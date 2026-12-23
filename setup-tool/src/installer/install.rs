use super::desktop_shortcuts::{
    cleanup_new_desktop_shortcuts, quote_windows_arg, DesktopShortcutSnapshot,
};
use super::download::{clean_progress_line, download_file_with_progress, resolve_github_latest_url};
use super::events::{spawn_os_worker, BusyGuard, EventBus, TempDirGuard, WorkerEvent};
use super::fnm::{finalize_fnm_post_install, install_node_with_fnm};
use super::git::finalize_git_post_install;
use crate::catalog::{AppSpec, InstallerKind};
use crate::detector::{check_winget_version, detect_app, DetectionStatus, CREATE_NO_WINDOW};
use std::fs;
use std::io::{BufRead, BufReader};
use std::os::windows::process::{CommandExt, ExitStatusExt};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Output, Stdio};

pub fn sanitize_custom_dir(raw: &str) -> Result<Option<String>, String> {
    let trimmed = raw
        .trim()
        .trim_matches('"')
        .trim()
        .trim_end_matches(['\\', '/']);
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed
        .chars()
        .any(|c| c.is_control() || matches!(c, '"' | '<' | '>' | '|' | '?' | '*'))
    {
        return Err(crate::tr!(
            "Đường dẫn cài đặt chứa ký tự không hợp lệ.",
            "The install path contains invalid characters."
        ));
    }

    let path = Path::new(trimmed);
    let mut has_prefix = false;
    let mut has_root = false;
    let mut has_normal = false;
    for comp in path.components() {
        match comp {
            Component::Prefix(_) => has_prefix = true,
            Component::RootDir => has_root = true,
            Component::Normal(seg) => {
                if seg.to_string_lossy().contains(':') {
                    return Err(crate::tr!(
                        "Đường dẫn cài đặt chứa ký tự ':' không hợp lệ.",
                        "The install path contains an invalid ':' character."
                    ));
                }
                has_normal = true;
            }
            Component::ParentDir | Component::CurDir => {
                return Err(crate::tr!(
                    "Đường dẫn cài đặt phải là đường dẫn tuyệt đối chuẩn.",
                    "The install path must be a normalized absolute path."
                ));
            }
        }
    }

    if !has_prefix || !has_root || !has_normal {
        return Err(crate::tr!(
            "Đường dẫn cài đặt phải là thư mục tuyệt đối hợp lệ (ví dụ C:\\Installers\\App).",
            "The install path must be a valid absolute folder (for example C:\\Installers\\App)."
        ));
    }

    Ok(Some(trimmed.to_string()))
}

/// Builds Inno Setup arguments for direct execution and `--override` string for Winget.
pub fn build_inno_args(
    custom_dir: Option<&str>,
    merge_tasks: &str,
    desktop_icon_task: Option<&str>,
    create_desktop_shortcuts: bool,
) -> (Vec<String>, String) {
    let mut direct_args = vec![
        "/VERYSILENT".to_string(),
        "/SUPPRESSMSGBOXES".to_string(),
        "/NORESTART".to_string(),
        "/SP-".to_string(),
    ];

    let mut override_parts = vec![
        "/VERYSILENT".to_string(),
        "/SUPPRESSMSGBOXES".to_string(),
        "/NORESTART".to_string(),
        "/SP-".to_string(),
    ];

    if let Some(dir) = custom_dir {
        if !dir.trim().is_empty() {
            direct_args.push(format!("/DIR={}", dir));
            override_parts.push(format!("/DIR=\"{}\"", dir));
        }
    }

    let mut tasks: Vec<String> = merge_tasks
        .split(',')
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .collect();
    if !create_desktop_shortcuts {
        if let Some(task) = desktop_icon_task.map(str::trim).filter(|t| !t.is_empty()) {
            let deny_task = format!("!{}", task);
            if !tasks.iter().any(|t| t.eq_ignore_ascii_case(&deny_task)) {
                tasks.push(deny_task);
            }
        }
    }
    let effective_tasks = tasks.join(",");
    if !effective_tasks.is_empty() {
        direct_args.push(format!("/MERGETASKS={}", effective_tasks));
        override_parts.push(format!("/MERGETASKS={}", effective_tasks));
    }

    (direct_args, override_parts.join(" "))
}

