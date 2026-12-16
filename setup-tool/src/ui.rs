use crate::catalog::{AppSpec, APPS, DEFAULT_BASE_DIR};
use crate::detector::{normalize_selected_install_dir, DetectionStatus};
use crate::installer::{
    bootstrap_webview2, install_app_async, scan_all_async, start_background_app_watcher,
    trigger_silent_scan_async, EventBus, HintMap, WorkerEvent,
};
use crate::updater::{
    check_self_update_async, perform_self_update_async, start_background_update_watcher,
    SelfUpdateState, APP_VERSION,
};
use crate::win32::{
    ask_install_webview2, browse_for_folder, copy_to_clipboard, is_webview2_installed,
    open_folder_in_explorer,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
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
}

#[derive(Debug, Deserialize)]
struct BatchInstallTarget {
    app_id: String,
    custom_dir: String,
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
        user_edited: bool,
    },
    InstallBatch {
        targets: Vec<BatchInstallTarget>,
    },
    OpenDir {
        app_id: String,
    },
    SelfUpdate,
    SetPrefs {
        lang: Option<String>,
        theme: Option<String>,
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
}

struct AppController {
    lang: String,
    theme: String,
    base_dir: String,
    items: Vec<AppItemState>,
    hints: HintMap,
    install_queue: VecDeque<(String, String)>,
    active_install: Option<String>,
    self_update: SelfUpdateState,
    should_exit: bool,
    winget_checked: bool,
    winget_version: Option<String>,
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
                }
            })
            .collect();

        let ctrl = Self {
            lang: lang.to_string(),
            theme: theme.to_string(),
            base_dir,
            items,
            hints: Arc::new(Mutex::new(HashMap::new())),
            install_queue: VecDeque::new(),
            active_install: None,
            self_update: SelfUpdateState::default(),
            should_exit: false,
            winget_checked: false,
            winget_version: None,
            logs,
            log_seq: 1,
            bus,
        };
        ctrl.sync_hints();
        ctrl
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
            DetectionStatus::NotInstalled
                if !item.user_customized_dir && item.custom_dir != item.default_dir =>
            {
                item.custom_dir = item.default_dir.clone();
                changed = true;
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
            if matches!(
                item.status,
                DetectionStatus::Queued | DetectionStatus::Installing { .. }
            ) {
                continue;
            }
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

    fn enqueue_install(&mut self, app_id: &str, custom_dir: String, user_edited: bool) {
        let Some(item) = self.items.iter_mut().find(|i| i.spec.id == app_id) else {
            return;
        };
        if item.status.is_busy() {
            return;
        }
        if user_edited {
            item.user_customized_dir = true;
        }
        item.custom_dir = custom_dir.clone();
        item.status = DetectionStatus::Queued;
        self.install_queue.push_back((app_id.to_string(), custom_dir));
        self.sync_hints();
        self.pump_install_queue();
    }

    fn pump_install_queue(&mut self) {
        if self.active_install.is_some() {
            return;
        }
        while let Some((next_id, next_dir)) = self.install_queue.pop_front() {
            if let Some(item) = self.items.iter_mut().find(|i| i.spec.id == next_id) {
                self.active_install = Some(next_id);
                item.status = DetectionStatus::Installing {
                    step: crate::tr!("Đang chuẩn bị trình cài đặt...", "Preparing the installer..."),
                    percent: Some(1),
                };
                install_app_async(
                    item.spec,
                    next_dir,
                    item.default_dir.clone(),
                    item.user_customized_dir,
                    self.bus.clone(),
                );
                break;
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
                            if Self::apply_detection_status(item, status) {
                                dirty = true;
                                hints_dirty = true;
                                if was_installed && !now_installed {
                                    transition_logs.push(crate::tr!(
                                        "○ Phát hiện {} đã được gỡ cài đặt.",
                                        "○ Detected {} was uninstalled.",
                                        item.spec.name
                                    ));
                                } else if !was_installed && now_installed {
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
                WorkerEvent::Log(line) => {
                    self.push_log(line);
                    dirty = true;
                }
                WorkerEvent::InstallFinished { app_id, status } => {
                    if let Some(item) = self.items.iter_mut().find(|i| i.spec.id == app_id) {
                        Self::apply_detection_status(item, status);
                        dirty = true;
                        hints_dirty = true;
                    }
                    if self.active_install.as_deref() == Some(app_id.as_str()) {
                        self.active_install = None;
                        self.pump_install_queue();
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
                        None,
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
    crate::tr!(
        "Laptop Setup — Quản lý cài đặt phần mềm",
        "Laptop Setup — Software setup manager"
    )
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

fn build_html(lang: &str, theme: &str) -> String {
    INDEX_HTML
        .replace("/*__THEME_CSS__*/", THEME_CSS)
        .replace("__LOGO_SYMBOL__", &logo_symbol())
        .replace("__LANG__", lang)
        .replace("__THEME__", theme)
}

pub fn run_gui() {
    let mut prefs = crate::i18n::load_prefs();
    let lang = crate::i18n::resolve_lang(&prefs);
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

    // Created hidden so it can be centered and revealed only once the splash has painted (no flash/jump).
    let window = match WindowBuilder::new()
        .with_title(window_title())
        .with_window_icon(Icon::from_resource(1, None).ok())
        .with_inner_size(LogicalSize::new(960.0, 680.0))
        .with_min_inner_size(LogicalSize::new(780.0, 520.0))
        .with_theme(saved_theme.map(theme_enum))
        .with_visible(false)
        .build(&event_loop)
    {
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
    let init_html = build_html(lang, theme);
    let mut shown = false;
    let show_deadline = Instant::now() + Duration::from_millis(1500);

    let wake_proxy = proxy.clone();
    let bus = EventBus::with_waker(move || {
        let _ = wake_proxy.send_event(UserEvent::WorkerWake);
    });
    let mut controller = AppController::new(APPS, bus, lang, theme, prefs.base_dir.as_deref());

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
                start_background_update_watcher(controller.bus.clone());
                start_background_app_watcher(Arc::clone(&controller.hints), controller.bus.clone());
                controller.trigger_scan_all();
            }
            Event::WindowEvent {
                event: WindowEvent::Focused(true),
                ..
            } => {
                if !controller.self_update.updating && !controller.self_update.available {
                    check_self_update_async(controller.bus.clone(), false);
                }
                trigger_silent_scan_async(Arc::clone(&controller.hints), controller.bus.clone());
            }
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                if let Some(ref dir) = temp_cleanup_dir {
                    let _ = std::fs::remove_dir_all(dir);
                }
                *control_flow = ControlFlow::Exit;
            }
            Event::UserEvent(UserEvent::WorkerWake) => {
                if controller.drain_worker_events() {
                    if controller.should_exit {
                        if let Some(ref dir) = temp_cleanup_dir {
                            let _ = std::fs::remove_dir_all(dir);
                        }
                        *control_flow = ControlFlow::Exit;
                        return;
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
                            user_edited,
                        } => {
                            controller.enqueue_install(&app_id, custom_dir, user_edited);
                            let json = controller.to_json();
                            let _ =
                                webview.evaluate_script(&format!("window.__applyState({});", json));
                        }
                        IpcCommand::InstallBatch { targets } => {
                            let count = targets.len();
                            if count > 0 {
                                controller.push_log(crate::tr!(
                                    "▶ Đã thêm {} ứng dụng vào hàng đợi cài đặt tuần tự...",
                                    "▶ Added {} apps to the sequential install queue...",
                                    count
                                ));
                                for t in targets {
                                    controller.enqueue_install(
                                        &t.app_id,
                                        t.custom_dir,
                                        t.user_edited,
                                    );
                                }
                                let json = controller.to_json();
                                let _ = webview
                                    .evaluate_script(&format!("window.__applyState({});", json));
                            }
                        }
                        IpcCommand::OpenDir { app_id } => {
                            if let Some(item) =
                                controller.items.iter().find(|i| i.spec.id == app_id)
                            {
                                if let DetectionStatus::Installed { install_dir, .. } =
                                    &item.status
                                {
                                    open_folder_in_explorer(install_dir);
                                }
                            }
                        }
                        IpcCommand::SetPrefs { lang, theme } => {
                            if let Some(l) = lang.as_deref().and_then(crate::i18n::normalize_lang) {
                                crate::i18n::set_english(l == "en");
                                controller.lang = l.to_string();
                                prefs.lang = Some(l.to_string());
                                window.set_title(&window_title());
                            }
                            if let Some(t) = theme.as_deref().and_then(crate::i18n::normalize_theme)
                            {
                                controller.theme = t.to_string();
                                prefs.theme = Some(t.to_string());
                                window.set_theme(Some(theme_enum(t)));
                                let _ = webview.set_background_color(theme_background(t));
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
        assert!(json.contains("\"app_id\":\"steam\""));
        // Verify non-busy items can be queued when status is NotInstalled
        ctrl.items[0].status = DetectionStatus::NotInstalled;
        ctrl.items[1].status = DetectionStatus::NotInstalled;
        ctrl.install_queue
            .push_back(("anki".into(), r"C:\Installers\Anki".into()));
        ctrl.items[1].status = DetectionStatus::Queued;
        let queued_json = ctrl.to_json();
        assert!(queued_json.contains("\"status_kind\":\"queued\""));
        let html = build_html("en", "dark");
        assert!(html.contains("search-input"));
        assert!(html.contains("install_batch"));
        assert!(html.contains("id=\"app-logo\""));
        assert!(!html.contains("__LOGO_SYMBOL__"));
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
}
