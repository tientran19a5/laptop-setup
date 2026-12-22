use crate::catalog::{AppSpec, InstallerKind, APPS, DEFAULT_BASE_DIR};
use crate::detector::{normalize_selected_install_dir, DetectionStatus};
use crate::installer::{
    apply_terminal_setup_async, bootstrap_webview2, install_app_async, query_git_identity_async,
    save_git_identity_async, scan_all_async, start_background_app_watcher,
    trigger_silent_scan_async, validate_git_identity, EventBus, GitIdentity, HintMap, WorkerEvent,
};
use crate::terminal_setup::{
    resolve_pwsh_profile_path, resolve_wt_settings_path, validate_starting_dir,
    validate_terminal_typography, TerminalSetupStatus, DEFAULT_DEV_DIR, DEFAULT_FONT_SIZE,
    DEFAULT_LINE_HEIGHT,
};
use crate::updater::{
    check_self_update_async, perform_self_update_async, start_background_update_watcher,
    SelfUpdateState, APP_VERSION,
};
use crate::win32::{
    ask_install_webview2, browse_for_folder, copy_to_clipboard, is_webview2_installed,
    launch_executable, open_folder_in_explorer,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tao::{
    dpi::{LogicalSize, PhysicalPosition},
    event::{Event, StartCause, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder},
    platform::windows::{IconExtWindows, WindowExtWindows},
    window::{Icon, Theme, WindowBuilder},
};
use wry::{WebContext, WebViewBuilder};

const THEME_CSS: &str = include_str!("theme.css");
const INDEX_HTML: &str = include_str!("index.html");
const LOGO_SVG: &str = include_str!("../assets/logo/logo.svg");

/// Builds an SVG `<symbol>` from the logo file so the page can reuse it via `<use>` without duplicating paths.
fn logo_symbol() -> String {
    let start = LOGO_SVG.find("<g").unwrap_or(0);
    let end = LOGO_SVG
        .rfind("</g>")
        .map(|i| i + 4)
        .unwrap_or(LOGO_SVG.len());
    format!(
        "<symbol id=\"app-logo\" viewBox=\"343 556 1363 937\">{}</symbol>",
        &LOGO_SVG[start..end]
    )
}

#[derive(Debug, Clone)]
enum UserEvent {
    WorkerWake,
    IpcMessage(String),
    Tray(crate::tray::TrayAction),
}

#[derive(Debug, Deserialize)]
struct BatchInstallTarget {
    app_id: String,
    custom_dir: String,
    #[serde(default)]
    node_version: Option<String>,
    #[serde(default)]
    user_edited: bool,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
enum IpcCommand {
    Ready,
    RefreshAll {
        custom_dirs: HashMap<String, String>,
    },
    BrowseDir {
        app_id: String,
    },
    ResetDir {
        app_id: String,
    },
    BrowseRootDir,
    Install {
        app_id: String,
        custom_dir: String,
        #[serde(default)]
        node_version: Option<String>,
        #[serde(default)]
        user_edited: bool,
        #[serde(default)]
        git_user_name: Option<String>,
        #[serde(default)]
        git_user_email: Option<String>,
        #[serde(default)]
        terminal_starting_dir: Option<String>,
        #[serde(default)]
        terminal_font_size: Option<String>,
        #[serde(default)]
        terminal_line_height: Option<String>,
    },
    InstallBatch {
        targets: Vec<BatchInstallTarget>,
        #[serde(default)]
        git_user_name: Option<String>,
        #[serde(default)]
        git_user_email: Option<String>,
        #[serde(default)]
        terminal_starting_dir: Option<String>,
        #[serde(default)]
        terminal_font_size: Option<String>,
        #[serde(default)]
        terminal_line_height: Option<String>,
    },
    Uninstall {
        app_id: String,
    },
    UninstallBatch {
        app_ids: Vec<String>,
    },
    SaveGitConfig {
        user_name: String,
        user_email: String,
    },
    SetGitDraft {
        user_name: String,
        user_email: String,
    },
    SetTerminalDraft {
        starting_dir: String,
        #[serde(default)]
        font_size: Option<String>,
        #[serde(default)]
        line_height: Option<String>,
    },
    BrowseTerminalDir,
    ApplyTerminalSetup {
        starting_dir: String,
        #[serde(default)]
        font_size: Option<String>,
        #[serde(default)]
        line_height: Option<String>,
    },
    OpenDir {
        app_id: String,
    },
    LaunchApp {
        app_id: String,
    },
    TogglePin {
        app_id: String,
    },
    SelfUpdate,
    WizardBrowse {
        current_dir: String,
    },
    WizardInstall {
        install_dir: String,
        desktop_shortcut: bool,
        start_menu_shortcut: bool,
        auto_start: bool,
    },
    WizardCancel,
    WizardOpenExisting,
    WizardUninstall,
    InstallWinget,
    SetPrefs {
        lang: Option<String>,
        theme: Option<String>,
        #[serde(default)]
        minimize_to_tray: Option<bool>,
        #[serde(default)]
        auto_start: Option<bool>,
    },
    CopyLogs,
}

#[derive(Debug, Serialize)]
struct AppCardPayload<'a> {
    app_id: &'a str,
    name: &'a str,
    icon_svg: &'a str,
    category: &'a str,
    category_en: &'a str,
    winget_id: &'a str,
    description: &'a str,
    description_en: &'a str,
    folder_leaf_name: &'a str,
    default_dir: &'a str,
    custom_dir: &'a str,
    is_msix: bool,
    custom_dir_supported: bool,
    pinned: bool,
    status_kind: &'a str,
    version: Option<&'a str>,
    install_dir: Option<&'a str>,
    method: Option<&'a str>,
    step_text: Option<&'a str>,
    percent: Option<u8>,
    error_text: Option<&'a str>,
}

#[derive(Debug, Serialize)]
struct DashboardPayload<'a> {
    lang: &'a str,
    theme: &'a str,
    app_version: &'a str,
    update_available: bool,
    update_remote_version: Option<&'a str>,
    update_in_progress: bool,
    update_error: Option<&'a str>,
    winget_checked: bool,
    winget_version: Option<&'a str>,
    base_dir: &'a str,
    git_user_name: Option<&'a str>,
    git_user_email: Option<&'a str>,
    git_draft_name: &'a str,
    git_draft_email: &'a str,
    git_config_saving: bool,
    git_config_error: Option<&'a str>,
    git_config_saved_seq: u64,
    terminal_font_ok: bool,
    terminal_starship_ok: bool,
    terminal_wt_ok: bool,
    terminal_dev_dir_ok: bool,
    terminal_starting_dir: &'a str,
    terminal_draft_dir: &'a str,
    terminal_font_size: u16,
    terminal_line_height: &'a str,
    terminal_draft_font_size: &'a str,
    terminal_draft_line_height: &'a str,
    terminal_saving: bool,
    terminal_error: Option<&'a str>,
    terminal_saved_seq: u64,
    pinned_apps: Vec<&'a str>,
    minimize_to_tray: bool,
    auto_start: bool,
    setup_mode: bool,
    wizard_dir: &'a str,
    wizard_installing: bool,
    wizard_step: Option<&'a str>,
    wizard_percent: u8,
    wizard_error: Option<&'a str>,
    wizard_installed: bool,
    wizard_installed_dir: Option<&'a str>,
    wizard_installed_version: Option<&'a str>,
    wizard_uninstalled_notice: bool,
    apps: Vec<AppCardPayload<'a>>,
    logs: Vec<&'a str>,
    log_seq: u64,
}

struct AppItemState {
    spec: &'static AppSpec,
    default_dir: String,
    custom_dir: String,
    user_customized_dir: bool,
    status: DetectionStatus,
    last_error: Option<String>,
}

enum QueueJob {
    Install {
        app_id: String,
        custom_dir: String,
        node_version: Option<String>,
    },
    Uninstall {
        app_id: String,
        install_dir_hint: Option<String>,
    },
}

struct AppController {
    lang: String,
    theme: String,
    base_dir: String,
    items: Vec<AppItemState>,
    hints: HintMap,
    job_queue: VecDeque<QueueJob>,
    active_job: Option<String>,
    self_update: SelfUpdateState,
    should_exit: bool,
    winget_checked: bool,
    winget_version: Option<String>,
    winget_auto_attempted: bool,
    git_live: GitIdentity,
    git_draft_name: String,
    git_draft_email: String,
    git_config_saving: bool,
    git_config_error: Option<String>,
    git_config_saved_seq: u64,
    terminal_live: TerminalSetupStatus,
    terminal_draft_dir: String,
    terminal_draft_font_size: String,
    terminal_draft_line_height: String,
    terminal_saving: bool,
    terminal_error: Option<String>,
    terminal_saved_seq: u64,
    pinned_apps: Vec<String>,
    minimize_to_tray: bool,
    auto_start: bool,
    setup_mode: bool,
    wizard_dir: String,
    wizard_installing: bool,
    wizard_step: Option<String>,
    wizard_percent: u8,
    wizard_error: Option<String>,
    wizard_installed: bool,
    wizard_installed_dir: Option<String>,
    wizard_installed_version: Option<String>,
    wizard_uninstalled_notice: bool,
    logs: VecDeque<String>,
    log_seq: u64,
    bus: EventBus,
}

