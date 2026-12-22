use crate::detector::CREATE_NO_WINDOW;
use crate::installer::{EventBus, WorkerEvent};
use std::collections::HashMap;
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
}

fn cache() -> &'static Mutex<CheckCache> {
    static CACHE: OnceLock<Mutex<CheckCache>> = OnceLock::new();
    CACHE.get_or_init(|| {
        Mutex::new(CheckCache {
            last_checked_at: None,
            last_evaluated_commit: None,
            detected_commit: None,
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

/// Removes `<exe>.old` and any `<exe>.old.<pid>` backups in the same directory; returns remaining count.
pub fn cleanup_old_binaries_in_dir(exe: &Path) -> usize {
    let old_path = old_backup_path(exe);
    if old_path.exists() {
        let _ = fs::remove_file(&old_path);
    }
    let Some(dir) = exe.parent() else {
        return usize::from(old_path.exists());
    };
    let Some(exe_name) = exe.file_name().and_then(|s| s.to_str()) else {
        return usize::from(old_path.exists());
    };
    let prefix = format!("{}.old.", exe_name).to_ascii_lowercase();
    let mut remaining = usize::from(old_path.exists());
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            let matches = p
                .file_name()
                .and_then(|s| s.to_str())
                .map(|n| n.to_ascii_lowercase().starts_with(&prefix))
                .unwrap_or(false);
            if matches && p.is_file() && fs::remove_file(&p).is_err() {
                remaining += 1;
            }
        }
    }
    remaining
}

/// Deletes `<current_exe>.old` (and `.old.<pid>`) left behind after a self-update hot-swap.
pub fn cleanup_old_binary_async() {
    let Ok(cur) = std::env::current_exe() else {
        return;
    };
    if cleanup_old_binaries_in_dir(&cur) == 0 {
        return;
    }
    std::thread::spawn(move || {
        for _ in 0..20 {
            if cleanup_old_binaries_in_dir(&cur) == 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    });
}

fn old_backup_path(exe: &Path) -> PathBuf {
    let mut s = exe.as_os_str().to_os_string();
    s.push(".old");
    PathBuf::from(s)
}

fn staging_in_target_dir(target_exe: &Path) -> PathBuf {
    let mut s = target_exe.as_os_str().to_os_string();
    s.push(format!(".staging.{}", std::process::id()));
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

/// Pure-Rust SHA-256 (FIPS 180-4) hex digest for verifying GitHub Release assets against `SHA256SUMS.txt`.
pub fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a_2f98, 0x7137_4491, 0xb5c0_fbcf, 0xe9b5_dba5, 0x3956_c25b, 0x59f1_11f1, 0x923f_82a4, 0xab1c_5ed5,
        0xd807_aa98, 0x1283_5b01, 0x2431_85be, 0x550c_7dc3, 0x72be_5d74, 0x80de_b1fe, 0x9bdc_06a7, 0xc19b_f174,
        0xe49b_69c1, 0xefbe_4786, 0x0fc1_9dc6, 0x240c_a1cc, 0x2de9_2c6f, 0x4a74_84aa, 0x5cb0_a9dc, 0x76f9_88da,
        0x983e_5152, 0xa831_c66d, 0xb003_27c8, 0xbf59_7fc7, 0xc6e0_0bf3, 0xd5a7_9147, 0x06ca_6351, 0x1429_2967,
        0x27b7_0a85, 0x2e1b_2138, 0x4d2c_6dfc, 0x5338_0d13, 0x650a_7354, 0x766a_0abb, 0x81c2_c92e, 0x9272_2c85,
        0xa2bf_e8a1, 0xa81a_664b, 0xc24b_8b70, 0xc76c_51a3, 0xd192_e819, 0xd699_0624, 0xf40e_3585, 0x106a_a070,
        0x19a4_c116, 0x1e37_6c08, 0x2748_774c, 0x34b0_bcb5, 0x391c_0cb3, 0x4ed8_aa4a, 0x5b9c_ca4f, 0x682e_6ff3,
        0x748f_82ee, 0x78a5_636f, 0x84c8_7814, 0x8cc7_0208, 0x90be_fffa, 0xa450_6ceb, 0xbef9_a3f7, 0xc671_78f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09_e667, 0xbb67_ae85, 0x3c6e_f372, 0xa54f_f53a,
        0x510e_527f, 0x9b05_688c, 0x1f83_d9ab, 0x5be0_cd19,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity(data.len() + 72);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in padded.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (i, word) in chunk.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(*word);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut hex = String::with_capacity(64);
    for word in h {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{:08x}", word);
    }
    hex
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateChecksum {
    Sha256(String),
    GitBlobSha1(String),
}

/// Parses a `SHA256SUMS.txt` file (`<64-hex>  <filename>`) into lowercase `filename -> sha256`.
pub fn parse_sha256sums(text: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let (Some(hash), Some(raw_name)) = (parts.next(), parts.next()) else {
            continue;
        };
        if hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit()) {
            let clean_name = raw_name.trim_start_matches('*').to_ascii_lowercase();
            if !clean_name.is_empty() {
                map.insert(clean_name, hash.to_ascii_lowercase());
            }
        }
    }
    map
}

pub fn update_poll_interval(window_visible: bool) -> Duration {
    if window_visible {
        Duration::from_secs(60)
    } else {
        Duration::from_secs(600)
    }
}

/// Starts a lightweight background watcher that polls Git `refs/heads/main` (~180 bytes, zero API rate limit),
/// slowing down automatically when hidden in the system tray.
pub fn start_background_update_watcher(bus: EventBus) {
    if WATCHER_STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(move || {
        let mut last_poll = Instant::now();
        loop {
            std::thread::sleep(Duration::from_secs(5));
            let interval = update_poll_interval(crate::installer::is_window_visible());
            if last_poll.elapsed() >= interval {
                last_poll = Instant::now();
                check_self_update_internal(&bus, false);
            }
        }
    });
}

/// Triggers an asynchronous self-update check (`force = true` bypasses the commit-cache & cooldown, used on Rescan).
pub fn check_self_update_async(bus: EventBus, force: bool) {
    std::thread::spawn(move || {
        check_self_update_internal(&bus, force);
    });
}

pub fn parse_release_dir_shas(json: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Ok(serde_json::Value::Array(items)) = serde_json::from_str::<serde_json::Value>(json)
    else {
        return map;
    };
    for item in items {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let Some(name) = obj.get("name").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(sha) = obj.get("sha").and_then(|v| v.as_str()) else {
            continue;
        };
        if sha.len() == 40 && sha.chars().all(|c| c.is_ascii_hexdigit()) {
            map.insert(name.to_ascii_lowercase(), sha.to_ascii_lowercase());
        }
    }
    map
}

fn fetch_release_dir_shas(git_ref: &str) -> HashMap<String, String> {
    for &slug in REPO_SLUGS {
        let api_url = format!(
            "https://api.github.com/repos/{}/contents/release?ref={}",
            slug, git_ref
        );
        if let Some(api_json) = fetch_text_with_curl(&api_url) {
            let map = parse_release_dir_shas(&api_json);
            if !map.is_empty() {
                return map;
            }
        }
    }
    HashMap::new()
}

pub fn should_cache_evaluated_commit(remote_ver: Option<&str>) -> bool {
    remote_ver.is_some()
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
            guard.detected_commit = Some(sha.clone());
            if should_cache_evaluated_commit(remote_ver.as_deref()) {
                guard.last_evaluated_commit = Some(sha.clone());
            }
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
            }
        }
    }
}