/// Builds the `winget install` argument list for the given `AppSpec` and optional custom directory.
pub fn build_winget_install_args(
    spec: &AppSpec,
    dir_hint: Option<&str>,
    create_desktop_shortcuts: bool,
) -> Vec<String> {
    let mut wg_args = vec![
        "install".to_string(),
        "--id".to_string(),
        spec.winget_id.to_string(),
        "-e".to_string(),
        "--source".to_string(),
        "winget".to_string(),
        "--accept-package-agreements".to_string(),
        "--accept-source-agreements".to_string(),
        "--disable-interactivity".to_string(),
        "--silent".to_string(),
        "--force".to_string(),
    ];

    match spec.installer_kind {
        InstallerKind::InnoSetup {
            merge_tasks,
            desktop_icon_task,
        } => {
            let (_, winget_override) = build_inno_args(
                dir_hint,
                merge_tasks,
                desktop_icon_task,
                create_desktop_shortcuts,
            );
            if !winget_override.is_empty() {
                wg_args.push("--override".to_string());
                wg_args.push(winget_override);
            }
        }
        InstallerKind::WixMsi { location_prop } => {
            if !location_prop.trim().is_empty() {
                if let Some(dir) = dir_hint {
                    wg_args.push("--location".to_string());
                    wg_args.push(dir.to_string());
                }
            }
        }
        InstallerKind::Nsis => {
            if dir_hint.is_some() {
                let (winget_override, _) = build_nsis_args(dir_hint);
                wg_args.push("--override".to_string());
                wg_args.push(winget_override);
            }
        }
        InstallerKind::Msix => {}
        InstallerKind::FnmNode => {}
        InstallerKind::InteractiveExe => {}
        InstallerKind::WingetWithLocation => {
            if let Some(dir) = dir_hint {
                wg_args.push("--location".to_string());
                wg_args.push(dir.to_string());
            }
        }
        InstallerKind::WingetOnly => {}
        InstallerKind::CustomExe { winget_override, .. } => {
            if let Some(override_args) = winget_override {
                wg_args.push("--override".to_string());
                wg_args.push(override_args.to_string());
            }
        }
    }

    wg_args
}

/// Builds `msiexec.exe` raw command-line tokens so paths with spaces are quoted properly (`PROP="C:\Path"`).
pub fn build_msi_raw_args(
    msi_path: &Path,
    custom_dir: Option<&str>,
    location_prop: &str,
) -> Vec<String> {
    let mut args = vec![
        "/i".to_string(),
        format!("\"{}\"", msi_path.to_string_lossy()),
        "/qn".to_string(),
        "/norestart".to_string(),
    ];
    if let Some(dir) = custom_dir {
        if !dir.trim().is_empty() && !location_prop.trim().is_empty() {
            args.push(format!("{}=\"{}\"", location_prop, dir));
        }
    }
    args
}


pub fn build_nsis_args(custom_dir: Option<&str>) -> (String, Option<String>) {
    if let Some(dir) = custom_dir.map(str::trim).filter(|d| !d.is_empty()) {
        let d_arg = format!("/D={}", dir);
        (format!("/S {}", d_arg), Some(d_arg))
    } else {
        ("/S".to_string(), None)
    }
}


pub fn is_installer_ok_code(code: Option<i32>) -> bool {
    matches!(code, Some(0 | 3010 | 1641))
}

pub fn is_winget_ok_code(code: Option<i32>) -> bool {
    matches!(code, Some(0)) || matches!(code.map(|c| c as u32), Some(0x8A15_002B | 0x8A15_0061))
}

pub fn resolve_effective_install_dir(
    spec: &'static AppSpec,
    custom_dir_raw: &str,
    default_dir: &str,
    user_customized_dir: bool,
) -> (String, bool) {
    if user_customized_dir {
        return (custom_dir_raw.to_string(), false);
    }
    let trimmed = custom_dir_raw.trim();
    let default_trimmed = default_dir.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case(default_trimmed) {
        return (custom_dir_raw.to_string(), false);
    }

    if matches!(detect_app(spec, Some(trimmed)), DetectionStatus::NotInstalled) {
        (default_dir.to_string(), true)
    } else {
        (custom_dir_raw.to_string(), false)
    }
}


pub fn cleanup_empty_dir_if_created(dir: &Path, existed_before: bool) {
    if !existed_before {
        let _ = fs::remove_dir(dir);
    }
}

struct AutoCreatedDirGuard {
    dir: Option<PathBuf>,
    existed_before: bool,
    keep: bool,
}

impl Drop for AutoCreatedDirGuard {
    fn drop(&mut self) {
        if !self.keep {
            if let Some(ref dir) = self.dir {
                cleanup_empty_dir_if_created(dir, self.existed_before);
            }
        }
    }
}

pub fn apply_terminal_setup_async(
    starting_dir: String,
    font_size: String,
    line_height: String,
    bus: EventBus,
) {
    std::thread::spawn(move || {
        let res = crate::terminal_setup::apply_terminal_dev_setup(
            &starting_dir,
            &font_size,
            &line_height,
            &bus,
        );
        if let Err(ref err) = res {
            bus.push(WorkerEvent::Log(format!("✖ [Terminal] {}", err)));
        }
        bus.push(WorkerEvent::TerminalSetupSaveFinished(res));
    });
}

pub fn run_elevated_repair_winrar_icons(exe_path: &Path) -> i32 {
    let is_winrar_exe = exe_path.is_file()
        && exe_path
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("winrar.exe"));
    if !is_winrar_exe {
        return 2;
    }
    match crate::win32::apply_winrar_default_icon_repairs(exe_path) {
        Ok(_) => 0,
        Err(_) => 1,
    }
}

