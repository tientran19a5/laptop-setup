#![allow(non_snake_case)]

use super::logo_symbol;
use super::protocol::UserEvent;
use crate::win32::{to_wide, BOOL, HWND, UINT};
use std::ptr::{null, null_mut};
use tao::dpi::{LogicalSize, PhysicalPosition};
use tao::event_loop::{EventLoopProxy, EventLoopWindowTarget};
use tao::platform::windows::{WindowBuilderExtWindows, WindowExtWindows};
use tao::window::{Window, WindowBuilder};
use wry::{WebContext, WebView, WebViewBuilder};

const OVERLAY_HTML: &str = include_str!("../overlay.html");
const OVERLAY_CSS: &str = include_str!("../overlay.css");
const OVERLAY_JS: &str = include_str!("../frontend/overlay.js");

const GWL_EXSTYLE: i32 = -20;
const GWLP_HWNDPARENT: i32 = -8;
const WS_EX_TOOLWINDOW: isize = 0x0000_0080;
const WS_EX_APPWINDOW: isize = 0x0004_0000;
const HWND_BOTTOM: HWND = std::ptr::without_provenance_mut(1);
const SWP_NOSIZE: UINT = 0x0001;
const SWP_NOMOVE: UINT = 0x0002;
const SWP_NOACTIVATE: UINT = 0x0010;
const SWP_FRAMECHANGED: UINT = 0x0020;
const SW_SHOWNOACTIVATE: i32 = 4;

const DEFAULT_MARGIN_PX: i32 = 24;
const MIN_LOGICAL_W: f64 = 48.0;
const MAX_LOGICAL_W: f64 = 440.0;
const MIN_LOGICAL_H: f64 = 48.0;
const MAX_LOGICAL_H: f64 = 460.0;

#[link(name = "user32")]
extern "system" {
    fn FindWindowW(lpClassName: *const u16, lpWindowName: *const u16) -> HWND;
    fn FindWindowExW(
        hWndParent: HWND,
        hWndChildAfter: HWND,
        lpszClass: *const u16,
        lpszWindow: *const u16,
    ) -> HWND;
    fn GetWindowLongPtrW(hWnd: HWND, nIndex: i32) -> isize;
    fn SetWindowLongPtrW(hWnd: HWND, nIndex: i32, dwNewLong: isize) -> isize;
    fn SetWindowPos(
        hWnd: HWND,
        hWndInsertAfter: HWND,
        X: i32,
        Y: i32,
        cx: i32,
        cy: i32,
        uFlags: UINT,
    ) -> BOOL;
    fn ShowWindow(hWnd: HWND, nCmdShow: i32) -> BOOL;
}

pub(super) fn build_overlay_html(lang: &str, theme: &str) -> String {
    OVERLAY_HTML
        .replace("/*__OVERLAY_CSS__*/", OVERLAY_CSS)
        .replace("/*__OVERLAY_JS__*/", OVERLAY_JS)
        .replace("__LOGO_SYMBOL__", &logo_symbol())
        .replace("__LANG__", lang)
        .replace("__THEME__", theme)
}

fn find_desktop_owner_hwnd() -> Option<isize> {
    unsafe {
        let progman_w = to_wide("Progman");
        let defview_w = to_wide("SHELLDLL_DefView");
        let workerw_w = to_wide("WorkerW");

        let progman = FindWindowW(progman_w.as_ptr(), null());
        if !progman.is_null() {
            let defview = FindWindowExW(progman, null_mut(), defview_w.as_ptr(), null());
            if !defview.is_null() {
                return Some(progman as isize);
            }
        }

        let mut worker = null_mut();
        loop {
            worker = FindWindowExW(null_mut(), worker, workerw_w.as_ptr(), null());
            if worker.is_null() {
                break;
            }
            let defview = FindWindowExW(worker, null_mut(), defview_w.as_ptr(), null());
            if !defview.is_null() {
                return Some(worker as isize);
            }
        }

        if !progman.is_null() {
            Some(progman as isize)
        } else {
            None
        }
    }
}

fn configure_desktop_overlay_hwnd(hwnd: HWND) {
    if hwnd.is_null() {
        return;
    }
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let next = (ex | WS_EX_TOOLWINDOW) & !WS_EX_APPWINDOW;
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next);
        SetWindowPos(
            hwnd,
            HWND_BOTTOM,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
    }
}