fn fetch_release_sha256sums(version: &str) -> HashMap<String, String> {
    let tag = version.trim().trim_start_matches('v');
    for &slug in REPO_SLUGS {
        let url = format!(
            "https://github.com/{}/releases/download/v{}/SHA256SUMS.txt",
            slug, tag
        );
        if let Some(txt) = fetch_text_with_curl(&url) {
            let map = parse_sha256sums(&txt);
            if !map.is_empty() {
                return map;
            }
        }
    }
    HashMap::new()
}

pub fn build_update_candidates(
    remote_ver: Option<&str>,
    git_ref: &str,
    release_sha256s: &HashMap<String, String>,
    repo_dir_sha1s: &HashMap<String, String>,
) -> Vec<(String, Option<UpdateChecksum>)> {
    let mut candidates = Vec::new();
    let fallback_sha1 = repo_dir_sha1s
        .get("laptop-setup.exe")
        .cloned()
        .map(UpdateChecksum::GitBlobSha1);

    // Priority 1: GitHub Releases + SHA-256 verification
    if let Some(rv) = remote_ver.map(|v| v.trim().trim_start_matches('v')).filter(|v| !v.is_empty())
    {
        let asset_name = format!("LaptopSetup-v{}-win-x64.exe", rv);
        let sha256 = release_sha256s
            .get(&asset_name.to_ascii_lowercase())
            .cloned()
            .map(UpdateChecksum::Sha256);
        for &slug in REPO_SLUGS {
            candidates.push((
                format!(
                    "https://github.com/{}/releases/download/v{}/{}",
                    slug, rv, asset_name
                ),
                sha256.clone(),
            ));
        }
    }

    // Priority 2: Legacy raw `release/laptop-setup.exe` fallback + Git blob SHA-1 verification
    for &slug in REPO_SLUGS {
        candidates.push((
            format!(
                "https://raw.githubusercontent.com/{}/{}/release/laptop-setup.exe",
                slug, git_ref
            ),
            fallback_sha1.clone(),
        ));
        candidates.push((
            format!(
                "https://github.com/{}/raw/{}/release/laptop-setup.exe",
                slug, git_ref
            ),
            fallback_sha1.clone(),
        ));
    }

    candidates
}

