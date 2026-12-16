use crate::detector::{extract_json_string_field, CREATE_NO_WINDOW};
use crate::installer::{EventBus, WorkerEvent};
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

const GIT_INFO_REFS_URLS: &[&str] = &[
    "https://github.com/tientran19a5/laptop-setup/info/refs?service=git-upload-pack",
    "https://github.com/tientran19a5/laptop/info/refs?service=git-upload-pack",
];

const REPO_SLUGS: &[&str] = &["tientran19a5/laptop-setup", "tientran19a5/laptop"];

static CHECK_IN_FLIGHT: AtomicBool = AtomicBool::new(false);
static WATCHER_STARTED: AtomicBool = AtomicBool::new(false);

struct CheckCache {
    last_checked_at: Option<Instant>,
    last_evaluated_commit: Option<String>,
    detected_commit: Option<String>,
    expected_exe_blob_sha: Option<String>,
}

fn cache() -> &'static Mutex<CheckCache> {
    static CACHE: OnceLock<Mutex<CheckCache>> = OnceLock::new();
    CACHE.get_or_init(|| {
        Mutex::new(CheckCache {
            last_checked_at: None,
            last_evaluated_commit: None,
            detected_commit: None,
            expected_exe_blob_sha: None,
        })
    })
}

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

/// Extracts the 40-char commit SHA of `refs/heads/main` from a Git smart-HTTP `info/refs` response.
pub fn extract_main_head_sha(refs_text: &str) -> Option<String> {
    for line in refs_text.lines() {
        let trimmed = line.trim();
        if let Some(before_ref) = trimmed.strip_suffix("refs/heads/main") {
            let token = before_ref.trim();
            // Pkt-line starts with a 4-hex-char length prefix (e.g. `003d<40-char-sha>`).
            if token.len() >= 40 {
                let candidate = &token[token.len() - 40..];
                if candidate.chars().all(|c| c.is_ascii_hexdigit()) {
                    return Some(candidate.to_ascii_lowercase());
                }
            }
        }
    }
    None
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

fn fetch_text_with_curl(url: &str) -> Option<String> {
    let out = Command::new("curl.exe")
        .args([
            "-sL",
            "--fail",
            "--proto",
            "=https",
            "--tlsv1.2",
            "--connect-timeout",
            "8",
            "-H",
            "User-Agent: laptop-setup-updater",
            "-H",
            "Cache-Control: no-cache",
            url,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;

    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).to_string())
}

fn fetch_live_main_commit_sha() -> Option<String> {
    for &url in GIT_INFO_REFS_URLS {
        if let Some(body) = fetch_text_with_curl(url) {
            if let Some(sha) = extract_main_head_sha(&body) {
                return Some(sha);
            }
        }
    }
    None
}

/// Starts a lightweight background watcher that polls Git `refs/heads/main` (~180 bytes, zero API rate limit)
/// every 30 seconds so already-open windows display new updates automatically without clicking Rescan.
pub fn start_background_update_watcher(bus: EventBus) {
    if WATCHER_STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(Duration::from_secs(30));
            check_self_update_internal(&bus, false);
        }
    });
}

/// Triggers an asynchronous self-update check (`force = true` bypasses the commit-cache & cooldown, used on Rescan).
pub fn check_self_update_async(bus: EventBus, force: bool) {
    std::thread::spawn(move || {
        check_self_update_internal(&bus, force);
    });
}

fn fetch_remote_exe_blob_sha(git_ref: &str) -> Option<String> {
    for &slug in REPO_SLUGS {
        let api_url = format!(
            "https://api.github.com/repos/{}/contents/release/laptop-setup.exe?ref={}",
            slug, git_ref
        );
        if let Some(api_json) = fetch_text_with_curl(&api_url) {
            if let Some(sha) = extract_json_string_field(&api_json, "sha") {
                if sha.len() == 40 && sha.chars().all(|c| c.is_ascii_hexdigit()) {
                    return Some(sha.to_ascii_lowercase());
                }
            }
        }
    }
    None
}