fn push_to_bottom(hwnd: HWND) {
    if hwnd.is_null() {
        return;
    }
    unsafe {
        SetWindowPos(
            hwnd,
            HWND_BOTTOM,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

fn reattach_desktop_owner_hwnd(hwnd: HWND) {
    if hwnd.is_null() {
        return;
    }
    if let Some(owner) = find_desktop_owner_hwnd() {
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_HWNDPARENT, owner);
            SetWindowPos(
                hwnd,
                HWND_BOTTOM,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
    }
}

fn show_overlay_no_activate(hwnd: HWND) {
    if hwnd.is_null() {
        return;
    }
    unsafe {
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        SetWindowPos(
            hwnd,
            HWND_BOTTOM,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

/// Each rect is `(left, top, right, bottom)` in physical screen pixels.
pub(super) fn clamp_position_to_rects(
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    monitors: &[(i32, i32, i32, i32)],
) -> (i32, i32) {
    if monitors.is_empty() {
        return (x, y);
    }

    let cx = x.saturating_add(w / 2);
    let cy = y.saturating_add(h / 2);

    let best = monitors
        .iter()
        .min_by_key(|&&(l, t, r, b)| {
            let clamped_x = cx.clamp(l, r);
            let clamped_y = cy.clamp(t, b);
            let dx = (cx - clamped_x) as i64;
            let dy = (cy - clamped_y) as i64;
            dx * dx + dy * dy
        })
        .copied()
        .unwrap_or(monitors[0]);

    let (l, t, r, b) = best;
    let max_x = (r - w).max(l);
    let max_y = (b - h).max(t);
    (x.clamp(l, max_x), y.clamp(t, max_y))
}

/// Preserves the nearest horizontal and vertical edges of the monitor when resizing.
pub(super) fn compute_anchored_position(
    old_pos: (i32, i32),
    old_size: (i32, i32),
    new_size: (i32, i32),
    monitor_rect: (i32, i32, i32, i32),
) -> (i32, i32) {
    let (ox, oy) = old_pos;
    let (ow, oh) = old_size;
    let (nw, nh) = new_size;
    let (l, t, r, b) = monitor_rect;

    let mid_x = l + (r - l) / 2;
    let mid_y = t + (b - t) / 2;

    let new_x = if ox + ow / 2 >= mid_x {
        (ox + ow) - nw
    } else {
        ox
    };
    let new_y = if oy + oh / 2 >= mid_y {
        (oy + oh) - nh
    } else {
        oy
    };

    clamp_position_to_rects(new_x, new_y, nw, nh, &[monitor_rect])
}

fn monitor_rects(window: &Window) -> Vec<(i32, i32, i32, i32)> {
    let mut rects: Vec<(i32, i32, i32, i32)> = window
        .available_monitors()
        .map(|m| {
            let p = m.position();
            let s = m.size();
            (p.x, p.y, p.x + s.width as i32, p.y + s.height as i32)
        })
        .collect();
    if rects.is_empty() {
        if let Some(m) = window.primary_monitor() {
            let p = m.position();
            let s = m.size();
            rects.push((p.x, p.y, p.x + s.width as i32, p.y + s.height as i32));
        }
    }
    rects
}

fn current_monitor_rect(window: &Window) -> Option<(i32, i32, i32, i32)> {
    let m = window
        .current_monitor()
        .or_else(|| window.primary_monitor())?;
    let p = m.position();
    let s = m.size();
    Some((p.x, p.y, p.x + s.width as i32, p.y + s.height as i32))
}

pub(super) struct DesktopOverlay {
    pub(super) window: Window,
    pub(super) webview: WebView,
    pub(super) ready: bool,
    pub(super) visible: bool,
    last_logical_size: (f64, f64),
}

impl DesktopOverlay {
    pub(super) fn create(
        target: &EventLoopWindowTarget<UserEvent>,
        web_context: &mut WebContext,
        proxy: &EventLoopProxy<UserEvent>,
        lang: &str,
        theme: &str,
        saved_pos: Option<(i32, i32)>,
        initial_collapsed: bool,
    ) -> Option<Self> {
        let init_size = if initial_collapsed {
            (60.0, 60.0)
        } else {
            (280.0, 140.0)
        };

        let mut builder = WindowBuilder::new()
            .with_title("Laptop Setup Overlay")
            .with_decorations(false)
            .with_transparent(true)
            .with_undecorated_shadow(false)
            .with_resizable(false)
            .with_minimizable(false)
            .with_maximizable(false)
            .with_always_on_bottom(true)
            .with_skip_taskbar(true)
            .with_focused(false)
            .with_visible(false)
            .with_inner_size(LogicalSize::new(init_size.0, init_size.1));

        if let Some(owner_hwnd) = find_desktop_owner_hwnd() {
            builder = builder.with_owner_window(owner_hwnd);
        }

        let window = builder.build(target).ok()?;
        let hwnd = window.hwnd() as HWND;
        configure_desktop_overlay_hwnd(hwnd);

        let scale = window.scale_factor();
        let phys_w = (init_size.0 * scale).round() as i32;
        let phys_h = (init_size.1 * scale).round() as i32;
        let rects = monitor_rects(&window);

        let (init_x, init_y) = match saved_pos {
            Some((sx, sy)) => clamp_position_to_rects(sx, sy, phys_w, phys_h, &rects),
            None => {
                if let Some(&(l, t, r, _b)) = rects.first() {
                    let x = (r - phys_w - DEFAULT_MARGIN_PX).max(l);
                    let y = t + DEFAULT_MARGIN_PX;
                    (x, y)
                } else {
                    (DEFAULT_MARGIN_PX, DEFAULT_MARGIN_PX)
                }
            }
        };
        window.set_outer_position(PhysicalPosition::new(init_x, init_y));

        let html = build_overlay_html(lang, theme);
        let ipc_proxy = proxy.clone();
        let webview = WebViewBuilder::new_with_web_context(web_context)
            .with_transparent(true)
            .with_focused(false)
            .with_devtools(cfg!(debug_assertions))
            .with_html(html)
            .with_ipc_handler(move |req| {
                let _ = ipc_proxy.send_event(UserEvent::OverlayIpcMessage(req.body().clone()));
            })
            .build(&window)
            .ok()?;

        Some(Self {
            window,
            webview,
            ready: false,
            visible: false,
            last_logical_size: init_size,
        })
    }

    pub(super) fn apply_state(&self, json: &str) {
        let _ = self
            .webview
            .evaluate_script(&format!("window.__applyOverlayState({});", json));
    }

    pub(super) fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
        let hwnd = self.window.hwnd() as HWND;
        if visible {
            show_overlay_no_activate(hwnd);
            self.window.set_visible(true);
            push_to_bottom(hwnd);
        } else {
            self.window.set_visible(false);
        }
    }

    /// Resizes the overlay window tightly around its rendered content while preserving
    /// its nearest monitor edge. Returns `Some((x, y))` if the outer position changed.
    pub(super) fn resize_anchored(&mut self, logical_w: f64, logical_h: f64) -> Option<(i32, i32)> {
        let w = logical_w.clamp(MIN_LOGICAL_W, MAX_LOGICAL_W);
        let h = logical_h.clamp(MIN_LOGICAL_H, MAX_LOGICAL_H);
        if (w - self.last_logical_size.0).abs() < 1.0 && (h - self.last_logical_size.1).abs() < 1.0
        {
            return None;
        }

        let scale = self.window.scale_factor();
        let old_pos = self.window.outer_position().ok()?;
        let old_size = self.window.outer_size();
        let new_phys_w = (w * scale).round() as i32;
        let new_phys_h = (h * scale).round() as i32;

        self.last_logical_size = (w, h);
        self.window.set_inner_size(LogicalSize::new(w, h));

        let mut moved_to = None;
        if let Some(m_rect) = current_monitor_rect(&self.window) {
            let (nx, ny) = compute_anchored_position(
                (old_pos.x, old_pos.y),
                (old_size.width as i32, old_size.height as i32),
                (new_phys_w, new_phys_h),
                m_rect,
            );
            if nx != old_pos.x || ny != old_pos.y {
                self.window
                    .set_outer_position(PhysicalPosition::new(nx, ny));
                moved_to = Some((nx, ny));
            }
        }
        push_to_bottom(self.window.hwnd() as HWND);
        moved_to
    }

    pub(super) fn reattach_desktop_owner(&self) {
        reattach_desktop_owner_hwnd(self.window.hwnd() as HWND);
    }

    pub(super) fn current_position(&self) -> Option<(i32, i32)> {
        self.window.outer_position().ok().map(|p| (p.x, p.y))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_build_overlay_html_replaces_placeholders() {
        let html = build_overlay_html("vi", "light");
        assert!(!html.contains("/*__OVERLAY_CSS__*/"));
        assert!(!html.contains("/*__OVERLAY_JS__*/"));
        assert!(!html.contains("__LOGO_SYMBOL__"));
        assert!(!html.contains("__LANG__"));
        assert!(!html.contains("__THEME__"));
        assert!(html.contains(r#"lang="vi""#));
        assert!(html.contains(r#"data-theme="light""#));
        assert!(html.contains(r#"id="app-logo""#));
        assert!(html.contains(r#"id="pill-shell""#));
        assert!(html.contains(r#"id="dock-shell""#));
    }

    #[test]
    fn test_clamp_position_to_rects_recovers_offscreen_window() {
        let monitors = [(0, 0, 1920, 1080)];
        // Unplugged right-side secondary monitor position recovers to primary right edge.
        assert_eq!(clamp_position_to_rects(2400, 120, 300, 180, &monitors), (1620, 120));
        // Negative off-screen position recovers to top-left.
        assert_eq!(clamp_position_to_rects(-500, -100, 300, 180, &monitors), (0, 0));
        // Valid inside position stays unchanged.
        assert_eq!(clamp_position_to_rects(400, 200, 300, 180, &monitors), (400, 200));
    }

    #[test]
    fn test_compute_anchored_position_preserves_right_and_bottom_edges() {
        let mon = (0, 0, 1920, 1080);
        // Top-right corner: expanding width shifts left so right edge stays fixed.
        let pos_tr = compute_anchored_position((1836, 24), (60, 60), (300, 200), mon);
        assert_eq!(pos_tr, (1596, 24));

        // Bottom-right corner: expanding shifts left and up so bottom-right stays fixed.
        let pos_br = compute_anchored_position((1836, 996), (60, 60), (300, 200), mon);
        assert_eq!(pos_br, (1596, 856));

        // Top-left corner: stays anchored at top-left.
        let pos_tl = compute_anchored_position((24, 24), (60, 60), (300, 200), mon);
        assert_eq!(pos_tl, (24, 24));
    }
}