pub fn verify_update_binary_checksum(bytes: &[u8], expected: Option<&UpdateChecksum>) -> bool {
    if bytes.len() <= 200_000 || !bytes.starts_with(b"MZ") {
        return false;
    }
    match expected {
        Some(UpdateChecksum::Sha256(h)) => sha256_hex(bytes).eq_ignore_ascii_case(h),
        Some(UpdateChecksum::GitBlobSha1(h)) => git_blob_sha1_hex(bytes).eq_ignore_ascii_case(h),
        None => true,
    }
}

#[cfg(test)]
pub fn verify_update_binary_bytes(bytes: &[u8], expected_sha: Option<&str>) -> bool {
    let checksum = expected_sha.map(|s| UpdateChecksum::GitBlobSha1(s.to_string()));
    verify_update_binary_checksum(bytes, checksum.as_ref())
}

fn verify_update_binary(path: &Path, expected: Option<&UpdateChecksum>) -> bool {
    let Ok(bytes) = fs::read(path) else {
        return false;
    };
    verify_update_binary_checksum(&bytes, expected)
}

/// Atomically swaps `source_new` into `target_exe` (safe across drives and when `.old` is locked).
pub fn swap_binary_in_place(
    source_new: &Path,
    target_exe: &Path,
) -> std::io::Result<Option<PathBuf>> {
    if let Some(parent) = target_exe.parent() {
        fs::create_dir_all(parent)?;
    }

    let staging = staging_in_target_dir(target_exe);
    let _ = fs::remove_file(&staging);
    fs::copy(source_new, &staging)?;

    if target_exe.exists() {
        let primary_old = old_backup_path(target_exe);
        let _ = fs::remove_file(&primary_old);
        let backup = if primary_old.exists() {
            PathBuf::from(format!("{}.{}", primary_old.display(), std::process::id()))
        } else {
            primary_old
        };

        if let Err(e) = fs::rename(target_exe, &backup) {
            let _ = fs::remove_file(&staging);
            return Err(e);
        }
        if let Err(e) = fs::rename(&staging, target_exe) {
            let _ = fs::rename(&backup, target_exe);
            let _ = fs::remove_file(&staging);
            return Err(e);
        }
        Ok(Some(backup))
    } else {
        if let Err(e) = fs::rename(&staging, target_exe) {
            let _ = fs::remove_file(&staging);
            return Err(e);
        }
        Ok(None)
    }
}

fn is_sharing_violation(err: &std::io::Error) -> bool {
    err.raw_os_error() == Some(32)
}

