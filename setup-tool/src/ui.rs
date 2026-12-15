use crate::catalog::{AppSpec, APPS};
use crate::detector::{normalize_selected_install_dir, DetectionStatus};
use crate::installer::{
    bootstrap_webview2, install_app_async, scan_async, EventBus, WorkerEvent,
};
use crate::win32::{
    ask_install_webview2, browse_for_folder, copy_to_clipboard, is_webview2_installed,
    open_folder_in_explorer,
};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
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
    Refresh { custom_dir: String },
    BrowseDir,
    Install { custom_dir: String },
    OpenDir,
    CopyLogs,
}

#[derive(Debug, Serialize)]
struct UiStatePayload<'a> {
    app_id: &'a str,
    name: &'a str,
    category: &'a str,
    winget_id: &'a str,
    description: &'a str,
    custom_dir: &'a str,
    winget_checked: bool,
    winget_version: Option<&'a str>,
    status_kind: &'a str,
    version: Option<&'a str>,
    install_dir: Option<&'a str>,
    method: Option<&'a str>,
    step_text: Option<&'a str>,
    percent: Option<u8>,
    error_text: Option<&'a str>,
    logs: Vec<&'a str>,
}

struct AppController {
    spec: &'static AppSpec,
    custom_dir: String,
    status: DetectionStatus,
    winget_checked: bool,
    winget_version: Option<String>,
    logs: VecDeque<String>,
    bus: EventBus,
}

impl AppController {
    fn new(spec: &'static AppSpec, bus: EventBus) -> Self {
        let mut logs = VecDeque::new();
        logs.push_back("▶ Khởi động Laptop Setup...".to_string());
        Self {
            spec,
            custom_dir: spec.default_custom_dir.to_string(),
            status: DetectionStatus::Checking,
            winget_checked: false,
            winget_version: None,
            logs,
            bus,
        }
    }

    fn push_log(&mut self, msg: String) {
        self.logs.push_back(msg);
        while self.logs.len() > 120 {
            self.logs.pop_front();
        }
    }

    fn trigger_scan(&mut self) {
        if matches!(self.status, DetectionStatus::Installing { .. }) {
            return;
        }
        self.status = DetectionStatus::Checking;
        self.push_log(format!("▶ Đang kiểm tra trạng thái {}...", self.spec.name));
        scan_async(self.spec, self.custom_dir.clone(), self.bus.clone());
    }

    fn trigger_install(&mut self) {
        if self.status.is_busy() {
            return;
        }
        self.status = DetectionStatus::Installing {
            step: "Đang chuẩn bị trình cài đặt...".to_string(),
            percent: Some(1),
        };
        install_app_async(self.spec, self.custom_dir.clone(), self.bus.clone());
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
                    if app_id == self.spec.id {
                        self.status = status;
                    }
                }
                WorkerEvent::Log(line) => {
                    self.push_log(line);
                }
                WorkerEvent::InstallFinished { app_id, status } => {
                    if app_id == self.spec.id {
                        self.status = status;
                    }
                }
            }
        }
        true
    }

    fn to_json(&self) -> String {
        let (status_kind, version, install_dir, method, step_text, percent, error_text) =
            match &self.status {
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

        let payload = UiStatePayload {
            app_id: self.spec.id,
            name: self.spec.name,
            category: self.spec.category,
            winget_id: self.spec.winget_id,
            description: self.spec.description,
            custom_dir: &self.custom_dir,
            winget_checked: self.winget_checked,
            winget_version: self.winget_version.as_deref(),
            status_kind,
            version,
            install_dir,
            method,
            step_text,
            percent,
            error_text,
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
        .with_inner_size(LogicalSize::new(860.0, 620.0))
        .with_min_inner_size(LogicalSize::new(720.0, 540.0))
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
    let mut controller = AppController::new(&APPS[0], bus);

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
                controller.trigger_scan();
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
                        IpcCommand::Refresh { custom_dir } => {
                            controller.custom_dir = custom_dir;
                            controller.trigger_scan();
                            let json = controller.to_json();
                            let _ =
                                webview.evaluate_script(&format!("window.__applyState({});", json));
                        }
                        IpcCommand::BrowseDir => {
                            if let Some(picked) =
                                browse_for_folder("Chọn thư mục cài đặt Visual Studio Code")
                            {
                                let normalized = normalize_selected_install_dir(
                                    &picked,
                                    controller.spec.folder_leaf_name,
                                );
                                controller.custom_dir = normalized.clone();
                                controller.push_log(format!(
                                    "ℹ Đã chọn thư mục đích: {}",
                                    normalized
                                ));
                                if let Ok(dir_json) = serde_json::to_string(&normalized) {
                                    let _ = webview.evaluate_script(&format!(
                                        "window.__setCustomDir({});",
                                        dir_json
                                    ));
                                }
                                let json = controller.to_json();
                                let _ = webview
                                    .evaluate_script(&format!("window.__applyState({});", json));
                            }
                        }
                        IpcCommand::Install { custom_dir } => {
                            controller.custom_dir = custom_dir;
                            controller.trigger_install();
                            let json = controller.to_json();
                            let _ =
                                webview.evaluate_script(&format!("window.__applyState({});", json));
                        }
                        IpcCommand::OpenDir => {
                            if let DetectionStatus::Installed { install_dir, .. } =
                                &controller.status
                            {
                                open_folder_in_explorer(install_dir);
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
    fn test_ui_state_serialization_and_html_embed() {
        let bus = EventBus::new();
        let ctrl = AppController::new(&APPS[0], bus);
        let json = ctrl.to_json();
        assert!(json.contains("\"app_id\":\"vscode\""));
        assert!(json.contains("\"status_kind\":\"checking\""));
        let html = build_html();
        assert!(html.contains("--bg-canvas: #09090b;"));
        assert!(html.contains("window.__applyState"));
    }
}
