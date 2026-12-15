use crate::detector::{extract_json_string_field, CREATE_NO_WINDOW};
use crate::installer::{EventBus, WorkerEvent};
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

const REMOTE_CARGO_TOML_API: &str =
    "https://api.github.com/repos/tientran19a5/laptop/contents/setup-tool/Cargo.toml?ref=main";
const REMOTE_CARGO_TOML_RAW: &str =
    "https://raw.githubusercontent.com/tientran19a5/laptop/main/setup-tool/Cargo.toml";
const REMOTE_EXE_CONTENTS_API: &str =
    "https://api.github.com/repos/tientran19a5/laptop/contents/release/laptop-setup.exe?ref=main";
const REMOTE_EXE_FALLBACK_URLS: &[&str] = &[
    "https://github.com/tientran19a5/laptop/raw/main/release/laptop-setup.exe",
    "https://raw.githubusercontent.com/tientran19a5/laptop/main/release/laptop-setup.exe",
];

#[derive(Debug, Clone, Default)]
pub struct SelfUpdateState {
    pub available: bool,
    pub remote_version: Option<String>,
    pub updating: bool,
    pub error: Option<String>,
}

/// Deletes `<current_exe>.old` left behind after a self-update hot-swap.
pub fn cleanup_old_binary_async() {
    let Ok(cur) = std::env::current_exe() else {
        return;
    };
    let old_path = old_backup_path(&cur);
    if !old_path.exists() {
        return;
    }
    std::thread::spawn(move || {
        for _ in 0..8 {
            if fs::remove_file(&old_path).is_ok() || !old_path.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    });
}

fn old_backup_path(exe: &Path) -> PathBuf {
    let mut s = exe.as_os_str().to_os_string();
    s.push(".old");
    PathBuf::from(s)
}

fn staging_new_path(exe: &Path) -> PathBuf {
    let mut s = exe.as_os_str().to_os_string();
    s.push(".new");
    PathBuf::from(s)
}

/// Parses `version = "X.Y.Z"` from `Cargo.toml` text.
pub fn parse_cargo_toml_version(toml_text: &str) -> Option<String> {
    let mut in_package = false;
    for line in toml_text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            in_package = trimmed == "[package]";
            continue;
        }
        if in_package {
            if let Some(rest) = trimmed.strip_prefix("version") {
                let after_eq = rest.trim_start().strip_prefix('=')?.trim();
                let unquoted = after_eq.strip_prefix('"')?.split('"').next()?.trim();
                if !unquoted.is_empty() {
                    return Some(unquoted.to_string());
                }
            }
        }
    }
    None
}

pub fn parse_semver(v: &str) -> Option<(u32, u32, u32)> {
    let clean = v.trim().trim_start_matches('v');
    let mut parts = clean.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().unwrap_or("0").parse().ok()?;
    let patch = parts
        .next()
        .unwrap_or("0")
        .split('-')
        .next()
        .unwrap_or("0")
        .parse()
        .ok()?;
    Some((major, minor, patch))
}

/// Pure-Rust Git blob SHA-1 (`SHA1("blob <len>\0" + data)`), matching GitHub's Contents API `sha`.
pub fn git_blob_sha1_hex(data: &[u8]) -> String {
    let header = format!("blob {}\0", data.len());
    let mut hasher = Sha1::new();
    hasher.update(header.as_bytes());
    hasher.update(data);
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(40);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{:02x}", b);
    }
    hex
}

struct Sha1 {
    state: [u32; 5],
    buf: [u8; 64],
    buf_len: usize,
    total_len: u64,
}

impl Sha1 {
    fn new() -> Self {
        Self {
            state: [
                0x6745_2301,
                0xEFCD_AB89,
                0x98BA_DCFE,
                0x1032_5476,
                0xC3D2_E1F0,
            ],
            buf: [0u8; 64],
            buf_len: 0,
            total_len: 0,
        }
    }

    fn update(&mut self, mut input: &[u8]) {
        self.total_len += input.len() as u64;
        while !input.is_empty() {
            let space = 64 - self.buf_len;
            let take = space.min(input.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&input[..take]);
            self.buf_len += take;
            input = &input[take..];
            if self.buf_len == 64 {
                let block = self.buf;
                self.process_block(&block);
                self.buf_len = 0;
            }
        }
    }

