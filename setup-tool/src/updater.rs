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

const REPO_SLUGS: &[&str] = &["tientran19a5/laptop-setup", "tientran19a5/laptop"];

static CHECK_IN_FLIGHT: AtomicBool = AtomicBool::new(false);
static WATCHER_STARTED: AtomicBool = AtomicBool::new(false);

struct CheckCache {
    last_checked_at: Option<Instant>,
    last_notified_version: Option<String>,
    detected_release_version: Option<String>,
}

fn cache() -> &'static Mutex<CheckCache> {
    static CACHE: OnceLock<Mutex<CheckCache>> = OnceLock::new();
    CACHE.get_or_init(|| {
        Mutex::new(CheckCache {
            last_checked_at: None,
            last_notified_version: None,
            detected_release_version: None,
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

pub fn parse_semver(v: &str) -> Option<(u32, u32, u32)> {
    let clean = v.trim().trim_start_matches(['v', 'V']);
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

/// Extracts a normalized semver string (without leading `v`) from a GitHub `/releases/latest` redirect `Location:` header.
pub fn parse_release_tag_from_headers(headers: &str) -> Option<String> {
    for line in headers.lines() {
        let trimmed = line.trim();
        let Some((name, value)) = trimmed.split_once(':') else {
            continue;
        };
        if !name.trim().eq_ignore_ascii_case("location") {
            continue;
        }
        let loc = value.trim();
        let Some((_, after_tag)) = loc.split_once("/releases/tag/") else {
            continue;
        };
        let tag = after_tag
            .split(['?', '#'])
            .next()
            .unwrap_or("")
            .trim_end_matches('/')
            .trim();
        let ver = tag.trim_start_matches(['v', 'V']);
        if !ver.is_empty() && parse_semver(ver).is_some() {
            return Some(ver.to_string());
        }
    }
    None
}

pub fn should_notify_update(last_notified: Option<&str>, remote_ver: &str, force: bool) -> bool {
    force || last_notified != Some(remote_ver)
}

pub fn is_downloaded_version_valid(
    downloaded_ver: Option<&str>,
    current_ver: &str,
    expected_ver: Option<&str>,
) -> bool {
    let Some(dl_sem) = downloaded_ver.and_then(parse_semver) else {
        return false;
    };
    let cur_sem = parse_semver(current_ver).unwrap_or((0, 0, 0));
    if dl_sem <= cur_sem {
        return false;
    }
    if let Some(exp_sem) = expected_ver.and_then(parse_semver) {
        if dl_sem < exp_sem {
            return false;
        }
    }
    true
}

fn fetch_headers_with_curl(url: &str) -> Option<String> {
    let out = Command::new("curl.exe")
        .args([
            "-sI",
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

fn url_head_ok_with_curl(url: &str) -> bool {
    let Ok(out) = Command::new("curl.exe")
        .args([
            "-sI",
            "-L",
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
    else {
        return false;
    };
    out.status.success()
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

/// Starts a lightweight background watcher that checks GitHub `/releases/latest` (zero API rate limit),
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

/// Triggers an asynchronous self-update check (`force = true` bypasses the notification cache & cooldown, used on Rescan).
pub fn check_self_update_async(bus: EventBus, force: bool) {
    std::thread::spawn(move || {
        check_self_update_internal(&bus, force);
    });
}

fn release_asset_name(version: &str) -> String {
    format!(
        "LaptopSetup-v{}-win-x64.exe",
        version.trim().trim_start_matches(['v', 'V'])
    )
}

struct PublishedRelease {
    version: String,
    sha256: String,
}

fn fetch_latest_published_release(min_exclusive_semver: (u32, u32, u32)) -> Option<PublishedRelease> {
    for &slug in REPO_SLUGS {
        let latest_url = format!("https://github.com/{}/releases/latest", slug);
        let Some(headers) = fetch_headers_with_curl(&latest_url) else {
            continue;
        };
        let Some(ver) = parse_release_tag_from_headers(&headers) else {
            continue;
        };
        let Some(r_sem) = parse_semver(&ver) else {
            continue;
        };
        if r_sem <= min_exclusive_semver {
            return None;
        }

        let sums_url = format!(
            "https://github.com/{}/releases/download/v{}/SHA256SUMS.txt",
            slug, ver
        );
        let Some(sums_txt) = fetch_text_with_curl(&sums_url) else {
            continue;
        };
        let sha_map = parse_sha256sums(&sums_txt);
        let asset_name = release_asset_name(&ver);
        let Some(sha256) = sha_map.get(&asset_name.to_ascii_lowercase()).cloned() else {
            continue;
        };

        let asset_url = format!(
            "https://github.com/{}/releases/download/v{}/{}",
            slug, ver, asset_name
        );
        if !url_head_ok_with_curl(&asset_url) {
            continue;
        }

        return Some(PublishedRelease {
            version: ver,
            sha256,
        });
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

    let local_sem = parse_semver(APP_VERSION).unwrap_or((0, 0, 0));
    let Some(rel) = fetch_latest_published_release(local_sem) else {
        return;
    };

    let notify = {
        let Ok(mut guard) = cache().lock() else {
            return;
        };
        guard.detected_release_version = Some(rel.version.clone());
        let should = should_notify_update(
            guard.last_notified_version.as_deref(),
            &rel.version,
            force,
        );
        if should {
            guard.last_notified_version = Some(rel.version.clone());
        }
        should
    };

    if notify {
        bus.push(WorkerEvent::Log(crate::tr!(
            "✨ Phát hiện bản cập nhật Laptop Setup mới trên GitHub: v{} (hiện tại: v{})",
            "✨ A new Laptop Setup version is available on GitHub: v{} (current: v{})",
            rel.version,
            APP_VERSION
        )));
        bus.push(WorkerEvent::SelfUpdateAvailable {
            remote_version: format!("v{}", rel.version),
        });
    }
}

fn fetch_release_sha256sums(version: &str) -> HashMap<String, String> {
    let tag = version.trim().trim_start_matches(['v', 'V']);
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
    release_sha256s: &HashMap<String, String>,
) -> Vec<(String, UpdateChecksum)> {
    let Some(rv) = remote_ver
        .map(|v| v.trim().trim_start_matches(['v', 'V']))
        .filter(|v| !v.is_empty())
    else {
        return Vec::new();
    };
    let asset_name = release_asset_name(rv);
    let Some(sha256) = release_sha256s
        .get(&asset_name.to_ascii_lowercase())
        .cloned()
    else {
        return Vec::new();
    };

    REPO_SLUGS
        .iter()
        .map(|&slug| {
            (
                format!(
                    "https://github.com/{}/releases/download/v{}/{}",
                    slug, rv, asset_name
                ),
                UpdateChecksum::Sha256(sha256.clone()),
            )
        })
        .collect()
}

pub fn verify_update_binary_checksum(bytes: &[u8], expected: Option<&UpdateChecksum>) -> bool {
    if bytes.len() <= 200_000 || !bytes.starts_with(b"MZ") {
        return false;
    }
    match expected {
        Some(UpdateChecksum::Sha256(h)) => sha256_hex(bytes).eq_ignore_ascii_case(h),
        None => true,
    }
}

fn verify_update_binary(path: &Path, expected: Option<&UpdateChecksum>) -> bool {
    let Ok(bytes) = fs::read(path) else {
        return false;
    };
    verify_update_binary_checksum(&bytes, expected)
}

fn verify_downloaded_update(
    path: &Path,
    expected: &UpdateChecksum,
    current_ver: &str,
    expected_ver: &str,
) -> bool {
    if !verify_update_binary(path, Some(expected)) {
        return false;
    }
    let pe_ver = crate::win32::read_exe_file_version(path);
    is_downloaded_version_valid(pe_ver.as_deref(), current_ver, Some(expected_ver))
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

        let local_sem = parse_semver(APP_VERSION).unwrap_or((0, 0, 0));
        let mut target_opt = fetch_latest_published_release(local_sem).map(|rel| {
            let mut map = HashMap::new();
            map.insert(release_asset_name(&rel.version).to_ascii_lowercase(), rel.sha256);
            (rel.version, map)
        });

        if target_opt.is_none() {
            let cached_ver = cache()
                .lock()
                .ok()
                .and_then(|g| g.detected_release_version.clone());
            if let Some(ver) = cached_ver {
                if parse_semver(&ver).is_some_and(|s| s > local_sem) {
                    let sha_map = fetch_release_sha256sums(&ver);
                    if sha_map.contains_key(&release_asset_name(&ver).to_ascii_lowercase()) {
                        target_opt = Some((ver, sha_map));
                    }
                }
            }
        }

        let Some((target_ver, release_sha256s)) = target_opt else {
            let msg = crate::tr!(
                "Bản cập nhật chưa sẵn sàng trên GitHub Releases, vui lòng thử lại sau ít phút.",
                "The update is not ready on GitHub Releases yet. Please try again in a few minutes."
            );
            bus.push(WorkerEvent::Log(format!("✖ {}", msg)));
            bus.push(WorkerEvent::SelfUpdateFailed(msg));
            return;
        };

        let candidates = build_update_candidates(Some(&target_ver), &release_sha256s);
        let temp_str = temp_new.to_string_lossy().to_string();
        let mut downloaded = false;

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
                Ok(o)
                    if o.status.success()
                        && verify_downloaded_update(
                            &temp_new,
                            expected_sha,
                            APP_VERSION,
                            &target_ver,
                        ) =>
                {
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
                    if o.status.success()
                        && verify_downloaded_update(
                            &temp_new,
                            expected_sha,
                            APP_VERSION,
                            &target_ver,
                        )
                    {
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
    fn test_parse_semver() {
        assert!(parse_semver("0.3.4") > parse_semver("0.3.3"));
        assert_eq!(parse_semver("v1.2.3"), Some((1, 2, 3)));
        assert_eq!(parse_semver("V0.5.4"), Some((0, 5, 4)));
        assert_eq!(parse_semver("not-a-ver"), None);
    }

    #[test]
    fn test_parse_release_tag_from_headers() {
        let http1 = "HTTP/1.1 302 Found\r\nLocation: https://github.com/tientran19a5/laptop-setup/releases/tag/v0.5.4\r\n";
        assert_eq!(parse_release_tag_from_headers(http1), Some("0.5.4".to_string()));

        let http2 = "HTTP/2 302\nlocation: https://github.com/tientran19a5/laptop-setup/releases/tag/V1.2.3/?foo=bar#baz\n";
        assert_eq!(parse_release_tag_from_headers(http2), Some("1.2.3".to_string()));

        let no_release = "HTTP/1.1 302 Found\r\nLocation: https://github.com/tientran19a5/laptop-setup/releases\r\n";
        assert_eq!(parse_release_tag_from_headers(no_release), None);

        let non_semver = "HTTP/1.1 302 Found\r\nLocation: https://github.com/tientran19a5/laptop-setup/releases/tag/nightly\r\n";
        assert_eq!(parse_release_tag_from_headers(non_semver), None);
    }

    #[test]
    fn test_should_notify_update_deduplicates_unless_forced_or_newer() {
        assert!(should_notify_update(None, "0.5.4", false));
        assert!(!should_notify_update(Some("0.5.4"), "0.5.4", false));
        assert!(should_notify_update(Some("0.5.4"), "0.5.4", true));
        assert!(should_notify_update(Some("0.5.4"), "0.5.5", false));
    }

    #[test]
    fn test_is_downloaded_version_valid() {
        assert!(!is_downloaded_version_valid(None, "0.5.3", Some("0.5.4")));
        assert!(!is_downloaded_version_valid(Some("0.5.3"), "0.5.3", Some("0.5.4")));
        assert!(!is_downloaded_version_valid(Some("0.5.2"), "0.5.3", Some("0.5.4")));
        assert!(!is_downloaded_version_valid(Some("0.5.4"), "0.5.3", Some("0.5.5")));
        assert!(is_downloaded_version_valid(Some("0.5.4"), "0.5.3", Some("0.5.4")));
        assert!(is_downloaded_version_valid(Some("0.5.5"), "0.5.3", Some("0.5.4")));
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
    fn test_verify_update_binary_checksum_sha256() {
        let mut pe = vec![0u8; 250_000];
        pe[0] = b'M';
        pe[1] = b'Z';
        let sha256 = UpdateChecksum::Sha256(sha256_hex(&pe));
        let bad256 = UpdateChecksum::Sha256("0".repeat(64));

        assert!(verify_update_binary_checksum(&pe, Some(&sha256)));
        assert!(!verify_update_binary_checksum(&pe, Some(&bad256)));
        assert!(verify_update_binary_checksum(&pe, None));

        let mut html = vec![b'<'; 250_000];
        html[..15].copy_from_slice(b"<!DOCTYPE html>");
        assert!(!verify_update_binary_checksum(&html, None));

        let tiny = b"MZ".to_vec();
        assert!(!verify_update_binary_checksum(&tiny, None));
    }

    #[test]
    fn test_build_update_candidates_requires_release_sha256_and_no_legacy_fallback() {
        let mut sha256s = HashMap::new();
        sha256s.insert("laptopsetup-v0.5.0-win-x64.exe".to_string(), "a".repeat(64));

        let cands = build_update_candidates(Some("0.5.0"), &sha256s);
        assert_eq!(cands.len(), REPO_SLUGS.len());
        assert_eq!(
            cands[0].0,
            "https://github.com/tientran19a5/laptop-setup/releases/download/v0.5.0/LaptopSetup-v0.5.0-win-x64.exe"
        );
        assert_eq!(cands[0].1, UpdateChecksum::Sha256("a".repeat(64)));
        assert!(cands
            .iter()
            .all(|(u, _)| !u.contains("release/laptop-setup.exe")));

        assert!(build_update_candidates(Some("0.5.0"), &HashMap::new()).is_empty());
        assert!(build_update_candidates(None, &sha256s).is_empty());
    }

    #[test]
    fn test_update_poll_interval_slows_when_hidden() {
        assert_eq!(update_poll_interval(true), Duration::from_secs(60));
        assert_eq!(update_poll_interval(false), Duration::from_secs(600));
        assert!(update_poll_interval(false) > update_poll_interval(true));
    }
}