impl AppController {
    fn new(
        specs: &'static [AppSpec],
        bus: EventBus,
        lang: &str,
        theme: &str,
        saved_base_dir: Option<&str>,
    ) -> Self {
        let base_dir = saved_base_dir
            .map(|s| s.trim().trim_matches('"').trim_end_matches(['\\', '/']))
            .filter(|s| !s.is_empty())
            .unwrap_or(DEFAULT_BASE_DIR)
            .to_string();

        let mut logs = VecDeque::new();
        logs.push_back(crate::tr!(
            "▶ Khởi động Laptop Setup (danh mục {} phần mềm)...",
            "▶ Starting Laptop Setup ({} apps in the catalog)...",
            specs.len()
        ));
        let items = specs
            .iter()
            .map(|spec| {
                let dir = format!(r"{}\{}", base_dir, spec.folder_leaf_name);
                AppItemState {
                    spec,
                    default_dir: dir.clone(),
                    custom_dir: dir,
                    user_customized_dir: false,
                    status: DetectionStatus::Checking,
                    last_error: None,
                }
            })
            .collect();

        let existing_install = crate::self_install::detect_existing_installation();
        let ctrl = Self {
            lang: lang.to_string(),
            theme: theme.to_string(),
            base_dir,
            items,
            hints: Arc::new(Mutex::new(HashMap::new())),
            job_queue: VecDeque::new(),
            active_job: None,
            self_update: SelfUpdateState::default(),
            should_exit: false,
            winget_checked: false,
            winget_version: None,
            winget_auto_attempted: false,
            git_live: GitIdentity::default(),
            git_draft_name: String::new(),
            git_draft_email: String::new(),
            git_config_saving: false,
            git_config_error: None,
            git_config_saved_seq: 0,
            terminal_live: TerminalSetupStatus::default(),
            terminal_draft_dir: DEFAULT_DEV_DIR.to_string(),
            terminal_draft_font_size: DEFAULT_FONT_SIZE.to_string(),
            terminal_draft_line_height: DEFAULT_LINE_HEIGHT.to_string(),
            terminal_saving: false,
            terminal_error: None,
            terminal_saved_seq: 0,
            pinned_apps: Vec::new(),
            minimize_to_tray: true,
            auto_start: false,
            setup_mode: false,
            wizard_dir: crate::self_install::default_wizard_install_dir(),
            wizard_installing: false,
            wizard_step: None,
            wizard_percent: 0,
            wizard_error: None,
            wizard_installed: existing_install.is_some(),
            wizard_installed_dir: existing_install.as_ref().map(|i| i.install_dir.clone()),
            wizard_installed_version: existing_install.map(|i| i.version),
            wizard_uninstalled_notice: false,
            logs,
            log_seq: 1,
            bus,
        };
        ctrl.sync_hints();
        ctrl
    }

    fn set_initial_git_draft(&mut self, name: Option<&str>, email: Option<&str>) {
        self.git_draft_name = name.unwrap_or("").trim().to_string();
        self.git_draft_email = email.unwrap_or("").trim().to_string();
    }

    fn update_git_draft_and_prefs(
        &mut self,
        prefs: &mut crate::i18n::Prefs,
        raw_name: &str,
        raw_email: &str,
    ) {
        let name = raw_name.trim().to_string();
        let email = raw_email.trim().to_string();
        self.git_draft_name = name.clone();
        self.git_draft_email = email.clone();
        prefs.git_user_name = if name.is_empty() { None } else { Some(name) };
        prefs.git_user_email = if email.is_empty() { None } else { Some(email) };
        crate::i18n::save_prefs(prefs);
    }

    fn set_initial_terminal_draft(
        &mut self,
        dir: Option<&str>,
        font_size: Option<u16>,
        line_height: Option<&str>,
    ) {
        let trimmed = dir.unwrap_or("").trim();
        self.terminal_draft_dir = if trimmed.is_empty() {
            DEFAULT_DEV_DIR.to_string()
        } else {
            trimmed.to_string()
        };
        if let Some(sz) = font_size.filter(|n| (6..=48).contains(n)) {
            self.terminal_draft_font_size = sz.to_string();
        }
        if let Some(lh) = line_height.map(str::trim).filter(|s| !s.is_empty()) {
            self.terminal_draft_line_height = lh.to_string();
        }
    }

    fn set_initial_pinned(&mut self, saved: &[String]) {
        self.pinned_apps = saved
            .iter()
            .filter(|id| self.items.iter().any(|i| i.spec.id == id.as_str()))
            .cloned()
            .collect();
    }

    fn toggle_pin(&mut self, app_id: &str) -> bool {
        if !self.items.iter().any(|i| i.spec.id == app_id) {
            return false;
        }
        if let Some(pos) = self.pinned_apps.iter().position(|id| id == app_id) {
            self.pinned_apps.remove(pos);
            false
        } else {
            self.pinned_apps.push(app_id.to_string());
            true
        }
    }

    fn update_terminal_draft_and_prefs(
        &mut self,
        prefs: &mut crate::i18n::Prefs,
        raw_dir: &str,
        raw_size: Option<&str>,
        raw_lh: Option<&str>,
    ) {
        let trimmed = raw_dir.trim();
        let val = if trimmed.is_empty() {
            DEFAULT_DEV_DIR.to_string()
        } else {
            trimmed.to_string()
        };
        self.terminal_draft_dir = val.clone();
        prefs.terminal_starting_dir = if val == DEFAULT_DEV_DIR {
            None
        } else {
            Some(val)
        };
        if let Some(sz_raw) = raw_size {
            let t = sz_raw.trim();
            self.terminal_draft_font_size = if t.is_empty() {
                DEFAULT_FONT_SIZE.to_string()
            } else {
                t.to_string()
            };
            prefs.terminal_font_size = t.parse::<u16>().ok().filter(|n| (6..=48).contains(n));
        }
        if let Some(lh_raw) = raw_lh {
            let t = lh_raw.trim();
            self.terminal_draft_line_height = if t.is_empty() {
                DEFAULT_LINE_HEIGHT.to_string()
            } else {
                t.to_string()
            };
            prefs.terminal_line_height = if t.is_empty() || t == DEFAULT_LINE_HEIGHT {
                None
            } else {
                Some(t.to_string())
            };
        }
        crate::i18n::save_prefs(prefs);
    }

    fn sync_hints(&self) {
        if let Ok(mut guard) = self.hints.lock() {
            for item in &self.items {
                guard.insert(item.spec.id, item.custom_dir.clone());
            }
        }
    }

    fn apply_detection_status(item: &mut AppItemState, status: DetectionStatus) -> bool {
        let mut changed = item.status != status;
        match &status {
            DetectionStatus::Installed { install_dir, .. } => {
                if !item.user_customized_dir {
                    let cleaned = install_dir.trim_end_matches(['\\', '/']);
                    if !cleaned.is_empty() && item.custom_dir != cleaned {
                        item.custom_dir = cleaned.to_string();
                        changed = true;
                    }
                }
            }
            DetectionStatus::NotInstalled => {
                if item.last_error.is_some() {
                    item.last_error = None;
                    changed = true;
                }
                if !item.user_customized_dir && item.custom_dir != item.default_dir {
                    item.custom_dir = item.default_dir.clone();
                    changed = true;
                }
            }
            _ => {}
        }
        item.status = status;
        changed
    }

    fn push_log(&mut self, msg: String) {
        self.logs.push_back(msg);
        self.log_seq += 1;
        while self.logs.len() > 160 {
            self.logs.pop_front();
        }
    }

    fn trigger_scan_all(&mut self) {
        let mut targets = Vec::new();
        for item in &mut self.items {
            if item.status.is_busy() && !matches!(item.status, DetectionStatus::Checking) {
                continue;
            }
            item.last_error = None;
            item.status = DetectionStatus::Checking;
            targets.push((item.spec, item.custom_dir.clone()));
        }
        if !targets.is_empty() {
            self.push_log(crate::tr!("▶ Đang quét trạng thái toàn bộ phần mềm...", "▶ Scanning the status of all apps..."));
            scan_all_async(targets, self.bus.clone());
        }
        if !self.self_update.updating {
            check_self_update_async(self.bus.clone(), true);
        }
    }

    fn trigger_self_update(&mut self) {
        if self.self_update.updating {
            return;
        }
        self.self_update.updating = true;
        self.self_update.error = None;
        perform_self_update_async(self.bus.clone());
    }

    fn enqueue_install(
        &mut self,
        app_id: &str,
        custom_dir: String,
        node_version: Option<String>,
        user_edited: bool,
    ) {
        let Some(item) = self.items.iter_mut().find(|i| i.spec.id == app_id) else {
            return;
        };
        if item.status.is_busy() {
            return;
        }
        if user_edited {
            item.user_customized_dir = true;
        }
        item.last_error = None;
        item.custom_dir = custom_dir.clone();
        item.status = DetectionStatus::Queued;
        self.job_queue.push_back(QueueJob::Install {
            app_id: app_id.to_string(),
            custom_dir,
            node_version,
        });
        self.sync_hints();
        self.pump_job_queue();
    }

    fn enqueue_uninstall(&mut self, app_id: &str) -> bool {
        let Some(item) = self.items.iter_mut().find(|i| i.spec.id == app_id) else {
            return false;
        };
        if item.status.is_busy() || !item.status.is_installed() {
            return false;
        }
        let install_dir_hint = match &item.status {
            DetectionStatus::Installed { install_dir, .. } if !install_dir.trim().is_empty() => {
                Some(install_dir.clone())
            }
            _ => {
                let c = item.custom_dir.trim();
                (!c.is_empty()).then(|| c.to_string())
            }
        };
        item.last_error = None;
        item.status = DetectionStatus::QueuedUninstall;
        self.job_queue.push_back(QueueJob::Uninstall {
            app_id: app_id.to_string(),
            install_dir_hint,
        });
        self.pump_job_queue();
        true
    }

    fn pump_job_queue(&mut self) {
        if self.active_job.is_some() {
            return;
        }
        while let Some(job) = self.job_queue.pop_front() {
            match job {
                QueueJob::Install {
                    app_id: next_id,
                    custom_dir: next_dir,
                    node_version,
                } => {
                    if let Some(item) = self.items.iter_mut().find(|i| i.spec.id == next_id) {
                        self.active_job = Some(next_id);
                        item.status = DetectionStatus::Installing {
                            step: crate::tr!(
                                "Đang chuẩn bị trình cài đặt...",
                                "Preparing the installer..."
                            ),
                            percent: Some(1),
                        };
                        let git_cfg = if item.spec.id == "git" {
                            validate_git_identity(
                                &self.git_draft_name,
                                &self.git_draft_email,
                                false,
                            )
                            .ok()
                        } else {
                            None
                        };
                        let terminal_dir_cfg =
                            if matches!(item.spec.id, "terminal" | "powershell" | "starship") {
                                Some((
                                    self.terminal_draft_dir.clone(),
                                    self.terminal_draft_font_size.clone(),
                                    self.terminal_draft_line_height.clone(),
                                ))
                            } else {
                                None
                            };
                        install_app_async(
                            item.spec,
                            next_dir,
                            item.default_dir.clone(),
                            item.user_customized_dir,
                            git_cfg,
                            terminal_dir_cfg,
                            node_version,
                            self.bus.clone(),
                        );
                        break;
                    }
                }
                QueueJob::Uninstall {
                    app_id: next_id,
                    install_dir_hint,
                } => {
                    if let Some(item) = self.items.iter_mut().find(|i| i.spec.id == next_id) {
                        self.active_job = Some(next_id);
                        item.status = DetectionStatus::Uninstalling {
                            step: crate::tr!(
                                "Đang chuẩn bị trình gỡ cài đặt...",
                                "Preparing the uninstaller..."
                            ),
                            percent: None,
                        };
                        crate::installer::uninstall_app_async(
                            item.spec,
                            install_dir_hint,
                            self.bus.clone(),
                        );
                        break;
                    }
                }
            }
        }
    }

