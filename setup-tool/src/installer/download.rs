use super::{EventBus, TempDirGuard, WorkerEvent};
use crate::detector::{check_winget_version, DetectionStatus, CREATE_NO_WINDOW};
use serde::Deserialize;
use std::fs::{self, File};
use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

static WINGET_INSTALL_IN_FLIGHT: AtomicBool = AtomicBool::new(false);

#[derive(Deserialize)]
struct GhRelease {
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Deserialize)]
struct GhAsset {
    browser_download_url: String,
}


pub fn extract_github_asset_url(json: &str, prefix: &str, suffix: &str) -> Option<String> {
    let release: GhRelease = serde_json::from_str(json).ok()?;
    let prefix_lower = prefix.to_ascii_lowercase();
    let suffix_lower = suffix.to_ascii_lowercase();
    release
        .assets
        .into_iter()
        .map(|a| a.browser_download_url)
        .find(|url| {
            let fname = url.rsplit('/').next().unwrap_or(url).to_ascii_lowercase();
            fname.starts_with(&prefix_lower) && fname.ends_with(&suffix_lower)
        })
}

pub(super) fn resolve_github_latest_url(api_url: &str, prefix: &str, suffix: &str) -> Option<String> {
    let out = Command::new("curl.exe")
        .args([
            "-sL",
            "--proto",
            "=https",
            "--tlsv1.2",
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
    extract_github_asset_url(&body, prefix, suffix)
}

fn probe_content_length(url: &str) -> Option<u64> {
    let out = Command::new("curl.exe")
        .args([
            "-sIL",
            "--proto",
            "=https",
            "--tlsv1.2",
            "--connect-timeout",
            "8",
            url,
        ])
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

pub(super) fn download_file_with_progress(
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
                "--proto",
                "=https",
                "--tlsv1.2",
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
            let mut last_progress: Option<(u64, u8)> = None;
            loop {
                match child.try_wait() {
                    Ok(Some(_status)) => break,
                    Ok(None) => {
                        let current = fs::metadata(dest).map(|m| m.len()).unwrap_or(0);
                        if current > 0 {
                            let cur_mb = current as f64 / 1_048_576.0;
                            let cur_tenths = (cur_mb * 10.0) as u64;
                            let pct = ((current.saturating_mul(92) / total_bytes.max(1)) as u8)
                                .clamp(3, 92);
                            if Some((cur_tenths, pct)) != last_progress {
                                last_progress = Some((cur_tenths, pct));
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
    let staging_dir = TempDirGuard(TempDirGuard::create("laptop-setup-wv2-boot"));
    let temp = staging_dir.0.join("MicrosoftEdgeWebview2Setup.exe");
    let temp_str = temp.to_string_lossy().to_string();
    let url = "https://go.microsoft.com/fwlink/p/?LinkId=2124703";

    let ok = Command::new("curl.exe")
        .args([
            "-L",
            "--fail",
            "--silent",
            "--proto",
            "=https",
            "--tlsv1.2",
            "-o",
            &temp_str,
            url,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);

    if !ok || !is_valid_pe_min_size(&temp, 500_000) {
        return false;
    }

    Command::new(&temp)
        .args(["/silent", "/install"])
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

struct WingetInstallGuard;

impl Drop for WingetInstallGuard {
    fn drop(&mut self) {
        WINGET_INSTALL_IN_FLIGHT.store(false, Ordering::SeqCst);
    }
}

/// Checks if Winget (`Microsoft.DesktopAppInstaller`) is present; if missing, downloads
/// the official `.msixbundle` from GitHub / `aka.ms/getwinget` and installs it silently.
pub fn ensure_winget_installed_async(bus: EventBus) {
    if WINGET_INSTALL_IN_FLIGHT
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return;
    }

    std::thread::spawn(move || {
        let _guard = WingetInstallGuard;
        if let Some(ver) = check_winget_version() {
            bus.push(WorkerEvent::WingetStatus(Some(ver)));
            return;
        }

        bus.push(WorkerEvent::Log(crate::tr!(
            "▶ Máy chưa có Winget, đang tự động tải & cài đặt Winget chính chủ...",
            "▶ Winget is not installed; downloading & installing official Winget..."
        )));

        let mut urls = Vec::new();
        if let Some(latest) = resolve_github_latest_url(
            "https://api.github.com/repos/microsoft/winget-cli/releases/latest",
            "microsoft.desktopappinstaller_",
            ".msixbundle",
        ) {
            urls.push(latest);
        }
        urls.push("https://aka.ms/getwinget".to_string());

        let staging_dir = TempDirGuard(TempDirGuard::create("laptop-setup-winget"));
        let temp_path = staging_dir.0.join("Microsoft.DesktopAppInstaller.msixbundle");
        let temp_str = temp_path.to_string_lossy().to_string();

        let mut downloaded = false;
        for url in &urls {
            let _ = fs::remove_file(&temp_path);
            let ok = Command::new("curl.exe")
                .args([
                    "-L",
                    "--fail",
                    "--silent",
                    "--proto",
                    "=https",
                    "--tlsv1.2",
                    "--connect-timeout",
                    "15",
                    "-H",
                    "User-Agent: laptop-setup",
                    "-o",
                    &temp_str,
                    url,
                ])
                .creation_flags(CREATE_NO_WINDOW)
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if ok && is_valid_installer_file(&temp_path) {
                downloaded = true;
                break;
            }
        }

        if downloaded {
            let ps_cmd = format!(
                "Add-AppxPackage -Path '{}'",
                temp_str.replace('\'', "''")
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

        let ver = check_winget_version();
        if let Some(ref v) = ver {
            bus.push(WorkerEvent::Log(crate::tr!(
                "✔ Đã cài đặt sẵn Winget {}!",
                "✔ Winget {} installed!",
                v
            )));
        } else {
            bus.push(WorkerEvent::Log(crate::tr!(
                "⚠ Chưa thể tự cài Winget (tool vẫn cài phần mềm bình thường qua Tải trực tiếp).",
                "⚠ Could not auto-install Winget (apps will still install via Direct download)."
            )));
        }
        bus.push(WorkerEvent::WingetStatus(ver));
    });
}

pub fn is_valid_installer_header(filename: &str, len: u64, head: &[u8]) -> bool {
    if len <= 1_000_000 {
        return false;
    }
    let lower = filename.to_ascii_lowercase();
    if lower.ends_with(".msi") {
        head.starts_with(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1])
    } else if lower.ends_with(".msix") || lower.ends_with(".msixbundle") {
        head.starts_with(b"PK\x03\x04")
    } else {
        head.starts_with(b"MZ")
    }
}

fn is_valid_pe_min_size(path: &Path, min_bytes: u64) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() || meta.len() <= min_bytes {
        return false;
    }
    let Ok(mut f) = File::open(path) else {
        return false;
    };
    let mut head = [0u8; 8];
    let Ok(n) = f.read(&mut head) else {
        return false;
    };
    head[..n].starts_with(b"MZ")
}

fn is_valid_installer_file(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    let Ok(mut f) = File::open(path) else {
        return false;
    };
    let mut head = [0u8; 8];
    let Ok(n) = f.read(&mut head) else {
        return false;
    };
    let filename = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
    is_valid_installer_header(filename, meta.len(), &head[..n])
}

pub(super) fn clean_progress_line(line: &str) -> String {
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
    fn test_extract_github_asset_url() {
        let sample = r#"{
            "assets": [
                {"browser_download_url": "https://github.com/ankitects/anki/releases/download/26.11/anki-26.11-win-arm64.msi"},
                {"browser_download_url": "https://github.com/ankitects/anki/releases/download/26.11/anki-26.11-win-x64.msi"}
            ]
        }"#;
        assert_eq!(
            extract_github_asset_url(sample, "anki-", "-win-x64.msi"),
            Some("https://github.com/ankitects/anki/releases/download/26.11/anki-26.11-win-x64.msi".to_string())
        );
    }

    #[test]
    fn test_extract_github_asset_url_matches_prefix_and_suffix() {
        let sample = r#"{
            "assets": [
                {"browser_download_url": "https://github.com/git-for-windows/git/releases/download/v2.56.1/PortableGit-2.56.1.2-64-bit.7z.exe"},
                {"browser_download_url": "https://github.com/git-for-windows/git/releases/download/v2.56.1/BusyBox-64-bit.exe"},
                {"browser_download_url": "https://github.com/git-for-windows/git/releases/download/v2.56.1/Git-2.56.1.2-64-bit.exe"}
            ]
        }"#;
        assert_eq!(
            extract_github_asset_url(sample, "git-", "-64-bit.exe"),
            Some("https://github.com/git-for-windows/git/releases/download/v2.56.1/Git-2.56.1.2-64-bit.exe".to_string())
        );
    }

    #[test]
    fn test_extract_github_asset_url_matches_obsidian_windows_exe() {
        let sample = r#"{
            "assets": [
                {"browser_download_url": "https://github.com/obsidianmd/obsidian-releases/releases/download/v1.16.2/Obsidian-1.16.2-arm64.AppImage"},
                {"browser_download_url": "https://github.com/obsidianmd/obsidian-releases/releases/download/v1.16.2/Obsidian-1.16.2.AppImage"},
                {"browser_download_url": "https://github.com/obsidianmd/obsidian-releases/releases/download/v1.16.2/Obsidian-1.16.2.dmg"},
                {"browser_download_url": "https://github.com/obsidianmd/obsidian-releases/releases/download/v1.16.2/Obsidian-1.16.2.apk"},
                {"browser_download_url": "https://github.com/obsidianmd/obsidian-releases/releases/download/v1.16.2/obsidian-1.16.2.tar.gz"},
                {"browser_download_url": "https://github.com/obsidianmd/obsidian-releases/releases/download/v1.16.2/Obsidian-1.16.2.exe"}
            ]
        }"#;
        assert_eq!(
            extract_github_asset_url(sample, "obsidian-", ".exe"),
            Some("https://github.com/obsidianmd/obsidian-releases/releases/download/v1.16.2/Obsidian-1.16.2.exe".to_string())
        );
    }


    #[test]
    fn test_validate_installer_bytes_checks_magic_headers() {
        assert!(!is_valid_installer_header("AnkiSetup-x64.msi", 2_000_000, b"<!DOCTYPE html>"));
        assert!(!is_valid_installer_header("VSCodeSetup.exe", 2_000_000, b"<!DOCTYPE html>"));
        assert!(!is_valid_installer_header("VSCodeSetup.exe", 500_000, b"MZ\x90\x00\x03\x00\x00\x00"));
        assert!(is_valid_installer_header("VSCodeSetup.exe", 2_000_000, b"MZ\x90\x00\x03\x00\x00\x00"));
        assert!(is_valid_installer_header(
            "AnkiSetup-x64.msi",
            2_000_000,
            &[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]
        ));
        assert!(!is_valid_installer_header("AnkiSetup-x64.msi", 2_000_000, b"MZ\x90\x00\x03\x00\x00\x00"));
    }

}