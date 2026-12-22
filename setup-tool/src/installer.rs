use crate::catalog::{AppSpec, InstallerKind, APPS};
use crate::detector::{
    check_winget_version, detect_app, detect_app_with_ctx, is_corepack_pnpm_shim,
    is_fnm_managed_node_path, DetectionStatus, ScanContext, CREATE_NO_WINDOW,
};
use serde::Deserialize;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read};
use std::os::windows::process::{CommandExt, ExitStatusExt};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GitIdentity {
    pub user_name: Option<String>,
    pub user_email: Option<String>,
}

#[derive(Debug, Clone, Copy)]
pub enum GitConfigScope<'a> {
    Global,
    #[allow(dead_code)]
    File(&'a Path),
}

#[derive(Debug, Clone)]
pub enum WorkerEvent {
    WingetStatus(Option<String>),
    StatusUpdated {
        app_id: String,
        status: DetectionStatus,
    },
    SilentScanCompleted(Vec<(&'static str, DetectionStatus)>),
    CustomDirReset {
        app_id: String,
        dir: String,
    },
    GitIdentityLoaded(GitIdentity),
    GitConfigSaveFinished(Result<GitIdentity, String>),
    TerminalSetupLoaded(crate::terminal_setup::TerminalSetupStatus),
    TerminalSetupSaveFinished(Result<crate::terminal_setup::TerminalSetupStatus, String>),
    Log(String),
    InstallFinished {
        app_id: String,
        status: DetectionStatus,
    },
    UninstallFinished {
        app_id: String,
        status: DetectionStatus,
        error: Option<String>,
    },
    SelfUpdateAvailable {
        remote_version: String,
    },
    SelfUpdateFailed(String),
    SelfUpdateRelaunching,
    WizardProgress {
        step: String,
        percent: u8,
    },
    WizardFinished(Result<(), String>),
    WizardUninstalled(Result<(), String>),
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

fn spawn_os_worker<F>(worker: F)
where
    F: FnOnce() + Send + 'static,
{
    if !cfg!(test) {
        let _ = std::thread::spawn(worker);
    }
}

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

/// Builds the `winget install` argument list for the given `AppSpec` and optional custom directory.
pub fn build_winget_install_args(spec: &AppSpec, dir_hint: Option<&str>) -> Vec<String> {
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
        InstallerKind::InnoSetup { merge_tasks } => {
            let (_, winget_override) = build_inno_args(dir_hint, merge_tasks);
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

#[derive(Deserialize)]
struct GhRelease {
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Deserialize)]
struct GhAsset {
    browser_download_url: String,
}

/// Builds NSIS silent arguments (`/S` + trailing unquoted `/D=<dir>`).
pub fn build_nsis_args(custom_dir: Option<&str>) -> (String, Option<String>) {
    if let Some(dir) = custom_dir.map(str::trim).filter(|d| !d.is_empty()) {
        let d_arg = format!("/D={}", dir);
        (format!("/S {}", d_arg), Some(d_arg))
    } else {
        ("/S".to_string(), None)
    }
}

/// Extracts a matching `"browser_download_url": ".../<prefix>...<suffix>"` from GitHub Release JSON.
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

fn resolve_github_latest_url(api_url: &str, prefix: &str, suffix: &str) -> Option<String> {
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

pub type HintMap = Arc<Mutex<HashMap<&'static str, String>>>;

static MANUAL_OR_INSTALL_BUSY: AtomicUsize = AtomicUsize::new(0);
static SILENT_SCAN_IN_FLIGHT: AtomicBool = AtomicBool::new(false);
static APP_WATCHER_STARTED: AtomicBool = AtomicBool::new(false);
static WINGET_INSTALL_IN_FLIGHT: AtomicBool = AtomicBool::new(false);

struct BusyGuard;

impl BusyGuard {
    fn new() -> Self {
        MANUAL_OR_INSTALL_BUSY.fetch_add(1, Ordering::SeqCst);
        Self
    }
}

impl Drop for BusyGuard {
    fn drop(&mut self) {
        MANUAL_OR_INSTALL_BUSY.fetch_sub(1, Ordering::SeqCst);
    }
}

struct InFlightResetGuard;

impl Drop for InFlightResetGuard {
    fn drop(&mut self) {
        SILENT_SCAN_IN_FLIGHT.store(false, Ordering::SeqCst);
    }
}

pub fn trigger_silent_scan_async(hints: HintMap, bus: EventBus) {
    if MANUAL_OR_INSTALL_BUSY.load(Ordering::SeqCst) > 0 {
        return;
    }
    if SILENT_SCAN_IN_FLIGHT
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return;
    }

    std::thread::spawn(move || {
        let _reset = InFlightResetGuard;
        if MANUAL_OR_INSTALL_BUSY.load(Ordering::SeqCst) > 0 {
            return;
        }
        let hint_snapshot: HashMap<&'static str, String> = hints
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();

        let ctx = ScanContext::capture();
        let mut results = Vec::with_capacity(APPS.len());
        for spec in APPS {
            if MANUAL_OR_INSTALL_BUSY.load(Ordering::SeqCst) > 0 {
                return;
            }
            let hint = hint_snapshot
                .get(spec.id)
                .map(|s| s.trim())
                .filter(|s| !s.is_empty());
            let status = detect_app_with_ctx(spec, hint, &ctx);
            results.push((spec.id, status));
        }

        if MANUAL_OR_INSTALL_BUSY.load(Ordering::SeqCst) == 0 {
            bus.push(WorkerEvent::SilentScanCompleted(results));
        }
    });
}

pub fn start_background_app_watcher(hints: HintMap, bus: EventBus) {
    if APP_WATCHER_STARTED
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return;
    }

    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_millis(2000));
        trigger_silent_scan_async(Arc::clone(&hints), bus.clone());
    });
}

