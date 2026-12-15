use crate::catalog::{AppSpec, InstallerKind};
use crate::detector::{check_winget_version, detect_app, DetectionStatus, CREATE_NO_WINDOW};
use std::fs;
use std::io::{BufRead, BufReader};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Debug, Clone)]
pub enum WorkerEvent {
    WingetStatus(Option<String>),
    StatusUpdated {
        app_id: String,
        status: DetectionStatus,
    },
    Log(String),
    InstallFinished {
        app_id: String,
        status: DetectionStatus,
    },
    SelfUpdateAvailable {
        remote_version: String,
    },
    SelfUpdateFailed(String),
    SelfUpdateRelaunching,
}

#[derive(Clone, Default)]
pub struct EventBus {
    queue: Arc<Mutex<Vec<WorkerEvent>>>,
    waker: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl EventBus {
    #[cfg(test)]
    pub fn new() -> Self {
        Self {
            queue: Arc::new(Mutex::new(Vec::new())),
            waker: None,
        }
    }

    pub fn with_waker<F>(waker: F) -> Self
    where
        F: Fn() + Send + Sync + 'static,
    {
        Self {
            queue: Arc::new(Mutex::new(Vec::new())),
            waker: Some(Arc::new(waker)),
        }
    }

    pub fn push(&self, event: WorkerEvent) {
        if let Ok(mut q) = self.queue.lock() {
            q.push(event);
        }
        if let Some(w) = &self.waker {
            w();
        }
    }

    pub fn drain(&self) -> Vec<WorkerEvent> {
        if let Ok(mut q) = self.queue.lock() {
            std::mem::take(&mut *q)
        } else {
            Vec::new()
        }
    }
}

pub fn sanitize_custom_dir(raw: &str) -> Result<Option<String>, String> {
    let trimmed = raw.trim().trim_matches('"').trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.contains('"') {
        return Err(crate::tr!("Đường dẫn cài đặt không được chứa dấu ngoặc kép (\").", "The install path must not contain double quotes (\")."));
    }
    Ok(Some(trimmed.trim_end_matches(['\\', '/']).to_string()))
}

/// Builds Inno Setup arguments for direct execution and `--override` string for Winget.
pub fn build_inno_args(custom_dir: Option<&str>, merge_tasks: &str) -> (Vec<String>, String) {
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

    if !merge_tasks.trim().is_empty() {
        direct_args.push(format!("/MERGETASKS={}", merge_tasks));
        override_parts.push(format!("/MERGETASKS={}", merge_tasks));
    }

    (direct_args, override_parts.join(" "))
}

/// Builds `msiexec.exe` silent installation arguments for WiX / MSI packages.
pub fn build_msi_args(msi_path: &Path, custom_dir: Option<&str>, location_prop: &str) -> Vec<String> {
    let mut args = vec![
        "/i".to_string(),
        msi_path.to_string_lossy().to_string(),
        "/qn".to_string(),
        "/norestart".to_string(),
    ];
    if let Some(dir) = custom_dir {
        if !dir.trim().is_empty() && !location_prop.trim().is_empty() {
            args.push(format!("{}={}", location_prop, dir));
        }
    }
    args
}

/// Extracts a matching `"browser_download_url": "https://...<suffix>"` from GitHub Release JSON.
pub fn extract_github_asset_url(json: &str, suffix: &str) -> Option<String> {
    let needle = "\"browser_download_url\"";
    let suffix_lower = suffix.to_ascii_lowercase();
    let mut search_from = 0;

    while let Some(rel) = json[search_from..].find(needle) {
        let after_key = search_from + rel + needle.len();
        let rest = json[after_key..].trim_start();
        if let Some(after_colon) = rest.strip_prefix(':') {
            let val = after_colon.trim_start();
            if let Some(inside) = val.strip_prefix('"') {
                if let Some(end_q) = inside.find('"') {
                    let url = &inside[..end_q];
                    if url.to_ascii_lowercase().ends_with(&suffix_lower) {
                        return Some(url.to_string());
                    }
                }
            }
        }
        search_from = after_key;
    }
    None
}

fn resolve_github_latest_url(api_url: &str, suffix: &str) -> Option<String> {
    let out = Command::new("curl.exe")
        .args([
            "-sL",
            "--connect-timeout",
            "8",
            "-H",
            "User-Agent: laptop-setup",
            api_url,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let body = String::from_utf8_lossy(&out.stdout);
    extract_github_asset_url(&body, suffix)
}

pub fn scan_all_async(targets: Vec<(&'static AppSpec, String)>, bus: EventBus) {
    std::thread::spawn(move || {
        for (spec, custom_dir) in targets {
            let hint = if custom_dir.trim().is_empty() {
                None
            } else {
                Some(custom_dir.as_str())
            };
            let status = detect_app(spec, hint);
            match &status {
                DetectionStatus::Installed {
                    version,
                    install_dir,
                    method,
                    ..
                } => {
                    bus.push(WorkerEvent::Log(crate::tr!(
                        "✔ Đã phát hiện {} v{} ({}) tại {}",
                        "✔ Detected {} v{} ({}) at {}",
                        spec.name, crate::i18n::version_label(version), crate::i18n::method_label(method), install_dir
                    )));
                }
                DetectionStatus::NotInstalled => {
                    bus.push(WorkerEvent::Log(crate::tr!(
                        "○ Chưa phát hiện {} trên máy này.",
                        "○ {} was not found on this PC.",
                        spec.name
                    )));
                }
                _ => {}
            }
            bus.push(WorkerEvent::StatusUpdated {
                app_id: spec.id.to_string(),
                status,
            });
        }

        let winget = check_winget_version();
        bus.push(WorkerEvent::WingetStatus(winget));
    });
}

pub fn install_app_async(spec: &'static AppSpec, custom_dir_raw: String, bus: EventBus) {
    std::thread::spawn(move || {
        let custom_dir = match sanitize_custom_dir(&custom_dir_raw) {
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

        let dir_hint = custom_dir.as_deref();
        if let Some(dir) = dir_hint {
            let _ = fs::create_dir_all(dir);
        }

        // Attempt 1: Winget (pinned to `--source winget --force`)
        if let Some(wg_ver) = check_winget_version() {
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
                "--force".to_string(),
            ];

            match spec.installer_kind {
                InstallerKind::InnoSetup { merge_tasks } => {
                    let (_, winget_override) = build_inno_args(dir_hint, merge_tasks);
                    if !winget_override.is_empty() {
                        wg_args.push("--override".to_string());
                        wg_args.push(winget_override);
                    }
                }
                InstallerKind::WixMsi { .. } => {
                    if let Some(dir) = dir_hint {
                        wg_args.push("--location".to_string());
                        wg_args.push(dir.to_string());
                    }
                }
                InstallerKind::StandardSilent { extra_args } => {
                    if let Some(dir) = dir_hint {
                        wg_args.push("--location".to_string());
                        wg_args.push(dir.to_string());
                    }
                    if !extra_args.is_empty() {
                        wg_args.push("--override".to_string());
                        wg_args.push(extra_args.join(" "));
                    }
                }
            }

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
                let verified = detect_app(spec, dir_hint);
                if verified.is_installed() {
                    bus.push(WorkerEvent::Log(crate::tr!(
                        "✔ Cài đặt hoàn tất {} qua Winget!",
                        "✔ {} installed via Winget!",
                        spec.name
                    )));
                    bus.push(WorkerEvent::InstallFinished {
                        app_id: spec.id.to_string(),
                        status: verified,
                    });
                    return;
                }

                let code_note = exit_status
                    .ok()
                    .and_then(|s| s.code())
                    .map(|c| crate::tr!(" (mã thoát: 0x{:X})", " (exit code: 0x{:X})", c as u32))
                    .unwrap_or_default();
                bus.push(WorkerEvent::Log(crate::tr!(
                    "⚠ Winget chưa hoàn tất{}, tự động chuyển sang tải trực tiếp gói cài đặt...",
                    "⚠ Winget did not finish{}, falling back to a direct download...",
                    code_note
                )));
            } else {
                bus.push(WorkerEvent::Log(crate::tr!(
                    "⚠ Không gọi được Winget, tự động chuyển sang tải trực tiếp...",
                    "⚠ Could not run Winget, falling back to a direct download..."
                )));
            }
        } else {
            bus.push(WorkerEvent::Log(crate::tr!(
                "ℹ Máy chưa có Winget, tự động tải bộ cài trực tiếp từ nguồn chính chủ...",
                "ℹ Winget is not available, downloading the installer directly from the official source..."
            )));
        }

        // Attempt 2: Resilient Multi-Mirror Direct Download
        let mut candidate_urls: Vec<String> = Vec::new();
        if let Some((api_url, suffix)) = spec.github_latest_asset {
            bus.push(WorkerEvent::StatusUpdated {
                app_id: spec.id.to_string(),
                status: DetectionStatus::Installing {
                    step: crate::tr!("Đang lấy link bản phát hành mới nhất từ GitHub...", "Resolving the latest release from GitHub..."),
                    percent: Some(2),
                },
            });
            if let Some(latest_url) = resolve_github_latest_url(api_url, suffix) {
                candidate_urls.push(latest_url);
            }
        }
        for &u in spec.direct_download_urls {
            if !candidate_urls.iter().any(|existing| existing == u) {
                candidate_urls.push(u.to_string());
            }
        }

        let temp_path: PathBuf = std::env::temp_dir().join(spec.installer_filename);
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

        bus.push(WorkerEvent::StatusUpdated {
            app_id: spec.id.to_string(),
            status: DetectionStatus::Installing {
                step: crate::tr!("Đang giải nén & cài đặt ngầm (Silent Install)...", "Running the silent installer..."),
                percent: Some(95),
            },
        });
        bus.push(WorkerEvent::Log(crate::tr!(
            "▶ Đang chạy trình cài đặt ngầm cho {}...",
            "▶ Running the silent installer for {}...",
            spec.name
        )));

        let run_res = match spec.installer_kind {
            InstallerKind::InnoSetup { merge_tasks } => {
                let (direct_args, _) = build_inno_args(dir_hint, merge_tasks);
                Command::new(&temp_path)
                    .args(&direct_args)
                    .creation_flags(CREATE_NO_WINDOW)
                    .output()
            }
            InstallerKind::WixMsi { location_prop } => {
                let msi_args = build_msi_args(&temp_path, dir_hint, location_prop);
                Command::new("msiexec.exe")
                    .args(&msi_args)
                    .creation_flags(CREATE_NO_WINDOW)
                    .output()
            }
            InstallerKind::StandardSilent { extra_args } => Command::new(&temp_path)
                .args(extra_args)
                .creation_flags(CREATE_NO_WINDOW)
                .output(),
        };

        let _ = fs::remove_file(&temp_path);

        match run_res {
            Ok(out) => {
                let verified = detect_app(spec, dir_hint);
                if verified.is_installed() {
                    bus.push(WorkerEvent::Log(crate::tr!(
                        "✔ Đã cài đặt thành công {}!",
                        "✔ {} installed successfully!",
                        spec.name
                    )));
                    bus.push(WorkerEvent::InstallFinished {
                        app_id: spec.id.to_string(),
                        status: verified,
                    });
                } else {
                    let msg = crate::tr!(
                        "Trình cài đặt kết thúc (mã {:?}) nhưng chưa phát hiện được {}",
                        "The installer finished (code {:?}) but {} was not detected",
                        out.status.code(),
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

fn probe_content_length(url: &str) -> Option<u64> {
    let out = Command::new("curl.exe")
        .args(["-sIL", "--connect-timeout", "8", url])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let headers = String::from_utf8_lossy(&out.stdout);
    let mut last_len = None;
    for line in headers.lines() {
        let lower = line.to_ascii_lowercase();
        if let Some(rest) = lower.strip_prefix("content-length:") {
            if let Ok(n) = rest.trim().parse::<u64>() {
                if n > 1_000_000 {
                    last_len = Some(n);
                }
            }
        }
    }
    last_len
}

fn download_file_with_progress(
    app_id: &str,
    urls: &[String],
    dest: &Path,
    bus: &EventBus,
) -> Result<(), String> {
    let dest_str = dest.to_string_lossy().to_string();
    let mut errors: Vec<String> = Vec::new();

    for (idx, url) in urls.iter().enumerate() {
        let _ = fs::remove_file(dest);
        bus.push(WorkerEvent::Log(crate::tr!(
            "▶ Đang tải trực tiếp (nguồn {}/{}): {}",
            "▶ Downloading directly (source {}/{}): {}",
            idx + 1,
            urls.len(),
            url
        )));
        bus.push(WorkerEvent::StatusUpdated {
            app_id: app_id.to_string(),
            status: DetectionStatus::Installing {
                step: crate::tr!("Đang kết nối tới máy chủ tải xuống...", "Connecting to the download server..."),
                percent: Some(3),
            },
        });

        let total_bytes = probe_content_length(url).unwrap_or(115_000_000);
        let total_mb = total_bytes as f64 / 1_048_576.0;

        let spawned = Command::new("curl.exe")
            .args([
                "-L",
                "--fail",
                "--silent",
                "--show-error",
                "--retry",
                "3",
                "--retry-delay",
                "2",
                "--retry-all-errors",
                "--connect-timeout",
                "15",
                "-o",
                &dest_str,
                url,
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .stderr(Stdio::piped())
            .spawn();

        if let Ok(mut child) = spawned {
            loop {
                match child.try_wait() {
                    Ok(Some(_status)) => break,
                    Ok(None) => {
                        let current = fs::metadata(dest).map(|m| m.len()).unwrap_or(0);
                        if current > 0 {
                            let cur_mb = current as f64 / 1_048_576.0;
                            let pct = ((current.saturating_mul(92) / total_bytes.max(1)) as u8)
                                .clamp(3, 92);
                            bus.push(WorkerEvent::StatusUpdated {
                                app_id: app_id.to_string(),
                                status: DetectionStatus::Installing {
                                    step: crate::tr!(
                                        "Đang tải bộ cài: {:.1} MB / {:.1} MB",
                                        "Downloading installer: {:.1} MB / {:.1} MB",
                                        cur_mb, total_mb
                                    ),
                                    percent: Some(pct),
                                },
                            });
                        }
                        std::thread::sleep(Duration::from_millis(250));
                    }
                    Err(_) => break,
                }
            }

            let output = child.wait_with_output();
            if let Ok(out) = output {
                if out.status.success() && is_valid_installer_file(dest) {
                    let final_mb =
                        fs::metadata(dest).map(|m| m.len()).unwrap_or(0) as f64 / 1_048_576.0;
                    bus.push(WorkerEvent::Log(crate::tr!(
                        "✔ Tải hoàn tất bộ cài ({:.1} MB).",
                        "✔ Installer downloaded ({:.1} MB).",
                        final_mb
                    )));
                    return Ok(());
                }
                let err_txt = String::from_utf8_lossy(&out.stderr).trim().to_string();
                if !err_txt.is_empty() {
                    bus.push(WorkerEvent::Log(format!("  ⚠ curl: {}", err_txt)));
                    errors.push(err_txt);
                }
            }
        }
    }

    for url in urls {
        let _ = fs::remove_file(dest);
        bus.push(WorkerEvent::StatusUpdated {
            app_id: app_id.to_string(),
            status: DetectionStatus::Installing {
                step: crate::tr!("Đang tải dự phòng qua PowerShell...", "Retrying the download via PowerShell..."),
                percent: None,
            },
        });
        let ps_cmd = format!(
            "$ProgressPreference = 'SilentlyContinue'; [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12; Invoke-WebRequest -Uri '{}' -OutFile '{}' -UseBasicParsing",
            url.replace('\'', "''"),
            dest_str.replace('\'', "''")
        );
        if let Ok(ps_out) = Command::new("powershell.exe")
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", &ps_cmd])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
        {
            if ps_out.status.success() && is_valid_installer_file(dest) {
                return Ok(());
            }
            let stderr = String::from_utf8_lossy(&ps_out.stderr).trim().to_string();
            if !stderr.is_empty() {
                errors.push(stderr);
            }
        }
    }

    Err(errors
        .last()
        .cloned()
        .unwrap_or_else(|| crate::tr!("Không thể kết nối tới máy chủ tải xuống (kiểm tra DNS / mạng).", "Could not reach the download server (check DNS / network).")))
}

pub fn bootstrap_webview2() -> bool {
    let temp = std::env::temp_dir().join("MicrosoftEdgeWebview2Setup.exe");
    let temp_str = temp.to_string_lossy().to_string();
    let url = "https://go.microsoft.com/fwlink/p/?LinkId=2124703";

    let ok = Command::new("curl.exe")
        .args(["-L", "--fail", "--silent", "-o", &temp_str, url])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);

    if !ok {
        return false;
    }

    let ran = Command::new(&temp)
        .args(["/silent", "/install"])
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    let _ = fs::remove_file(&temp);
    ran
}

fn is_valid_installer_file(path: &Path) -> bool {
    fs::metadata(path)
        .map(|m| m.is_file() && m.len() > 1_000_000)
        .unwrap_or(false)
}

fn clean_progress_line(line: &str) -> String {
    let seg = line.rsplit('\r').next().unwrap_or(line).trim();
    if seg.is_empty() {
        return String::new();
    }
    if seg.len() <= 2 && matches!(seg, "-" | "\\" | "|" | "/") {
        return String::new();
    }
    if seg.chars().all(|c| {
        matches!(
            c,
            '█' | '▒' | '░' | '▓' | '─' | ' ' | '-' | '\\' | '|' | '/'
        )
    }) {
        return String::new();
    }
    seg.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_build_inno_args_with_custom_dir() {
        let (direct, override_str) = build_inno_args(
            Some(r"C:\Resources\Applications\Microsoft VS Code"),
            "!runcode,addtopath",
        );
        assert!(direct.contains(&r"/DIR=C:\Resources\Applications\Microsoft VS Code".to_string()));
        assert!(direct.contains(&"/MERGETASKS=!runcode,addtopath".to_string()));
        assert!(override_str.contains(r#"/DIR="C:\Resources\Applications\Microsoft VS Code""#));
        assert!(override_str.contains("/MERGETASKS=!runcode,addtopath"));
    }

    #[test]
    fn test_build_inno_args_default_dir() {
        let (direct, override_str) = build_inno_args(None, "!runcode,addtopath");
        assert!(!direct.iter().any(|a| a.starts_with("/DIR=")));
        assert!(!override_str.contains("/DIR="));
        assert!(direct.contains(&"/VERYSILENT".to_string()));
    }

    #[test]
    fn test_build_msi_args() {
        let p = PathBuf::from(r"C:\Temp\AnkiSetup-x64.msi");
        let args = build_msi_args(&p, Some(r"C:\Resources\Applications\Anki"), "INSTALLFOLDER");
        assert_eq!(
            args,
            vec![
                "/i",
                r"C:\Temp\AnkiSetup-x64.msi",
                "/qn",
                "/norestart",
                r"INSTALLFOLDER=C:\Resources\Applications\Anki"
            ]
        );
    }

    #[test]
    fn test_extract_github_asset_url() {
        let sample = r#"{
            "assets": [
                {"browser_download_url": "https://github.com/ankitects/anki/releases/download/26.11/anki-26.11-win-arm64.msi"},
                {"browser_download_url": "https://github.com/ankitects/anki/releases/download/26.11/anki-26.11-win-x64.msi"}
            ]
        }"#;
        assert_eq!(
            extract_github_asset_url(sample, "-win-x64.msi"),
            Some("https://github.com/ankitects/anki/releases/download/26.11/anki-26.11-win-x64.msi".to_string())
        );
    }
}
