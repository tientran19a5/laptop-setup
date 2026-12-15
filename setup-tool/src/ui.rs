use crate::catalog::{AppSpec, APPS};
use crate::detector::{normalize_selected_install_dir, DetectionStatus};
use crate::installer::{
    bootstrap_webview2, install_app_async, scan_all_async, EventBus, WorkerEvent,
};
use crate::updater::{
    check_self_update_async, perform_self_update_async, SelfUpdateState, APP_VERSION,
};
use crate::win32::{
    ask_install_webview2, browse_for_folder, copy_to_clipboard, is_webview2_installed,
    open_folder_in_explorer,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};
use tao::{
    dpi::{LogicalSize, PhysicalPosition},
    event::{Event, StartCause, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder},
    window::{Theme, WindowBuilder},
};
use wry::{WebContext, WebViewBuilder};

const THEME_CSS: &str = include_str!("theme.css");
const INDEX_HTML: &str = include_str!("index.html");

#[derive(Debug, Clone)]
enum UserEvent {
    WorkerWake,
    IpcMessage(String),
}

#[derive(Debug, Deserialize)]
struct BatchInstallTarget {
    app_id: String,
    custom_dir: String,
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
    BrowseRootDir,
    Install {
        app_id: String,
        custom_dir: String,
    },
    InstallBatch {
        targets: Vec<BatchInstallTarget>,
    },
    OpenDir {
        app_id: String,
    },
    SelfUpdate,
    CopyLogs,
}

#[derive(Debug, Serialize)]
struct AppCardPayload<'a> {
    app_id: &'a str,
    name: &'a str,
    category: &'a str,
    winget_id: &'a str,
    description: &'a str,
    folder_leaf_name: &'a str,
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
    app_version: &'a str,
    update_available: bool,
    update_remote_version: Option<&'a str>,
    update_in_progress: bool,
    update_error: Option<&'a str>,
    winget_checked: bool,
    winget_version: Option<&'a str>,
    apps: Vec<AppCardPayload<'a>>,
    logs: Vec<&'a str>,
}

struct AppItemState {
    spec: &'static AppSpec,
    custom_dir: String,
    status: DetectionStatus,
}

struct AppController {
    items: Vec<AppItemState>,
    install_queue: VecDeque<(String, String)>,
    active_install: Option<String>,
    self_update: SelfUpdateState,
    should_exit: bool,
    winget_checked: bool,
    winget_version: Option<String>,
    logs: VecDeque<String>,
    bus: EventBus,
}

impl AppController {
    fn new(specs: &'static [AppSpec], bus: EventBus) -> Self {
        let mut logs = VecDeque::new();
        logs.push_back(format!(
            "▶ Khởi động Laptop Setup (danh mục {} phần mềm)...",
            specs.len()
        ));
        let items = specs
            .iter()
            .map(|spec| AppItemState {
                spec,
                custom_dir: spec.default_custom_dir.to_string(),
                status: DetectionStatus::Checking,
            })
            .collect();

        Self {
            items,
            install_queue: VecDeque::new(),
            active_install: None,
            self_update: SelfUpdateState::default(),
            should_exit: false,
            winget_checked: false,
            winget_version: None,
            logs,
            bus,
        }
    }