pub fn scan_all_async(targets: Vec<(&'static AppSpec, String)>, bus: EventBus) {
    std::thread::spawn(move || {
        let _busy = BusyGuard::new();
        let ctx = ScanContext::capture();
        for (spec, custom_dir) in targets {
            let hint = if custom_dir.trim().is_empty() {
                None
            } else {
                Some(custom_dir.as_str())
            };
            let status = detect_app_with_ctx(spec, hint, &ctx);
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
                status: status.clone(),
            });
            if spec.id == "git" {
                match &status {
                    DetectionStatus::Installed { exe_path, .. } => {
                        let identity = read_git_identity(Path::new(exe_path), GitConfigScope::Global);
                        bus.push(WorkerEvent::GitIdentityLoaded(identity));
                    }
                    DetectionStatus::NotInstalled => {
                        bus.push(WorkerEvent::GitIdentityLoaded(GitIdentity::default()));
                    }
                    _ => {}
                }
            }
        }

        let term_status = crate::terminal_setup::detect_terminal_setup(None);
        bus.push(WorkerEvent::TerminalSetupLoaded(term_status));

        let winget = check_winget_version();
        bus.push(WorkerEvent::WingetStatus(winget));
    });
}

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn create(prefix: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("{}-{}", prefix, std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::create_dir_all(&dir);
        dir
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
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

pub fn validate_git_identity(
    raw_name: &str,
    raw_email: &str,
    require_any: bool,
) -> Result<(Option<String>, Option<String>), String> {
    let name = raw_name.trim();
    let email = raw_email.trim();

    if name.chars().any(|c| c.is_control()) {
        return Err(crate::tr!(
            "Tên Git (user.name) chứa ký tự điều khiển không hợp lệ.",
            "Git user.name contains invalid control characters."
        ));
    }
    if email.chars().any(|c| c.is_control()) {
        return Err(crate::tr!(
            "Email Git (user.email) chứa ký tự điều khiển không hợp lệ.",
            "Git user.email contains invalid control characters."
        ));
    }

    if !email.is_empty() {
        let valid_email = !email.contains(char::is_whitespace)
            && email.split('@').count() == 2
            && email
                .split_once('@')
                .map(|(local, domain)| {
                    !local.is_empty()
                        && !domain.is_empty()
                        && domain.contains('.')
                        && !domain.starts_with('.')
                        && !domain.ends_with('.')
                })
                .unwrap_or(false);
        if !valid_email {
            return Err(crate::tr!(
                "Email Git không đúng định dạng (ví dụ: ten@example.com).",
                "Git email is invalid (for example: name@example.com)."
            ));
        }
    }

    let name_opt = if name.is_empty() {
        None
    } else {
        Some(name.to_string())
    };
    let email_opt = if email.is_empty() {
        None
    } else {
        Some(email.to_string())
    };

    if require_any && name_opt.is_none() && email_opt.is_none() {
        return Err(crate::tr!(
            "Vui lòng nhập ít nhất user.name hoặc user.email để lưu.",
            "Please enter at least user.name or user.email to save."
        ));
    }

    Ok((name_opt, email_opt))
}

fn push_scope_args<'a>(args: &mut Vec<&'a str>, scope: GitConfigScope<'a>) {
    match scope {
        GitConfigScope::Global => args.push("--global"),
        GitConfigScope::File(p) => {
            args.push("--file");
            args.push(p.to_str().unwrap_or(""));
        }
    }
}

fn read_git_config_key(git_exe: &Path, scope: GitConfigScope<'_>, key: &str) -> Option<String> {
    let mut args = vec!["config"];
    push_scope_args(&mut args, scope);
    args.extend(["--get", "--", key]);

    let out = Command::new(git_exe)
        .args(&args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let val = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if val.is_empty() {
        None
    } else {
        Some(val)
    }
}

pub fn read_git_identity(git_exe: &Path, scope: GitConfigScope<'_>) -> GitIdentity {
    GitIdentity {
        user_name: read_git_config_key(git_exe, scope, "user.name"),
        user_email: read_git_config_key(git_exe, scope, "user.email"),
    }
}

fn write_git_config_key(
    git_exe: &Path,
    scope: GitConfigScope<'_>,
    key: &str,
    val: &str,
) -> Result<(), String> {
    let mut args = vec!["config"];
    push_scope_args(&mut args, scope);
    args.extend(["--replace-all", "--", key, val]);

    let out = Command::new(git_exe)
        .args(&args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| {
            crate::tr!(
                "Không chạy được git.exe: {}",
                "Could not execute git.exe: {}",
                e
            )
        })?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            crate::tr!(
                "git config thất bại (mã {:?})",
                "git config failed (code {:?})",
                out.status.code()
            )
        } else {
            stderr
        });
    }
    Ok(())
}

