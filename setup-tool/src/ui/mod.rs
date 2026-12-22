mod controller;
mod ipc;
mod protocol;

use controller::{build_tray_state, launch_app_by_id, AppController};
use ipc::{handle_ipc_command, IpcContext};
use protocol::{IpcCommand, UserEvent};

use crate::catalog::APPS;
use crate::installer::{
    bootstrap_webview2, start_background_app_watcher, trigger_silent_scan_async, EventBus,
};
use crate::updater::{check_self_update_async, start_background_update_watcher};
use crate::win32::{ask_install_webview2, is_webview2_installed};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tao::{
    dpi::{LogicalSize, PhysicalPosition},
    event::{Event, StartCause, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder},
    platform::windows::{IconExtWindows, WindowExtWindows},
    window::{Icon, Theme, WindowBuilder},
};
use wry::{WebContext, WebViewBuilder};

const THEME_CSS: &str = include_str!("../theme.css");
const INDEX_HTML: &str = include_str!("../index.html");
const LOGO_SVG: &str = include_str!("../../assets/logo/logo.svg");
const APP_JS: &str = concat!(
    include_str!("../frontend/i18n.js"),
    "\n",
    include_str!("../frontend/modals.js"),
    "\n",
    include_str!("../frontend/render.js"),
    "\n",
    include_str!("../frontend/app.js"),
);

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
        .replace("/*__APP_JS__*/", APP_JS)
        .replace("__LOGO_SYMBOL__", &logo_symbol())
        .replace("__LANG__", lang)
        .replace("__THEME__", theme)
        .replace("__MODE__", mode)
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
    crate::installer::set_window_visible(!start_in_tray || setup_mode);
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
            crate::installer::set_window_visible(true);
            window.set_visible(true);
            window.set_focus();
            crate::tray::bring_window_to_front(window.hwnd() as crate::win32::HWND);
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
                    crate::installer::set_window_visible(false);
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
                    crate::installer::set_window_visible(true);
                    window.set_minimized(false);
                    window.set_visible(true);
                    window.set_focus();
                    crate::tray::bring_window_to_front(window.hwnd() as crate::win32::HWND);
                    if !controller.self_update.updating && !controller.self_update.available {
                        check_self_update_async(controller.bus.clone(), false);
                    }
                    trigger_silent_scan_async(
                        Arc::clone(&controller.hints),
                        controller.bus.clone(),
                    );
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
                    handle_ipc_command(
                        cmd,
                        &mut IpcContext {
                            controller: &mut controller,
                            prefs: &mut prefs,
                            window: &window,
                            webview: &webview,
                            tray_handle: &tray_handle,
                            temp_cleanup_dir: &temp_cleanup_dir,
                            shown: &mut shown,
                            control_flow,
                        },
                    );
                }
            }
            _ => {}
        }
    });
}