    fn push_log(&mut self, msg: String) {
        self.logs.push_back(msg);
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
            self.push_log("▶ Đang quét trạng thái toàn bộ phần mềm...".to_string());
            scan_all_async(targets, self.bus.clone());
        }
        if !self.self_update.updating {
            check_self_update_async(self.bus.clone());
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

    fn enqueue_install(&mut self, app_id: &str, custom_dir: String) {
        let Some(item) = self.items.iter_mut().find(|i| i.spec.id == app_id) else {
            return;
        };
        if item.status.is_busy() {
            return;
        }
        item.custom_dir = custom_dir.clone();
        item.status = DetectionStatus::Queued;
        self.install_queue.push_back((app_id.to_string(), custom_dir));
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
                    step: "Đang chuẩn bị trình cài đặt...".to_string(),
                    percent: Some(1),
                };
                install_app_async(item.spec, next_dir, self.bus.clone());
                break;
            }
        }
    }

    fn drain_worker_events(&mut self) -> bool {
        let events = self.bus.drain();
        if events.is_empty() {
            return false;
        }
        for ev in events {
            match ev {
                WorkerEvent::WingetStatus(ver) => {
                    self.winget_version = ver;
                    self.winget_checked = true;
                }
                WorkerEvent::StatusUpdated { app_id, status } => {
                    if let Some(item) = self.items.iter_mut().find(|i| i.spec.id == app_id) {
                        item.status = status;
                    }
                }
                WorkerEvent::Log(line) => {
                    self.push_log(line);
                }
                WorkerEvent::InstallFinished { app_id, status } => {
                    if let Some(item) = self.items.iter_mut().find(|i| i.spec.id == app_id) {
                        item.status = status;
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
                }
                WorkerEvent::SelfUpdateFailed(err) => {
                    self.self_update.updating = false;
                    self.self_update.error = Some(err);
                }
                WorkerEvent::SelfUpdateRelaunching => {
                    self.should_exit = true;
                }
            }
        }
        true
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
                category: item.spec.category,
                winget_id: item.spec.winget_id,
                description: item.spec.description,
                folder_leaf_name: item.spec.folder_leaf_name,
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
            app_version: APP_VERSION,
            update_available: self.self_update.available,
            update_remote_version: self.self_update.remote_version.as_deref(),
            update_in_progress: self.self_update.updating,
            update_error: self.self_update.error.as_deref(),
            winget_checked: self.winget_checked,
            winget_version: self.winget_version.as_deref(),
            apps: app_cards,
            logs: self.logs.iter().map(|s| s.as_str()).collect(),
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

fn build_html() -> String {
    INDEX_HTML.replace("/*__THEME_CSS__*/", THEME_CSS)
}

pub fn run_gui() {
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
        .with_title("Laptop Setup — Quản lý cài đặt phần mềm")
        .with_inner_size(LogicalSize::new(960.0, 680.0))
        .with_min_inner_size(LogicalSize::new(780.0, 520.0))
        .with_theme(Some(Theme::Dark))
        .with_visible(false)
        .build(&event_loop)
    {
        Ok(w) => w,
        Err(_) => return,
    };
    center_window(&window);
    let mut shown = false;
    let show_deadline = Instant::now() + Duration::from_millis(1500);

    let wake_proxy = proxy.clone();
    let bus = EventBus::with_waker(move || {
        let _ = wake_proxy.send_event(UserEvent::WorkerWake);
    });
    let mut controller = AppController::new(APPS, bus);

    // Store WebView2 cache inside %TEMP% so Downloads / release folder stays 100% clean.
    // Fallback to a per-process temp dir if the shared cache dir is locked by another integrity level (e.g. Admin vs User).
    let primary_dir = std::env::temp_dir().join("laptop-setup-webview2");
    let fallback_dir = std::env::temp_dir().join(format!("laptop-setup-wv2-{}", std::process::id()));
    let mut temp_cleanup_dir: Option<std::path::PathBuf> = None;

    let build_wv = |ctx: &mut WebContext| {
        let ipc_proxy = proxy.clone();
        WebViewBuilder::new_with_web_context(ctx)
            .with_background_color((9, 9, 11, 255))
            .with_devtools(cfg!(debug_assertions))
            .with_html(build_html())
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
                controller.trigger_scan_all();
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
                                }
                            }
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
                                let prompt = format!("Chọn thư mục cài đặt {}", app_name);
                                if let Some(picked) = browse_for_folder(&prompt) {
                                    let normalized =
                                        normalize_selected_install_dir(&picked, leaf_name);
                                    if let Some(item) = controller
                                        .items
                                        .iter_mut()
                                        .find(|i| i.spec.id == app_id)
                                    {
                                        item.custom_dir = normalized.clone();
                                    }
                                    controller.push_log(format!(
                                        "ℹ [{}] Đã chọn thư mục đích: {}",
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
                        IpcCommand::BrowseRootDir => {
                            if let Some(picked) = browse_for_folder(
                                "Chọn thư mục gốc chung cho tất cả ứng dụng (ví dụ C:\\Installers)",
                            ) {
                                let base = picked.trim().trim_end_matches(['\\', '/']).to_string();
                                if !base.is_empty() {
                                    let mut updates: HashMap<String, String> = HashMap::new();
                                    for item in &mut controller.items {
                                        if !item.status.is_busy() {
                                            let full = format!(
                                                r"{}\{}",
                                                base, item.spec.folder_leaf_name
                                            );
                                            item.custom_dir = full.clone();
                                            updates.insert(item.spec.id.to_string(), full);
                                        }
                                    }
                                    controller.push_log(format!(
                                        "ℹ Đã đặt thư mục gốc chung: {}\\\\<Tên ứng dụng>",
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
                        IpcCommand::Install { app_id, custom_dir } => {
                            controller.enqueue_install(&app_id, custom_dir);
                            let json = controller.to_json();
                            let _ =
                                webview.evaluate_script(&format!("window.__applyState({});", json));
                        }
                        IpcCommand::InstallBatch { targets } => {
                            let count = targets.len();
                            if count > 0 {
                                controller.push_log(format!(
                                    "▶ Đã thêm {} ứng dụng vào hàng đợi cài đặt tuần tự...",
                                    count
                                ));
                                for t in targets {
                                    controller.enqueue_install(&t.app_id, t.custom_dir);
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
        let mut ctrl = AppController::new(APPS, bus);
        let json = ctrl.to_json();
        assert!(json.contains("\"app_id\":\"vscode\""));
        assert!(json.contains("\"app_id\":\"anki\""));
        // Verify non-busy items can be queued when status is NotInstalled
        ctrl.items[0].status = DetectionStatus::NotInstalled;
        ctrl.items[1].status = DetectionStatus::NotInstalled;
        ctrl.install_queue
            .push_back(("anki".into(), r"C:\Installers\Anki".into()));
        ctrl.items[1].status = DetectionStatus::Queued;
        let queued_json = ctrl.to_json();
        assert!(queued_json.contains("\"status_kind\":\"queued\""));
        let html = build_html();
        assert!(html.contains("search-input"));
        assert!(html.contains("install_batch"));
    }
}