pub fn apply_git_identity(
    git_exe: &Path,
    name: Option<&str>,
    email: Option<&str>,
    scope: GitConfigScope<'_>,
) -> Result<GitIdentity, String> {
    if let Some(n) = name {
        write_git_config_key(git_exe, scope, "user.name", n)?;
    }
    if let Some(e) = email {
        write_git_config_key(git_exe, scope, "user.email", e)?;
    }
    Ok(read_git_identity(git_exe, scope))
}

pub fn query_git_identity_async(git_exe: PathBuf, bus: EventBus) {
    std::thread::spawn(move || {
        let identity = read_git_identity(&git_exe, GitConfigScope::Global);
        bus.push(WorkerEvent::GitIdentityLoaded(identity));
    });
}

pub fn save_git_identity_async(
    git_exe: PathBuf,
    name: Option<String>,
    email: Option<String>,
    bus: EventBus,
) {
    std::thread::spawn(move || {
        match apply_git_identity(
            &git_exe,
            name.as_deref(),
            email.as_deref(),
            GitConfigScope::Global,
        ) {
            Ok(updated) => {
                bus.push(WorkerEvent::Log(crate::tr!(
                    "✔ [Git] Đã lưu cấu hình toàn cục: user.name=\"{}\", user.email=\"{}\"",
                    "✔ [Git] Saved global identity: user.name=\"{}\", user.email=\"{}\"",
                    updated.user_name.as_deref().unwrap_or("—"),
                    updated.user_email.as_deref().unwrap_or("—")
                )));
                bus.push(WorkerEvent::GitConfigSaveFinished(Ok(updated)));
            }
            Err(err) => {
                bus.push(WorkerEvent::Log(format!("✖ [Git] {}", err)));
                bus.push(WorkerEvent::GitConfigSaveFinished(Err(err)));
            }
        }
    });
}