fn finalize_winrar_post_install(spec: &AppSpec, verified: &DetectionStatus, bus: &EventBus) {
    if spec.id != "winrar" {
        return;
    }
    let DetectionStatus::Installed { ref exe_path, .. } = verified else {
        return;
    };
    let exe = Path::new(exe_path);
    if !exe.is_file() {
        return;
    }
    match crate::win32::apply_winrar_default_icon_repairs(exe) {
        Ok(0) => {}
        Ok(n) => {
            bus.push(WorkerEvent::Log(crate::tr!(
                "✔ [WinRAR] Đã cập nhật lại {} khóa icon tệp nén về thư mục mới.",
                "✔ [WinRAR] Repaired {} stale archive file icon association(s).",
                n
            )));
        }
        Err(5) => {
            bus.push(WorkerEvent::Log(crate::tr!(
                "ℹ [WinRAR] Đang yêu cầu quyền Quản trị viên (UAC) để sửa khóa icon tệp nén cũ...",
                "ℹ [WinRAR] Requesting Administrator permission (UAC) to repair stale archive icon keys..."
            )));
            if let Ok(cur_exe) = std::env::current_exe() {
                let params = format!("--repair-winrar-icons {}", quote_windows_arg(exe_path));
                let _ = crate::win32::run_elevated_and_wait(
                    &cur_exe.to_string_lossy(),
                    &params,
                    None,
                    30_000,
                );
            }
            if crate::win32::find_stale_winrar_default_icons(exe).is_empty() {
                bus.push(WorkerEvent::Log(crate::tr!(
                    "✔ [WinRAR] Đã cập nhật lại icon tệp nén về thư mục mới.",
                    "✔ [WinRAR] Repaired stale archive file icon associations."
                )));
            } else {
                bus.push(WorkerEvent::Log(crate::tr!(
                    "⚠ [WinRAR] Chưa cập nhật được khóa icon cũ (có thể mở WinRAR → Settings → Integration → OK).",
                    "⚠ [WinRAR] Could not repair stale icon keys (open WinRAR → Settings → Integration → OK)."
                )));
            }
        }
        Err(code) => {
            bus.push(WorkerEvent::Log(crate::tr!(
                "⚠ [WinRAR] Chưa sửa được khóa icon tệp nén (mã {}).",
                "⚠ [WinRAR] Could not repair archive file icon keys (code {}).",
                code
            )));
        }
    }
}

fn finalize_terminal_post_install(
    spec: &AppSpec,
    verified: &DetectionStatus,
    terminal_cfg: &Option<(String, String, String)>,
    bus: &EventBus,
) {
    if !matches!(spec.id, "terminal" | "powershell" | "starship") || !verified.is_installed() {
        return;
    }
    let (dir, font_size, line_height) = match terminal_cfg {
        Some((d, fs, lh)) => (
            if d.trim().is_empty() {
                crate::terminal_setup::DEFAULT_DEV_DIR
            } else {
                d.trim()
            },
            fs.as_str(),
            lh.as_str(),
        ),
        None => (
            crate::terminal_setup::DEFAULT_DEV_DIR,
            "",
            "",
        ),
    };

    match crate::terminal_setup::apply_terminal_dev_setup(dir, font_size, line_height, bus) {
        Ok(status) => {
            bus.push(WorkerEvent::TerminalSetupSaveFinished(Ok(status)));
        }
        Err(err) => {
            bus.push(WorkerEvent::Log(crate::tr!(
                "⚠ [Terminal] Đã cài xong {} nhưng chưa hoàn tất cấu hình Terminal: {}",
                "⚠ [Terminal] Installed {} but Terminal setup hit an issue: {}",
                spec.name,
                err
            )));
            bus.push(WorkerEvent::TerminalSetupLoaded(
                crate::terminal_setup::detect_terminal_setup(Some(dir)),
            ));
        }
    }
}

fn run_exe_installer_with_uac_fallback(
    path: &Path,
    args: &[&str],
    app_name: &str,
    bus: &EventBus,
    show_installer_window: bool,
) -> std::io::Result<Output> {
    match Command::new(path)
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
    {
        Err(error) if error.raw_os_error() == Some(740) => {
            bus.push(WorkerEvent::Log(crate::tr!(
                "ℹ Đang yêu cầu quyền Quản trị viên (UAC) để cài đặt {}...",
                "ℹ Requesting Administrator permission (UAC) to install {}...",
                app_name
            )));

            let file = path.to_string_lossy();
            let params = args.join(" ");
            let working_dir = path.parent().and_then(Path::to_str);
            let elevated_run = if show_installer_window {
                crate::win32::run_elevated_and_wait_visible
            } else {
                crate::win32::run_elevated_and_wait
            };
            let exit_code = elevated_run(&file, &params, working_dir, 900_000).map_err(|error| match error {
                crate::win32::ElevatedRunError::Cancelled => std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "Administrator permission request was cancelled.",
                ),
                crate::win32::ElevatedRunError::TimedOut => std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "Elevated installer timed out.",
                ),
                crate::win32::ElevatedRunError::Failed(message) => std::io::Error::other(message),
            })?;

            Ok(Output {
                status: std::process::ExitStatus::from_raw(exit_code.unwrap_or(0) as u32),
                stdout: Vec::new(),
                stderr: Vec::new(),
            })
        }
        result => result,
    }
}

