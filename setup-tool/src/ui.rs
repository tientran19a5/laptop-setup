use crate::catalog::{AppSpec, APPS};
use crate::detector::{normalize_selected_install_dir, DetectionStatus};
use crate::installer::{
    bootstrap_webview2, install_app_async, scan_all_async, EventBus, WorkerEvent,
};
use crate::win32::{
    ask_install_webview2, browse_for_folder, copy_to_clipboard, is_webview2_installed,
    open_folder_in_explorer,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use tao::{
    dpi::LogicalSize,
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
#[serde(tag = "cmd", rename_all = "snake_case")]
enum IpcCommand {
    Ready,
    RefreshAll {
        custom_dirs: HashMap<String, String>,
    },
    BrowseDir {
        app_id: String,
    },
    Install {
        app_id: String,
        custom_dir: String,
    },
    OpenDir {
        app_id: String,
    },
    CopyLogs,
}

#[derive(Debug, Serialize)]
struct AppCardPayload<'a> {
    app_id: &'a str,
    name: &'a str,
    category: &'a str,
    winget_id: &'a str,
    description: &'a str,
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
            winget_checked: false,
            winget_version: None,
            logs,
            bus,
        }
    }

    fn push_log(&mut self, msg: String) {
        self.logs.push_back(msg);
        while self.logs.len() > 140 {
            self.logs.pop_front();
        }
    }

    fn trigger_scan_all(&mut self) {
        let mut targets = Vec::new();
        for item in &mut self.items {
            if matches!(item.status, DetectionStatus::Installing { .. }) {
                continue;
            }
            item.status = DetectionStatus::Checking;
            targets.push((item.spec, item.custom_dir.clone()));
        }
        if !targets.is_empty() {
            self.push_log("▶ Đang quét trạng thái toàn bộ phần mềm...".to_string());
            scan_all_async(targets, self.bus.clone());
        }
    }

    fn trigger_install(&mut self, app_id: &str, custom_dir: String) {
        let Some(item) = self.items.iter_mut().find(|i| i.spec.id == app_id) else {
            return;
        };
        if item.status.is_busy() {
            return;
        }
        item.custom_dir = custom_dir.clone();
        item.status = DetectionStatus::Installing {
            step: "Đang chuẩn bị trình cài đặt...".to_string(),
            percent: Some(1),
        };
        install_app_async(item.spec, custom_dir, self.bus.clone());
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
            winget_checked: self.winget_checked,
            winget_version: self.winget_version.as_deref(),
            apps: app_cards,
            logs: self.logs.iter().map(|s| s.as_str()).collect(),
        };

        serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_string())
    }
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

    let window = match WindowBuilder::new()
        .with_title("Laptop Setup — Quản lý cài đặt phần mềm")
        .with_inner_size(LogicalSize::new(920.0, 740.0))
        .with_min_inner_size(LogicalSize::new(760.0, 560.0))
        .with_theme(Some(Theme::Dark))
        .build(&event_loop)
    {
        Ok(w) => w,
        Err(_) => return,
    };

    let wake_proxy = proxy.clone();
    let bus = EventBus::with_waker(move || {
        let _ = wake_proxy.send_event(UserEvent::WorkerWake);
    });
    let mut controller = AppController::new(APPS, bus);

    // Store WebView2 cache inside %TEMP% so Downloads / release folder stays 100% clean
    let data_dir = std::env::temp_dir().join("laptop-setup-webview2");
    let mut web_context = WebContext::new(Some(data_dir));

    let ipc_proxy = proxy.clone();
    let webview = match WebViewBuilder::new_with_web_context(&mut web_context)
        .with_background_color((9, 9, 11, 255))
        .with_devtools(cfg!(debug_assertions))
        .with_html(build_html())
        .with_ipc_handler(move |req| {
            let _ = ipc_proxy.send_event(UserEvent::IpcMessage(req.body().clone()));
        })
        .build(&window)
    {
        Ok(wv) => wv,
        Err(_) => return,
    };

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;

        match event {
            Event::NewEvents(StartCause::Init) => {
                controller.trigger_scan_all();
            }
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                *control_flow = ControlFlow::Exit;
            }
            Event::UserEvent(UserEvent::WorkerWake) => {
                if controller.drain_worker_events() {
                    let json = controller.to_json();
                    let _ = webview.evaluate_script(&format!("window.__applyState({});", json));
                }
            }
            Event::UserEvent(UserEvent::IpcMessage(raw)) => {
                if let Ok(cmd) = serde_json::from_str::<IpcCommand>(&raw) {
                    match cmd {
                        IpcCommand::Ready => {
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
                        IpcCommand::Install { app_id, custom_dir } => {
                            controller.trigger_install(&app_id, custom_dir);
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
                                    open_folder_in_explorer(install_dir);
                                }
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
    fn test_multi_app_dashboard_serialization() {
        let bus = EventBus::new();
        let ctrl = AppController::new(APPS, bus);
        let json = ctrl.to_json();
        assert!(json.contains("\"app_id\":\"vscode\""));
        assert!(json.contains("\"app_id\":\"anki\""));
        let html = build_html();
        assert!(html.contains("apps-list"));
        assert!(html.contains("window.__applyState"));
    }
}