fn is_permission_denied(err: &std::io::Error) -> bool {
    err.kind() == std::io::ErrorKind::PermissionDenied || err.raw_os_error() == Some(5)
}

pub fn run_elevated_apply_update(target_exe: &Path) -> i32 {
    let Ok(cur_exe) = std::env::current_exe() else {
        return 2;
    };
    if !verify_update_binary(&cur_exe, None) {
        return 2;
    }
    for attempt in 0..10 {
        match swap_binary_in_place(&cur_exe, target_exe) {
            Ok(_) => return 0,
            Err(e) if is_sharing_violation(&e) && attempt + 1 < 10 => {
                std::thread::sleep(Duration::from_millis(150));
            }
            Err(e) if is_permission_denied(&e) => return 5,
            Err(_) => return 1,
        }
    }
    1
}

pub fn apply_binary_with_uac_fallback(
    source_new: &Path,
    target_exe: &Path,
    bus: Option<&EventBus>,
) -> Result<(), String> {
    let mut last_err = None;
    for attempt in 0..8 {
        match swap_binary_in_place(source_new, target_exe) {
            Ok(_) => return Ok(()),
            Err(e) if is_sharing_violation(&e) && attempt + 1 < 8 => {
                last_err = Some(e);
                std::thread::sleep(Duration::from_millis(150));
            }
            Err(e) => {
                last_err = Some(e);
                break;
            }
        }
    }

    let err = last_err.unwrap_or_else(|| std::io::Error::other("Unknown file swap error"));
    if is_permission_denied(&err) {
        if let Some(b) = bus {
            b.push(WorkerEvent::Log(crate::tr!(
                "ℹ Thư mục cài đặt cần quyền Quản trị viên; đang yêu cầu UAC...",
                "ℹ Destination folder requires Administrator permission; requesting UAC..."
            )));
        }
        let params = format!("--apply-update \"{}\"", target_exe.display());
        return match crate::win32::run_elevated_and_wait(
            &source_new.to_string_lossy(),
            &params,
            None,
            60_000,
        ) {
            Ok(Some(0)) if target_exe.is_file() => Ok(()),
            Err(crate::win32::ElevatedRunError::Cancelled) => Err(crate::tr!(
                "Đã hủy cấp quyền Quản trị viên (UAC) khi cập nhật.",
                "Administrator permission (UAC) was cancelled during update."
            )),
            _ => Err(crate::tr!(
                "Không thể ghi file cập nhật với quyền Quản trị viên.",
                "Could not write update file with Administrator permission."
            )),
        };
    }

    Err(crate::tr!(
        "Không thể cập nhật tệp thực thi: {}",
        "Could not replace executable: {}",
        err
    ))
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

        let temp_new = std::env::temp_dir().join(format!(
            "laptop-setup-update-{}.exe",
            std::process::id()
        ));
        let _ = fs::remove_file(&temp_new);

        bus.push(WorkerEvent::Log(crate::tr!(
            "▶ Đang tải bản Laptop Setup mới nhất từ GitHub...",
            "▶ Downloading the latest Laptop Setup from GitHub..."
        )));

        let git_ref = fetch_live_main_commit_sha()
            .or_else(|| cache().lock().ok().and_then(|g| g.detected_commit.clone()))
            .unwrap_or_else(|| "main".to_string());

        let release_shas = fetch_release_dir_shas(&git_ref);
        let temp_str = temp_new.to_string_lossy().to_string();
        let mut downloaded = false;

        // Resolve latest version from Cargo.toml at immutable commit SHA
        let mut remote_ver_opt = None;
        for &slug in REPO_SLUGS {
            let cargo_url = format!(
                "https://raw.githubusercontent.com/{}/{}/setup-tool/Cargo.toml",
                slug, git_ref
            );
            if let Some(txt) = fetch_text_with_curl(&cargo_url) {
                if let Some(v) = parse_cargo_toml_version(&txt) {
                    remote_ver_opt = Some(v);
                    break;
                }
            }
        }

        let release_sha256s = remote_ver_opt
            .as_deref()
            .map(fetch_release_sha256sums)
            .unwrap_or_default();
        let candidates = build_update_candidates(
            remote_ver_opt.as_deref(),
            &git_ref,
            &release_sha256s,
            &release_shas,
        );

        let mut last_net_err = String::new();
        for (url, expected_sha) in &candidates {
            let _ = fs::remove_file(&temp_new);
            let out = Command::new("curl.exe")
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
                    &temp_str,
                    url,
                ])
                .creation_flags(CREATE_NO_WINDOW)
                .output();

            match out {
                Ok(o) if o.status.success() && verify_update_binary(&temp_new, expected_sha.as_ref()) => {
                    downloaded = true;
                    break;
                }
                Ok(o) => {
                    let s = String::from_utf8_lossy(&o.stderr).trim().to_string();
                    if !s.is_empty() {
                        last_net_err = s;
                    }
                }
                Err(e) => {
                    last_net_err = e.to_string();
                }
            }
            let _ = fs::remove_file(&temp_new);
        }

        if !downloaded {
            for (url, expected_sha) in &candidates {
                let _ = fs::remove_file(&temp_new);
                let ps_cmd = format!(
                    "$ProgressPreference = 'SilentlyContinue'; [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12; Invoke-WebRequest -Uri '{}' -OutFile '{}' -UseBasicParsing",
                    url.replace('\'', "''"),
                    temp_str.replace('\'', "''")
                );
                if let Ok(o) = Command::new("powershell.exe")
                    .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", &ps_cmd])
                    .creation_flags(CREATE_NO_WINDOW)
                    .output()
                {
                    if o.status.success() && verify_update_binary(&temp_new, expected_sha.as_ref()) {
                        downloaded = true;
                        break;
                    }
                }
                let _ = fs::remove_file(&temp_new);
            }
        }

        if !downloaded {
            let _ = fs::remove_file(&temp_new);
            let msg = if last_net_err.is_empty() {
                crate::tr!(
                    "Không tải được file cập nhật hợp lệ từ GitHub (kiểm tra kết nối mạng).",
                    "Could not download a valid update from GitHub (check your network connection)."
                )
            } else {
                crate::tr!(
                    "Không tải được file cập nhật hợp lệ từ GitHub ({}).",
                    "Could not download a valid update from GitHub ({}).",
                    last_net_err
                )
            };
            bus.push(WorkerEvent::Log(format!("✖ {}", msg)));
            bus.push(WorkerEvent::SelfUpdateFailed(msg));
            return;
        }

        let swap_res = apply_binary_with_uac_fallback(&temp_new, &cur_exe, Some(&bus));
        let _ = fs::remove_file(&temp_new);
        if let Err(msg) = swap_res {
            bus.push(WorkerEvent::Log(format!("✖ {}", msg)));
            bus.push(WorkerEvent::SelfUpdateFailed(msg));
            return;
        }

        bus.push(WorkerEvent::Log(crate::tr!(
            "✔ Cập nhật hoàn tất! Đang khởi động lại phiên bản mới...",
            "✔ Update complete! Restarting into the new version..."
        )));

        crate::tray::release_single_instance_mutex();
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

    #[test]
    fn test_parse_release_dir_shas_extracts_both_assets() {
        let sample = r#"[
            {"name": "laptop-setup.exe", "sha": "aac51c3000000000000000000000000000000001"},
            {"name": "LaptopSetup-v0.4.18-win-x64.exe", "sha": "AAC51C3000000000000000000000000000000002"},
            {"name": "README.txt", "sha": "invalid"}
        ]"#;
        let map = parse_release_dir_shas(sample);
        assert_eq!(
            map.get("laptop-setup.exe").map(String::as_str),
            Some("aac51c3000000000000000000000000000000001")
        );
        assert_eq!(
            map.get("laptopsetup-v0.4.18-win-x64.exe").map(String::as_str),
            Some("aac51c3000000000000000000000000000000002")
        );
        assert!(!map.contains_key("readme.txt"));
    }

    #[test]
    fn test_swap_binary_in_place_and_locked_old_fallback() {
        let base = std::env::temp_dir().join(format!("laptop-setup-swap-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let src_dir = base.join("src");
        let dst_dir = base.join("dst");
        fs::create_dir_all(&src_dir).unwrap();
        fs::create_dir_all(&dst_dir).unwrap();

        let source_new = src_dir.join("new.exe");
        let target_exe = dst_dir.join("Laptop Setup.exe");
        fs::write(&target_exe, b"old-bytes").unwrap();
        fs::write(&source_new, b"new-bytes").unwrap();

        let backup1 = swap_binary_in_place(&source_new, &target_exe).unwrap();
        assert!(backup1.is_some());
        assert_eq!(fs::read(&target_exe).unwrap(), b"new-bytes");
        assert_eq!(fs::read(backup1.unwrap()).unwrap(), b"old-bytes");

        // Second swap when `.old` is still present/locked should fall back to `.old.<pid>` and cleanup should clear it.
        fs::write(&source_new, b"newer-bytes").unwrap();
        let backup2 = swap_binary_in_place(&source_new, &target_exe).unwrap();
        assert!(backup2.is_some());
        assert_eq!(fs::read(&target_exe).unwrap(), b"newer-bytes");
        assert_eq!(cleanup_old_binaries_in_dir(&target_exe), 0);

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_should_cache_evaluated_commit_requires_remote_version() {
        assert!(!should_cache_evaluated_commit(None));
        assert!(should_cache_evaluated_commit(Some("0.4.19")));
    }

    #[test]
    fn test_sha256_hex_known_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b"hello world"),
            "b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9"
        );
    }

    #[test]
    fn test_parse_sha256sums_extracts_valid_entries() {
        let txt = "\
BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD  LaptopSetup-v0.5.0-win-x64.exe
e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855 *other.exe
invalid-line
deadbeef  short.exe
";
        let map = parse_sha256sums(txt);
        assert_eq!(
            map.get("laptopsetup-v0.5.0-win-x64.exe").map(String::as_str),
            Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        );
        assert_eq!(
            map.get("other.exe").map(String::as_str),
            Some("e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855")
        );
        assert!(!map.contains_key("short.exe"));
    }

    #[test]
    fn test_verify_update_binary_checksum_sha256_and_sha1() {
        let mut pe = vec![0u8; 250_000];
        pe[0] = b'M';
        pe[1] = b'Z';
        let sha256 = UpdateChecksum::Sha256(sha256_hex(&pe));
        let bad256 = UpdateChecksum::Sha256("0".repeat(64));
        let sha1 = UpdateChecksum::GitBlobSha1(git_blob_sha1_hex(&pe));

        assert!(verify_update_binary_checksum(&pe, Some(&sha256)));
        assert!(!verify_update_binary_checksum(&pe, Some(&bad256)));
        assert!(verify_update_binary_checksum(&pe, Some(&sha1)));
        assert!(verify_update_binary_checksum(&pe, None));
    }

    #[test]
    fn test_build_update_candidates_prefers_github_releases_with_sha256() {
        let mut sha256s = HashMap::new();
        sha256s.insert("laptopsetup-v0.5.0-win-x64.exe".to_string(), "a".repeat(64));
        let mut sha1s = HashMap::new();
        sha1s.insert("laptop-setup.exe".to_string(), "b".repeat(40));

        let cands = build_update_candidates(Some("0.5.0"), "abc123", &sha256s, &sha1s);
        assert_eq!(
            cands[0].0,
            "https://github.com/tientran19a5/laptop-setup/releases/download/v0.5.0/LaptopSetup-v0.5.0-win-x64.exe"
        );
        assert_eq!(cands[0].1, Some(UpdateChecksum::Sha256("a".repeat(64))));
        assert!(cands.iter().any(|(u, c)| {
            u.ends_with("/abc123/release/laptop-setup.exe")
                && *c == Some(UpdateChecksum::GitBlobSha1("b".repeat(40)))
        }));
    }

    #[test]
    fn test_update_poll_interval_slows_when_hidden() {
        assert_eq!(update_poll_interval(true), Duration::from_secs(60));
        assert_eq!(update_poll_interval(false), Duration::from_secs(600));
        assert!(update_poll_interval(false) > update_poll_interval(true));
    }
}