    fn finalize(mut self) -> [u8; 20] {
        let bit_len = self.total_len * 8;
        self.buf[self.buf_len] = 0x80;
        self.buf_len += 1;

        if self.buf_len > 56 {
            for b in &mut self.buf[self.buf_len..64] {
                *b = 0;
            }
            let block = self.buf;
            self.process_block(&block);
            self.buf_len = 0;
        }

        for b in &mut self.buf[self.buf_len..56] {
            *b = 0;
        }
        self.buf[56..64].copy_from_slice(&bit_len.to_be_bytes());
        let last_block = self.buf;
        self.process_block(&last_block);

        let mut out = [0u8; 20];
        for (i, word) in self.state.iter().enumerate() {
            out[i * 4..(i + 1) * 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }

    fn process_block(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }

        let mut a = self.state[0];
        let mut b = self.state[1];
        let mut c = self.state[2];
        let mut d = self.state[3];
        let mut e = self.state[4];

        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A82_7999),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }

        self.state[0] = self.state[0].wrapping_add(a);
        self.state[1] = self.state[1].wrapping_add(b);
        self.state[2] = self.state[2].wrapping_add(c);
        self.state[3] = self.state[3].wrapping_add(d);
        self.state[4] = self.state[4].wrapping_add(e);
    }
}

fn fetch_text_with_curl(url: &str, accept_raw: bool) -> Option<String> {
    let mut args = vec![
        "-sL",
        "--fail",
        "--connect-timeout",
        "8",
        "-H",
        "User-Agent: laptop-setup-updater",
        "-H",
        "Cache-Control: no-cache",
    ];
    if accept_raw {
        args.push("-H");
        args.push("Accept: application/vnd.github.raw");
    }
    args.push(url);

    let out = Command::new("curl.exe")
        .args(&args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;

    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).to_string())
}

pub fn check_self_update_async(bus: EventBus) {
    std::thread::spawn(move || {
        let local_sem = parse_semver(APP_VERSION).unwrap_or((0, 0, 0));

        // 1. Check live Cargo.toml version via GitHub Contents API (0s CDN lag), fallback to raw CDN
        let remote_ver = fetch_text_with_curl(REMOTE_CARGO_TOML_API, true)
            .or_else(|| fetch_text_with_curl(REMOTE_CARGO_TOML_RAW, false))
            .and_then(|txt| parse_cargo_toml_version(&txt));

        if let Some(ref r_ver) = remote_ver {
            if let Some(r_sem) = parse_semver(r_ver) {
                if r_sem > local_sem {
                    bus.push(WorkerEvent::Log(crate::tr!(
                        "✨ Phát hiện bản cập nhật Laptop Setup mới trên GitHub: v{} (hiện tại: v{})",
                        "✨ A new Laptop Setup version is available on GitHub: v{} (current: v{})",
                        r_ver, APP_VERSION
                    )));
                    bus.push(WorkerEvent::SelfUpdateAvailable {
                        remote_version: format!("v{}", r_ver),
                    });
                    return;
                }
                if local_sem > r_sem {
                    return;
                }
            }
        }

        // 2. Same semver: compare exact Git blob SHA-1 of release/laptop-setup.exe
        let Ok(cur_exe) = std::env::current_exe() else {
            return;
        };
        let Ok(local_bytes) = fs::read(&cur_exe) else {
            return;
        };
        let local_sha = git_blob_sha1_hex(&local_bytes);

        if let Some(api_json) = fetch_text_with_curl(REMOTE_EXE_CONTENTS_API, false) {
            if let Some(remote_sha) = extract_json_string_field(&api_json, "sha") {
                if remote_sha.len() == 40 && !remote_sha.eq_ignore_ascii_case(&local_sha) {
                    let label = remote_ver
                        .map(|v| crate::tr!("v{} (build mới)", "v{} (new build)", v))
                        .unwrap_or_else(|| crate::tr!("bản mới nhất", "latest"));
                    bus.push(WorkerEvent::Log(crate::tr!(
                        "✨ Đã có bản build Laptop Setup mới trên GitHub ({})",
                        "✨ A new Laptop Setup build is available on GitHub ({})",
                        label
                    )));
                    bus.push(WorkerEvent::SelfUpdateAvailable {
                        remote_version: label,
                    });
                }
            }
        }
    });
}

pub fn is_valid_pe_executable(path: &Path) -> bool {
    let Ok(bytes) = fs::read(path) else {
        return false;
    };
    bytes.len() > 200_000 && bytes.starts_with(b"MZ")
}

