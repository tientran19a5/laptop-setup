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
        let fallback_sha = release_shas.get("laptop-setup.exe").cloned();
        let temp_str = temp_new.to_string_lossy().to_string();
        let mut downloaded = false;

        // Download using immutable commit SHA first (0s CDN cache lag, 0 API rate limit), then branch raw fallback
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

        let mut candidates: Vec<(String, Option<String>)> = Vec::new();
        for &slug in REPO_SLUGS {
            if let Some(ref rv) = remote_ver_opt {
                let asset_name = format!("LaptopSetup-v{}-win-x64.exe", rv);
                let sha = release_shas
                    .get(&asset_name.to_ascii_lowercase())
                    .cloned()
                    .or_else(|| fallback_sha.clone());
                candidates.push((
                    format!(
                        "https://raw.githubusercontent.com/{}/{}/release/{}",
                        slug, git_ref, asset_name
                    ),
                    sha,
                ));
            }
            candidates.push((
                format!(
                    "https://raw.githubusercontent.com/{}/{}/release/laptop-setup.exe",
                    slug, git_ref
                ),
                fallback_sha.clone(),
            ));
            candidates.push((
                format!(
                    "https://github.com/{}/raw/{}/release/laptop-setup.exe",
                    slug, git_ref
                ),
                fallback_sha.clone(),
            ));
        }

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
                Ok(o) if o.status.success() && verify_update_binary(&temp_new, expected_sha.as_deref()) => {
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
                    if o.status.success() && verify_update_binary(&temp_new, expected_sha.as_deref()) {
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
}
