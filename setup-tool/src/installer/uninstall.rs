use super::fnm::{uninstall_corepack_pnpm, uninstall_fnm_node_version};
use super::git::GitIdentity;
use super::{
    clean_progress_line, is_installer_ok_code, spawn_os_worker, BusyGuard, EventBus, WorkerEvent,
};
use crate::catalog::{AppSpec, InstallerKind};
use crate::detector::{
    check_winget_version, detect_app, is_corepack_pnpm_shim, is_fnm_managed_node_path,
    DetectionStatus, CREATE_NO_WINDOW,
};
use std::fs;
use std::io::{BufRead, BufReader};
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

/// Splits a Registry `UninstallString` / `QuietUninstallString` into `(executable, args)`.
pub fn parse_uninstall_command(raw: &str) -> Option<(String, String)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    if let Some(after_open) = trimmed.strip_prefix('"') {
        if let Some(close_idx) = after_open.find('"') {
            let exe = after_open[..close_idx].trim().to_string();
            let args = after_open[close_idx + 1..].trim().to_string();
            return (!exe.is_empty()).then_some((exe, args));
        }
    }

    let lower = trimmed.to_ascii_lowercase();
    let mut search_from = 0;
    while let Some(rel) = lower[search_from..].find(".exe") {
        let end = search_from + rel + 4;
        let next = trimmed.as_bytes().get(end).copied();
        if matches!(next, None | Some(b' ') | Some(b'\t') | Some(b'/')) {
            let exe = trimmed[..end].trim().to_string();
            let args = trimmed[end..].trim().to_string();
            return (!exe.is_empty()).then_some((exe, args));
        }
        search_from = end;
    }

    match trimmed.find(char::is_whitespace) {
        Some(idx) => {
            let exe = trimmed[..idx].trim().to_string();
            let args = trimmed[idx..].trim().to_string();
            (!exe.is_empty()).then_some((exe, args))
        }
        None => Some((trimmed.to_string(), String::new())),
    }
}

/// Validates a strict 38-character MSI ProductCode `{XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX}`.
pub fn is_strict_msi_guid(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.len() != 38 || bytes[0] != b'{' || bytes[37] != b'}' {
        return false;
    }
    for (idx, &b) in bytes.iter().enumerate().take(37).skip(1) {
        if matches!(idx, 9 | 14 | 19 | 24) {
            if b != b'-' {
                return false;
            }
        } else if !b.is_ascii_hexdigit() {
            return false;
        }
    }
    true
}

pub fn extract_msi_product_code_from_cmd(cmd: &str) -> Option<String> {
    if !cmd.to_ascii_lowercase().contains("msiexec") {
        return None;
    }
    let bytes = cmd.as_bytes();
    let mut i = 0;
    while i + 38 <= bytes.len() {
        if bytes[i] == b'{' && bytes[i + 37] == b'}' {
            if let Ok(candidate) = std::str::from_utf8(&bytes[i..i + 38]) {
                if is_strict_msi_guid(candidate) {
                    return Some(candidate.to_string());
                }
            }
        }
        i += 1;
    }
    None
}

pub fn extract_msi_product_code_from_entry(
    spec: &AppSpec,
    entry: &crate::win32::UninstallEntry,
) -> Option<String> {
    if let Some(code) = entry
        .quiet_uninstall_string
        .as_deref()
        .and_then(extract_msi_product_code_from_cmd)
    {
        return Some(code);
    }
    if let Some(code) = entry
        .uninstall_string
        .as_deref()
        .and_then(extract_msi_product_code_from_cmd)
    {
        return Some(code);
    }

    let subkey = entry.subkey_name.trim();
    if is_strict_msi_guid(subkey)
        && (entry.windows_installer || matches!(spec.installer_kind, InstallerKind::WixMsi { .. }))
    {
        return Some(subkey.to_string());
    }
    None
}