#[allow(clippy::too_many_arguments)]
pub fn install_app_async(
    spec: &'static AppSpec,
    custom_dir_raw: String,
    default_dir: String,
    user_customized_dir: bool,
    git_cfg: Option<(Option<String>, Option<String>)>,
    terminal_dir_cfg: Option<(String, String, String)>,
    node_version: Option<String>,
    create_desktop_shortcuts: bool,
    bus: EventBus,
) {
    spawn_os_worker(move || {
        let _busy = BusyGuard::new();
        if matches!(spec.installer_kind, InstallerKind::FnmNode) {
            install_node_with_fnm(spec, node_version.as_deref(), &bus);
            return;
        }
        let (effective_dir_raw, was_reset) = resolve_effective_install_dir(
            spec,
            &custom_dir_raw,
            &default_dir,
            user_customized_dir,
        );
        if was_reset {
            bus.push(WorkerEvent::CustomDirReset {
                app_id: spec.id.to_string(),
                dir: effective_dir_raw.clone(),
            });
            bus.push(WorkerEvent::Log(crate::tr!(
                "ℹ [{}] Thư mục cũ không còn tồn tại; đặt lại về mặc định: {}",
                "ℹ [{}] Previous folder no longer exists; reset to default: {}",
                spec.name,
                effective_dir_raw
            )));
        }

        let custom_dir = match sanitize_custom_dir(&effective_dir_raw) {
            Ok(d) => d,
            Err(err) => {
                bus.push(WorkerEvent::Log(format!("✖ [{}] {}", spec.name, err)));
                bus.push(WorkerEvent::InstallFinished {
                    app_id: spec.id.to_string(),
                    status: DetectionStatus::Failed(err),
                });
                return;
            }
        };

        if spec.id == "steam" && matches!(detect_app(spec, None), DetectionStatus::NotInstalled) {
            crate::win32::clean_stale_steam_hkcu_path();
        }

        let supports_custom_dir = match spec.installer_kind {
            InstallerKind::Msix => false,
            InstallerKind::FnmNode => false,
            InstallerKind::WixMsi { location_prop } => !location_prop.trim().is_empty(),
            InstallerKind::CustomExe { .. }
            | InstallerKind::InteractiveExe
            | InstallerKind::WingetOnly => false,
            _ => true,
        };
        let dir_hint = if supports_custom_dir {
            custom_dir.as_deref()
        } else {
            None
        };
        let dir_existed_before = dir_hint
            .map(|d| Path::new(d).exists())
            .unwrap_or(true);
        if let Some(dir) = dir_hint {
            let _ = fs::create_dir_all(dir);
        }
        let mut dir_guard = AutoCreatedDirGuard {
            dir: dir_hint.map(PathBuf::from),
            existed_before: dir_existed_before,
            keep: false,
        };

        // Attempt 1: Winget (pinned to `--source winget --silent --force`)
        let winget_version = if spec.winget_id.trim().is_empty() {
            None
        } else {
            check_winget_version()
        };
        if let Some(wg_ver) = winget_version {
            bus.push(WorkerEvent::WingetStatus(Some(wg_ver)));
            bus.push(WorkerEvent::StatusUpdated {
                app_id: spec.id.to_string(),
                status: DetectionStatus::Installing {
                    step: crate::tr!("Đang tải & cài đặt qua Winget (--source winget)...", "Downloading & installing via Winget (--source winget)..."),
                    percent: None,
                },
            });
            bus.push(WorkerEvent::Log(crate::tr!(
                "▶ Đang cài đặt {} qua Winget ({})...",
                "▶ Installing {} via Winget ({})...",
                spec.name, spec.winget_id
            )));

            let wg_args = build_winget_install_args(spec, dir_hint, create_desktop_shortcuts);
            let winget_desktop_snapshot =
                (!create_desktop_shortcuts).then(DesktopShortcutSnapshot::capture);

            let spawned = Command::new("winget")
                .args(&wg_args)
                .creation_flags(CREATE_NO_WINDOW)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn();

            if let Ok(mut child) = spawned {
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
                let exit_status = child.wait();
                let exit_code = exit_status.as_ref().ok().and_then(|s| s.code());
                let verified = detect_app(spec, dir_hint);
                if let Some(ref snap) = winget_desktop_snapshot {
                    cleanup_new_desktop_shortcuts(snap, spec.name, &bus);
                }
                if is_winget_ok_code(exit_code) && verified.is_installed() {
                    dir_guard.keep = true;
                    bus.push(WorkerEvent::Log(crate::tr!(
                        "✔ Cài đặt hoàn tất {} qua Winget!",
                        "✔ {} installed via Winget!",
                        spec.name
                    )));
                    finalize_git_post_install(spec, &verified, &git_cfg, &bus);
                    finalize_fnm_post_install(spec, &verified, &bus);
                    finalize_terminal_post_install(spec, &verified, &terminal_dir_cfg, &bus);
                    finalize_winrar_post_install(spec, &verified, &bus);
                    bus.push(WorkerEvent::InstallFinished {
                        app_id: spec.id.to_string(),
                        status: verified,
                    });
                    return;
                }

                let code_note = exit_code
                    .map(|c| crate::tr!(" (mã thoát: 0x{:X})", " (exit code: 0x{:X})", c as u32))
                    .unwrap_or_default();
                if matches!(
                    spec.installer_kind,
                    InstallerKind::WingetOnly | InstallerKind::WingetWithLocation
                ) {
                    bus.push(WorkerEvent::Log(crate::tr!(
                        "⚠ Winget chưa hoàn tất{}; ứng dụng này không có bộ cài dự phòng.",
                        "⚠ Winget did not finish{}; this app has no installer fallback.",
                        code_note
                    )));
                } else {
                    bus.push(WorkerEvent::Log(crate::tr!(
                        "⚠ Winget chưa hoàn tất{}, tự động chuyển sang tải trực tiếp gói cài đặt...",
                        "⚠ Winget did not finish{}, falling back to a direct download...",
                        code_note
                    )));
                }
            } else {
                let message = if matches!(
                    spec.installer_kind,
                    InstallerKind::WingetOnly | InstallerKind::WingetWithLocation
                ) {
                    crate::tr!(
                        "⚠ Không gọi được Winget; ứng dụng này chỉ cài được qua Winget.",
                        "⚠ Could not run Winget; this app can only be installed via Winget."
                    )
                } else {
                    crate::tr!(
                        "⚠ Không gọi được Winget, tự động chuyển sang tải trực tiếp...",
                        "⚠ Could not run Winget, falling back to a direct download..."
                    )
                };
                bus.push(WorkerEvent::Log(message));
            }
        } else {
            let message = if spec.winget_id.trim().is_empty() {
                crate::tr!(
                    "ℹ Không có gói Winget cho ứng dụng này, đang dùng bộ cài chính chủ...",
                    "ℹ No Winget package is configured; using the official installer..."
                )
            } else if matches!(
                spec.installer_kind,
                InstallerKind::WingetOnly | InstallerKind::WingetWithLocation
            ) {
                crate::tr!(
                    "ℹ Máy chưa có Winget; ứng dụng này chỉ cài được qua Winget.",
                    "ℹ Winget is unavailable; this app can only be installed via Winget."
                )
            } else {
                crate::tr!(
                    "ℹ Máy chưa có Winget, tự động tải bộ cài trực tiếp từ nguồn chính chủ...",
                    "ℹ Winget is not available, downloading the installer directly from the official source..."
                )
            };
            bus.push(WorkerEvent::Log(message));
        }

        // Attempt 2: Resilient Multi-Mirror Direct Download
        let mut candidate_urls: Vec<String> = Vec::new();
        if let Some((api_url, prefix, suffix)) = spec.github_latest_asset {
            bus.push(WorkerEvent::StatusUpdated {
                app_id: spec.id.to_string(),
                status: DetectionStatus::Installing {
                    step: crate::tr!("Đang lấy link bản phát hành mới nhất từ GitHub...", "Resolving the latest release from GitHub..."),
                    percent: Some(2),
                },
            });
            if let Some(latest_url) = resolve_github_latest_url(api_url, prefix, suffix) {
                candidate_urls.push(latest_url);
            }
        }
        for &u in spec.direct_download_urls {
            if !candidate_urls.iter().any(|existing| existing == u) {
                candidate_urls.push(u.to_string());
            }
        }

        if matches!(
            spec.installer_kind,
            InstallerKind::WingetOnly | InstallerKind::WingetWithLocation
        ) {
            let msg = crate::tr!(
                "Không thể cài đặt qua Winget; ứng dụng này không có bộ cài dự phòng.",
                "Could not install via Winget; this app has no installer fallback."
            );
            bus.push(WorkerEvent::Log(format!("✖ [{}] {}", spec.name, msg)));
            bus.push(WorkerEvent::InstallFinished {
                app_id: spec.id.to_string(),
                status: DetectionStatus::Failed(msg),
            });
            return;
        }

        let staging_dir = TempDirGuard(TempDirGuard::create("laptop-setup-dl"));
        let temp_path: PathBuf = staging_dir.0.join(spec.installer_filename);
        let _ = fs::remove_file(&temp_path);

        if let Err(err) =
            download_file_with_progress(spec.id, &candidate_urls, &temp_path, &bus)
        {
            let msg = crate::tr!("Tải bộ cài thất bại: {}", "Installer download failed: {}", err);
            bus.push(WorkerEvent::Log(format!("✖ [{}] {}", spec.name, msg)));
            bus.push(WorkerEvent::InstallFinished {
                app_id: spec.id.to_string(),
                status: DetectionStatus::Failed(msg),
            });
            return;
        }

        let is_interactive_installer = matches!(spec.installer_kind, InstallerKind::InteractiveExe);
        let installer_step = if is_interactive_installer {
            crate::tr!("Đang mở bộ cài...", "Opening the installer...")
        } else {
            crate::tr!(
                "Đang giải nén & cài đặt ngầm (Silent Install)...",
                "Running the silent installer..."
            )
        };
        bus.push(WorkerEvent::StatusUpdated {
            app_id: spec.id.to_string(),
            status: DetectionStatus::Installing {
                step: installer_step,
                percent: Some(95),
            },
        });
        let installer_log = if is_interactive_installer {
            crate::tr!(
                "▶ Đang mở bộ cài cho {}...",
                "▶ Opening the installer for {}...",
                spec.name
            )
        } else {
            crate::tr!(
                "▶ Đang chạy trình cài đặt ngầm cho {}...",
                "▶ Running the silent installer for {}...",
                spec.name
            )
        };
        bus.push(WorkerEvent::Log(installer_log));

        let direct_desktop_snapshot =
            (!create_desktop_shortcuts).then(DesktopShortcutSnapshot::capture);

        let run_res = match spec.installer_kind {
            InstallerKind::InnoSetup {
                merge_tasks,
                desktop_icon_task,
            } => {
                let (direct_args, _) = build_inno_args(
                    dir_hint,
                    merge_tasks,
                    desktop_icon_task,
                    create_desktop_shortcuts,
                );
                Command::new(&temp_path)
                    .args(&direct_args)
                    .creation_flags(CREATE_NO_WINDOW)
                    .output()
            }
            InstallerKind::WixMsi { location_prop } => {
                let msi_args = build_msi_raw_args(&temp_path, dir_hint, location_prop);
                let mut cmd = Command::new("msiexec.exe");
                for arg in &msi_args {
                    cmd.raw_arg(arg);
                }
                cmd.creation_flags(CREATE_NO_WINDOW).output()
            }
            InstallerKind::Nsis => {
                let (_, raw_dir) = build_nsis_args(dir_hint);
                let mut cmd = Command::new(&temp_path);
                cmd.arg("/S");
                if let Some(d_arg) = raw_dir {
                    cmd.raw_arg(d_arg);
                }
                cmd.creation_flags(CREATE_NO_WINDOW).output()
            }
            InstallerKind::Msix => {
                let ps_cmd = format!(
                    "Add-AppxPackage -Path '{}'",
                    temp_path.to_string_lossy().replace('\'', "''")
                );
                Command::new("powershell.exe")
                    .args([
                        "-NoProfile",
                        "-NonInteractive",
                        "-ExecutionPolicy",
                        "Bypass",
                        "-Command",
                        &ps_cmd,
                    ])
                    .creation_flags(CREATE_NO_WINDOW)
                    .output()
            }
            InstallerKind::FnmNode => return,
            InstallerKind::CustomExe { direct_args, .. } => {
                run_exe_installer_with_uac_fallback(
                    &temp_path,
                    direct_args,
                    spec.name,
                    &bus,
                    false,
                )
            }
            InstallerKind::InteractiveExe => {
                run_exe_installer_with_uac_fallback(&temp_path, &[], spec.name, &bus, true)
            }
            InstallerKind::WingetWithLocation => return,
            InstallerKind::WingetOnly => return,
        };

        let _ = fs::remove_file(&temp_path);

        match run_res {
            Ok(out) => {
                let exit_code = out.status.code();
                let verified = detect_app(spec, dir_hint);
                if let Some(ref snap) = direct_desktop_snapshot {
                    cleanup_new_desktop_shortcuts(snap, spec.name, &bus);
                }
                if is_installer_ok_code(exit_code) && verified.is_installed() {
                    dir_guard.keep = true;
                    bus.push(WorkerEvent::Log(crate::tr!(
                        "✔ Đã cài đặt thành công {}!",
                        "✔ {} installed successfully!",
                        spec.name
                    )));
                    finalize_git_post_install(spec, &verified, &git_cfg, &bus);
                    finalize_fnm_post_install(spec, &verified, &bus);
                    finalize_terminal_post_install(spec, &verified, &terminal_dir_cfg, &bus);
                    finalize_winrar_post_install(spec, &verified, &bus);
                    bus.push(WorkerEvent::InstallFinished {
                        app_id: spec.id.to_string(),
                        status: verified,
                    });
                } else {
                    let msg = crate::tr!(
                        "Trình cài đặt kết thúc (mã {:?}) nhưng cài đặt {} chưa thành công",
                        "The installer finished (code {:?}) without completing {} setup",
                        exit_code,
                        spec.name
                    );
                    bus.push(WorkerEvent::Log(format!("✖ {}", msg)));
                    bus.push(WorkerEvent::InstallFinished {
                        app_id: spec.id.to_string(),
                        status: DetectionStatus::Failed(msg),
                    });
                }
            }
            Err(e) => {
                let msg = crate::tr!("Không thể khởi chạy bộ cài: {}", "Could not start the installer: {}", e);
                bus.push(WorkerEvent::Log(format!("✖ {}", msg)));
                bus.push(WorkerEvent::InstallFinished {
                    app_id: spec.id.to_string(),
                    status: DetectionStatus::Failed(msg),
                });
            }
        }
    });
}