fn check_self_update_internal(bus: &EventBus, force: bool) {
    if !force {
        if let Ok(guard) = cache().lock() {
            if let Some(prev) = guard.last_checked_at {
                if prev.elapsed() < Duration::from_secs(10) {
                    return;
                }
            }
        }
    }

    if CHECK_IN_FLIGHT.swap(true, Ordering::SeqCst) {
        return;
    }
    struct ResetGuard;
    impl Drop for ResetGuard {
        fn drop(&mut self) {
            CHECK_IN_FLIGHT.store(false, Ordering::SeqCst);
        }
    }
    let _reset = ResetGuard;

    if let Ok(mut guard) = cache().lock() {
        guard.last_checked_at = Some(Instant::now());
    }

    // Step 1: Query real-time Git smart-HTTP ref (~180 bytes, 0s CDN cache lag, 0 REST API quota)
    let head_sha = fetch_live_main_commit_sha();

    if !force {
        if let (Some(ref sha), Ok(guard)) = (&head_sha, cache().lock()) {
            if guard.last_evaluated_commit.as_deref() == Some(sha.as_str()) {
                return;
            }
        }
    }

    let git_ref = head_sha.as_deref().unwrap_or("main");
    let local_sem = parse_semver(APP_VERSION).unwrap_or((0, 0, 0));

    // Step 2: Fetch Cargo.toml at immutable commit SHA (0s CDN lag, 0 REST API quota)
    let mut remote_ver = None;
    for &slug in REPO_SLUGS {
        let url = format!(
            "https://raw.githubusercontent.com/{}/{}/setup-tool/Cargo.toml",
            slug, git_ref
        );
        if let Some(txt) = fetch_text_with_curl(&url) {
            if let Some(ver) = parse_cargo_toml_version(&txt) {
                remote_ver = Some(ver);
                break;
            }
        }
    }

    if let Some(ref sha) = head_sha {
        if let Ok(mut guard) = cache().lock() {
            if guard.detected_commit.as_deref() != Some(sha.as_str()) {
                guard.expected_exe_blob_sha = None;
            }
            guard.last_evaluated_commit = Some(sha.clone());
            guard.detected_commit = Some(sha.clone());
        }
    }

    if let Some(ref r_ver) = remote_ver {
        if let Some(r_sem) = parse_semver(r_ver) {
            if r_sem > local_sem {
                bus.push(WorkerEvent::Log(crate::tr!(
                    "✨ Phát hiện bản cập nhật Laptop Setup mới trên GitHub: v{} (hiện tại: v{})",
                    "✨ A new Laptop Setup version is available on GitHub: v{} (current: v{})",
                    r_ver,
                    APP_VERSION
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

    // Step 3: Same semver — compare exact Git blob SHA-1 once per new commit
    let Ok(cur_exe) = std::env::current_exe() else {
        return;
    };
    let Ok(local_bytes) = fs::read(&cur_exe) else {
        return;
    };
    let local_sha = git_blob_sha1_hex(&local_bytes);

    let Some(remote_sha) = fetch_remote_exe_blob_sha(git_ref) else {
        return;
    };
    if let Ok(mut guard) = cache().lock() {
        guard.expected_exe_blob_sha = Some(remote_sha.clone());
    }
    if !remote_sha.eq_ignore_ascii_case(&local_sha) {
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

pub fn verify_update_binary_bytes(bytes: &[u8], expected_sha: Option<&str>) -> bool {
    if bytes.len() <= 200_000 || !bytes.starts_with(b"MZ") {
        return false;
    }
    if let Some(expected) = expected_sha {
        return git_blob_sha1_hex(bytes).eq_ignore_ascii_case(expected);
    }
    true
}

fn verify_update_binary(path: &Path, expected_sha: Option<&str>) -> bool {
    let Ok(bytes) = fs::read(path) else {
        return false;
    };
    verify_update_binary_bytes(&bytes, expected_sha)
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

        let git_ref = fetch_live_main_commit_sha()
            .or_else(|| cache().lock().ok().and_then(|g| g.detected_commit.clone()))
            .unwrap_or_else(|| "main".to_string());

        let cached_sha = cache().lock().ok().and_then(|g| {
            if g.detected_commit.as_deref() == Some(git_ref.as_str()) {
                g.expected_exe_blob_sha.clone()
            } else {
                None
            }
        });
        let expected_sha = cached_sha.or_else(|| fetch_remote_exe_blob_sha(&git_ref));

        let new_str = new_exe.to_string_lossy().to_string();
        let mut downloaded = false;

        // Download using immutable commit SHA first (0s CDN cache lag, 0 API rate limit), then branch raw fallback
        let mut candidate_urls: Vec<String> = Vec::new();
        for &slug in REPO_SLUGS {
            candidate_urls.push(format!(
                "https://raw.githubusercontent.com/{}/{}/release/laptop-setup.exe",
                slug, git_ref
            ));
            candidate_urls.push(format!(
                "https://github.com/{}/raw/{}/release/laptop-setup.exe",
                slug, git_ref
            ));
        }

        for url in &candidate_urls {
            let ok = Command::new("curl.exe")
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
                    "1",
                    "--connect-timeout",
                    "15",
                    "-H",
                    "User-Agent: laptop-setup-updater",
                    "-H",
                    "Cache-Control: no-cache",
                    "-o",
                    &new_str,
                    url,
                ])
                .creation_flags(CREATE_NO_WINDOW)
                .status()
                .map(|s| s.success())
                .unwrap_or(false);

            if ok && verify_update_binary(&new_exe, expected_sha.as_deref()) {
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
            let msg = crate::tr!(
                "Không thể tráo file đang chạy: {}",
                "Could not replace the running file: {}",
                e
            );
            bus.push(WorkerEvent::Log(format!("✖ {}", msg)));
            bus.push(WorkerEvent::SelfUpdateFailed(msg));
            return;
        }

        if let Err(e) = fs::rename(&new_exe, &cur_exe) {
            let _ = fs::rename(&old_exe, &cur_exe);
            let _ = fs::remove_file(&new_exe);
            let msg = crate::tr!(
                "Không thể ghi file mới: {}",
                "Could not write the new file: {}",
                e
            );
            bus.push(WorkerEvent::Log(format!("✖ {}", msg)));
            bus.push(WorkerEvent::SelfUpdateFailed(msg));
            return;
        }

        bus.push(WorkerEvent::Log(crate::tr!(
            "✔ Cập nhật hoàn tất! Đang khởi động lại phiên bản mới...",
            "✔ Update complete! Restarting into the new version..."
        )));

        let _ = Command::new(&cur_exe).arg("--restarted").spawn();
        std::thread::sleep(Duration::from_millis(150));
        bus.push(WorkerEvent::SelfUpdateRelaunching);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_git_blob_sha1_matches_git_hash_object() {
        assert_eq!(
            git_blob_sha1_hex(b"hello world"),
            "95d09f2b10159347eece71399a7e2e907ea3df4f"
        );
        let long = vec![b'a'; 200];
        let h = git_blob_sha1_hex(&long);
        assert_eq!(h.len(), 40);
    }

    #[test]
    fn test_parse_cargo_toml_version_and_semver() {
        let sample = r#"
[package]
name = "laptop-setup"
version = "0.3.4"
edition = "2021"
"#;
        assert_eq!(parse_cargo_toml_version(sample), Some("0.3.4".to_string()));
        assert!(parse_semver("0.3.4") > parse_semver("0.3.3"));
        assert_eq!(parse_semver("v1.2.3"), Some((1, 2, 3)));
    }

    #[test]
    fn test_extract_main_head_sha() {
        let pkt = "001e# service=git-upload-pack\n000001598c3533cccf693f1b984f23c1cc85c36d94189c8a HEAD\n003d8c3533cccf693f1b984f23c1cc85c36d94189c8a refs/heads/main\n0000";
        assert_eq!(
            extract_main_head_sha(pkt),
            Some("8c3533cccf693f1b984f23c1cc85c36d94189c8a".to_string())
        );
    }

    #[test]
    fn test_verify_update_binary_bytes() {
        let mut pe = vec![0u8; 250_000];
        pe[0] = b'M';
        pe[1] = b'Z';
        let sha = git_blob_sha1_hex(&pe);

        assert!(verify_update_binary_bytes(&pe, Some(&sha)));
        assert!(!verify_update_binary_bytes(
            &pe,
            Some("0000000000000000000000000000000000000000")
        ));
        assert!(verify_update_binary_bytes(&pe, None));

        let mut html = vec![b'<'; 250_000];
        html[..15].copy_from_slice(b"<!DOCTYPE html>");
        assert!(!verify_update_binary_bytes(&html, None));
    }
}