fn finalize_git_post_install(
    spec: &AppSpec,
    verified: &DetectionStatus,
    git_cfg: &Option<(Option<String>, Option<String>)>,
    bus: &EventBus,
) {
    if spec.id != "git" {
        return;
    }
    let DetectionStatus::Installed { ref exe_path, .. } = verified else {
        return;
    };
    let git_exe = Path::new(exe_path);
    if let Some((name_opt, email_opt)) = git_cfg {
        if name_opt.is_some() || email_opt.is_some() {
            match apply_git_identity(
                git_exe,
                name_opt.as_deref(),
                email_opt.as_deref(),
                GitConfigScope::Global,
            ) {
                Ok(updated) => {
                    bus.push(WorkerEvent::Log(crate::tr!(
                        "✔ [Git] Đã cấu hình toàn cục: user.name=\"{}\", user.email=\"{}\"",
                        "✔ [Git] Global identity configured: user.name=\"{}\", user.email=\"{}\"",
                        updated.user_name.as_deref().unwrap_or("—"),
                        updated.user_email.as_deref().unwrap_or("—")
                    )));
                    bus.push(WorkerEvent::GitConfigSaveFinished(Ok(updated)));
                }
                Err(err) => {
                    bus.push(WorkerEvent::Log(crate::tr!(
                        "⚠ [Git] Đã cài Git nhưng chưa lưu được git config: {}",
                        "⚠ [Git] Git installed, but failed to save git config: {}",
                        err
                    )));
                    bus.push(WorkerEvent::GitIdentityLoaded(read_git_identity(
                        git_exe,
                        GitConfigScope::Global,
                    )));
                }
            }
            return;
        }
    }
    bus.push(WorkerEvent::GitIdentityLoaded(read_git_identity(
        git_exe,
        GitConfigScope::Global,
    )));
}

fn finalize_fnm_post_install(spec: &AppSpec, verified: &DetectionStatus, bus: &EventBus) {
    if spec.id != "fnm" || !verified.is_installed() {
        return;
    }

    match crate::terminal_setup::ensure_pwsh_fnm_profile(
        &crate::terminal_setup::resolve_pwsh_profile_path(),
    ) {
        Ok(true) => bus.push(WorkerEvent::Log(crate::tr!(
            "✔ Đã bật fnm trong PowerShell profile; mở lại PowerShell để sử dụng.",
            "✔ Enabled fnm in the PowerShell profile; restart PowerShell to use it."
        ))),
        Ok(false) => bus.push(WorkerEvent::Log(crate::tr!(
            "ℹ PowerShell profile đã cấu hình fnm.",
            "ℹ The PowerShell profile already configures fnm."
        ))),
        Err(err) => bus.push(WorkerEvent::Log(crate::tr!(
            "⚠ Đã cài fnm nhưng chưa cấu hình được PowerShell profile: {}",
            "⚠ fnm installed, but the PowerShell profile could not be configured: {}",
            err
        ))),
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

fn normalize_fnm_node_version(raw_version: Option<&str>) -> Result<String, String> {
    let version = raw_version.unwrap_or("26").trim();
    if version.is_empty()
        || version.starts_with('-')
        || !version
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '/' | '_'))
    {
        return Err(crate::tr!(
            "Phiên bản Node.js không hợp lệ. Hãy nhập ví dụ 26 hoặc v26.15.1.",
            "Invalid Node.js version. Enter a value such as 26 or v26.15.1."
        ));
    }
    Ok(version.to_string())
}

fn fnm_install_args(version: &str) -> [String; 3] {
    ["install".into(), "--use".into(), version.to_string()]
}

fn fnm_environment_from_json(
    output: &[u8],
    inherited_path: Option<&OsStr>,
) -> Result<HashMap<String, String>, String> {
    let mut env: HashMap<String, String> = serde_json::from_slice(output)
        .map_err(|error| format!("Could not read fnm environment: {}", error))?;
    let multishell_path = env
        .get("FNM_MULTISHELL_PATH")
        .filter(|path| !path.trim().is_empty())
        .ok_or_else(|| "fnm env did not return FNM_MULTISHELL_PATH".to_string())?;

    let mut path_dirs = vec![PathBuf::from(multishell_path)];
    if let Some(inherited_path) = inherited_path {
        path_dirs.extend(std::env::split_paths(inherited_path));
    }
    let path = std::env::join_paths(path_dirs)
        .map_err(|error| format!("Could not prepare fnm PATH: {}", error))?;
    env.insert("PATH".into(), path.to_string_lossy().into_owned());
    Ok(env)
}