    fn drain_worker_events(&mut self) -> bool {
        let events = self.bus.drain();
        if events.is_empty() {
            return false;
        }
        let mut dirty = false;
        let mut hints_dirty = false;
        for ev in events {
            match ev {
                WorkerEvent::WingetStatus(ver) => {
                    if ver.is_some() {
                        self.winget_auto_attempted = true;
                    } else if !self.winget_auto_attempted {
                        self.winget_auto_attempted = true;
                        crate::installer::ensure_winget_installed_async(self.bus.clone());
                    }
                    if !self.winget_checked || self.winget_version != ver {
                        self.winget_version = ver;
                        self.winget_checked = true;
                        dirty = true;
                    }
                }
                WorkerEvent::StatusUpdated { app_id, status } => {
                    if let Some(item) = self.items.iter_mut().find(|i| i.spec.id == app_id) {
                        if Self::apply_detection_status(item, status) {
                            dirty = true;
                            hints_dirty = true;
                        }
                    }
                }
                WorkerEvent::SilentScanCompleted(results) => {
                    let mut transition_logs = Vec::new();
                    for (app_id, status) in results {
                        if let Some(item) = self.items.iter_mut().find(|i| i.spec.id == app_id) {
                            if item.status.is_busy()
                                || matches!(item.status, DetectionStatus::Checking)
                            {
                                continue;
                            }
                            let was_installed = item.status.is_installed();
                            let now_installed = status.is_installed();
                            let new_git_exe = if app_id == "git" && !was_installed && now_installed {
                                if let DetectionStatus::Installed { ref exe_path, .. } = status {
                                    Some(PathBuf::from(exe_path))
                                } else {
                                    None
                                }
                            } else {
                                None
                            };
                            if Self::apply_detection_status(item, status) {
                                dirty = true;
                                hints_dirty = true;
                                if was_installed && !now_installed {
                                    if app_id == "git" {
                                        self.git_live = GitIdentity::default();
                                    }
                                    transition_logs.push(crate::tr!(
                                        "○ Phát hiện {} đã được gỡ cài đặt.",
                                        "○ Detected {} was uninstalled.",
                                        item.spec.name
                                    ));
                                } else if !was_installed && now_installed {
                                    if let Some(exe) = new_git_exe {
                                        query_git_identity_async(exe, self.bus.clone());
                                    }
                                    transition_logs.push(crate::tr!(
                                        "✔ Phát hiện {} vừa được cài đặt.",
                                        "✔ Detected {} was installed.",
                                        item.spec.name
                                    ));
                                }
                            }
                        }
                    }
                    for line in transition_logs {
                        self.push_log(line);
                    }
                }
                WorkerEvent::CustomDirReset { app_id, dir } => {
                    if let Some(item) = self.items.iter_mut().find(|i| i.spec.id == app_id) {
                        item.custom_dir = dir;
                        item.user_customized_dir = false;
                        dirty = true;
                        hints_dirty = true;
                    }
                }
                WorkerEvent::GitIdentityLoaded(id) => {
                    if self.git_live != id {
                        self.git_live = id.clone();
                        dirty = true;
                    }
                    if let Some(n) = id.user_name {
                        if self.git_draft_name != n {
                            self.git_draft_name = n;
                            dirty = true;
                        }
                    }
                    if let Some(e) = id.user_email {
                        if self.git_draft_email != e {
                            self.git_draft_email = e;
                            dirty = true;
                        }
                    }
                }
                WorkerEvent::GitConfigSaveFinished(res) => {
                    self.git_config_saving = false;
                    match res {
                        Ok(id) => {
                            self.git_live = id.clone();
                            self.git_config_error = None;
                            self.git_config_saved_seq += 1;
                            if let Some(n) = id.user_name {
                                self.git_draft_name = n;
                            }
                            if let Some(e) = id.user_email {
                                self.git_draft_email = e;
                            }
                        }
                        Err(err) => {
                            self.git_config_error = Some(err);
                        }
                    }
                    dirty = true;
                }
                WorkerEvent::TerminalSetupLoaded(status) => {
                    if self.terminal_draft_dir == DEFAULT_DEV_DIR && !status.starting_dir.is_empty()
                    {
                        self.terminal_draft_dir = status.starting_dir.clone();
                    }
                    if self.terminal_draft_font_size == DEFAULT_FONT_SIZE.to_string()
                        && status.font_size >= 6
                    {
                        self.terminal_draft_font_size = status.font_size.to_string();
                    }
                    if self.terminal_draft_line_height == DEFAULT_LINE_HEIGHT
                        && !status.line_height.is_empty()
                    {
                        self.terminal_draft_line_height = status.line_height.clone();
                    }
                    if self.terminal_live != status {
                        self.terminal_live = status;
                        dirty = true;
                    }
                }
                WorkerEvent::TerminalSetupSaveFinished(res) => {
                    self.terminal_saving = false;
                    match res {
                        Ok(status) => {
                            self.terminal_draft_dir = status.starting_dir.clone();
                            if status.font_size >= 6 {
                                self.terminal_draft_font_size = status.font_size.to_string();
                            }
                            if !status.line_height.is_empty() {
                                self.terminal_draft_line_height = status.line_height.clone();
                            }
                            self.terminal_live = status;
                            self.terminal_error = None;
                            self.terminal_saved_seq += 1;
                        }
                        Err(err) => {
                            self.terminal_error = Some(err);
                        }
                    }
                    dirty = true;
                }
                WorkerEvent::Log(line) => {
                    self.push_log(line);
                    dirty = true;
                }
                WorkerEvent::InstallFinished { app_id, status } => {
                    if let Some(item) = self.items.iter_mut().find(|i| i.spec.id == app_id) {
                        item.last_error = None;
                        Self::apply_detection_status(item, status);
                        dirty = true;
                        hints_dirty = true;
                    }
                    if self.active_job.as_deref() == Some(app_id.as_str()) {
                        self.active_job = None;
                        self.pump_job_queue();
                    }
                }
                WorkerEvent::UninstallFinished {
                    app_id,
                    status,
                    error,
                } => {
                    if let Some(item) = self.items.iter_mut().find(|i| i.spec.id == app_id) {
                        match error {
                            Some(err) => {
                                if status.is_installed() {
                                    Self::apply_detection_status(item, status);
                                    item.last_error = Some(err);
                                } else {
                                    item.last_error = None;
                                    Self::apply_detection_status(item, DetectionStatus::Failed(err));
                                }
                            }
                            None => {
                                item.last_error = None;
                                Self::apply_detection_status(item, status);
                            }
                        }
                        if app_id == "git" && !item.status.is_installed() {
                            self.git_live = GitIdentity::default();
                        }
                        dirty = true;
                        hints_dirty = true;
                    }
                    if self.active_job.as_deref() == Some(app_id.as_str()) {
                        self.active_job = None;
                        self.pump_job_queue();
                    }
                }
                WorkerEvent::SelfUpdateAvailable { remote_version } => {
                    self.self_update.available = true;
                    self.self_update.remote_version = Some(remote_version);
                    self.self_update.error = None;
                    dirty = true;
                }
                WorkerEvent::SelfUpdateFailed(err) => {
                    self.self_update.updating = false;
                    self.self_update.error = Some(err);
                    dirty = true;
                }
                WorkerEvent::SelfUpdateRelaunching => {
                    self.should_exit = true;
                    dirty = true;
                }
                WorkerEvent::WizardProgress { step, percent } => {
                    self.wizard_step = Some(step);
                    self.wizard_percent = percent;
                    dirty = true;
                }
                WorkerEvent::WizardFinished(res) => {
                    match res {
                        Ok(()) => {
                            self.should_exit = true;
                        }
                        Err(err) => {
                            self.wizard_installing = false;
                            self.wizard_error = Some(err);
                        }
                    }
                    dirty = true;
                }
                WorkerEvent::WizardUninstalled(res) => {
                    self.wizard_installing = false;
                    match res {
                        Ok(()) => {
                            self.wizard_installed = false;
                            self.wizard_installed_dir = None;
                            self.wizard_installed_version = None;
                            self.wizard_uninstalled_notice = true;
                            self.wizard_error = None;
                        }
                        Err(err) => {
                            self.wizard_error = Some(err);
                        }
                    }
                    dirty = true;
                }
            }
        }
        if hints_dirty {
            self.sync_hints();
        }
        dirty
    }