pub fn perform_self_update_async(bus: EventBus) {
    std::thread::spawn(move || {
        let cur_exe = match std::env::current_exe() {
            Ok(p) => p,
            Err(e) => {
                bus.push(WorkerEvent::SelfUpdateFailed(crate::tr!(
                    "Không xác định được đường dẫn file hiện tại: {}",
                    "Could not determine the path of the running file: {}",
                    e
                )));
                return;
            }
        };

        let new_exe = staging_new_path(&cur_exe);
        let old_exe = old_backup_path(&cur_exe);
        let _ = fs::remove_file(&new_exe);

        bus.push(WorkerEvent::Log(crate::tr!(
            "▶ Đang tải bản Laptop Setup mới nhất từ GitHub...",
            "▶ Downloading the latest Laptop Setup from GitHub..."
        )));

        let new_str = new_exe.to_string_lossy().to_string();
        let mut downloaded = false;

        // Try live GitHub Contents API raw stream first (0s CDN lag), then fallback raw URLs
        let mut attempts: Vec<(&str, bool)> = vec![(REMOTE_EXE_CONTENTS_API, true)];
        for &u in REMOTE_EXE_FALLBACK_URLS {
            attempts.push((u, false));
        }

        for (url, use_api_raw) in attempts {
            let mut args = vec![
                "-L",
                "--fail",
                "--silent",
                "--show-error",
                "--retry",
                "3",
                "--retry-delay",
                "1",
                "--connect-timeout",
                "15",
                "-H",
                "User-Agent: laptop-setup-updater",
                "-H",
                "Cache-Control: no-cache",
            ];
            if use_api_raw {
                args.push("-H");
                args.push("Accept: application/vnd.github.raw");
            }
            args.push("-o");
            args.push(&new_str);
            args.push(url);

            let ok = Command::new("curl.exe")
                .args(&args)
                .creation_flags(CREATE_NO_WINDOW)
                .status()
                .map(|s| s.success())
                .unwrap_or(false);

            if ok && is_valid_pe_executable(&new_exe) {
                downloaded = true;
                break;
            }
            let _ = fs::remove_file(&new_exe);
        }

        if !downloaded {
            let msg = crate::tr!(
                "Không tải được file cập nhật hợp lệ từ GitHub (kiểm tra kết nối mạng).",
                "Could not download a valid update from GitHub (check your network connection)."
            );
            bus.push(WorkerEvent::Log(format!("✖ {}", msg)));
            bus.push(WorkerEvent::SelfUpdateFailed(msg));
            return;
        }

        // Atomic swap: move running exe -> .old, move .new -> current_exe
        let _ = fs::remove_file(&old_exe);
        if let Err(e) = fs::rename(&cur_exe, &old_exe) {
            let _ = fs::remove_file(&new_exe);
            let msg = crate::tr!("Không thể tráo file đang chạy: {}", "Could not replace the running file: {}", e);
            bus.push(WorkerEvent::Log(format!("✖ {}", msg)));
            bus.push(WorkerEvent::SelfUpdateFailed(msg));
            return;
        }

        if let Err(e) = fs::rename(&new_exe, &cur_exe) {
            // Rollback immediately so user never loses their executable
            let _ = fs::rename(&old_exe, &cur_exe);
            let _ = fs::remove_file(&new_exe);
            let msg = crate::tr!("Không thể ghi file mới: {}", "Could not write the new file: {}", e);
            bus.push(WorkerEvent::Log(format!("✖ {}", msg)));
            bus.push(WorkerEvent::SelfUpdateFailed(msg));
            return;
        }

        bus.push(WorkerEvent::Log(crate::tr!(
            "✔ Cập nhật hoàn tất! Đang khởi động lại phiên bản mới...",
            "✔ Update complete! Restarting into the new version..."
        )));

        let _ = Command::new(&cur_exe).spawn();
        std::thread::sleep(Duration::from_millis(150));
        bus.push(WorkerEvent::SelfUpdateRelaunching);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_git_blob_sha1_matches_git_hash_object() {
        // `printf "hello world" | git hash-object --stdin` == 95d09f2b10159347eece71399a7e2e907ea3df4f
        assert_eq!(
            git_blob_sha1_hex(b"hello world"),
            "95d09f2b10159347eece71399a7e2e907ea3df4f"
        );
        // Multi-block (>64 bytes) check
        let long = vec![b'a'; 200];
        let h = git_blob_sha1_hex(&long);
        assert_eq!(h.len(), 40);
    }

    #[test]
    fn test_parse_cargo_toml_version_and_semver() {
        let sample = r#"
[package]
name = "laptop-setup"
version = "0.3.0"
edition = "2021"
"#;
        assert_eq!(parse_cargo_toml_version(sample), Some("0.3.0".to_string()));
        assert!(parse_semver("0.3.0") > parse_semver("0.2.0"));
        assert_eq!(parse_semver("v1.2.3"), Some((1, 2, 3)));
    }
}