fn fnm_child_environment(fnm_exe: &Path) -> Result<HashMap<String, String>, String> {
    let output = Command::new(fnm_exe)
        .args(["env", "--json"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|error| format!("Could not run fnm env --json: {}", error))?;
    if !output.status.success() {
        return Err(command_error("fnm env --json", output));
    }
    fnm_environment_from_json(&output.stdout, std::env::var_os("PATH").as_deref())
}

fn fnm_message_is_windows_access_denied(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("os error 5") || lower.contains("access is denied")
}

fn fnm_output_is_windows_access_denied(output: &std::process::Output) -> bool {
    let message = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    fnm_message_is_windows_access_denied(&message)
}

fn run_fnm_install_with_retry(
    fnm_exe: &Path,
    fnm_env: &HashMap<String, String>,
    version: &str,
    spec: &AppSpec,
    bus: &EventBus,
) -> Result<std::process::Output, String> {
    let mut retried_file_lock = false;
    loop {
        let output = Command::new(fnm_exe)
            .args(fnm_install_args(version))
            .envs(fnm_env.iter())
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|error| format!("Could not run fnm: {}", error))?;

        if output.status.success()
            || retried_file_lock
            || !fnm_output_is_windows_access_denied(&output)
        {
            return Ok(output);
        }

        retried_file_lock = true;
        bus.push(WorkerEvent::Log(crate::tr!(
            "⚠ Windows đang giữ tệp Node vừa tải. Chờ 5 giây rồi thử lại fnm một lần.",
            "⚠ Windows is holding a newly downloaded Node file. Waiting 5 seconds, then retrying fnm once."
        )));
        bus.push(WorkerEvent::StatusUpdated {
            app_id: spec.id.to_string(),
            status: DetectionStatus::Installing {
                step: crate::tr!(
                    "Đang chờ Windows nhả tệp Node rồi thử lại...",
                    "Waiting for Windows to release the Node file before retrying..."
                ),
                percent: Some(92),
            },
        });
        std::thread::sleep(Duration::from_secs(5));
    }
}