    fn to_json(&self) -> String {
        let mut app_cards = Vec::with_capacity(self.items.len());
        for item in &self.items {
            let (status_kind, version, install_dir, method, step_text, percent, error_text) =
                match &item.status {
                    DetectionStatus::Checking => ("checking", None, None, None, None, None, None),
                    DetectionStatus::Installed {
                        version,
                        install_dir,
                        method,
                        ..
                    } => (
                        "installed",
                        Some(version.as_str()),
                        Some(install_dir.as_str()),
                        Some(method.as_str()),
                        None,
                        None,
                        item.last_error.as_deref(),
                    ),
                    DetectionStatus::NotInstalled => {
                        ("not_installed", None, None, None, None, None, None)
                    }
                    DetectionStatus::Queued => ("queued", None, None, None, None, None, None),
                    DetectionStatus::Installing { step, percent } => (
                        "installing",
                        None,
                        None,
                        None,
                        Some(step.as_str()),
                        *percent,
                        None,
                    ),
                    DetectionStatus::QueuedUninstall => {
                        ("queued_uninstall", None, None, None, None, None, None)
                    }
                    DetectionStatus::Uninstalling { step, percent } => (
                        "uninstalling",
                        None,
                        None,
                        None,
                        Some(step.as_str()),
                        *percent,
                        None,
                    ),
                    DetectionStatus::Failed(err) => {
                        ("failed", None, None, None, None, None, Some(err.as_str()))
                    }
                };

            app_cards.push(AppCardPayload {
                app_id: item.spec.id,
                name: item.spec.name,
                icon_svg: item.spec.icon_svg,
                category: item.spec.category,
                category_en: item.spec.category_en,
                winget_id: item.spec.winget_id,
                description: item.spec.description,
                description_en: item.spec.description_en,
                folder_leaf_name: item.spec.folder_leaf_name,
                default_dir: &item.default_dir,
                custom_dir: &item.custom_dir,
                is_msix: matches!(item.spec.installer_kind, InstallerKind::Msix),
                custom_dir_supported: !matches!(item.spec.installer_kind, InstallerKind::Msix)
                    && !matches!(item.spec.installer_kind, InstallerKind::WingetOnly)
                    && !matches!(item.spec.installer_kind, InstallerKind::FnmNode)
                    && !matches!(item.spec.installer_kind, InstallerKind::CustomExe { .. })
                    && !matches!(item.spec.installer_kind, InstallerKind::InteractiveExe)
                    && !matches!(
                        item.spec.installer_kind,
                        InstallerKind::WixMsi { location_prop } if location_prop.trim().is_empty()
                    ),
                pinned: self.pinned_apps.iter().any(|id| id == item.spec.id),
                status_kind,
                version,
                install_dir,
                method,
                step_text,
                percent,
                error_text,
            });
        }

        let payload = DashboardPayload {
            lang: &self.lang,
            theme: &self.theme,
            app_version: APP_VERSION,
            update_available: self.self_update.available,
            update_remote_version: self.self_update.remote_version.as_deref(),
            update_in_progress: self.self_update.updating,
            update_error: self.self_update.error.as_deref(),
            winget_checked: self.winget_checked,
            winget_version: self.winget_version.as_deref(),
            base_dir: &self.base_dir,
            git_user_name: self.git_live.user_name.as_deref(),
            git_user_email: self.git_live.user_email.as_deref(),
            git_draft_name: &self.git_draft_name,
            git_draft_email: &self.git_draft_email,
            git_config_saving: self.git_config_saving,
            git_config_error: self.git_config_error.as_deref(),
            git_config_saved_seq: self.git_config_saved_seq,
            terminal_font_ok: self.terminal_live.font_installed,
            terminal_starship_ok: self.terminal_live.starship_profile_configured,
            terminal_wt_ok: self.terminal_live.wt_profile_configured,
            terminal_dev_dir_ok: self.terminal_live.dev_dir_exists,
            terminal_starting_dir: &self.terminal_live.starting_dir,
            terminal_draft_dir: &self.terminal_draft_dir,
            terminal_font_size: if self.terminal_live.font_size >= 6 {
                self.terminal_live.font_size
            } else {
                DEFAULT_FONT_SIZE
            },
            terminal_line_height: if self.terminal_live.line_height.is_empty() {
                DEFAULT_LINE_HEIGHT
            } else {
                &self.terminal_live.line_height
            },
            terminal_draft_font_size: &self.terminal_draft_font_size,
            terminal_draft_line_height: &self.terminal_draft_line_height,
            terminal_saving: self.terminal_saving,
            terminal_error: self.terminal_error.as_deref(),
            terminal_saved_seq: self.terminal_saved_seq,
            pinned_apps: self.pinned_apps.iter().map(|s| s.as_str()).collect(),
            minimize_to_tray: self.minimize_to_tray,
            auto_start: self.auto_start,
            setup_mode: self.setup_mode,
            wizard_dir: &self.wizard_dir,
            wizard_installing: self.wizard_installing,
            wizard_step: self.wizard_step.as_deref(),
            wizard_percent: self.wizard_percent,
            wizard_error: self.wizard_error.as_deref(),
            wizard_installed: self.wizard_installed,
            wizard_installed_dir: self.wizard_installed_dir.as_deref(),
            wizard_installed_version: self.wizard_installed_version.as_deref(),
            wizard_uninstalled_notice: self.wizard_uninstalled_notice,
            apps: app_cards,
            logs: self.logs.iter().map(|s| s.as_str()).collect(),
            log_seq: self.log_seq,
        };

        serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_string())
    }
}

/// Centers the window on the monitor it currently occupies (falls back to the primary monitor).
fn center_window(window: &tao::window::Window) {
    let Some(monitor) = window.current_monitor().or_else(|| window.primary_monitor()) else {
        return;
    };
    let m_pos = monitor.position();
    let m_size = monitor.size();
    let w_size = window.outer_size();
    let x = m_pos.x + (m_size.width as i32 - w_size.width as i32) / 2;
    let y = m_pos.y + (m_size.height as i32 - w_size.height as i32) / 2;
    window.set_outer_position(PhysicalPosition::new(x, y));
}

fn window_title() -> String {
    "Laptop Setup".to_string()
}

fn theme_enum(theme: &str) -> Theme {
    if theme == "light" {
        Theme::Light
    } else {
        Theme::Dark
    }
}

fn theme_background(theme: &str) -> (u8, u8, u8, u8) {
    if theme == "light" {
        (250, 250, 250, 255)
    } else {
        (9, 9, 11, 255)
    }
}

#[cfg(test)]
fn build_html(lang: &str, theme: &str) -> String {
    build_html_with_mode(lang, theme, "app")
}

fn build_html_with_mode(lang: &str, theme: &str, mode: &str) -> String {
    INDEX_HTML
        .replace("/*__THEME_CSS__*/", THEME_CSS)
        .replace("__LOGO_SYMBOL__", &logo_symbol())
        .replace("__LANG__", lang)
        .replace("__THEME__", theme)
        .replace("__MODE__", mode)
}

fn launch_app_by_id(controller: &mut AppController, app_id: &str) {
    let target = controller
        .items
        .iter()
        .find(|i| i.spec.id == app_id)
        .and_then(|item| match &item.status {
            DetectionStatus::Installed {
                exe_path,
                install_dir,
                ..
            } => Some((item.spec.name, exe_path.clone(), install_dir.clone())),
            _ => None,
        });
    if let Some((app_name, exe_path, install_dir)) = target {
        let launched = match app_id {
            "terminal" => launch_executable("wt.exe", None) || launch_executable(&exe_path, None),
            "powershell" => {
                launch_executable("pwsh.exe", None) || launch_executable(&exe_path, None)
            }
            "git" => {
                let bash = PathBuf::from(&install_dir).join("git-bash.exe");
                if bash.is_file() {
                    launch_executable(&bash.to_string_lossy(), Some(&install_dir))
                } else {
                    open_folder_in_explorer(&install_dir);
                    true
                }
            }
            "starship" => launch_executable("wt.exe", None) || launch_executable("pwsh.exe", None),
            _ => launch_executable(&exe_path, Some(&install_dir)),
        };
        if launched {
            controller.push_log(crate::tr!(
                "▶ Đang mở {}...",
                "▶ Launching {}...",
                app_name
            ));
        } else {
            controller.push_log(crate::tr!(
                "✖ Không thể khởi chạy {}.",
                "✖ Could not launch {}.",
                app_name
            ));
        }
    }
}

fn build_tray_state(controller: &AppController) -> crate::tray::TrayMenuState {
    let pinned = controller
        .pinned_apps
        .iter()
        .filter_map(|pid| {
            controller.items.iter().find(|i| i.spec.id == pid).map(|i| {
                (
                    i.spec.id.to_string(),
                    i.spec.name.to_string(),
                    i.status.is_installed(),
                )
            })
        })
        .collect();
    crate::tray::TrayMenuState {
        english: controller.lang == "en",
        pinned,
    }
}

