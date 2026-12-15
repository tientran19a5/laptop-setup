use crate::catalog::{AppSpec, InstallerKind};
use crate::detector::{check_winget_version, detect_app, DetectionStatus, CREATE_NO_WINDOW};
use crate::win32::{PostMessageW, HWND, WM_APP};
use std::fs;
use std::io::{BufRead, BufReader};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

pub const WM_WORKER_EVENT: u32 = WM_APP + 1;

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
}

#[derive(Clone)]
pub struct EventBus {
    hwnd: isize,
    queue: Arc<Mutex<Vec<WorkerEvent>>>,
}

impl EventBus {
    pub fn new(hwnd: HWND) -> Self {
        Self {
            hwnd: hwnd as isize,
            queue: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn push(&self, event: WorkerEvent) {
        if let Ok(mut q) = self.queue.lock() {
            q.push(event);
        }
        unsafe {
            PostMessageW(self.hwnd as HWND, WM_WORKER_EVENT, 0, 0);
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
        return Err("Đường dẫn cài đặt không được chứa dấu ngoặc kép (\").".to_string());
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

pub fn scan_async(spec: &'static AppSpec, custom_dir: String, bus: EventBus) {
    std::thread::spawn(move || {
        let winget = check_winget_version();
        bus.push(WorkerEvent::WingetStatus(winget));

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
                bus.push(WorkerEvent::Log(format!(
                    "✔ Đã phát hiện {} v{} ({}) tại {}",
                    spec.name, version, method, install_dir
                )));
            }
            DetectionStatus::NotInstalled => {
                bus.push(WorkerEvent::Log(format!(
                    "○ Chưa phát hiện {} trên máy này.",
                    spec.name
                )));
            }
            _ => {}
        }
        bus.push(WorkerEvent::StatusUpdated {
            app_id: spec.id.to_string(),
            status,
        });
    });
}

pub fn install_app_async(spec: &'static AppSpec, custom_dir_raw: String, bus: EventBus) {
    std::thread::spawn(move || {
        let custom_dir = match sanitize_custom_dir(&custom_dir_raw) {
            Ok(d) => d,
            Err(err) => {
                bus.push(WorkerEvent::Log(format!("✖ {}", err)));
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

        let (direct_args, winget_override) = match spec.installer_kind {
            InstallerKind::InnoSetup { merge_tasks } => build_inno_args(dir_hint, merge_tasks),
            InstallerKind::StandardSilent { extra_args } => (
                extra_args.iter().map(|s| s.to_string()).collect(),
                extra_args.join(" "),
            ),
        };

        // Attempt 1: Winget
        if let Some(wg_ver) = check_winget_version() {
            bus.push(WorkerEvent::WingetStatus(Some(wg_ver)));
            bus.push(WorkerEvent::StatusUpdated {
                app_id: spec.id.to_string(),
                status: DetectionStatus::Installing(
                    "Đang tải & cài đặt qua Winget...".to_string(),
                ),
            });
            bus.push(WorkerEvent::Log(format!(
                "▶ Đang cài đặt {} qua Winget ({})...",
                spec.name, spec.winget_id
            )));

            let mut wg_args = vec![
                "install".to_string(),
                "--id".to_string(),
                spec.winget_id.to_string(),
                "-e".to_string(),
                "--accept-package-agreements".to_string(),
                "--accept-source-agreements".to_string(),
                "--disable-interactivity".to_string(),
            ];
            if !winget_override.is_empty() {
                wg_args.push("--override".to_string());
                wg_args.push(winget_override);
            }

            let spawned = Command::new("winget")
                .args(&wg_args)
                .creation_flags(CREATE_NO_WINDOW)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn();

            if let Ok(mut child) = spawned {
                if let Some(stdout) = child.stdout.take() {
                    let reader = BufReader::new(stdout);
                    for line in reader.lines().map_while(Result::ok) {
                        let cleaned = clean_progress_line(&line);
                        if !cleaned.is_empty() {
                            bus.push(WorkerEvent::Log(format!("  {}", cleaned)));
                        }
                    }
                }
                let _ = child.wait();
                let verified = detect_app(spec, dir_hint);
                if verified.is_installed() {
                    bus.push(WorkerEvent::Log(format!(
                        "✔ Cài đặt hoàn tất {} qua Winget!",
                        spec.name
                    )));
                    bus.push(WorkerEvent::InstallFinished {
                        app_id: spec.id.to_string(),
                        status: verified,
                    });
                    return;
                }
            }

            bus.push(WorkerEvent::Log(
                "⚠ Winget không hoàn tất cài đặt, tự động chuyển sang tải trực tiếp từ Microsoft..."
                    .to_string(),
            ));
        } else {
            bus.push(WorkerEvent::Log(
                "⚠ Máy chưa có Winget, tự động tải bộ cài trực tiếp từ Microsoft...".to_string(),
            ));
        }

        // Attempt 2: Direct Official Download Fallback
        bus.push(WorkerEvent::StatusUpdated {
            app_id: spec.id.to_string(),
            status: DetectionStatus::Installing(
                "Đang tải bộ cài chính chủ từ Microsoft...".to_string(),
            ),
        });
        bus.push(WorkerEvent::Log(format!(
            "▶ Đang tải {} từ {}...",
            spec.installer_filename, spec.direct_download_url
        )));

        let temp_path: PathBuf = std::env::temp_dir().join(spec.installer_filename);
        let _ = fs::remove_file(&temp_path);

        let downloaded = download_file(spec.direct_download_url, &temp_path);
        if let Err(err) = downloaded {
            let msg = format!("Tải bộ cài thất bại: {}", err);
            bus.push(WorkerEvent::Log(format!("✖ {}", msg)));
            bus.push(WorkerEvent::InstallFinished {
                app_id: spec.id.to_string(),
                status: DetectionStatus::Failed(msg),
            });
            return;
        }

        bus.push(WorkerEvent::StatusUpdated {
            app_id: spec.id.to_string(),
            status: DetectionStatus::Installing(
                "Đang chạy cài đặt ngầm (Silent Install)...".to_string(),
            ),
        });
        bus.push(WorkerEvent::Log(
            "▶ Đang chạy trình cài đặt ngầm (tự thêm PATH & menu chuột phải)...".to_string(),
        ));

        let run_res = Command::new(&temp_path)
            .args(&direct_args)
            .creation_flags(CREATE_NO_WINDOW)
            .output();

        let _ = fs::remove_file(&temp_path);

        match run_res {
            Ok(out) => {
                let verified = detect_app(spec, dir_hint);
                if verified.is_installed() {
                    bus.push(WorkerEvent::Log(format!(
                        "✔ Đã cài đặt thành công {}!",
                        spec.name
                    )));
                    bus.push(WorkerEvent::InstallFinished {
                        app_id: spec.id.to_string(),
                        status: verified,
                    });
                } else {
                    let msg = format!(
                        "Trình cài đặt thoát với mã {:?} nhưng chưa thấy {}",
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
                let msg = format!("Không thể chạy bộ cài: {}", e);
                bus.push(WorkerEvent::Log(format!("✖ {}", msg)));
                bus.push(WorkerEvent::InstallFinished {
                    app_id: spec.id.to_string(),
                    status: DetectionStatus::Failed(msg),
                });
            }
        }
    });
}

fn download_file(url: &str, dest: &PathBuf) -> Result<(), String> {
    let dest_str = dest.to_string_lossy().to_string();

    // Try built-in Windows 10/11 curl.exe first
    let curl_ok = Command::new("curl.exe")
        .args(["-L", "--fail", "--silent", "--show-error", "-o", &dest_str, url])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);

    if curl_ok && is_valid_installer_file(dest) {
        return Ok(());
    }

    // Fallback to PowerShell Invoke-WebRequest
    let ps_cmd = format!(
        "[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12; Invoke-WebRequest -Uri '{}' -OutFile '{}' -UseBasicParsing",
        url.replace('\'', "''"),
        dest_str.replace('\'', "''")
    );
    let ps_out = Command::new("powershell.exe")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", &ps_cmd])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| e.to_string())?;

    if ps_out.status.success() && is_valid_installer_file(dest) {
        return Ok(());
    }

    let stderr = String::from_utf8_lossy(&ps_out.stderr).trim().to_string();
    if stderr.is_empty() {
        Err("Không tải được file cài đặt (kiểm tra kết nối mạng).".to_string())
    } else {
        Err(stderr)
    }
}

fn is_valid_installer_file(path: &PathBuf) -> bool {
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
}