fn install_node_with_fnm(spec: &'static AppSpec, raw_version: Option<&str>, bus: &EventBus) {
    let version = match normalize_fnm_node_version(raw_version) {
        Ok(version) => version,
        Err(error) => {
            bus.push(WorkerEvent::Log(format!("✖ [{}] {}", spec.name, error)));
            bus.push(WorkerEvent::InstallFinished {
                app_id: spec.id.to_string(),
                status: DetectionStatus::Failed(error),
            });
            return;
        }
    };
    let Some(fnm_exe) = fnm_executable_path() else {
        let error = crate::tr!(
            "Cần cài fnm trước khi cài Node.js. Hãy cài fnm trong danh sách rồi thử lại.",
            "fnm is required to install Node.js. Install fnm from the app list, then try again."
        );
        bus.push(WorkerEvent::Log(format!("✖ [{}] {}", spec.name, error)));
        bus.push(WorkerEvent::InstallFinished {
            app_id: spec.id.to_string(),
            status: DetectionStatus::Failed(error),
        });
        return;
    };
    let fnm_env = match fnm_child_environment(&fnm_exe) {
        Ok(env) => env,
        Err(error) => {
            let error = crate::tr!(
                "Không khởi tạo được môi trường fnm: {}",
                "Could not initialize fnm environment: {}",
                error
            );
            bus.push(WorkerEvent::Log(format!("✖ [{}] {}", spec.name, error)));
            bus.push(WorkerEvent::InstallFinished {
                app_id: spec.id.to_string(),
                status: DetectionStatus::Failed(error),
            });
            return;
        }
    };

    bus.push(WorkerEvent::StatusUpdated {
        app_id: spec.id.to_string(),
        status: DetectionStatus::Installing {
            step: crate::tr!(
                "Đang cài Node.js {} bằng fnm...",
                "Installing Node.js {} through fnm...",
                version
            ),
            percent: Some(2),
        },
    });
    bus.push(WorkerEvent::Log(crate::tr!(
        "▶ Đang chạy fnm install --use {}...",
        "▶ Running fnm install --use {}...",
        version
    )));

    let output = match run_fnm_install_with_retry(&fnm_exe, &fnm_env, &version, spec, bus) {
        Ok(output) => output,
        Err(error) => {
            let error = crate::tr!(
                "Không chạy được fnm: {}",
                "Could not run fnm: {}",
                error
            );
            bus.push(WorkerEvent::Log(format!("✖ [{}] {}", spec.name, error)));
            bus.push(WorkerEvent::InstallFinished {
                app_id: spec.id.to_string(),
                status: DetectionStatus::Failed(error),
            });
            return;
        }
    };

    if !output.status.success() {
        let is_access_denied = fnm_output_is_windows_access_denied(&output);
        let error = command_error("fnm install", output);
        let error = if is_access_denied {
            crate::tr!(
                "Windows đã từ chối chuyển tệp Node vào thư mục fnm. Trình quét bảo mật có thể đang giữ tệp; hãy chờ rồi thử lại. Chi tiết: {}",
                "Windows denied moving the Node files into fnm's folder. A security scanner may be holding a file; wait and retry. Details: {}",
                error
            )
        } else {
            error
        };
        bus.push(WorkerEvent::Log(format!("✖ [{}] {}", spec.name, error)));
        bus.push(WorkerEvent::InstallFinished {
            app_id: spec.id.to_string(),
            status: DetectionStatus::Failed(error),
        });
        return;
    }

    let verified = detect_app(spec, None);
    if verified.is_installed() {
        let version = match &verified {
            DetectionStatus::Installed { version, .. } => version.as_str(),
            _ => "unknown",
        };
        bus.push(WorkerEvent::Log(crate::tr!(
            "✔ Node.js v{} đã được cài và đăng ký trong fnm.",
            "✔ Node.js v{} was installed and registered with fnm.",
            version
        )));
        bus.push(WorkerEvent::InstallFinished {
            app_id: spec.id.to_string(),
            status: verified,
        });
    } else {
        let error = crate::tr!(
            "fnm cài xong nhưng chưa tìm thấy phiên bản Node.js trong thư mục quản lý của fnm.",
            "fnm finished, but no Node.js version was found in fnm's managed versions."
        );
        bus.push(WorkerEvent::Log(format!("✖ [{}] {}", spec.name, error)));
        bus.push(WorkerEvent::InstallFinished {
            app_id: spec.id.to_string(),
            status: DetectionStatus::Failed(error),
        });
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
                crate::win32::ElevatedRunError::Failed(message) => {
                    std::io::Error::new(std::io::ErrorKind::Other, message)
                }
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

pub fn install_app_async(
    spec: &'static AppSpec,
    custom_dir_raw: String,
    default_dir: String,
    user_customized_dir: bool,
    git_cfg: Option<(Option<String>, Option<String>)>,
    terminal_dir_cfg: Option<(String, String, String)>,
    node_version: Option<String>,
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
        if let Some(dir) = dir_hint {
            let _ = fs::create_dir_all(dir);
        }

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

            let wg_args = build_winget_install_args(spec, dir_hint);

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
                if is_winget_ok_code(exit_code) && verified.is_installed() {
                    bus.push(WorkerEvent::Log(crate::tr!(
                        "✔ Cài đặt hoàn tất {} qua Winget!",
                        "✔ {} installed via Winget!",
                        spec.name
                    )));
                    finalize_git_post_install(spec, &verified, &git_cfg, &bus);
                    finalize_fnm_post_install(spec, &verified, &bus);
                    finalize_terminal_post_install(spec, &verified, &terminal_dir_cfg, &bus);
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

        let run_res = match spec.installer_kind {
            InstallerKind::InnoSetup { merge_tasks } => {
                let (direct_args, _) = build_inno_args(dir_hint, merge_tasks);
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
                if is_installer_ok_code(exit_code) && verified.is_installed() {
                    bus.push(WorkerEvent::Log(crate::tr!(
                        "✔ Đã cài đặt thành công {}!",
                        "✔ {} installed successfully!",
                        spec.name
                    )));
                    finalize_git_post_install(spec, &verified, &git_cfg, &bus);
                    finalize_fnm_post_install(spec, &verified, &bus);
                    finalize_terminal_post_install(spec, &verified, &terminal_dir_cfg, &bus);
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

fn command_error(tool: &str, output: std::process::Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let details = if !stderr.is_empty() { stderr } else { stdout };
    if details.is_empty() {
        format!("{} exited with code {:?}", tool, output.status.code())
    } else {
        format!("{}: {}", tool, details)
    }
}

fn fnm_executable_path() -> Option<PathBuf> {
    APPS
        .iter()
        .find(|spec| spec.id == "fnm")
        .and_then(|spec| match detect_app(spec, None) {
            DetectionStatus::Installed { exe_path, .. } if Path::new(&exe_path).is_file() => {
                Some(PathBuf::from(exe_path))
            }
            _ => None,
        })
}

fn uninstall_fnm_node_version(version: &str) -> Result<(), String> {
    let fnm_exe = fnm_executable_path().unwrap_or_else(|| PathBuf::from("fnm.exe"));
    let output = Command::new(fnm_exe)
        .args(["uninstall", version])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|err| format!("Could not run fnm: {}", err))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(command_error("fnm uninstall", output))
    }
}

fn corepack_pnpm_dirs(exe_path: &Path) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(dir) = exe_path.parent() {
        candidates.push(dir.to_path_buf());
        if let Ok(node_path) = std::fs::canonicalize(dir.join("node.exe")) {
            if let Some(node_dir) = node_path.parent() {
                candidates.push(node_dir.to_path_buf());
            }
        }
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        let alias_dir = PathBuf::from(appdata).join("fnm").join("aliases").join("default");
        candidates.push(alias_dir.clone());
        if let Ok(node_path) = std::fs::canonicalize(alias_dir.join("node.exe")) {
            if let Some(node_dir) = node_path.parent() {
                candidates.push(node_dir.to_path_buf());
            }
        }
    }

    let mut unique = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for dir in candidates {
        let key = dir.to_string_lossy().to_ascii_lowercase();
        if seen.insert(key)
            && (is_corepack_pnpm_shim(&dir.join("pnpm.cmd"))
                || is_corepack_pnpm_shim(&dir.join("pnpm.ps1")))
            && dir.join("corepack.cmd").is_file()
        {
            unique.push(dir);
        }
    }
    unique
}

fn uninstall_corepack_pnpm(exe_path: &Path) -> Result<(), String> {
    let dirs = corepack_pnpm_dirs(exe_path);
    if dirs.is_empty() {
        return Err("Could not find a Corepack install directory for the pnpm shim".into());
    }
    for dir in dirs {
        let corepack_cmd = dir.join("corepack.cmd");
        let output = Command::new("cmd.exe")
            .arg("/C")
            .arg(&corepack_cmd)
            .arg("disable")
            .arg("--install-directory")
            .arg(&dir)
            .arg("pnpm")
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|err| format!("Could not run Corepack: {}", err))?;
        if !output.status.success() {
            return Err(command_error("corepack disable pnpm", output));
        }
    }
    Ok(())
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
    fn test_fnm_windows_access_denied_retry_matcher() {
        assert!(fnm_message_is_windows_access_denied(
            "Can't download the requested binary: Access is denied. (os error 5)"
        ));
        assert!(fnm_message_is_windows_access_denied(
            "拒绝访问 (os error 5)"
        ));
        assert!(!fnm_message_is_windows_access_denied(
            "error sending request for url"
        ));
    }

    #[test]
    fn test_fnm_environment_json_sets_multishell_path_before_inherited_path() {
        let fnm_env = fnm_environment_from_json(
            br#"{"FNM_DIR":"C:\\Users\\test\\AppData\\Roaming\\fnm","FNM_MULTISHELL_PATH":"C:\\Users\\test\\AppData\\Local\\fnm_multishells\\123"}"#,
            Some(OsStr::new(r"C:\Windows;C:\Tools")),
        )
        .unwrap();

        assert_eq!(
            fnm_env.get("FNM_DIR").map(String::as_str),
            Some(r"C:\Users\test\AppData\Roaming\fnm")
        );
        let paths: Vec<PathBuf> = std::env::split_paths(OsStr::new(fnm_env.get("PATH").unwrap()))
            .collect();
        assert_eq!(
            paths,
            [
                PathBuf::from(r"C:\Users\test\AppData\Local\fnm_multishells\123"),
                PathBuf::from(r"C:\Windows"),
                PathBuf::from(r"C:\Tools"),
            ]
        );
        assert!(fnm_environment_from_json(br#"{"FNM_DIR":"C:\\fnm"}"#, None).is_err());
    }

    #[test]
    fn test_fnm_node_version_and_install_args() {
        assert_eq!(normalize_fnm_node_version(None).unwrap(), "26");
        assert_eq!(
            normalize_fnm_node_version(Some(" v26.15.1 ")).unwrap(),
            "v26.15.1"
        );
        assert_eq!(normalize_fnm_node_version(Some("lts/iron")).unwrap(), "lts/iron");
        assert!(normalize_fnm_node_version(Some("--help")).is_err());
        assert!(normalize_fnm_node_version(Some("26; whoami")).is_err());
        assert_eq!(
            fnm_install_args("26"),
            ["install".to_string(), "--use".to_string(), "26".to_string()]
        );
    }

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
    fn test_validate_git_identity() {
        assert_eq!(
            validate_git_identity("  Trần Tiên  ", " tien@example.com ", false).unwrap(),
            (
                Some("Trần Tiên".to_string()),
                Some("tien@example.com".to_string())
            )
        );
        assert_eq!(
            validate_git_identity("Tien", "12345+user@users.noreply.github.com", true).unwrap(),
            (
                Some("Tien".to_string()),
                Some("12345+user@users.noreply.github.com".to_string())
            )
        );
        assert_eq!(validate_git_identity("  ", "  ", false).unwrap(), (None, None));
        assert!(validate_git_identity("", "", true).is_err());

        for bad_email in [
            "not-an-email",
            "a b@example.com",
            "@domain.com",
            "user@",
            "a@b@c.com",
            "user@nodot",
        ] {
            assert!(
                validate_git_identity("Tien", bad_email, false).is_err(),
                "expected error for email '{}'",
                bad_email
            );
        }
        assert!(validate_git_identity("Bad\nName", "tien@example.com", false).is_err());
    }

    #[test]
    fn test_apply_and_read_git_identity_with_temp_file() {
        let Some(git_spec) = APPS.iter().find(|a| a.id == "git") else {
            return;
        };
        let DetectionStatus::Installed { exe_path, .. } = detect_app(git_spec, None) else {
            return;
        };
        let temp_dir = TempDirGuard::create("laptop-setup-gitcfg-test");
        let cfg_path = temp_dir.join("gitconfig");
        let git_exe = Path::new(&exe_path);

        let initial = apply_git_identity(
            git_exe,
            Some("Trần Văn Tiên"),
            Some("tien@example.com"),
            GitConfigScope::File(&cfg_path),
        )
        .expect("apply initial git config");
        assert_eq!(initial.user_name.as_deref(), Some("Trần Văn Tiên"));
        assert_eq!(initial.user_email.as_deref(), Some("tien@example.com"));

        let read_back = read_git_identity(git_exe, GitConfigScope::File(&cfg_path));
        assert_eq!(read_back, initial);

        let updated = apply_git_identity(
            git_exe,
            None,
            Some("new-tien@example.com"),
            GitConfigScope::File(&cfg_path),
        )
        .expect("update email");
        assert_eq!(updated.user_name.as_deref(), Some("Trần Văn Tiên"));
        assert_eq!(updated.user_email.as_deref(), Some("new-tien@example.com"));
        let _ = fs::remove_dir_all(&temp_dir);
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
    fn test_build_winget_install_args_location_support() {
        let target = r"C:\Installers\TestApp";

        for id in ["winrar", "qbittorrent", "telegram", "crystaldiskinfo", "vlc"] {
            let spec = APPS.iter().find(|a| a.id == id).unwrap();
            let with_loc = build_winget_install_args(spec, Some(target));
            let pos = with_loc
                .iter()
                .position(|arg| arg == "--location")
                .unwrap_or_else(|| panic!("expected --location for {id}"));
            assert_eq!(with_loc.get(pos + 1).map(String::as_str), Some(target));

            let without_loc = build_winget_install_args(spec, None);
            assert!(
                !without_loc.iter().any(|arg| arg == "--location"),
                "did not expect --location for {id} when dir_hint is None"
            );
        }

        for id in ["foxit-pdf-reader", "zalo", "google-drive"] {
            let spec = APPS.iter().find(|a| a.id == id).unwrap();
            let args = build_winget_install_args(spec, Some(target));
            assert!(
                !args.iter().any(|arg| arg == "--location"),
                "did not expect --location for WingetOnly app {id}"
            );
        }
    }
}