pub fn run_gui(start_in_tray: bool, setup_mode: bool) {
    let mut prefs = crate::i18n::load_prefs();
    let lang = if setup_mode {
        "en"
    } else {
        crate::i18n::resolve_lang(&prefs)
    };
    crate::i18n::set_english(lang == "en");
    let saved_theme = prefs
        .theme
        .as_deref()
        .and_then(crate::i18n::normalize_theme);

    if !is_webview2_installed() {
        if ask_install_webview2() {
            let _ = bootstrap_webview2();
        }
        if !is_webview2_installed() {
            return;
        }
    }

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    let title = window_title();

    // Created hidden so it can be centered and revealed only once the UI has painted (no flash/jump).
    let mut builder = WindowBuilder::new()
        .with_title(title)
        .with_window_icon(Icon::from_resource(1, None).ok())
        .with_theme(saved_theme.map(theme_enum))
        .with_visible(false);
    if setup_mode {
        builder = builder
            .with_inner_size(LogicalSize::new(580.0, 525.0))
            .with_min_inner_size(LogicalSize::new(540.0, 490.0))
            .with_resizable(false);
    } else {
        builder = builder
            .with_inner_size(LogicalSize::new(960.0, 680.0))
            .with_min_inner_size(LogicalSize::new(780.0, 520.0));
    }
    let window = match builder.build(&event_loop) {
        Ok(w) => w,
        Err(_) => return,
    };
    center_window(&window);
    let theme: &'static str = saved_theme.unwrap_or_else(|| {
        if matches!(window.theme(), Theme::Light) {
            "light"
        } else {
            "dark"
        }
    });
    let init_html = build_html_with_mode(lang, theme, if setup_mode { "wizard" } else { "app" });
    let mut shown = start_in_tray && !setup_mode;
    let show_deadline = Instant::now() + Duration::from_millis(1500);

    let wake_proxy = proxy.clone();
    let bus = EventBus::with_waker(move || {
        let _ = wake_proxy.send_event(UserEvent::WorkerWake);
    });
    let current_exe_dir = crate::self_install::sibling_base_dir_from_installed()
        .or_else(crate::self_install::capture_launch_dir_if_external);
    let effective_base_dir = crate::i18n::resolve_base_dir(&prefs, current_exe_dir.as_deref());
    let mut controller = AppController::new(
        APPS,
        bus,
        lang,
        theme,
        effective_base_dir.as_deref(),
    );
    controller.setup_mode = setup_mode;
    controller.set_initial_git_draft(
        prefs.git_user_name.as_deref(),
        prefs.git_user_email.as_deref(),
    );
    controller.set_initial_terminal_draft(
        prefs.terminal_starting_dir.as_deref(),
        prefs.terminal_font_size,
        prefs.terminal_line_height.as_deref(),
    );
    controller.set_initial_pinned(&prefs.pinned_apps);
    controller.minimize_to_tray = crate::i18n::resolve_minimize_to_tray(&prefs);
    controller.auto_start = crate::tray::is_auto_start_enabled();

    let tray_handle = if setup_mode {
        None
    } else {
        let tray_proxy = proxy.clone();
        crate::tray::TrayHandle::start(build_tray_state(&controller), move |action| {
            let _ = tray_proxy.send_event(UserEvent::Tray(action));
        })
    };

    // Store WebView2 cache inside %TEMP% so Downloads / release folder stays 100% clean.
    // Fallback to a per-process temp dir if the shared cache dir is locked by another integrity level (e.g. Admin vs User).
    let primary_dir = std::env::temp_dir().join("laptop-setup-webview2");
    let fallback_dir = std::env::temp_dir().join(format!("laptop-setup-wv2-{}", std::process::id()));
    let mut temp_cleanup_dir: Option<std::path::PathBuf> = None;

    let build_wv = |ctx: &mut WebContext| {
        let ipc_proxy = proxy.clone();
        WebViewBuilder::new_with_web_context(ctx)
            .with_background_color(theme_background(theme))
            .with_devtools(cfg!(debug_assertions))
            .with_html(init_html.clone())
            .with_ipc_handler(move |req| {
                let _ = ipc_proxy.send_event(UserEvent::IpcMessage(req.body().clone()));
            })
            .build(&window)
    };

    let mut web_context = WebContext::new(Some(primary_dir));
    let webview = match build_wv(&mut web_context) {
        Ok(wv) => wv,
        Err(_) => {
            temp_cleanup_dir = Some(fallback_dir.clone());
            web_context = WebContext::new(Some(fallback_dir));
            match build_wv(&mut web_context) {
                Ok(wv) => wv,
                Err(_) => return,
            }
        }
    };

    event_loop.run(move |event, _, control_flow| {
        *control_flow = if shown {
            ControlFlow::Wait
        } else {
            ControlFlow::WaitUntil(show_deadline)
        };

        // Safety net: reveal the window even if the page never reports ready.
        if !shown && Instant::now() >= show_deadline {
            shown = true;
            window.set_visible(true);
            window.set_focus();
            *control_flow = ControlFlow::Wait;
        }

        match event {
            Event::NewEvents(StartCause::Init) => {
                if !setup_mode {
                    start_background_update_watcher(controller.bus.clone());
                    start_background_app_watcher(
                        Arc::clone(&controller.hints),
                        controller.bus.clone(),
                    );
                    controller.trigger_scan_all();
                }
            }
            Event::WindowEvent {
                event: WindowEvent::Focused(true),
                ..
            } => {
                if !setup_mode {
                    if !controller.self_update.updating && !controller.self_update.available {
                        check_self_update_async(controller.bus.clone(), false);
                    }
                    trigger_silent_scan_async(
                        Arc::clone(&controller.hints),
                        controller.bus.clone(),
                    );
                }
            }
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                if !setup_mode && controller.minimize_to_tray && tray_handle.is_some() {
                    window.set_visible(false);
                } else {
                    if let Some(ref th) = tray_handle {
                        th.destroy();
                    }
                    crate::tray::release_single_instance_mutex();
                    if let Some(ref dir) = temp_cleanup_dir {
                        let _ = std::fs::remove_dir_all(dir);
                    }
                    *control_flow = ControlFlow::Exit;
                }
            }
            Event::UserEvent(UserEvent::Tray(action)) => match action {
                crate::tray::TrayAction::ShowWindow => {
                    shown = true;
                    window.set_minimized(false);
                    window.set_visible(true);
                    window.set_focus();
                    crate::tray::bring_window_to_front(window.hwnd() as crate::win32::HWND);
                }
                crate::tray::TrayAction::LaunchApp(app_id) => {
                    launch_app_by_id(&mut controller, &app_id);
                    let json = controller.to_json();
                    let _ = webview.evaluate_script(&format!("window.__applyState({});", json));
                }
                crate::tray::TrayAction::Exit => {
                    if let Some(ref th) = tray_handle {
                        th.destroy();
                    }
                    crate::tray::release_single_instance_mutex();
                    if let Some(ref dir) = temp_cleanup_dir {
                        let _ = std::fs::remove_dir_all(dir);
                    }
                    *control_flow = ControlFlow::Exit;
                }
            },
            Event::UserEvent(UserEvent::WorkerWake) => {
                if controller.drain_worker_events() {
                    if controller.should_exit {
                        if let Some(ref th) = tray_handle {
                            th.destroy();
                        }
                        crate::tray::release_single_instance_mutex();
                        if let Some(ref dir) = temp_cleanup_dir {
                            let _ = std::fs::remove_dir_all(dir);
                        }
                        *control_flow = ControlFlow::Exit;
                        return;
                    }
                    if let Some(ref th) = tray_handle {
                        th.update_state(build_tray_state(&controller));
                    }
                    if prefs.git_user_name.as_deref().unwrap_or("") != controller.git_draft_name
                        || prefs.git_user_email.as_deref().unwrap_or("")
                            != controller.git_draft_email
                    {
                        prefs.git_user_name = if controller.git_draft_name.is_empty() {
                            None
                        } else {
                            Some(controller.git_draft_name.clone())
                        };
                        prefs.git_user_email = if controller.git_draft_email.is_empty() {
                            None
                        } else {
                            Some(controller.git_draft_email.clone())
                        };
                        crate::i18n::save_prefs(&prefs);
                    }
                    let json = controller.to_json();
                    let _ = webview.evaluate_script(&format!("window.__applyState({});", json));
                }
            }
            Event::UserEvent(UserEvent::IpcMessage(raw)) => {
                if let Ok(cmd) = serde_json::from_str::<IpcCommand>(&raw) {
                    match cmd {
                        IpcCommand::Ready => {
                            if !shown {
                                shown = true;
                                window.set_visible(true);
                                window.set_focus();
                                *control_flow = ControlFlow::Wait;
                            }
                            controller.drain_worker_events();
                            let json = controller.to_json();
                            let _ =
                                webview.evaluate_script(&format!("window.__applyState({});", json));
                        }
                        IpcCommand::RefreshAll { custom_dirs } => {
                            for item in &mut controller.items {
                                if let Some(dir) = custom_dirs.get(item.spec.id) {
                                    item.custom_dir = dir.clone();
                                    item.user_customized_dir = dir != &item.default_dir;
                                }
                            }
                            controller.sync_hints();
                            controller.trigger_scan_all();
                            let json = controller.to_json();
                            let _ =
                                webview.evaluate_script(&format!("window.__applyState({});", json));
                        }
                        IpcCommand::BrowseDir { app_id } => {
                            let target_meta = controller
                                .items
                                .iter()
                                .find(|i| i.spec.id == app_id)
                                .map(|i| (i.spec.name, i.spec.folder_leaf_name));
                            if let Some((app_name, leaf_name)) = target_meta {
                                let prompt = crate::tr!("Chọn thư mục cài đặt {}", "Choose the install folder for {}", app_name);
                                if let Some(picked) = browse_for_folder(window.hwnd() as crate::win32::HWND, &prompt) {
                                    let normalized =
                                        normalize_selected_install_dir(&picked, leaf_name);
                                    if let Some(item) = controller
                                        .items
                                        .iter_mut()
                                        .find(|i| i.spec.id == app_id)
                                    {
                                        item.custom_dir = normalized.clone();
                                        item.user_customized_dir = true;
                                    }
                                    controller.sync_hints();
                                    controller.push_log(crate::tr!(
                                        "ℹ [{}] Đã chọn thư mục đích: {}",
                                        "ℹ [{}] Target folder selected: {}",
                                        app_name, normalized
                                    ));
                                    if let (Ok(id_j), Ok(dir_j)) = (
                                        serde_json::to_string(&app_id),
                                        serde_json::to_string(&normalized),
                                    ) {
                                        let _ = webview.evaluate_script(&format!(
                                            "window.__setCustomDir({}, {});",
                                            id_j, dir_j
                                        ));
                                    }
                                    let json = controller.to_json();
                                    let _ = webview.evaluate_script(&format!(
                                        "window.__applyState({});",
                                        json
                                    ));
                                }
                            }
                        }
                        IpcCommand::ResetDir { app_id } => {
                            if let Some(item) = controller
                                .items
                                .iter_mut()
                                .find(|i| i.spec.id == app_id)
                            {
                                item.custom_dir = item.default_dir.clone();
                                item.user_customized_dir = false;
                                let reset_dir = item.custom_dir.clone();
                                if let (Ok(id_j), Ok(dir_j)) = (
                                    serde_json::to_string(&app_id),
                                    serde_json::to_string(&reset_dir),
                                ) {
                                    let _ = webview.evaluate_script(&format!(
                                        "window.__resetCustomDir({}, {});",
                                        id_j, dir_j
                                    ));
                                }
                            }
                            controller.sync_hints();
                            let json = controller.to_json();
                            let _ =
                                webview.evaluate_script(&format!("window.__applyState({});", json));
                        }
                        IpcCommand::BrowseRootDir => {
                            if let Some(picked) = browse_for_folder(
                                window.hwnd() as crate::win32::HWND,
                                &crate::tr!(
                                "Chọn thư mục gốc chung cho tất cả ứng dụng (ví dụ C:\\Installers)",
                                "Choose a common base folder for all apps (for example C:\\Installers)"
                            ),
                            ) {
                                let base = picked.trim().trim_end_matches(['\\', '/']).to_string();
                                if !base.is_empty() {
                                    controller.base_dir = base.clone();
                                    prefs.base_dir = Some(base.clone());
                                    crate::i18n::save_prefs(&prefs);

                                    let mut updates: HashMap<String, String> = HashMap::new();
                                    for item in &mut controller.items {
                                        let full = format!(
                                            r"{}\{}",
                                            base, item.spec.folder_leaf_name
                                        );
                                        item.default_dir = full.clone();
                                        if !item.status.is_busy() {
                                            item.custom_dir = full.clone();
                                            item.user_customized_dir = false;
                                            updates.insert(item.spec.id.to_string(), full);
                                        }
                                    }
                                    controller.sync_hints();
                                    controller.push_log(crate::tr!(
                                        "ℹ Đã đặt thư mục gốc chung: {}\\<Tên ứng dụng>",
                                        "ℹ Base folder set to: {}\\<App name>",
                                        base
                                    ));
                                    if let Ok(map_json) = serde_json::to_string(&updates) {
                                        let _ = webview.evaluate_script(&format!(
                                            "window.__applyBulkDirs({});",
                                            map_json
                                        ));
                                    }
                                    let json = controller.to_json();
                                    let _ = webview.evaluate_script(&format!(
                                        "window.__applyState({});",
                                        json
                                    ));
                                }
                            }
                        }
                        IpcCommand::Install {
                            app_id,
                            custom_dir,
                            node_version,
                            user_edited,
                            git_user_name,
                            git_user_email,
                            terminal_starting_dir,
                            terminal_font_size,
                            terminal_line_height,
                        } => {
                            if matches!(app_id.as_str(), "terminal" | "powershell" | "starship")
                                && (terminal_starting_dir.is_some()
                                    || terminal_font_size.is_some()
                                    || terminal_line_height.is_some())
                            {
                                let cur_dir = terminal_starting_dir
                                    .unwrap_or_else(|| controller.terminal_draft_dir.clone());
                                controller.update_terminal_draft_and_prefs(
                                    &mut prefs,
                                    &cur_dir,
                                    terminal_font_size.as_deref(),
                                    terminal_line_height.as_deref(),
                                );
                            }
                            let mut allow_install = true;
                            if app_id == "git" {
                                if git_user_name.is_some() || git_user_email.is_some() {
                                    controller.update_git_draft_and_prefs(
                                        &mut prefs,
                                        git_user_name.as_deref().unwrap_or(""),
                                        git_user_email.as_deref().unwrap_or(""),
                                    );
                                }
                                match validate_git_identity(
                                    &controller.git_draft_name,
                                    &controller.git_draft_email,
                                    false,
                                ) {
                                    Ok(_) => controller.git_config_error = None,
                                    Err(err) => {
                                        controller.git_config_error = Some(err.clone());
                                        controller.push_log(format!("✖ [Git] {}", err));
                                        allow_install = false;
                                    }
                                }
                            }
                            if allow_install {
                                controller.enqueue_install(
                                    &app_id,
                                    custom_dir,
                                    node_version,
                                    user_edited,
                                );
                            }
                            let json = controller.to_json();
                            let _ =
                                webview.evaluate_script(&format!("window.__applyState({});", json));
                        }
                        IpcCommand::InstallBatch {
                            targets,
                            git_user_name,
                            git_user_email,
                            terminal_starting_dir,
                            terminal_font_size,
                            terminal_line_height,
                        } => {
                            if terminal_starting_dir.is_some()
                                || terminal_font_size.is_some()
                                || terminal_line_height.is_some()
                            {
                                let cur_dir = terminal_starting_dir
                                    .unwrap_or_else(|| controller.terminal_draft_dir.clone());
                                controller.update_terminal_draft_and_prefs(
                                    &mut prefs,
                                    &cur_dir,
                                    terminal_font_size.as_deref(),
                                    terminal_line_height.as_deref(),
                                );
                            }
                            let has_git = targets.iter().any(|t| t.app_id == "git");
                            let mut git_valid = true;
                            if has_git {
                                if git_user_name.is_some() || git_user_email.is_some() {
                                    controller.update_git_draft_and_prefs(
                                        &mut prefs,
                                        git_user_name.as_deref().unwrap_or(""),
                                        git_user_email.as_deref().unwrap_or(""),
                                    );
                                }
                                match validate_git_identity(
                                    &controller.git_draft_name,
                                    &controller.git_draft_email,
                                    false,
                                ) {
                                    Ok(_) => controller.git_config_error = None,
                                    Err(err) => {
                                        controller.git_config_error = Some(err.clone());
                                        controller.push_log(format!("✖ [Git] {}", err));
                                        git_valid = false;
                                    }
                                }
                            }
                            let valid_targets: Vec<BatchInstallTarget> = targets
                                .into_iter()
                                .filter(|t| git_valid || t.app_id != "git")
                                .collect();
                            let count = valid_targets.len();
                            if count > 0 {
                                controller.push_log(crate::tr!(
                                    "▶ Đã thêm {} ứng dụng vào hàng đợi cài đặt tuần tự...",
                                    "▶ Added {} apps to the sequential install queue...",
                                    count
                                ));
                                for t in valid_targets {
                                    controller.enqueue_install(
                                        &t.app_id,
                                        t.custom_dir,
                                        t.node_version,
                                        t.user_edited,
                                    );
                                }
                            }
                            if count > 0 || !git_valid {
                                let json = controller.to_json();
                                let _ = webview
                                    .evaluate_script(&format!("window.__applyState({});", json));
                            }
                        }
                        IpcCommand::Uninstall { app_id } => {
                            if controller.enqueue_uninstall(&app_id) {
                                let json = controller.to_json();
                                let _ = webview
                                    .evaluate_script(&format!("window.__applyState({});", json));
                            }
                        }
                        IpcCommand::UninstallBatch { app_ids } => {
                            let eligible_count = app_ids
                                .iter()
                                .filter(|id| {
                                    controller.items.iter().any(|i| {
                                        i.spec.id == id.as_str()
                                            && !i.status.is_busy()
                                            && i.status.is_installed()
                                    })
                                })
                                .count();
                            if eligible_count > 0 {
                                controller.push_log(crate::tr!(
                                    "▶ Đã thêm {} ứng dụng vào hàng đợi gỡ cài đặt tuần tự...",
                                    "▶ Added {} apps to the sequential uninstall queue...",
                                    eligible_count
                                ));
                                for app_id in app_ids {
                                    controller.enqueue_uninstall(&app_id);
                                }
                                let json = controller.to_json();
                                let _ = webview
                                    .evaluate_script(&format!("window.__applyState({});", json));
                            }
                        }
                        IpcCommand::SetGitDraft {
                            user_name,
                            user_email,
                        } => {
                            controller.update_git_draft_and_prefs(
                                &mut prefs,
                                &user_name,
                                &user_email,
                            );
                            if validate_git_identity(
                                &controller.git_draft_name,
                                &controller.git_draft_email,
                                false,
                            )
                            .is_ok()
                            {
                                controller.git_config_error = None;
                            }
                            let json = controller.to_json();
                            let _ =
                                webview.evaluate_script(&format!("window.__applyState({});", json));
                        }
                        IpcCommand::SaveGitConfig {
                            user_name,
                            user_email,
                        } => {
                            controller.update_git_draft_and_prefs(
                                &mut prefs,
                                &user_name,
                                &user_email,
                            );
                            match validate_git_identity(
                                &controller.git_draft_name,
                                &controller.git_draft_email,
                                true,
                            ) {
                                Err(err) => {
                                    controller.git_config_error = Some(err.clone());
                                    controller.push_log(format!("✖ [Git] {}", err));
                                }
                                Ok((name_opt, email_opt)) => {
                                    if !controller.git_config_saving {
                                        let git_exe = controller
                                            .items
                                            .iter()
                                            .find(|i| i.spec.id == "git")
                                            .and_then(|i| match &i.status {
                                                DetectionStatus::Installed { exe_path, .. } => {
                                                    Some(PathBuf::from(exe_path))
                                                }
                                                _ => None,
                                            });
                                        if let Some(exe) = git_exe {
                                            controller.git_config_saving = true;
                                            controller.git_config_error = None;
                                            save_git_identity_async(
                                                exe,
                                                name_opt,
                                                email_opt,
                                                controller.bus.clone(),
                                            );
                                        } else {
                                            let err = crate::tr!(
                                                "Git chưa được cài đặt trên máy.",
                                                "Git is not installed on this PC."
                                            );
                                            controller.git_config_error = Some(err);
                                        }
                                    }
                                }
                            }
                            let json = controller.to_json();
                            let _ =
                                webview.evaluate_script(&format!("window.__applyState({});", json));
                        }
                        IpcCommand::SetTerminalDraft {
                            starting_dir,
                            font_size,
                            line_height,
                        } => {
                            controller.update_terminal_draft_and_prefs(
                                &mut prefs,
                                &starting_dir,
                                font_size.as_deref(),
                                line_height.as_deref(),
                            );
                            if validate_starting_dir(&controller.terminal_draft_dir).is_ok()
                                && validate_terminal_typography(
                                    &controller.terminal_draft_font_size,
                                    &controller.terminal_draft_line_height,
                                )
                                .is_ok()
                            {
                                controller.terminal_error = None;
                            }
                            let json = controller.to_json();
                            let _ =
                                webview.evaluate_script(&format!("window.__applyState({});", json));
                        }
                        IpcCommand::BrowseTerminalDir => {
                            let prompt = crate::tr!(
                                "Chọn thư mục mặc định khi mở Terminal (ví dụ C:\\Users\\...\\dev)",
                                "Choose the default starting folder for Terminal (e.g. C:\\Users\\...\\dev)"
                            );
                            if let Some(picked) =
                                browse_for_folder(window.hwnd() as crate::win32::HWND, &prompt)
                            {
                                let chosen = match validate_starting_dir(&picked) {
                                    Ok((disp, _, _)) => disp,
                                    Err(_) => picked.trim().to_string(),
                                };
                                controller.update_terminal_draft_and_prefs(
                                    &mut prefs, &chosen, None, None,
                                );
                                controller.terminal_error = None;
                                if let Ok(dir_j) = serde_json::to_string(&chosen) {
                                    let _ = webview.evaluate_script(&format!(
                                        "window.__setTerminalDir({});",
                                        dir_j
                                    ));
                                }
                                let json = controller.to_json();
                                let _ = webview
                                    .evaluate_script(&format!("window.__applyState({});", json));
                            }
                        }
                        IpcCommand::ApplyTerminalSetup {
                            starting_dir,
                            font_size,
                            line_height,
                        } => {
                            controller.update_terminal_draft_and_prefs(
                                &mut prefs,
                                &starting_dir,
                                font_size.as_deref(),
                                line_height.as_deref(),
                            );
                            let dir_res = validate_starting_dir(&controller.terminal_draft_dir);
                            let typo_res = validate_terminal_typography(
                                &controller.terminal_draft_font_size,
                                &controller.terminal_draft_line_height,
                            );
                            match (dir_res, typo_res) {
                                (Err(err), _) | (_, Err(err)) => {
                                    controller.terminal_error = Some(err.clone());
                                    controller.push_log(format!("✖ [Terminal] {}", err));
                                }
                                (Ok((disp, _, _)), Ok((sz, lh))) => {
                                    if !controller.terminal_saving {
                                        controller.terminal_saving = true;
                                        controller.terminal_error = None;
                                        apply_terminal_setup_async(
                                            disp,
                                            sz.to_string(),
                                            lh,
                                            controller.bus.clone(),
                                        );
                                    }
                                }
                            }
                            let json = controller.to_json();
                            let _ =
                                webview.evaluate_script(&format!("window.__applyState({});", json));
                        }
                        IpcCommand::OpenDir { app_id } => {
                            if let Some(item) =
                                controller.items.iter().find(|i| i.spec.id == app_id)
                            {
                                if let DetectionStatus::Installed { install_dir, .. } =
                                    &item.status
                                {
                                    let is_windows_apps = install_dir
                                        .to_ascii_lowercase()
                                        .contains(r"\windowsapps\");
                                    if is_windows_apps && app_id == "terminal" {
                                        let wt_dir = resolve_wt_settings_path()
                                            .parent()
                                            .map(|p| p.to_path_buf());
                                        if let Some(d) = wt_dir.filter(|d| d.is_dir()) {
                                            open_folder_in_explorer(&d.to_string_lossy());
                                        } else {
                                            open_folder_in_explorer(install_dir);
                                        }
                                    } else if is_windows_apps && app_id == "powershell" {
                                        let ps_dir = resolve_pwsh_profile_path()
                                            .parent()
                                            .map(|p| p.to_path_buf());
                                        if let Some(d) = ps_dir.filter(|d| d.is_dir()) {
                                            open_folder_in_explorer(&d.to_string_lossy());
                                        } else {
                                            open_folder_in_explorer(install_dir);
                                        }
                                    } else {
                                        open_folder_in_explorer(install_dir);
                                    }
                                }
                            }
                        }
                        IpcCommand::LaunchApp { app_id } => {
                            launch_app_by_id(&mut controller, &app_id);
                            let json = controller.to_json();
                            let _ =
                                webview.evaluate_script(&format!("window.__applyState({});", json));
                        }
                        IpcCommand::TogglePin { app_id } => {
                            controller.toggle_pin(&app_id);
                            prefs.pinned_apps = controller.pinned_apps.clone();
                            crate::i18n::save_prefs(&prefs);
                            if let Some(ref th) = tray_handle {
                                th.update_state(build_tray_state(&controller));
                            }
                            let json = controller.to_json();
                            let _ =
                                webview.evaluate_script(&format!("window.__applyState({});", json));
                        }
                        IpcCommand::SetPrefs {
                            lang,
                            theme,
                            minimize_to_tray,
                            auto_start,
                        } => {
                            if let Some(l) = lang.as_deref().and_then(crate::i18n::normalize_lang) {
                                crate::i18n::set_english(l == "en");
                                controller.lang = l.to_string();
                                prefs.lang = Some(l.to_string());
                                window.set_title(&window_title());
                                if let Some(ref th) = tray_handle {
                                    th.update_state(build_tray_state(&controller));
                                }
                            }
                            if let Some(t) = theme.as_deref().and_then(crate::i18n::normalize_theme)
                            {
                                controller.theme = t.to_string();
                                prefs.theme = Some(t.to_string());
                                window.set_theme(Some(theme_enum(t)));
                                let _ = webview.set_background_color(theme_background(t));
                            }
                            if let Some(m) = minimize_to_tray {
                                controller.minimize_to_tray = m;
                                prefs.minimize_to_tray = Some(m);
                            }
                            if let Some(a) = auto_start {
                                crate::tray::set_auto_start_enabled(a);
                                controller.auto_start = crate::tray::is_auto_start_enabled();
                            }
                            crate::i18n::save_prefs(&prefs);
                            let json = controller.to_json();
                            let _ =
                                webview.evaluate_script(&format!("window.__applyState({});", json));
                        }
                        IpcCommand::SelfUpdate => {
                            controller.trigger_self_update();
                            let json = controller.to_json();
                            let _ =
                                webview.evaluate_script(&format!("window.__applyState({});", json));
                        }
                        IpcCommand::WizardBrowse { current_dir } => {
                            let _ = current_dir;
                            let prompt = crate::tr!(
                                "Chọn thư mục cài đặt Laptop Setup",
                                "Choose install folder for Laptop Setup"
                            );
                            if let Some(picked) =
                                browse_for_folder(window.hwnd() as crate::win32::HWND, &prompt)
                            {
                                let normalized =
                                    normalize_selected_install_dir(&picked, "Laptop Setup");
                                controller.wizard_dir = normalized.clone();
                                if let Ok(dir_j) = serde_json::to_string(&normalized) {
                                    let _ = webview.evaluate_script(&format!(
                                        "window.__setWizardDir({});",
                                        dir_j
                                    ));
                                }
                                let json = controller.to_json();
                                let _ = webview
                                    .evaluate_script(&format!("window.__applyState({});", json));
                            }
                        }
                        IpcCommand::WizardInstall {
                            install_dir,
                            desktop_shortcut,
                            start_menu_shortcut,
                            auto_start,
                        } => {
                            if !controller.wizard_installing {
                                controller.wizard_dir = install_dir.clone();
                                controller.wizard_installing = true;
                                controller.wizard_error = None;
                                controller.wizard_uninstalled_notice = false;
                                controller.wizard_percent = 5;
                                crate::self_install::run_wizard_install_async(
                                    crate::self_install::WizardInstallOptions {
                                        install_dir,
                                        desktop_shortcut,
                                        start_menu_shortcut,
                                        auto_start,
                                    },
                                    controller.bus.clone(),
                                );
                                let json = controller.to_json();
                                let _ = webview
                                    .evaluate_script(&format!("window.__applyState({});", json));
                            }
                        }
                        IpcCommand::WizardCancel => {
                            if !controller.wizard_installing {
                                if let Some(ref dir) = temp_cleanup_dir {
                                    let _ = std::fs::remove_dir_all(dir);
                                }
                                *control_flow = ControlFlow::Exit;
                            }
                        }
                        IpcCommand::WizardOpenExisting => {
                            if crate::self_install::launch_existing_installation() {
                                if let Some(ref dir) = temp_cleanup_dir {
                                    let _ = std::fs::remove_dir_all(dir);
                                }
                                *control_flow = ControlFlow::Exit;
                            }
                        }
                        IpcCommand::WizardUninstall => {
                            if !controller.wizard_installing {
                                controller.wizard_installing = true;
                                controller.wizard_error = None;
                                controller.wizard_uninstalled_notice = false;
                                controller.wizard_percent = 10;
                                crate::self_install::run_wizard_uninstall_async(
                                    controller.bus.clone(),
                                );
                                let json = controller.to_json();
                                let _ = webview
                                    .evaluate_script(&format!("window.__applyState({});", json));
                            }
                        }
                        IpcCommand::InstallWinget => {
                            if controller.winget_version.is_none() {
                                crate::installer::ensure_winget_installed_async(
                                    controller.bus.clone(),
                                );
                            }
                        }
                        IpcCommand::CopyLogs => {
                            let all_logs: Vec<&str> =
                                controller.logs.iter().map(|s| s.as_str()).collect();
                            copy_to_clipboard(&all_logs.join("\r\n"));
                        }
                    }
                }
            }
            _ => {}
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_multi_app_dashboard_and_batch_queue() {
        let bus = EventBus::new();
        let mut ctrl = AppController::new(APPS, bus, "en", "dark", None);
        assert_eq!(ctrl.base_dir, r"C:\Installers");
        assert_eq!(ctrl.items[0].custom_dir, r"C:\Installers\Microsoft VS Code");
        let json = ctrl.to_json();
        assert!(json.contains("\"app_id\":\"vscode\""));
        assert!(json.contains("\"app_id\":\"anki\""));
        assert!(json.contains("\"app_id\":\"git\""));
        assert!(json.contains("\"app_id\":\"terminal\""));
        assert!(json.contains("\"app_id\":\"powershell\""));
        assert!(json.contains("\"app_id\":\"starship\""));
        assert!(json.contains("\"app_id\":\"steam\""));
        assert!(json.contains("\"app_id\":\"antigravity\""));
        assert!(json.contains("\"name\":\"Antigravity App\""));
        assert!(json.contains("\"winget_id\":\"Google.Antigravity\""));
        // Verify non-busy items can be queued when status is NotInstalled
        ctrl.items[0].status = DetectionStatus::NotInstalled;
        ctrl.items[1].status = DetectionStatus::NotInstalled;
        ctrl.job_queue.push_back(QueueJob::Install {
            app_id: "anki".into(),
            custom_dir: r"C:\Installers\Anki".into(),
            node_version: None,
        });
        ctrl.items[1].status = DetectionStatus::Queued;
        let queued_json = ctrl.to_json();
        assert!(queued_json.contains("\"status_kind\":\"queued\""));
        let html = build_html("en", "dark");
        assert!(html.contains("search-input"));
        assert!(html.contains("install_batch"));
        assert!(html.contains("uninstall_batch"));
        assert!(html.contains("id=\"app-logo\""));
        assert!(!html.contains("__LOGO_SYMBOL__"));
    }

    #[test]
    fn test_single_and_batch_uninstall_queue_and_failure_preserves_installed_state() {
        let bus = EventBus::new();
        let mut ctrl = AppController::new(APPS, bus.clone(), "en", "dark", None);

        // Mark vscode and steam as installed; git as not installed.
        ctrl.items[0].status = DetectionStatus::Installed {
            version: "1.96.2".to_string(),
            install_dir: r"C:\Installers\Microsoft VS Code".to_string(),
            exe_path: r"C:\Installers\Microsoft VS Code\Code.exe".to_string(),
            method: "registry".to_string(),
        };
        let steam_idx = ctrl
            .items
            .iter()
            .position(|i| i.spec.id == "steam")
            .expect("steam in catalog");
        ctrl.items[steam_idx].status = DetectionStatus::Installed {
            version: "2.10".to_string(),
            install_dir: r"C:\Installers\Steam".to_string(),
            exe_path: r"C:\Installers\Steam\steam.exe".to_string(),
            method: "registry".to_string(),
        };
        let git_idx = ctrl
            .items
            .iter()
            .position(|i| i.spec.id == "git")
            .expect("git in catalog");
        ctrl.items[git_idx].status = DetectionStatus::NotInstalled;

        // NotInstalled app cannot be enqueued for uninstall.
        assert!(!ctrl.enqueue_uninstall("git"));

        // Enqueue both installed apps: first becomes active Uninstalling, second QueuedUninstall.
        assert!(ctrl.enqueue_uninstall("vscode"));
        assert!(ctrl.enqueue_uninstall("steam"));
        assert_eq!(ctrl.active_job.as_deref(), Some("vscode"));
        assert!(matches!(
            ctrl.items[0].status,
            DetectionStatus::Uninstalling { .. }
        ));
        assert!(matches!(
            ctrl.items[steam_idx].status,
            DetectionStatus::QueuedUninstall
        ));
        let j1 = ctrl.to_json();
        assert!(j1.contains("\"status_kind\":\"uninstalling\""));
        assert!(j1.contains("\"status_kind\":\"queued_uninstall\""));

        // Simulate failed uninstall on vscode while still installed -> keeps Installed + error_text.
        bus.push(WorkerEvent::UninstallFinished {
            app_id: "vscode".to_string(),
            status: DetectionStatus::Installed {
                version: "1.96.2".to_string(),
                install_dir: r"C:\Installers\Microsoft VS Code".to_string(),
                exe_path: r"C:\Installers\Microsoft VS Code\Code.exe".to_string(),
                method: "registry".to_string(),
            },
            error: Some("UAC cancelled".to_string()),
        });
        assert!(ctrl.drain_worker_events());
        assert!(ctrl.items[0].status.is_installed());
        assert_eq!(ctrl.items[0].last_error.as_deref(), Some("UAC cancelled"));
        // Queue automatically pumped to steam.
        assert_eq!(ctrl.active_job.as_deref(), Some("steam"));
        assert!(matches!(
            ctrl.items[steam_idx].status,
            DetectionStatus::Uninstalling { .. }
        ));
        let j2 = ctrl.to_json();
        assert!(j2.contains("\"error_text\":\"UAC cancelled\""));

        // Simulate successful uninstall on steam -> NotInstalled, active_job cleared.
        bus.push(WorkerEvent::UninstallFinished {
            app_id: "steam".to_string(),
            status: DetectionStatus::NotInstalled,
            error: None,
        });
        assert!(ctrl.drain_worker_events());
        assert_eq!(ctrl.items[steam_idx].status, DetectionStatus::NotInstalled);
        assert_eq!(ctrl.active_job, None);
    }

    #[test]
    fn test_log_seq_increments_past_ring_buffer_cap() {
        let bus = EventBus::new();
        let mut ctrl = AppController::new(APPS, bus, "en", "dark", None);
        let start_seq = ctrl.log_seq;
        for i in 0..170 {
            ctrl.push_log(format!("line {}", i));
        }
        assert_eq!(ctrl.logs.len(), 160);
        assert_eq!(ctrl.log_seq, start_seq + 170);
        let json = ctrl.to_json();
        assert!(json.contains(&format!("\"log_seq\":{}", ctrl.log_seq)));
    }

    #[test]
    fn test_base_dir_initializes_item_dirs_and_serializes() {
        let bus = EventBus::new();
        let ctrl = AppController::new(APPS, bus, "en", "dark", Some(r#" "D:\Apps\" "#));
        assert_eq!(ctrl.base_dir, r"D:\Apps");
        assert_eq!(ctrl.items[0].custom_dir, r"D:\Apps\Microsoft VS Code");
        assert_eq!(ctrl.items[1].custom_dir, r"D:\Apps\Anki");
        let json = ctrl.to_json();
        assert!(json.contains("\"base_dir\":\"D:\\\\Apps\""));
    }

    #[test]
    fn test_uninstall_transition_resets_auto_filled_custom_dir_to_base_dir() {
        let bus = EventBus::new();
        let mut ctrl = AppController::new(APPS, bus.clone(), "en", "dark", None);
        let steam_idx = ctrl
            .items
            .iter()
            .position(|i| i.spec.id == "steam")
            .expect("steam in catalog");
        assert_eq!(ctrl.items[steam_idx].default_dir, r"C:\Installers\Steam");

        // Auto-detected existing Steam in an old folder
        bus.push(WorkerEvent::StatusUpdated {
            app_id: "steam".to_string(),
            status: DetectionStatus::Installed {
                version: "11.0".to_string(),
                install_dir: r"C:\Resources\Applications\Steam".to_string(),
                exe_path: r"C:\Resources\Applications\Steam\steam.exe".to_string(),
                method: "Windows Registry".to_string(),
            },
        });
        assert!(ctrl.drain_worker_events());
        assert_eq!(
            ctrl.items[steam_idx].custom_dir,
            r"C:\Resources\Applications\Steam"
        );
        assert!(!ctrl.items[steam_idx].user_customized_dir);

        // Silent watcher sees Steam was uninstalled -> custom_dir resets to default_dir
        bus.push(WorkerEvent::SilentScanCompleted(vec![(
            "steam",
            DetectionStatus::NotInstalled,
        )]));
        assert!(ctrl.drain_worker_events());
        assert_eq!(ctrl.items[steam_idx].custom_dir, r"C:\Installers\Steam");

        // Repeating the identical SilentScanCompleted emits zero UI updates
        bus.push(WorkerEvent::SilentScanCompleted(vec![(
            "steam",
            DetectionStatus::NotInstalled,
        )]));
        assert!(!ctrl.drain_worker_events());
    }

    #[test]
    fn test_user_customized_dir_preserved_across_uninstall_transition() {
        let bus = EventBus::new();
        let mut ctrl = AppController::new(APPS, bus.clone(), "en", "dark", None);
        let steam_idx = ctrl
            .items
            .iter()
            .position(|i| i.spec.id == "steam")
            .expect("steam in catalog");

        ctrl.items[steam_idx].custom_dir = r"D:\Games\Steam".to_string();
        ctrl.items[steam_idx].user_customized_dir = true;
        ctrl.items[steam_idx].status = DetectionStatus::Installed {
            version: "11.0".to_string(),
            install_dir: r"D:\Games\Steam".to_string(),
            exe_path: r"D:\Games\Steam\steam.exe".to_string(),
            method: "Windows Registry".to_string(),
        };

        bus.push(WorkerEvent::SilentScanCompleted(vec![(
            "steam",
            DetectionStatus::NotInstalled,
        )]));
        assert!(ctrl.drain_worker_events());
        assert_eq!(ctrl.items[steam_idx].custom_dir, r"D:\Games\Steam");
        assert!(ctrl.items[steam_idx].user_customized_dir);
    }

    #[test]
    fn test_git_identity_state_and_payload_serialization() {
        let bus = EventBus::new();
        let mut ctrl = AppController::new(APPS, bus.clone(), "vi", "dark", None);
        ctrl.set_initial_git_draft(Some("Draft Name"), Some("draft@example.com"));
        let json0 = ctrl.to_json();
        assert!(json0.contains("\"git_draft_name\":\"Draft Name\""));
        assert!(json0.contains("\"git_draft_email\":\"draft@example.com\""));
        assert!(json0.contains("\"git_user_name\":null"));
        assert!(json0.contains("\"git_config_saved_seq\":0"));

        bus.push(WorkerEvent::GitIdentityLoaded(GitIdentity {
            user_name: Some("Trần Tiên".to_string()),
            user_email: Some("tien@example.com".to_string()),
        }));
        assert!(ctrl.drain_worker_events());
        assert_eq!(ctrl.git_live.user_name.as_deref(), Some("Trần Tiên"));
        assert_eq!(ctrl.git_draft_email, "tien@example.com");

        ctrl.git_config_saving = true;
        bus.push(WorkerEvent::GitConfigSaveFinished(Ok(GitIdentity {
            user_name: Some("Trần Tiên".to_string()),
            user_email: Some("new@example.com".to_string()),
        })));
        assert!(ctrl.drain_worker_events());
        assert!(!ctrl.git_config_saving);
        assert_eq!(ctrl.git_config_saved_seq, 1);
        let json1 = ctrl.to_json();
        assert!(json1.contains("\"git_user_email\":\"new@example.com\""));
        assert!(json1.contains("\"git_config_saved_seq\":1"));
    }

    #[test]
    fn test_terminal_setup_state_and_payload_serialization() {
        let bus = EventBus::new();
        let mut ctrl = AppController::new(APPS, bus.clone(), "vi", "dark", None);
        ctrl.set_initial_terminal_draft(Some(r"%USERPROFILE%\dev"), Some(11), Some("1.3"));
        let json0 = ctrl.to_json();
        assert!(json0.contains("\"terminal_font_ok\":false"));
        assert!(json0.contains("\"terminal_saved_seq\":0"));
        assert!(json0.contains("\"terminal_draft_font_size\":\"11\""));
        assert!(json0.contains("\"terminal_draft_line_height\":\"1.3\""));
        assert!(json0.contains("\"is_msix\":true"));

        ctrl.terminal_saving = true;
        bus.push(WorkerEvent::TerminalSetupSaveFinished(Ok(
            TerminalSetupStatus {
                font_installed: true,
                starship_profile_configured: true,
                wt_profile_configured: true,
                dev_dir_exists: true,
                starting_dir: r"%USERPROFILE%\dev".to_string(),
                font_size: 11,
                line_height: "1.3".to_string(),
            },
        )));
        assert!(ctrl.drain_worker_events());
        assert!(!ctrl.terminal_saving);
        assert_eq!(ctrl.terminal_saved_seq, 1);
        let json1 = ctrl.to_json();
        assert!(json1.contains("\"terminal_font_ok\":true"));
        assert!(json1.contains("\"terminal_starship_ok\":true"));
        assert!(json1.contains("\"terminal_wt_ok\":true"));
        assert!(json1.contains("\"terminal_dev_dir_ok\":true"));
        assert!(json1.contains("\"terminal_saved_seq\":1"));
    }

    #[test]
    fn test_toggle_pin_persists_and_serializes() {
        let bus = EventBus::new();
        let mut ctrl = AppController::new(APPS, bus, "vi", "dark", None);
        assert!(ctrl.toggle_pin("vscode"));
        assert!(ctrl.toggle_pin("terminal"));
        let json = ctrl.to_json();
        assert!(json.contains("\"pinned_apps\":[\"vscode\",\"terminal\"]"));
        assert!(json.contains("\"pinned\":true"));

        assert!(!ctrl.toggle_pin("vscode"));
        assert_eq!(ctrl.pinned_apps, vec!["terminal".to_string()]);
    }

    #[test]
    fn test_custom_dir_supported_flags_in_dashboard_payload() {
        let bus = EventBus::new();
        let ctrl = AppController::new(APPS, bus, "en", "dark", None);
        let payload: serde_json::Value =
            serde_json::from_str(&ctrl.to_json()).expect("valid dashboard json");
        let apps = payload["apps"].as_array().expect("apps array");

        let is_supported = |id: &str| {
            apps.iter()
                .find(|a| a["app_id"] == id)
                .and_then(|a| a["custom_dir_supported"].as_bool())
                .unwrap_or_else(|| panic!("missing app_id {id}"))
        };

        for id in ["winrar", "qbittorrent", "telegram", "crystaldiskinfo", "vlc"] {
            assert!(is_supported(id), "expected custom_dir_supported=true for {id}");
        }
        for id in [
            "foxit-pdf-reader",
            "zalo",
            "google-drive",
            "mumuplayer",
            "fnm",
            "pnpm",
        ] {
            assert!(
                !is_supported(id),
                "expected custom_dir_supported=false for {id}"
            );
        }
    }

    #[test]
    fn test_batch_install_confirmation_modal_present_in_html() {
        for lang in ["vi", "en"] {
            let html = build_html(lang, "dark");
            assert!(html.contains(r#"id="install-modal""#));
            assert!(html.contains(r#"id="btn-install-confirm""#));
            assert!(html.contains("openInstallModal"));
            assert!(html.contains("confirmInstallBatchTitle"));
        }
    }
}