pub fn augment_silent_uninstall_args(spec: &AppSpec, exe: &str, existing_args: &str) -> String {
    let fname = Path::new(exe)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let tokens: Vec<String> = existing_args
        .split_whitespace()
        .map(str::to_string)
        .collect();

    if spec.id == "docker-desktop" {
        let mut out = tokens;
        if !out.iter().any(|token| token.eq_ignore_ascii_case("--quiet")) {
            out.push("--quiet".to_string());
        }
        return out.join(" ");
    }

    if spec.id == "discord"
        || (fname == "update.exe" && tokens.iter().any(|t| t.eq_ignore_ascii_case("--uninstall")))
    {
        let mut out = tokens;
        if !out.iter().any(|t| t.eq_ignore_ascii_case("--uninstall")) {
            out.push("--uninstall".to_string());
        }
        if !out
            .iter()
            .any(|t| t.eq_ignore_ascii_case("-s") || t.eq_ignore_ascii_case("--silent"))
        {
            out.push("-s".to_string());
        }
        return out.join(" ");
    }

    if fname.starts_with("unins0") || matches!(spec.installer_kind, InstallerKind::InnoSetup { .. })
    {
        let mut out: Vec<String> = tokens
            .into_iter()
            .filter(|t| !t.eq_ignore_ascii_case("/silent"))
            .collect();
        for flag in ["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART"] {
            if !out.iter().any(|t| t.eq_ignore_ascii_case(flag)) {
                out.push(flag.to_string());
            }
        }
        return out.join(" ");
    }

    if fname == "setup.exe" && spec.id == "chrome" {
        let mut out = tokens;
        for flag in ["--uninstall", "--force-uninstall"] {
            if !out.iter().any(|t| t.eq_ignore_ascii_case(flag)) {
                out.push(flag.to_string());
            }
        }
        return out.join(" ");
    }

    if matches!(spec.installer_kind, InstallerKind::Nsis)
        || matches!(fname.as_str(), "uninstall.exe" | "uninst.exe")
    {
        let mut out = tokens;
        // NSIS requires uppercase `/S` (lowercase `/s` opens the interactive GUI).
        if !out.iter().any(|t| t == "/S") {
            out.push("/S".to_string());
        }
        return out.join(" ");
    }

    existing_args.trim().to_string()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NativeUninstallAction {
    AppxPackage {
        full_name: String,
    },
    MsiProduct {
        product_code: String,
        is_hklm: bool,
    },
    Command {
        exe: String,
        args: String,
        is_hklm: bool,
    },
}

fn normalize_dir_cmp(path: &str) -> String {
    path.trim()
        .trim_matches('"')
        .trim_end_matches(['\\', '/'])
        .to_ascii_lowercase()
}

fn is_system_program_files_dir(dir: &str) -> bool {
    let norm = normalize_dir_cmp(dir);
    for env_key in ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"] {
        if let Ok(val) = std::env::var(env_key) {
            let env_norm = normalize_dir_cmp(&val);
            if !env_norm.is_empty() && (norm == env_norm || norm.starts_with(&format!("{}\\", env_norm)))
            {
                return true;
            }
        }
    }
    norm.starts_with(r"c:\program files\") || norm.starts_with(r"c:\program files (x86)\")
}

fn push_unique_action(plan: &mut Vec<NativeUninstallAction>, action: NativeUninstallAction) {
    let dup = plan.iter().any(|existing| match (existing, &action) {
        (
            NativeUninstallAction::AppxPackage { full_name: a },
            NativeUninstallAction::AppxPackage { full_name: b },
        ) => a.eq_ignore_ascii_case(b),
        (
            NativeUninstallAction::MsiProduct {
                product_code: a, ..
            },
            NativeUninstallAction::MsiProduct {
                product_code: b, ..
            },
        ) => a.eq_ignore_ascii_case(b),
        (
            NativeUninstallAction::Command {
                exe: a, args: aa, ..
            },
            NativeUninstallAction::Command {
                exe: b, args: ba, ..
            },
        ) => a.eq_ignore_ascii_case(b) && aa == ba,
        _ => false,
    });
    if !dup {
        plan.push(action);
    }
}

pub fn build_native_uninstall_plan(
    spec: &AppSpec,
    detected_install_dir: Option<&str>,
    appx_packages: &[crate::win32::AppxPackageEntry],
    exact_reg_entries: &[crate::win32::UninstallEntry],
    all_reg_entries: &[crate::win32::UninstallEntry],
) -> Vec<NativeUninstallAction> {
    let mut plan = Vec::new();

    if !spec.appx_package_prefixes.is_empty() {
        for pkg in appx_packages {
            let full_lower = pkg.full_name.to_ascii_lowercase();
            let matches = spec
                .appx_package_prefixes
                .iter()
                .any(|p| full_lower.starts_with(&p.to_ascii_lowercase()));
            if matches {
                push_unique_action(
                    &mut plan,
                    NativeUninstallAction::AppxPackage {
                        full_name: pkg.full_name.clone(),
                    },
                );
            }
        }
    }

    let mut reg_candidates: Vec<&crate::win32::UninstallEntry> = Vec::new();
    for entry in exact_reg_entries {
        reg_candidates.push(entry);
    }
    if !spec.uninstall_name_prefixes.is_empty() {
        for entry in all_reg_entries {
            if crate::detector::matches_uninstall_prefix(
                &entry.display_name,
                spec.uninstall_name_prefixes,
            ) {
                reg_candidates.push(entry);
            }
        }
    }

    let detected_norm = detected_install_dir
        .map(normalize_dir_cmp)
        .filter(|s| !s.is_empty());
    reg_candidates.sort_by_key(|entry| {
        let matches_dir = detected_norm.as_ref().is_some_and(|target| {
            entry
                .install_location
                .as_deref()
                .map(normalize_dir_cmp)
                .is_some_and(|loc| !loc.is_empty() && loc == *target)
        });
        if matches_dir {
            0usize
        } else {
            1usize
        }
    });

    for entry in reg_candidates {
        if let Some(product_code) = extract_msi_product_code_from_entry(spec, entry) {
            push_unique_action(
                &mut plan,
                NativeUninstallAction::MsiProduct {
                    product_code,
                    is_hklm: entry.is_hklm,
                },
            );
            continue;
        }

        let quiet_parsed = entry
            .quiet_uninstall_string
            .as_deref()
            .and_then(parse_uninstall_command)
            .filter(|(exe, _)| !exe.contains(['\\', '/']) || Path::new(exe).is_file());
        let chosen = quiet_parsed.or_else(|| {
            entry
                .uninstall_string
                .as_deref()
                .and_then(parse_uninstall_command)
        });
        if let Some((exe, raw_args)) = chosen {
            let args = augment_silent_uninstall_args(spec, &exe, &raw_args);
            push_unique_action(
                &mut plan,
                NativeUninstallAction::Command {
                    exe,
                    args,
                    is_hklm: entry.is_hklm,
                },
            );
        }
    }

    if let Some(dir) = detected_install_dir.map(str::trim).filter(|s| !s.is_empty()) {
        let dir_path = Path::new(dir);
        let is_hklm = is_system_program_files_dir(dir);

        for unins in ["unins000.exe", "unins001.exe"] {
            let p = dir_path.join(unins);
            if p.is_file() {
                push_unique_action(
                    &mut plan,
                    NativeUninstallAction::Command {
                        exe: p.to_string_lossy().to_string(),
                        args: "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART".to_string(),
                        is_hklm,
                    },
                );
            }
        }

        for uninst in ["uninstall.exe", "uninst.exe"] {
            let p = dir_path.join(uninst);
            if p.is_file() {
                push_unique_action(
                    &mut plan,
                    NativeUninstallAction::Command {
                        exe: p.to_string_lossy().to_string(),
                        args: "/S".to_string(),
                        is_hklm,
                    },
                );
            }
        }

        if spec.id == "discord" {
            let root_candidate = if dir_path.join("Update.exe").is_file() {
                Some(dir_path)
            } else {
                let is_app_dir = dir_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(|n| n.len() > 4 && n[..4].eq_ignore_ascii_case("app-"))
                    .unwrap_or(false);
                if is_app_dir {
                    dir_path
                        .parent()
                        .filter(|p| p.join("Update.exe").is_file())
                } else {
                    None
                }
            };
            if let Some(root) = root_candidate {
                if !root.join(".dead").exists() {
                    let update_exe = root.join("Update.exe");
                    push_unique_action(
                        &mut plan,
                        NativeUninstallAction::Command {
                            exe: update_exe.to_string_lossy().to_string(),
                            args: "--uninstall -s".to_string(),
                            is_hklm,
                        },
                    );
                }
            }
        }

        if spec.id == "chrome" {
            if let Ok(entries) = fs::read_dir(dir_path) {
                for entry in entries.flatten() {
                    let sub = entry.path();
                    if !sub.is_dir() {
                        continue;
                    }
                    let setup_exe = sub.join("Installer").join("setup.exe");
                    if setup_exe.is_file() {
                        let args = if is_hklm {
                            "--uninstall --system-level --force-uninstall"
                        } else {
                            "--uninstall --force-uninstall"
                        };
                        push_unique_action(
                            &mut plan,
                            NativeUninstallAction::Command {
                                exe: setup_exe.to_string_lossy().to_string(),
                                args: args.to_string(),
                                is_hklm,
                            },
                        );
                    }
                }
            }
        }
    }

    plan
}

fn wait_until_uninstalled(
    spec: &AppSpec,
    dir_hint: Option<&str>,
    max_wait_ms: u64,
) -> DetectionStatus {
    let mut status = detect_app(spec, dir_hint);
    if !status.is_installed() {
        return status;
    }
    let step_ms = 350u64;
    let mut elapsed = 0u64;
    while elapsed < max_wait_ms {
        std::thread::sleep(Duration::from_millis(step_ms));
        elapsed += step_ms;
        status = detect_app(spec, dir_hint);
        if !status.is_installed() {
            return status;
        }
    }
    status
}

fn complete_custom_uninstall(
    spec: &'static AppSpec,
    dir_hint: Option<&str>,
    bus: &EventBus,
    method: &str,
    result: Result<(), String>,
) {
    let verified = if result.is_ok() {
        wait_until_uninstalled(spec, dir_hint, 4500)
    } else {
        detect_app(spec, dir_hint)
    };
    if !verified.is_installed() {
        finalize_post_uninstall(spec, bus);
        bus.push(WorkerEvent::Log(crate::tr!(
            "✔ Đã gỡ cài đặt {} qua {}.",
            "✔ Uninstalled {} via {}.",
            spec.name,
            method
        )));
        bus.push(WorkerEvent::UninstallFinished {
            app_id: spec.id.to_string(),
            status: DetectionStatus::NotInstalled,
            error: None,
        });
        return;
    }

    let error = match result {
        Err(error) => error,
        Ok(()) => format!(
            "{} is still detected after the uninstall command",
            spec.name
        ),
    };
    bus.push(WorkerEvent::Log(crate::tr!(
        "⚠ Chưa gỡ được {} qua {}: {}",
        "⚠ Could not uninstall {} via {}: {}",
        spec.name,
        method,
        error
    )));
    bus.push(WorkerEvent::UninstallFinished {
        app_id: spec.id.to_string(),
        status: verified,
        error: Some(error),
    });
}

fn finalize_post_uninstall(spec: &AppSpec, bus: &EventBus) {
    if spec.id == "steam" {
        crate::win32::clean_stale_steam_hkcu_path();
    }
    if spec.id == "git" {
        bus.push(WorkerEvent::GitIdentityLoaded(GitIdentity::default()));
    }
    if spec.id == "fnm" && !detect_app(spec, None).is_installed() {
        if let Err(err) = crate::terminal_setup::remove_pwsh_fnm_profile(
            &crate::terminal_setup::resolve_pwsh_profile_path(),
        ) {
            bus.push(WorkerEvent::Log(crate::tr!(
                "⚠ Đã gỡ fnm nhưng chưa cập nhật được PowerShell profile: {}",
                "⚠ fnm was uninstalled, but the PowerShell profile could not be updated: {}",
                err
            )));
        }
    }
    if matches!(spec.id, "terminal" | "powershell" | "starship") {
        bus.push(WorkerEvent::TerminalSetupLoaded(
            crate::terminal_setup::detect_terminal_setup(None),
        ));
    }
}

pub fn uninstall_app_async(
    spec: &'static AppSpec,
    install_dir_hint: Option<String>,
    bus: EventBus,
) {
    spawn_os_worker(move || {
        let _busy = BusyGuard::new();
        let dir_hint = install_dir_hint
            .as_deref()
            .map(str::trim)
            .filter(|s| {
                !s.is_empty()
                    && !matches!(
                        spec.installer_kind,
                        InstallerKind::Msix
                            | InstallerKind::WingetOnly
                            | InstallerKind::FnmNode
                            | InstallerKind::InteractiveExe
                    )
            });

        let current = detect_app(spec, dir_hint);
        let detected_dir = match &current {
            DetectionStatus::Installed { install_dir, .. } => Some(install_dir.clone()),
            _ => dir_hint.map(str::to_string),
        };
        if !current.is_installed() {
            finalize_post_uninstall(spec, &bus);
            bus.push(WorkerEvent::Log(crate::tr!(
                "○ {} đã được gỡ cài đặt trước đó.",
                "○ {} is already uninstalled.",
                spec.name
            )));
            bus.push(WorkerEvent::UninstallFinished {
                app_id: spec.id.to_string(),
                status: DetectionStatus::NotInstalled,
                error: None,
            });
            return;
        }

        if matches!(spec.installer_kind, InstallerKind::FnmNode) {
            if let DetectionStatus::Installed {
                version, exe_path, ..
            } = &current
            {
                if is_fnm_managed_node_path(Path::new(exe_path)) {
                    bus.push(WorkerEvent::StatusUpdated {
                        app_id: spec.id.to_string(),
                        status: DetectionStatus::Uninstalling {
                            step: crate::tr!(
                                "Đang gỡ phiên bản Node.js qua fnm...",
                                "Uninstalling the Node.js version via fnm..."
                            ),
                            percent: None,
                        },
                    });
                    bus.push(WorkerEvent::Log(crate::tr!(
                        "▶ Đang gỡ Node.js {} qua fnm...",
                        "▶ Uninstalling Node.js {} via fnm...",
                        version
                    )));
                    let result = uninstall_fnm_node_version(version);
                    complete_custom_uninstall(spec, dir_hint, &bus, "fnm", result);
                    return;
                }
            }
        }

        if spec.id == "pnpm" {
            if let DetectionStatus::Installed { exe_path, .. } = &current {
                if is_corepack_pnpm_shim(Path::new(exe_path)) {
                    bus.push(WorkerEvent::StatusUpdated {
                        app_id: spec.id.to_string(),
                        status: DetectionStatus::Uninstalling {
                            step: crate::tr!(
                                "Đang gỡ shim pnpm của Corepack...",
                                "Uninstalling the Corepack pnpm shim..."
                            ),
                            percent: None,
                        },
                    });
                    bus.push(WorkerEvent::Log(crate::tr!(
                        "▶ Đang gỡ shim pnpm qua Corepack...",
                        "▶ Uninstalling the pnpm shim via Corepack..."
                    )));
                    let result = uninstall_corepack_pnpm(Path::new(exe_path));
                    complete_custom_uninstall(spec, dir_hint, &bus, "Corepack", result);
                    return;
                }
            }
        }

        // Attempt 1: Winget uninstall (no `--source winget` so local ARP/MSIX packages match)
        let winget_version = if spec.winget_id.trim().is_empty() {
            None
        } else {
            check_winget_version()
        };
        if let Some(wg_ver) = winget_version {
            bus.push(WorkerEvent::WingetStatus(Some(wg_ver)));
            bus.push(WorkerEvent::StatusUpdated {
                app_id: spec.id.to_string(),
                status: DetectionStatus::Uninstalling {
                    step: crate::tr!(
                        "Đang gỡ cài đặt qua Winget...",
                        "Uninstalling via Winget..."
                    ),
                    percent: None,
                },
            });
            bus.push(WorkerEvent::Log(crate::tr!(
                "▶ Đang gỡ cài đặt {} qua Winget ({})...",
                "▶ Uninstalling {} via Winget ({})...",
                spec.name,
                spec.winget_id
            )));

            let wg_args = [
                "uninstall",
                "--id",
                spec.winget_id,
                "-e",
                "--silent",
                "--accept-source-agreements",
                "--disable-interactivity",
            ];
            if let Ok(mut child) = Command::new("winget")
                .args(wg_args)
                .creation_flags(CREATE_NO_WINDOW)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
            {
                let stderr_handle = child.stderr.take().map(|stderr| {
                    let bus_err = bus.clone();
                    std::thread::spawn(move || {
                        let reader = BufReader::new(stderr);
                        for line in reader.lines().map_while(Result::ok) {
                            let cleaned = clean_progress_line(&line);
                            if !cleaned.is_empty() {
                                bus_err.push(WorkerEvent::Log(format!("  [winget] {}", cleaned)));
                            }
                        }
                    })
                });

                if let Some(stdout) = child.stdout.take() {
                    let reader = BufReader::new(stdout);
                    for line in reader.lines().map_while(Result::ok) {
                        let cleaned = clean_progress_line(&line);
                        if !cleaned.is_empty() {
                            bus.push(WorkerEvent::Log(format!("  {}", cleaned)));
                        }
                    }
                }

                if let Some(h) = stderr_handle {
                    let _ = h.join();
                }
                let exit_code = child.wait().ok().and_then(|s| s.code());
                let verified = wait_until_uninstalled(spec, dir_hint, 4500);
                if !verified.is_installed() {
                    finalize_post_uninstall(spec, &bus);
                    bus.push(WorkerEvent::Log(crate::tr!(
                        "✔ Đã gỡ cài đặt hoàn tất {} qua Winget!",
                        "✔ {} uninstalled via Winget!",
                        spec.name
                    )));
                    bus.push(WorkerEvent::UninstallFinished {
                        app_id: spec.id.to_string(),
                        status: DetectionStatus::NotInstalled,
                        error: None,
                    });
                    return;
                }

                let code_note = exit_code
                    .map(|c| crate::tr!(" (mã thoát: 0x{:X})", " (exit code: 0x{:X})", c as u32))
                    .unwrap_or_default();
                bus.push(WorkerEvent::Log(crate::tr!(
                    "⚠ Winget chưa gỡ xong{}, chuyển sang trình gỡ cài đặt gốc...",
                    "⚠ Winget did not finish uninstalling{}, falling back to native uninstaller...",
                    code_note
                )));
        } else if !spec.winget_id.trim().is_empty() {
            bus.push(WorkerEvent::Log(crate::tr!(
                "⚠ Không gọi được Winget, chuyển sang trình gỡ cài đặt gốc...",
                "⚠ Could not run Winget, falling back to native uninstaller..."
            )));
        }
        }

        // Attempt 2: Native Direct Uninstaller (AppX / MSI / Registry / Disk fallback + UAC)
        bus.push(WorkerEvent::StatusUpdated {
            app_id: spec.id.to_string(),
            status: DetectionStatus::Uninstalling {
                step: crate::tr!(
                    "Đang chạy trình gỡ cài đặt gốc...",
                    "Running native silent uninstaller..."
                ),
                percent: None,
            },
        });
        bus.push(WorkerEvent::Log(crate::tr!(
            "▶ Đang chạy trình gỡ cài đặt ngầm cho {}...",
            "▶ Running native silent uninstaller for {}...",
            spec.name
        )));

        let appx = crate::win32::enumerate_appx_packages();
        let mut exact_entries = Vec::new();
        for root in [
            crate::win32::HKEY_CURRENT_USER,
            crate::win32::HKEY_LOCAL_MACHINE,
        ] {
            for subkey in spec.uninstall_reg_subkeys {
                if let Some(entry) = crate::win32::reg_read_uninstall_entry(root, subkey) {
                    exact_entries.push(entry);
                }
            }
        }
        let all_entries = crate::win32::enumerate_uninstall_entries();
        let actions = build_native_uninstall_plan(
            spec,
            detected_dir.as_deref(),
            &appx,
            &exact_entries,
            &all_entries,
        );

        let mut uac_cancelled = false;
        for action in &actions {
            match action {
                NativeUninstallAction::AppxPackage { full_name } => {
                    let ps_cmd = format!(
                        "Remove-AppxPackage -Package '{}'",
                        full_name.replace('\'', "''")
                    );
                    let _ = Command::new("powershell.exe")
                        .args([
                            "-NoProfile",
                            "-NonInteractive",
                            "-ExecutionPolicy",
                            "Bypass",
                            "-Command",
                            &ps_cmd,
                        ])
                        .creation_flags(CREATE_NO_WINDOW)
                        .output();
                }
                NativeUninstallAction::MsiProduct {
                    product_code,
                    is_hklm,
                } => {
                    let msi_args = format!("/x \"{}\" /qn /norestart", product_code);
                    let mut cmd = Command::new("msiexec.exe");
                    cmd.raw_arg(&msi_args);
                    let out = cmd.creation_flags(CREATE_NO_WINDOW).output();
                    let code = out.as_ref().ok().and_then(|o| o.status.code());
                    let ok = is_installer_ok_code(code) || code == Some(1605);
                    if !ok && (*is_hklm || matches!(code, Some(1603 | 1625))) {
                        bus.push(WorkerEvent::Log(crate::tr!(
                            "ℹ Đang yêu cầu quyền Quản trị viên (UAC) để gỡ {}...",
                            "ℹ Requesting Administrator permission (UAC) to uninstall {}...",
                            spec.name
                        )));
                        match crate::win32::run_elevated_and_wait(
                            "msiexec.exe",
                            &msi_args,
                            None,
                            300_000,
                        ) {
                            Err(crate::win32::ElevatedRunError::Cancelled) => {
                                uac_cancelled = true;
                                break;
                            }
                            Err(crate::win32::ElevatedRunError::TimedOut) => {
                                bus.push(WorkerEvent::Log(crate::tr!(
                                    "⚠ Trình gỡ cài đặt đã hết thời gian chờ.",
                                    "⚠ Elevated uninstaller timed out."
                                )));
                            }
                            Err(crate::win32::ElevatedRunError::Failed(e)) => {
                                bus.push(WorkerEvent::Log(format!("⚠ {}", e)));
                            }
                            Ok(_) => {}
                        }
                    }
                }
                NativeUninstallAction::Command { exe, args, is_hklm } => {
                    let mut cmd = Command::new(exe);
                    let trimmed_args = args.trim();
                    if !trimmed_args.is_empty() {
                        cmd.raw_arg(trimmed_args);
                    }
                    let res = cmd.creation_flags(CREATE_NO_WINDOW).output();
                    let needs_uac = match &res {
                        Err(e) => e.raw_os_error() == Some(740),
                        Ok(out) => {
                            let code = out.status.code();
                            !is_installer_ok_code(code) && *is_hklm
                        }
                    };
                    if needs_uac {
                        bus.push(WorkerEvent::Log(crate::tr!(
                            "ℹ Đang yêu cầu quyền Quản trị viên (UAC) để gỡ {}...",
                            "ℹ Requesting Administrator permission (UAC) to uninstall {}...",
                            spec.name
                        )));
                        match crate::win32::run_elevated_and_wait(
                            exe,
                            trimmed_args,
                            None,
                            300_000,
                        ) {
                            Err(crate::win32::ElevatedRunError::Cancelled) => {
                                uac_cancelled = true;
                                break;
                            }
                            Err(crate::win32::ElevatedRunError::TimedOut) => {
                                bus.push(WorkerEvent::Log(crate::tr!(
                                    "⚠ Trình gỡ cài đặt đã hết thời gian chờ.",
                                    "⚠ Elevated uninstaller timed out."
                                )));
                            }
                            Err(crate::win32::ElevatedRunError::Failed(e)) => {
                                bus.push(WorkerEvent::Log(format!("⚠ {}", e)));
                            }
                            Ok(_) => {}
                        }
                    }
                }
            }

            if !wait_until_uninstalled(spec, dir_hint, 4500).is_installed() {
                break;
            }
        }

        let final_status = wait_until_uninstalled(spec, dir_hint, 4500);
        if !final_status.is_installed() {
            finalize_post_uninstall(spec, &bus);
            bus.push(WorkerEvent::Log(crate::tr!(
                "✔ Đã gỡ cài đặt thành công {}!",
                "✔ {} uninstalled successfully!",
                spec.name
            )));
            bus.push(WorkerEvent::UninstallFinished {
                app_id: spec.id.to_string(),
                status: DetectionStatus::NotInstalled,
                error: None,
            });
        } else {
            let msg = if uac_cancelled {
                crate::tr!(
                    "Đã hủy cấp quyền Quản trị viên (UAC) khi gỡ {}.",
                    "Administrator permission (UAC) was cancelled while uninstalling {}.",
                    spec.name
                )
            } else if actions.is_empty() {
                crate::tr!(
                    "Không tìm thấy trình gỡ cài đặt cho {}.",
                    "Could not find an uninstaller for {}.",
                    spec.name
                )
            } else {
                crate::tr!(
                    "Gỡ cài đặt {} chưa hoàn tất. Hãy đóng ứng dụng nếu đang mở rồi thử lại.",
                    "Uninstalling {} did not complete. Close the app if it is open and try again.",
                    spec.name
                )
            };
            bus.push(WorkerEvent::Log(format!("✖ {}", msg)));
            bus.push(WorkerEvent::UninstallFinished {
                app_id: spec.id.to_string(),
                status: final_status,
                error: Some(msg),
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::APPS;

    #[test]
    fn test_uninstall_async_is_noop_in_tests() {
        static MISSING_APP: AppSpec = AppSpec {
            id: "hermes-test-missing-app",
            name: "Hermes Test Missing App",
            icon_svg: "",
            publisher: "",
            category: "",
            category_en: "",
            description: "",
            description_en: "",
            winget_id: "",
            default_custom_dir: "",
            folder_leaf_name: "hermes-test-missing-app",
            uninstall_reg_subkeys: &[],
            uninstall_name_prefixes: &[],
            appx_package_prefixes: &[],
            standard_dirs: &[],
            exe_rel_path: "hermes-test-missing-app.exe",
            cli_shim_rel_paths: &[],
            cli_cmd: "",
            package_json_rel_path: None,
            dist_info_pkg: None,
            github_latest_asset: None,
            direct_download_urls: &[],
            installer_filename: "",
            installer_kind: InstallerKind::Nsis,
        };

        let (wake_tx, wake_rx) = std::sync::mpsc::channel();
        let bus = EventBus::with_waker(move || {
            let _ = wake_tx.send(());
        });
        uninstall_app_async(&MISSING_APP, None, bus);

        assert!(
            wake_rx.recv_timeout(Duration::from_millis(500)).is_err(),
            "unit tests must not launch uninstall workers"
        );
    }

    #[test]
    fn test_parse_uninstall_command_quoted_and_unquoted() {
        assert_eq!(
            parse_uninstall_command(r#""C:\Program Files\Git\unins000.exe" /SILENT"#),
            Some((
                r"C:\Program Files\Git\unins000.exe".to_string(),
                "/SILENT".to_string()
            ))
        );
        assert_eq!(
            parse_uninstall_command(r"C:\Program Files\Git\unins000.exe /SILENT /NORESTART"),
            Some((
                r"C:\Program Files\Git\unins000.exe".to_string(),
                "/SILENT /NORESTART".to_string()
            ))
        );
        assert_eq!(
            parse_uninstall_command(
                "MsiExec.exe/X{2814AA46-8475-4B5A-B9EB-47359B66EA3E}"
            ),
            Some((
                "MsiExec.exe".to_string(),
                "/X{2814AA46-8475-4B5A-B9EB-47359B66EA3E}".to_string()
            ))
        );
        assert_eq!(parse_uninstall_command("   "), None);
    }

    #[test]
    fn test_extract_msi_product_code_rejects_inno_is1_and_extracts_valid_guids() {
        let vscode = APPS.iter().find(|a| a.id == "vscode").unwrap();
        let anki = APPS.iter().find(|a| a.id == "anki").unwrap();

        let inno_entry = crate::win32::UninstallEntry {
            subkey_name: "{771FD6B0-FA20-440A-A002-3B3BAC16DC50}_is1".to_string(),
            is_hklm: false,
            display_name: "Microsoft Visual Studio Code (User)".to_string(),
            publisher: None,
            display_version: None,
            install_location: None,
            display_icon: None,
            uninstall_string: Some(r#""C:\Installers\Microsoft VS Code\unins000.exe""#.to_string()),
            quiet_uninstall_string: None,
            windows_installer: false,
        };
        assert_eq!(extract_msi_product_code_from_entry(vscode, &inno_entry), None);

        let msi_entry = crate::win32::UninstallEntry {
            subkey_name: "{2814AA46-8475-4B5A-B9EB-47359B66EA3E}".to_string(),
            is_hklm: true,
            display_name: "Anki".to_string(),
            publisher: None,
            display_version: None,
            install_location: None,
            display_icon: None,
            uninstall_string: Some(
                "MsiExec.exe /I{2814AA46-8475-4B5A-B9EB-47359B66EA3E}".to_string(),
            ),
            quiet_uninstall_string: None,
            windows_installer: true,
        };
        assert_eq!(
            extract_msi_product_code_from_entry(anki, &msi_entry),
            Some("{2814AA46-8475-4B5A-B9EB-47359B66EA3E}".to_string())
        );
    }

    #[test]
    fn test_augment_silent_uninstall_args_for_inno_nsis_and_chrome() {
        let git = APPS.iter().find(|a| a.id == "git").unwrap();
        let steam = APPS.iter().find(|a| a.id == "steam").unwrap();
        let chrome = APPS.iter().find(|a| a.id == "chrome").unwrap();

        assert_eq!(
            augment_silent_uninstall_args(
                git,
                r"C:\Installers\Git\unins000.exe",
                "/SILENT /LOG"
            ),
            "/LOG /VERYSILENT /SUPPRESSMSGBOXES /NORESTART"
        );
        assert_eq!(
            augment_silent_uninstall_args(steam, r"C:\Installers\Steam\uninstall.exe", ""),
            "/S"
        );
        assert_eq!(
            augment_silent_uninstall_args(
                chrome,
                r"C:\Program Files\Google\Chrome\Application\134.0.0.0\Installer\setup.exe",
                "--uninstall --system-level --multi-install --chrome"
            ),
            "--uninstall --system-level --multi-install --chrome --force-uninstall"
        );
    }

    #[test]
    fn test_build_native_uninstall_plan_covers_msix_msi_inno_nsis_and_chrome() {
        let terminal = APPS.iter().find(|a| a.id == "terminal").unwrap();
        let anki = APPS.iter().find(|a| a.id == "anki").unwrap();
        let vscode = APPS.iter().find(|a| a.id == "vscode").unwrap();
        let steam = APPS.iter().find(|a| a.id == "steam").unwrap();
        let chrome = APPS.iter().find(|a| a.id == "chrome").unwrap();

        let appx = vec![crate::win32::AppxPackageEntry {
            full_name: "Microsoft.WindowsTerminal_1.22.11141.0_x64__8wekyb3d8bbwe".to_string(),
            version: "1.22.11141".to_string(),
            root_folder: r"C:\Program Files\WindowsApps\WT".to_string(),
        }];
        let term_plan = build_native_uninstall_plan(terminal, None, &appx, &[], &[]);
        assert_eq!(
            term_plan,
            vec![NativeUninstallAction::AppxPackage {
                full_name: "Microsoft.WindowsTerminal_1.22.11141.0_x64__8wekyb3d8bbwe".to_string(),
            }]
        );

        let msi_entry = crate::win32::UninstallEntry {
            subkey_name: "{2814AA46-8475-4B5A-B9EB-47359B66EA3E}".to_string(),
            is_hklm: true,
            display_name: "Anki".to_string(),
            publisher: None,
            display_version: None,
            install_location: Some(r"C:\Installers\Anki".to_string()),
            display_icon: None,
            uninstall_string: Some(
                "MsiExec.exe /X{2814AA46-8475-4B5A-B9EB-47359B66EA3E}".to_string(),
            ),
            quiet_uninstall_string: None,
            windows_installer: true,
        };
        assert_eq!(
            build_native_uninstall_plan(anki, Some(r"C:\Installers\Anki"), &[], &[msi_entry], &[]),
            vec![NativeUninstallAction::MsiProduct {
                product_code: "{2814AA46-8475-4B5A-B9EB-47359B66EA3E}".to_string(),
                is_hklm: true,
            }]
        );

        let vscode_entry = crate::win32::UninstallEntry {
            subkey_name: "{771FD6B0-FA20-440A-A002-3B3BAC16DC50}_is1".to_string(),
            is_hklm: false,
            display_name: "Microsoft Visual Studio Code (User)".to_string(),
            publisher: None,
            display_version: None,
            install_location: Some(r"C:\Installers\Microsoft VS Code".to_string()),
            display_icon: None,
            uninstall_string: Some(r#""C:\Installers\Microsoft VS Code\unins000.exe""#.to_string()),
            quiet_uninstall_string: None,
            windows_installer: false,
        };
        assert_eq!(
            build_native_uninstall_plan(
                vscode,
                Some(r"C:\Installers\Microsoft VS Code"),
                &[],
                &[vscode_entry],
                &[]
            ),
            vec![NativeUninstallAction::Command {
                exe: r"C:\Installers\Microsoft VS Code\unins000.exe".to_string(),
                args: "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART".to_string(),
                is_hklm: false,
            }]
        );

        let steam_entry = crate::win32::UninstallEntry {
            subkey_name: "Steam".to_string(),
            is_hklm: true,
            display_name: "Steam".to_string(),
            publisher: None,
            display_version: None,
            install_location: Some(r"C:\Installers\Steam".to_string()),
            display_icon: None,
            uninstall_string: Some(r#""C:\Installers\Steam\uninstall.exe""#.to_string()),
            quiet_uninstall_string: None,
            windows_installer: false,
        };
        assert_eq!(
            build_native_uninstall_plan(steam, Some(r"C:\Installers\Steam"), &[], &[steam_entry], &[]),
            vec![NativeUninstallAction::Command {
                exe: r"C:\Installers\Steam\uninstall.exe".to_string(),
                args: "/S".to_string(),
                is_hklm: true,
            }]
        );

        let chrome_entry = crate::win32::UninstallEntry {
            subkey_name: "Google Chrome".to_string(),
            is_hklm: true,
            display_name: "Google Chrome".to_string(),
            publisher: None,
            display_version: None,
            install_location: Some(r"Z:\MockApps\Google\Chrome\Application".to_string()),
            display_icon: None,
            uninstall_string: Some(
                r#""Z:\MockApps\Google\Chrome\Application\134.0.0.0\Installer\setup.exe" --uninstall --system-level --multi-install --chrome"#
                    .to_string(),
            ),
            quiet_uninstall_string: None,
            windows_installer: false,
        };
        assert_eq!(
            build_native_uninstall_plan(
                chrome,
                Some(r"Z:\MockApps\Google\Chrome\Application"),
                &[],
                &[chrome_entry],
                &[]
            ),
            vec![NativeUninstallAction::Command {
                exe: r"Z:\MockApps\Google\Chrome\Application\134.0.0.0\Installer\setup.exe"
                    .to_string(),
                args: "--uninstall --system-level --multi-install --chrome --force-uninstall"
                    .to_string(),
                is_hklm: true,
            }]
        );
    }

    #[test]
    fn test_augment_silent_uninstall_args_for_discord_squirrel() {
        let discord = APPS.iter().find(|a| a.id == "discord").unwrap();
        assert_eq!(
            augment_silent_uninstall_args(
                discord,
                r"C:\Users\me\AppData\Local\Discord\Update.exe",
                "--uninstall"
            ),
            "--uninstall -s"
        );
        assert_eq!(
            augment_silent_uninstall_args(
                discord,
                r"C:\Users\me\AppData\Local\Discord\Update.exe",
                "--uninstall -s"
            ),
            "--uninstall -s"
        );
        assert_eq!(
            augment_silent_uninstall_args(
                discord,
                r"C:\Users\me\AppData\Local\Discord\Update.exe",
                ""
            ),
            "--uninstall -s"
        );
    }

    #[test]
    fn test_build_native_uninstall_plan_discord_registry_and_disk_fallback() {
        let discord = APPS.iter().find(|a| a.id == "discord").unwrap();
        let tmp = std::env::temp_dir().join(format!("laptop-setup-discord-uninst-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let update_exe = tmp.join("Update.exe");
        fs::write(&update_exe, b"MZ").unwrap();

        let dir_str = tmp.to_string_lossy().to_string();
        let update_str = update_exe.to_string_lossy().to_string();

        // Registry entry gets augmented with `-s`
        let reg_entry = crate::win32::UninstallEntry {
            subkey_name: "Discord".to_string(),
            is_hklm: false,
            display_name: "Discord".to_string(),
            publisher: Some("Discord Inc.".to_string()),
            display_version: Some("1.0.9175".to_string()),
            install_location: Some(dir_str.clone()),
            display_icon: None,
            uninstall_string: Some(format!("\"{}\" --uninstall", update_str)),
            quiet_uninstall_string: None,
            windows_installer: false,
        };
        assert_eq!(
            build_native_uninstall_plan(discord, Some(&dir_str), &[], &[reg_entry], &[]),
            vec![NativeUninstallAction::Command {
                exe: update_str.clone(),
                args: "--uninstall -s".to_string(),
                is_hklm: false,
            }]
        );

        // Disk fallback without registry entry
        assert_eq!(
            build_native_uninstall_plan(discord, Some(&dir_str), &[], &[], &[]),
            vec![NativeUninstallAction::Command {
                exe: update_str,
                args: "--uninstall -s".to_string(),
                is_hklm: false,
            }]
        );

        // .dead directory returns empty plan
        fs::write(tmp.join(".dead"), b"").unwrap();
        assert!(build_native_uninstall_plan(discord, Some(&dir_str), &[], &[], &[]).is_empty());

        let _ = fs::remove_dir_all(&tmp);
    }
}