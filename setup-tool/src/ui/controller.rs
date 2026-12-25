use super::protocol::{AppCardPayload, DashboardPayload, OverlayAppItem, OverlayPayload};
use crate::catalog::{AppSpec, InstallerKind, DEFAULT_BASE_DIR};
use crate::detector::DetectionStatus;
use crate::installer::{
    install_app_async, query_git_identity_async, scan_all_async, validate_git_identity, EventBus,
    GitIdentity, HintMap, WorkerEvent,
};
use crate::terminal_setup::{
    TerminalSetupStatus, DEFAULT_DEV_DIR, DEFAULT_FONT_SIZE, DEFAULT_LINE_HEIGHT,
};
use crate::updater::{
    check_self_update_async, perform_self_update_async, SelfUpdateState, APP_VERSION,
};
use crate::win32::{launch_executable_with_args, open_folder_in_explorer};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};


pub(super) struct AppItemState {
    pub(super) spec: &'static AppSpec,
    pub(super) default_dir: String,
    pub(super) custom_dir: String,
    pub(super) user_customized_dir: bool,
    pub(super) status: DetectionStatus,
    pub(super) pre_queue_status: Option<DetectionStatus>,
    pub(super) available_version: Option<String>,
    pub(super) last_error: Option<String>,
}

pub(super) enum QueueJob {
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

pub(super) struct AppController {
    pub(super) lang: String,
    pub(super) theme: String,
    pub(super) base_dir: String,
    pub(super) items: Vec<AppItemState>,
    pub(super) hints: HintMap,
    pub(super) job_queue: VecDeque<QueueJob>,
    pub(super) active_job: Option<String>,
    pub(super) self_update: SelfUpdateState,
    pub(super) should_exit: bool,
    pub(super) winget_checked: bool,
    pub(super) winget_version: Option<String>,
    pub(super) winget_auto_attempted: bool,
    pub(super) git_live: GitIdentity,
    pub(super) git_draft_name: String,
    pub(super) git_draft_email: String,
    pub(super) git_config_saving: bool,
    pub(super) git_config_error: Option<String>,
    pub(super) git_config_saved_seq: u64,
    pub(super) terminal_live: TerminalSetupStatus,
    pub(super) terminal_draft_dir: String,
    pub(super) terminal_draft_font_size: String,
    pub(super) terminal_draft_line_height: String,
    pub(super) terminal_saving: bool,
    pub(super) terminal_error: Option<String>,
    pub(super) terminal_saved_seq: u64,
    pub(super) pinned_apps: Vec<String>,
    pub(super) minimize_to_tray: bool,
    pub(super) auto_start: bool,
    pub(super) overlay_enabled: bool,
    pub(super) overlay_collapsed: bool,
    pub(super) create_desktop_shortcuts: bool,
    pub(super) setup_mode: bool,
    pub(super) wizard_dir: String,
    pub(super) wizard_installing: bool,
    pub(super) wizard_step: Option<String>,
    pub(super) wizard_percent: u8,
    pub(super) wizard_error: Option<String>,
    pub(super) wizard_installed: bool,
    pub(super) wizard_installed_dir: Option<String>,
    pub(super) wizard_installed_version: Option<String>,
    pub(super) wizard_uninstalled_notice: bool,
    pub(super) logs: VecDeque<String>,
    pub(super) log_seq: u64,
    pub(super) bus: EventBus,
}

impl AppController {
    pub(super) fn new(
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
                    pre_queue_status: None,
                    available_version: None,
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
            overlay_enabled: true,
            overlay_collapsed: false,
            create_desktop_shortcuts: false,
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

    pub(super) fn set_initial_git_draft(&mut self, name: Option<&str>, email: Option<&str>) {
        self.git_draft_name = name.unwrap_or("").trim().to_string();
        self.git_draft_email = email.unwrap_or("").trim().to_string();
    }

    pub(super) fn update_git_draft_and_prefs(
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

    pub(super) fn set_initial_terminal_draft(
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

    pub(super) fn set_initial_pinned(&mut self, saved: &[String]) {
        self.pinned_apps = saved
            .iter()
            .filter(|id| self.items.iter().any(|i| i.spec.id == id.as_str()))
            .cloned()
            .collect();
    }

    pub(super) fn toggle_pin(&mut self, app_id: &str) -> bool {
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

    pub(super) fn update_terminal_draft_and_prefs(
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

    pub(super) fn sync_hints(&self) {
        if let Ok(mut guard) = self.hints.lock() {
            for item in &self.items {
                guard.insert(item.spec.id, item.custom_dir.clone());
            }
        }
    }

    fn apply_detection_status(item: &mut AppItemState, status: DetectionStatus) -> bool {
        let mut changed = item.status != status;
        match &status {
            DetectionStatus::Installed {
                version,
                install_dir,
                ..
            } => {
                if let Some(ref avail) = item.available_version {
                    if !crate::installer::is_upgrade_newer(version, avail) {
                        item.available_version = None;
                        changed = true;
                    }
                }
                if !item.user_customized_dir {
                    let cleaned = install_dir.trim_end_matches(['\\', '/']);
                    if !cleaned.is_empty() && item.custom_dir != cleaned {
                        item.custom_dir = cleaned.to_string();
                        changed = true;
                    }
                }
            }
            DetectionStatus::NotInstalled => {
                if item.available_version.is_some() {
                    item.available_version = None;
                    changed = true;
                }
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

    pub(super) fn push_log(&mut self, msg: String) {
        self.logs.push_back(msg);
        self.log_seq += 1;
        while self.logs.len() > 160 {
            self.logs.pop_front();
        }
    }

    pub(super) fn trigger_scan_all(&mut self) {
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
        crate::installer::check_winget_upgrades_async(self.bus.clone());
    }

    pub(super) fn trigger_self_update(&mut self) {
        if self.self_update.updating {
            return;
        }
        self.self_update.updating = true;
        self.self_update.error = None;
        perform_self_update_async(self.bus.clone());
    }

    pub(super) fn enqueue_install(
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
        item.pre_queue_status = Some(item.status.clone());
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

    pub(super) fn enqueue_uninstall(&mut self, app_id: &str) -> bool {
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
        item.pre_queue_status = Some(item.status.clone());
        item.status = DetectionStatus::QueuedUninstall;
        self.job_queue.push_back(QueueJob::Uninstall {
            app_id: app_id.to_string(),
            install_dir_hint,
        });
        self.pump_job_queue();
        true
    }

    pub(super) fn cancel_queued(&mut self, app_id: &str) -> bool {
        let Some(item) = self.items.iter_mut().find(|i| i.spec.id == app_id) else {
            return false;
        };
        if !matches!(
            item.status,
            DetectionStatus::Queued | DetectionStatus::QueuedUninstall
        ) {
            return false;
        }
        self.job_queue.retain(|job| match job {
            QueueJob::Install { app_id: id, .. } | QueueJob::Uninstall { app_id: id, .. } => {
                id != app_id
            }
        });
        let restored = item
            .pre_queue_status
            .take()
            .unwrap_or(DetectionStatus::NotInstalled);
        let name = item.spec.name;
        item.status = restored;
        self.push_log(crate::tr!(
            "○ [{}] Đã hủy khỏi hàng đợi.",
            "○ [{}] Removed from queue.",
            name
        ));
        true
    }

    pub(super) fn cancel_all_queued(&mut self) -> usize {
        let queued_ids: Vec<String> = self
            .job_queue
            .drain(..)
            .map(|job| match job {
                QueueJob::Install { app_id, .. } | QueueJob::Uninstall { app_id, .. } => app_id,
            })
            .collect();
        let mut count = 0;
        for id in queued_ids {
            if let Some(item) = self.items.iter_mut().find(|i| i.spec.id == id) {
                if matches!(
                    item.status,
                    DetectionStatus::Queued | DetectionStatus::QueuedUninstall
                ) {
                    item.status = item
                        .pre_queue_status
                        .take()
                        .unwrap_or(DetectionStatus::NotInstalled);
                    count += 1;
                }
            }
        }
        if count > 0 {
            self.push_log(crate::tr!(
                "○ Đã hủy {} tác vụ đang chờ trong hàng đợi.",
                "○ Cancelled {} queued task(s).",
                count
            ));
        }
        count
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
                        item.pre_queue_status = None;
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
                            self.create_desktop_shortcuts,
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
                        item.pre_queue_status = None;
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

    pub(super) fn drain_worker_events(&mut self) -> bool {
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
                WorkerEvent::UpgradesChecked(map) => {
                    let mut found_count = 0usize;
                    for item in &mut self.items {
                        let next_avail = match (&item.status, map.get(item.spec.id)) {
                            (DetectionStatus::Installed { version, .. }, Some(avail))
                                if crate::installer::is_upgrade_newer(version, avail) =>
                            {
                                found_count += 1;
                                Some(avail.clone())
                            }
                            _ => None,
                        };
                        if item.available_version != next_avail {
                            item.available_version = next_avail;
                            dirty = true;
                        }
                    }
                    if found_count > 0 {
                        self.push_log(crate::tr!(
                            "↑ Phát hiện {} ứng dụng đã cài có bản cập nhật mới qua Winget.",
                            "↑ Found {} installed app(s) with updates available via Winget.",
                            found_count
                        ));
                        dirty = true;
                    }
                }
            }
        }
        if hints_dirty {
            self.sync_hints();
        }
        dirty
    }

    pub(super) fn to_json(&self) -> String {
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
                available_version: item.available_version.as_deref(),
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
            overlay_enabled: self.overlay_enabled,
            create_desktop_shortcuts: self.create_desktop_shortcuts,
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

    #[cfg(test)]
    pub(super) fn build_overlay_json(&self) -> String {
        self.build_overlay_json_with_max_grid_height(348)
    }

    pub(super) fn build_overlay_json_with_max_grid_height(&self, max_grid_height: u32) -> String {
        let pinned_items: Vec<OverlayAppItem<'_>> = self
            .pinned_apps
            .iter()
            .filter_map(|pid| {
                self.items
                    .iter()
                    .find(|i| i.spec.id == pid.as_str())
                    .map(|i| OverlayAppItem {
                        app_id: i.spec.id,
                        name: i.spec.name,
                        icon_svg: i.spec.icon_svg,
                        installed: i.status.is_installed(),
                        pinned: true,
                    })
            })
            .collect();

        let (using_fallback, apps) = if pinned_items.is_empty() {
            let installed_items = self
                .items
                .iter()
                .filter(|i| i.status.is_installed())
                .map(|i| OverlayAppItem {
                    app_id: i.spec.id,
                    name: i.spec.name,
                    icon_svg: i.spec.icon_svg,
                    installed: true,
                    pinned: false,
                })
                .collect();
            (true, installed_items)
        } else {
            (false, pinned_items)
        };

        let payload = OverlayPayload {
            lang: &self.lang,
            theme: &self.theme,
            collapsed: self.overlay_collapsed,
            using_fallback,
            max_grid_height,
            apps,
        };
        serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_string())
    }
}


#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum LaunchStep {
    Exe {
        target: String,
        args: Option<String>,
        working_dir: Option<String>,
    },
    OpenFolder(String),
}

pub(super) fn build_launch_steps(app_id: &str, exe_path: &str, install_dir: &str) -> Vec<LaunchStep> {
    let exe_p = std::path::Path::new(exe_path);
    let inst_p = std::path::Path::new(install_dir);
    let exe_dir = exe_p
        .parent()
        .map(|p| p.to_string_lossy().to_string())
        .filter(|s| !s.trim().is_empty())
        .or_else(|| (!install_dir.trim().is_empty()).then(|| install_dir.to_string()));

    match app_id {
        "terminal" => vec![
            LaunchStep::Exe {
                target: "wt.exe".to_string(),
                args: None,
                working_dir: None,
            },
            LaunchStep::Exe {
                target: r"shell:AppsFolder\Microsoft.WindowsTerminal_8wekyb3d8bbwe!App".to_string(),
                args: None,
                working_dir: None,
            },
            LaunchStep::Exe {
                target: exe_path.to_string(),
                args: None,
                working_dir: None,
            },
        ],
        "powershell" => vec![
            LaunchStep::Exe {
                target: "pwsh.exe".to_string(),
                args: None,
                working_dir: None,
            },
            LaunchStep::Exe {
                target: exe_path.to_string(),
                args: None,
                working_dir: None,
            },
        ],
        "starship" | "fnm" | "pnpm" => vec![
            LaunchStep::Exe {
                target: "wt.exe".to_string(),
                args: None,
                working_dir: None,
            },
            LaunchStep::Exe {
                target: "pwsh.exe".to_string(),
                args: None,
                working_dir: None,
            },
            LaunchStep::Exe {
                target: "powershell.exe".to_string(),
                args: None,
                working_dir: None,
            },
            LaunchStep::Exe {
                target: "cmd.exe".to_string(),
                args: None,
                working_dir: None,
            },
        ],
        "git" => {
            let bash = inst_p.join("git-bash.exe");
            let alt_bash = exe_p
                .parent()
                .and_then(|p| p.parent())
                .map(|p| p.join("git-bash.exe"));
            if bash.is_file() {
                vec![LaunchStep::Exe {
                    target: bash.to_string_lossy().to_string(),
                    args: None,
                    working_dir: Some(install_dir.to_string()),
                }]
            } else if let Some(b) = alt_bash.filter(|p| p.is_file()) {
                let wd = b.parent().map(|p| p.to_string_lossy().to_string());
                vec![LaunchStep::Exe {
                    target: b.to_string_lossy().to_string(),
                    args: None,
                    working_dir: wd,
                }]
            } else {
                vec![LaunchStep::OpenFolder(install_dir.to_string())]
            }
        }
        "discord" => {
            let mut steps = Vec::new();
            let update_exe = inst_p.join("Update.exe");
            if update_exe.is_file() && !inst_p.join(".dead").exists() {
                steps.push(LaunchStep::Exe {
                    target: update_exe.to_string_lossy().to_string(),
                    args: Some("--processStart Discord.exe".to_string()),
                    working_dir: exe_dir.clone(),
                });
            }
            let is_update_exe = exe_p
                .file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.eq_ignore_ascii_case("update.exe"))
                .unwrap_or(false);
            if !is_update_exe {
                steps.push(LaunchStep::Exe {
                    target: exe_path.to_string(),
                    args: None,
                    working_dir: exe_dir,
                });
            }
            steps
        }
        _ => vec![LaunchStep::Exe {
            target: exe_path.to_string(),
            args: None,
            working_dir: exe_dir,
        }],
    }
}

pub(super) fn launch_app_by_id(controller: &mut AppController, app_id: &str) {
    let Some(idx) = controller.items.iter().position(|i| i.spec.id == app_id) else {
        return;
    };
    let (spec, custom_dir, mut exe_path, mut install_dir) = match &controller.items[idx].status {
        DetectionStatus::Installed {
            exe_path,
            install_dir,
            ..
        } => (
            controller.items[idx].spec,
            controller.items[idx].custom_dir.clone(),
            exe_path.clone(),
            install_dir.clone(),
        ),
        _ => return,
    };
    let app_name = spec.name;

    if !matches!(app_id, "terminal" | "powershell" | "starship" | "fnm" | "pnpm")
        && !std::path::Path::new(&exe_path).is_file()
    {
        let refreshed = crate::detector::detect_app(spec, Some(&custom_dir));
        AppController::apply_detection_status(&mut controller.items[idx], refreshed.clone());
        controller.sync_hints();
        match refreshed {
            DetectionStatus::Installed {
                exe_path: new_exe,
                install_dir: new_dir,
                ..
            } => {
                exe_path = new_exe;
                install_dir = new_dir;
            }
            _ => {
                controller.push_log(crate::tr!(
                    "✖ {} không còn được cài đặt trên máy.",
                    "✖ {} is no longer installed on this PC.",
                    app_name
                ));
                return;
            }
        }
    }

    let steps = build_launch_steps(app_id, &exe_path, &install_dir);
    let launched = steps.into_iter().any(|step| match step {
        LaunchStep::Exe {
            target,
            args,
            working_dir,
        } => launch_executable_with_args(&target, args.as_deref(), working_dir.as_deref()),
        LaunchStep::OpenFolder(dir) => {
            open_folder_in_explorer(&dir);
            true
        }
    });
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

pub(super) fn build_tray_state(controller: &AppController) -> crate::tray::TrayMenuState {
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
        overlay_enabled: controller.overlay_enabled,
        pinned,
    }
}

#[cfg(test)]
mod tests {
    use super::super::build_html;
    use super::*;
    use crate::catalog::APPS;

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
        assert!(json.contains("\"app_id\":\"obsidian\""));
        assert!(json.contains("\"name\":\"Obsidian\""));
        assert!(json.contains("\"winget_id\":\"Obsidian.Obsidian\""));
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
    fn test_build_overlay_json_uses_pinned_or_falls_back_to_installed() {
        let bus = EventBus::new();
        let mut ctrl = AppController::new(APPS, bus, "vi", "dark", None);

        let vscode_idx = ctrl.items.iter().position(|i| i.spec.id == "vscode").unwrap();
        let git_idx = ctrl.items.iter().position(|i| i.spec.id == "git").unwrap();
        let steam_idx = ctrl.items.iter().position(|i| i.spec.id == "steam").unwrap();

        ctrl.items[vscode_idx].status = DetectionStatus::Installed {
            version: "1.96.0".into(),
            install_dir: r"C:\Installers\Microsoft VS Code".into(),
            exe_path: r"C:\Installers\Microsoft VS Code\Code.exe".into(),
            method: "registry".into(),
        };
        ctrl.items[git_idx].status = DetectionStatus::Installed {
            version: "2.48.0".into(),
            install_dir: r"C:\Installers\Git".into(),
            exe_path: r"C:\Installers\Git\cmd\git.exe".into(),
            method: "registry".into(),
        };
        ctrl.items[steam_idx].status = DetectionStatus::NotInstalled;

        // When no apps are pinned, fallback shows all installed apps.
        let fallback_val: serde_json::Value =
            serde_json::from_str(&ctrl.build_overlay_json()).expect("valid overlay json");
        assert_eq!(fallback_val["using_fallback"], true);
        assert_eq!(fallback_val["lang"], "vi");
        assert_eq!(fallback_val["theme"], "dark");
        let fb_apps = fallback_val["apps"].as_array().unwrap();
        assert_eq!(fb_apps.len(), 2);
        assert!(fb_apps.iter().all(|a| a["installed"] == true && a["pinned"] == false));

        // When pinned apps exist, preserve pin order and include installed state.
        ctrl.toggle_pin("steam");
        ctrl.toggle_pin("vscode");
        let pinned_val: serde_json::Value =
            serde_json::from_str(&ctrl.build_overlay_json()).expect("valid overlay json");
        assert_eq!(pinned_val["using_fallback"], false);
        let p_apps = pinned_val["apps"].as_array().unwrap();
        assert_eq!(p_apps.len(), 2);
        assert_eq!(p_apps[0]["app_id"], "steam");
        assert_eq!(p_apps[0]["installed"], false);
        assert_eq!(p_apps[0]["pinned"], true);
        assert_eq!(p_apps[1]["app_id"], "vscode");
        assert_eq!(p_apps[1]["installed"], true);
        assert_eq!(p_apps[1]["pinned"], true);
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

        for id in ["winrar", "qbittorrent", "telegram", "crystaldiskinfo", "vlc", "obsidian"] {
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
            assert!(!html.contains("/*__APP_JS__*/"), "APP_JS placeholder must be replaced");
            assert!(html.contains(r#"id="install-modal""#));
            assert!(html.contains(r#"id="btn-install-confirm""#));
            assert!(html.contains(r#"id="btn-cancel-queue""#));
            assert!(html.contains(r#"id="chk-create-desktop-icons""#));
            assert!(html.contains("openInstallModal"));
            assert!(html.contains("confirmInstallBatchTitle"));
            assert!(html.contains("userEditedTermInputs.delete('dir')"));
        }
    }

    #[test]
    fn test_create_desktop_shortcuts_defaults_false_in_dashboard_payload() {
        let bus = EventBus::new();
        let mut ctrl = AppController::new(APPS, bus, "en", "dark", None);
        let p0: serde_json::Value = serde_json::from_str(&ctrl.to_json()).unwrap();
        assert_eq!(p0["create_desktop_shortcuts"], false);

        ctrl.create_desktop_shortcuts = true;
        let p1: serde_json::Value = serde_json::from_str(&ctrl.to_json()).unwrap();
        assert_eq!(p1["create_desktop_shortcuts"], true);
    }

    #[test]
    fn test_cancel_queued_single_and_all_restores_previous_status() {
        let bus = EventBus::new();
        let mut ctrl = AppController::new(APPS, bus, "en", "dark", None);

        let vscode_idx = ctrl.items.iter().position(|i| i.spec.id == "vscode").unwrap();
        let git_idx = ctrl.items.iter().position(|i| i.spec.id == "git").unwrap();
        let steam_idx = ctrl.items.iter().position(|i| i.spec.id == "steam").unwrap();
        let anki_idx = ctrl.items.iter().position(|i| i.spec.id == "anki").unwrap();

        let git_installed = DetectionStatus::Installed {
            version: "2.50.0".to_string(),
            install_dir: r"C:\Installers\Git".to_string(),
            exe_path: r"C:\Installers\Git\cmd\git.exe".to_string(),
            method: "registry".to_string(),
        };
        let anki_installed = DetectionStatus::Installed {
            version: "26.10".to_string(),
            install_dir: r"C:\Installers\Anki".to_string(),
            exe_path: r"C:\Installers\Anki\anki.exe".to_string(),
            method: "registry".to_string(),
        };
        ctrl.items[vscode_idx].status = DetectionStatus::NotInstalled;
        ctrl.items[git_idx].status = git_installed.clone();
        ctrl.items[steam_idx].status = DetectionStatus::NotInstalled;
        ctrl.items[anki_idx].status = anki_installed.clone();

        // First job becomes active (cannot be cancelled via cancel_queued)
        ctrl.enqueue_install("vscode", r"C:\Installers\Microsoft VS Code".into(), None, false);
        assert!(!ctrl.cancel_queued("vscode"));

        // Next three jobs stay queued
        ctrl.enqueue_install("git", r"C:\Installers\Git".into(), None, false);
        ctrl.enqueue_install("steam", r"C:\Installers\Steam".into(), None, false);
        assert!(ctrl.enqueue_uninstall("anki"));

        // Cancel single queued reinstall -> restores exact Installed status
        assert!(ctrl.cancel_queued("git"));
        assert_eq!(ctrl.items[git_idx].status, git_installed);

        // Cancel remaining queued jobs (steam install + anki uninstall)
        assert_eq!(ctrl.cancel_all_queued(), 2);
        assert_eq!(ctrl.items[steam_idx].status, DetectionStatus::NotInstalled);
        assert_eq!(ctrl.items[anki_idx].status, anki_installed);
        assert!(ctrl.job_queue.is_empty());
    }

    #[test]
    fn test_upgrades_checked_sets_and_clears_available_version() {
        let bus = EventBus::new();
        let mut ctrl = AppController::new(APPS, bus.clone(), "en", "dark", None);
        let idx = ctrl.items.iter().position(|i| i.spec.id == "starship").unwrap();
        ctrl.items[idx].status = DetectionStatus::Installed {
            version: "1.28.0".to_string(),
            install_dir: r"C:\Installers\Starship".to_string(),
            exe_path: r"C:\Installers\Starship\bin\starship.exe".to_string(),
            method: "registry".to_string(),
        };

        let mut map = HashMap::new();
        map.insert("starship".to_string(), "1.28.1".to_string());
        map.insert("winrar".to_string(), "7.30.0".to_string()); // not installed -> ignored
        bus.push(WorkerEvent::UpgradesChecked(map));
        assert!(ctrl.drain_worker_events());
        assert_eq!(ctrl.items[idx].available_version.as_deref(), Some("1.28.1"));
        assert!(ctrl.to_json().contains("\"available_version\":\"1.28.1\""));

        // Once updated to 1.28.1, available_version clears automatically
        bus.push(WorkerEvent::StatusUpdated {
            app_id: "starship".to_string(),
            status: DetectionStatus::Installed {
                version: "1.28.1".to_string(),
                install_dir: r"C:\Installers\Starship".to_string(),
                exe_path: r"C:\Installers\Starship\bin\starship.exe".to_string(),
                method: "registry".to_string(),
            },
        });
        assert!(ctrl.drain_worker_events());
        assert_eq!(ctrl.items[idx].available_version, None);
    }

    #[test]
    fn test_build_launch_steps_for_discord_cli_tools_and_nested_gui_apps() {
        // Discord with Squirrel Update.exe on disk
        let tmp = std::env::temp_dir().join(format!("laptop-setup-discord-launch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let app_dir = tmp.join("app-1.0.9175");
        std::fs::create_dir_all(&app_dir).unwrap();
        let update_exe = tmp.join("Update.exe");
        let discord_exe = app_dir.join("Discord.exe");
        std::fs::write(&update_exe, b"MZ").unwrap();
        std::fs::write(&discord_exe, b"MZ").unwrap();

        let discord_steps = build_launch_steps(
            "discord",
            &discord_exe.to_string_lossy(),
            &tmp.to_string_lossy(),
        );
        assert_eq!(
            discord_steps,
            vec![
                LaunchStep::Exe {
                    target: update_exe.to_string_lossy().to_string(),
                    args: Some("--processStart Discord.exe".to_string()),
                    working_dir: Some(app_dir.to_string_lossy().to_string()),
                },
                LaunchStep::Exe {
                    target: discord_exe.to_string_lossy().to_string(),
                    args: None,
                    working_dir: Some(app_dir.to_string_lossy().to_string()),
                },
            ]
        );
        let _ = std::fs::remove_dir_all(&tmp);

        // CLI tools open a terminal instead of flashing and closing
        for tool in ["starship", "fnm", "pnpm"] {
            let steps = build_launch_steps(tool, r"C:\bin\tool.exe", r"C:\bin");
            assert!(matches!(steps.first(), Some(LaunchStep::Exe { target, .. }) if target == "wt.exe"));
            assert!(steps.iter().any(|s| matches!(s, LaunchStep::Exe { target, .. } if target == "cmd.exe")));
        }

        // Terminal includes shell:AppsFolder fallback
        let term_steps = build_launch_steps(
            "terminal",
            r"C:\Program Files\WindowsApps\WT\WindowsTerminal.exe",
            r"C:\Program Files\WindowsApps\WT",
        );
        assert!(term_steps.iter().any(|s| matches!(
            s,
            LaunchStep::Exe { target, .. } if target == r"shell:AppsFolder\Microsoft.WindowsTerminal_8wekyb3d8bbwe!App"
        )));

        // Nested GUI executable uses its own parent directory as working_dir
        let mumu_steps = build_launch_steps(
            "mumuplayer",
            r"C:\Resources\Applications\MuMuPlayerGlobal\nx_main\MuMuNxMain.exe",
            r"C:\Resources\Applications\MuMuPlayerGlobal",
        );
        assert_eq!(
            mumu_steps,
            vec![LaunchStep::Exe {
                target: r"C:\Resources\Applications\MuMuPlayerGlobal\nx_main\MuMuNxMain.exe".to_string(),
                args: None,
                working_dir: Some(r"C:\Resources\Applications\MuMuPlayerGlobal\nx_main".to_string()),
            }]
        );
    }
}