#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::APPS;

    #[test]
    fn test_build_inno_args_with_custom_dir() {
        let (direct, override_str) = build_inno_args(
            Some(r"C:\Resources\Applications\Microsoft VS Code"),
            "!runcode,addtopath",
            Some("desktopicon"),
            false,
        );
        assert!(direct.contains(&r"/DIR=C:\Resources\Applications\Microsoft VS Code".to_string()));
        assert!(direct.contains(&"/MERGETASKS=!runcode,addtopath,!desktopicon".to_string()));
        assert!(override_str.contains(r#"/DIR="C:\Resources\Applications\Microsoft VS Code""#));
        assert!(override_str.contains("/MERGETASKS=!runcode,addtopath,!desktopicon"));
    }

    #[test]
    fn test_build_inno_args_default_dir() {
        let (direct, override_str) = build_inno_args(None, "!runcode,addtopath", None, false);
        assert!(!direct.iter().any(|a| a.starts_with("/DIR=")));
        assert!(!override_str.contains("/DIR="));
        assert!(direct.contains(&"/VERYSILENT".to_string()));
        assert!(direct.contains(&"/MERGETASKS=!runcode,addtopath".to_string()));
    }

    #[test]
    fn test_build_inno_args_desktop_icon_task_opt_in_and_git_excluded() {
        let vscode = APPS.iter().find(|a| a.id == "vscode").unwrap();
        let wg_no_icon = build_winget_install_args(vscode, None, false);
        let ov_no_icon = wg_no_icon
            .iter()
            .position(|a| a == "--override")
            .and_then(|i| wg_no_icon.get(i + 1))
            .unwrap();
        assert!(ov_no_icon.contains("!desktopicon"));

        let wg_with_icon = build_winget_install_args(vscode, None, true);
        let ov_with_icon = wg_with_icon
            .iter()
            .position(|a| a == "--override")
            .and_then(|i| wg_with_icon.get(i + 1))
            .unwrap();
        assert!(!ov_with_icon.contains("!desktopicon"));

        let git = APPS.iter().find(|a| a.id == "git").unwrap();
        let git_args = build_winget_install_args(git, None, false);
        let git_ov = git_args
            .iter()
            .position(|a| a == "--override")
            .and_then(|i| git_args.get(i + 1))
            .unwrap();
        assert!(!git_ov.contains("!desktopicon"));
    }

    #[test]
    fn test_build_msi_args() {
        let p = PathBuf::from(r"C:\Temp\AnkiSetup-x64.msi");
        let args = build_msi_raw_args(&p, Some(r"C:\Resources\Applications\Anki"), "INSTALLFOLDER");
        assert_eq!(
            args,
            vec![
                "/i",
                r#""C:\Temp\AnkiSetup-x64.msi""#,
                "/qn",
                "/norestart",
                r#"INSTALLFOLDER="C:\Resources\Applications\Anki""#
            ]
        );
    }


    #[test]
    fn test_build_nsis_args() {
        let (wg, raw) = build_nsis_args(Some(r"C:\Program Files (x86)\Steam"));
        assert_eq!(wg, r"/S /D=C:\Program Files (x86)\Steam");
        assert_eq!(raw, Some(r"/D=C:\Program Files (x86)\Steam".to_string()));

        let (wg_none, raw_none) = build_nsis_args(None);
        assert_eq!(wg_none, "/S");
        assert_eq!(raw_none, None);
    }

    #[test]
    fn test_sanitize_custom_dir_rejects_unsafe_paths() {
        assert_eq!(sanitize_custom_dir("").unwrap(), None);
        assert_eq!(
            sanitize_custom_dir("  \"C:\\Resources\\Applications\\Anki\\\"  ").unwrap(),
            Some(r"C:\Resources\Applications\Anki".to_string())
        );
        assert!(sanitize_custom_dir(r"Apps\VSCode").is_err());
        assert!(sanitize_custom_dir(r"C:\").is_err());
        assert!(sanitize_custom_dir("C:").is_err());
        assert!(sanitize_custom_dir(r"C:\Apps\Bad*Dir").is_err());
        assert!(sanitize_custom_dir(r"C:\Apps\Bad|Dir").is_err());
        assert!(sanitize_custom_dir("C:\\Apps\\Bad\nDir").is_err());
    }

    #[test]
    fn test_format_msi_raw_args_quotes_spaces_properly() {
        let p = PathBuf::from(r"C:\Users\Tien Tran\Temp\AnkiSetup-x64.msi");
        let args = build_msi_raw_args(&p, Some(r"C:\Program Files\Anki"), "INSTALLFOLDER");
        assert_eq!(
            args,
            vec![
                "/i",
                r#""C:\Users\Tien Tran\Temp\AnkiSetup-x64.msi""#,
                "/qn",
                "/norestart",
                r#"INSTALLFOLDER="C:\Program Files\Anki""#
            ]
        );
    }


    #[test]
    fn test_installer_and_winget_exit_code_classification() {
        assert!(is_installer_ok_code(Some(0)));
        assert!(is_installer_ok_code(Some(3010)));
        assert!(is_installer_ok_code(Some(1641)));
        assert!(!is_installer_ok_code(Some(1)));
        assert!(!is_installer_ok_code(Some(1603)));
        assert!(!is_installer_ok_code(Some(5)));
        assert!(!is_installer_ok_code(None));

        assert!(is_winget_ok_code(Some(0)));
        assert!(is_winget_ok_code(Some(0x8A15_002Bu32 as i32)));
        assert!(is_winget_ok_code(Some(0x8A15_0061u32 as i32)));
        assert!(!is_winget_ok_code(Some(1)));
        assert!(!is_winget_ok_code(None));
    }

    #[test]
    fn test_resolve_effective_install_dir_snaps_deleted_auto_dir_to_default() {
        static TEST_SPEC: AppSpec = AppSpec {
            id: "test_steam",
            name: "Test Steam",
            icon_svg: "",
            publisher: "Valve",
            category: "Test",
            category_en: "Test",
            description: "Test",
            description_en: "Test",
            winget_id: "Valve.Steam",
            default_custom_dir: r"C:\Installers\Steam",
            folder_leaf_name: "Steam",
            uninstall_reg_subkeys: &[],
            uninstall_name_prefixes: &[],
            appx_package_prefixes: &[],
            standard_dirs: &[],
            exe_rel_path: "nonexistent_test_app_99999.exe",
            cli_shim_rel_paths: &[],
            cli_cmd: "",
            package_json_rel_path: None,
            dist_info_pkg: None,
            github_latest_asset: None,
            direct_download_urls: &[],
            installer_filename: "TestSetup.exe",
            installer_kind: InstallerKind::Nsis,
        };

        let (resolved, was_reset) = resolve_effective_install_dir(
            &TEST_SPEC,
            r"C:\Resources\Applications\Steam",
            r"C:\Installers\Steam",
            false,
        );
        assert!(was_reset);
        assert_eq!(resolved, r"C:\Installers\Steam");

        let (kept, was_reset_custom) = resolve_effective_install_dir(
            &TEST_SPEC,
            r"C:\Custom\Steam",
            r"C:\Installers\Steam",
            true,
        );
        assert!(!was_reset_custom);
        assert_eq!(kept, r"C:\Custom\Steam");
    }


    #[test]
    fn test_build_winget_install_args_location_support() {
        let target = r"C:\Installers\TestApp";

        for id in ["winrar", "qbittorrent", "telegram", "crystaldiskinfo", "vlc"] {
            let spec = APPS.iter().find(|a| a.id == id).unwrap();
            let with_loc = build_winget_install_args(spec, Some(target), false);
            let pos = with_loc
                .iter()
                .position(|arg| arg == "--location")
                .unwrap_or_else(|| panic!("expected --location for {id}"));
            assert_eq!(with_loc.get(pos + 1).map(String::as_str), Some(target));

            let without_loc = build_winget_install_args(spec, None, false);
            assert!(
                !without_loc.iter().any(|arg| arg == "--location"),
                "did not expect --location for {id} when dir_hint is None"
            );
        }

        for id in ["foxit-pdf-reader", "zalo", "google-drive"] {
            let spec = APPS.iter().find(|a| a.id == id).unwrap();
            let args = build_winget_install_args(spec, Some(target), false);
            assert!(
                !args.iter().any(|arg| arg == "--location"),
                "did not expect --location for WingetOnly app {id}"
            );
        }
    }


    #[test]
    fn test_cleanup_empty_dir_if_created() {
        let base = std::env::temp_dir().join(format!("laptop-setup-cleanup-dir-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();

        let empty_new = base.join("empty_new");
        fs::create_dir_all(&empty_new).unwrap();
        cleanup_empty_dir_if_created(&empty_new, false);
        assert!(!empty_new.exists());

        let nonempty_new = base.join("nonempty_new");
        fs::create_dir_all(&nonempty_new).unwrap();
        fs::write(nonempty_new.join("file.txt"), b"ok").unwrap();
        cleanup_empty_dir_if_created(&nonempty_new, false);
        assert!(nonempty_new.exists());

        let existing_empty = base.join("existing_empty");
        fs::create_dir_all(&existing_empty).unwrap();
        cleanup_empty_dir_if_created(&existing_empty, true);
        assert!(existing_empty.exists());

        let _ = fs::remove_dir_all(&base);
    }
}