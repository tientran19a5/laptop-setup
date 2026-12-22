use crate::catalog::{AppSpec, APPS};
use crate::detector::{
    check_winget_version, detect_app_with_ctx, DetectionStatus, ScanContext,
};
use crate::installer::git::{read_git_identity, GitConfigScope, GitIdentity};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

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
    UpgradesChecked(HashMap<String, String>),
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

pub(super) fn spawn_os_worker<F>(worker: F)
where
    F: FnOnce() + Send + 'static,
{
    if !cfg!(test) {
        let _ = std::thread::spawn(worker);
    }
}


pub type HintMap = Arc<Mutex<HashMap<&'static str, String>>>;

static MANUAL_OR_INSTALL_BUSY: AtomicUsize = AtomicUsize::new(0);
static SILENT_SCAN_IN_FLIGHT: AtomicBool = AtomicBool::new(false);
static APP_WATCHER_STARTED: AtomicBool = AtomicBool::new(false);
static WINDOW_VISIBLE: AtomicBool = AtomicBool::new(true);

pub fn set_window_visible(visible: bool) {
    WINDOW_VISIBLE.store(visible, Ordering::SeqCst);
}

pub fn is_window_visible() -> bool {
    WINDOW_VISIBLE.load(Ordering::SeqCst)
}

pub fn background_scan_interval(window_visible: bool) -> Duration {
    if window_visible {
        Duration::from_secs(5)
    } else {
        Duration::from_secs(60)
    }
}

pub(super) struct BusyGuard;

impl BusyGuard {
    pub(super) fn new() -> Self {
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

    std::thread::spawn(move || {
        let mut last_scan = Instant::now();
        loop {
            std::thread::sleep(Duration::from_secs(1));
            let interval = background_scan_interval(is_window_visible());
            if last_scan.elapsed() >= interval {
                last_scan = Instant::now();
                trigger_silent_scan_async(Arc::clone(&hints), bus.clone());
            }
        }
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

pub(super) struct TempDirGuard(pub(super) PathBuf);

impl TempDirGuard {
    pub(super) fn create(prefix: &str) -> PathBuf {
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


pub(super) fn command_error(tool: &str, output: std::process::Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let details = if !stderr.is_empty() { stderr } else { stdout };
    if details.is_empty() {
        format!("{} exited with code {:?}", tool, output.status.code())
    } else {
        format!("{}: {}", tool, details)
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_background_scan_interval_slows_when_hidden() {
        let visible = background_scan_interval(true);
        let hidden = background_scan_interval(false);
        assert_eq!(visible, Duration::from_secs(5));
        assert_eq!(hidden, Duration::from_secs(60));
        assert!(hidden > visible);
    }

}