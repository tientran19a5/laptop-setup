#![allow(non_snake_case)]

use super::logo_symbol;
use super::protocol::UserEvent;
use crate::win32::{to_wide, BOOL, DWORD, HWND, LPARAM, UINT};
use std::ptr::{null, null_mut};
use tao::dpi::{LogicalSize, PhysicalPosition};
use tao::event_loop::{EventLoopProxy, EventLoopWindowTarget};
use tao::platform::windows::{WindowBuilderExtWindows, WindowExtWindows};
use tao::window::{Window, WindowBuilder};
use wry::{WebContext, WebView, WebViewBuilder};

const OVERLAY_HTML: &str = include_str!("../overlay.html");
const OVERLAY_CSS: &str = include_str!("../overlay.css");
const OVERLAY_JS: &str = include_str!("../frontend/overlay.js");

const GWLP_HWNDPARENT: i32 = -8;
const GWL_EXSTYLE: i32 = -20;
const WS_EX_TOPMOST: isize = 0x0000_0008;
const WS_EX_TRANSPARENT: isize = 0x0000_0020;
const WS_EX_TOOLWINDOW: isize = 0x0000_0080;
const WS_EX_APPWINDOW: isize = 0x0004_0000;
const WS_EX_NOACTIVATE: isize = 0x0800_0000;
const DWMWA_CLOAKED: DWORD = 14;
const GW_HWNDNEXT: UINT = 2;
const GW_HWNDPREV: UINT = 3;
const GW_OWNER: UINT = 4;
const HWND_TOP: HWND = null_mut();
const HWND_BOTTOM: HWND = std::ptr::without_provenance_mut(1);
const SWP_NOSIZE: UINT = 0x0001;
const SWP_NOMOVE: UINT = 0x0002;
const SWP_NOZORDER: UINT = 0x0004;
const SWP_NOACTIVATE: UINT = 0x0010;
const SWP_FRAMECHANGED: UINT = 0x0020;
const SWP_NOOWNERZORDER: UINT = 0x0200;
const SW_SHOWNOACTIVATE: i32 = 4;
const MONITORINFOF_PRIMARY: DWORD = 1;
const MONITOR_DEFAULTTONEAREST: DWORD = 2;
const WM_NCLBUTTONDOWN: UINT = 0x00A1;
const HTCAPTION: usize = 2;

const DEFAULT_MARGIN_PX: i32 = 24;
const SCREEN_PADDING_LOGICAL: f64 = 16.0;
const MIN_LOGICAL_W: f64 = 48.0;
const MAX_LOGICAL_W: f64 = 440.0;
const MIN_LOGICAL_H: f64 = 48.0;
const MAX_LOGICAL_H: f64 = 460.0;

#[allow(clippy::upper_case_acronyms)]
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct RECT {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[allow(clippy::upper_case_acronyms)]
#[repr(C)]
struct MONITORINFO {
    cbSize: DWORD,
    rcMonitor: RECT,
    rcWork: RECT,
    dwFlags: DWORD,
}

impl Default for MONITORINFO {
    fn default() -> Self {
        Self {
            cbSize: std::mem::size_of::<Self>() as DWORD,
            rcMonitor: RECT::default(),
            rcWork: RECT::default(),
            dwFlags: 0,
        }
    }
}

#[allow(clippy::upper_case_acronyms)]
type HMONITOR = *mut std::ffi::c_void;
#[allow(clippy::upper_case_acronyms)]
type HDC = *mut std::ffi::c_void;

#[link(name = "user32")]
extern "system" {
    fn GetShellWindow() -> HWND;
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
    fn EnumDisplayMonitors(
        hdc: HDC,
        lprcClip: *const RECT,
        lpfnEnum: unsafe extern "system" fn(HMONITOR, HDC, *mut RECT, LPARAM) -> BOOL,
        dwData: LPARAM,
    ) -> BOOL;
    fn GetMonitorInfoW(hMonitor: HMONITOR, lpmi: *mut MONITORINFO) -> BOOL;
    fn MonitorFromWindow(hwnd: HWND, dwFlags: DWORD) -> HMONITOR;
    fn GetWindow(hWnd: HWND, uCmd: UINT) -> HWND;
    fn GetWindowRect(hWnd: HWND, lpRect: *mut RECT) -> BOOL;
    fn IsWindowVisible(hWnd: HWND) -> BOOL;
    fn IsIconic(hWnd: HWND) -> BOOL;
    fn GetForegroundWindow() -> HWND;
    fn SetForegroundWindow(hWnd: HWND) -> BOOL;
    fn ReleaseCapture() -> BOOL;
    fn SendMessageW(hWnd: HWND, Msg: UINT, wParam: usize, lParam: LPARAM) -> isize;
}

#[link(name = "dwmapi")]
extern "system" {
    fn DwmGetWindowAttribute(
        hwnd: HWND,
        dwAttribute: DWORD,
        pvAttribute: *mut std::ffi::c_void,
        cbAttribute: DWORD,
    ) -> i32;
}

pub(super) fn build_overlay_html(lang: &str, theme: &str) -> String {
    OVERLAY_HTML
        .replace("/*__OVERLAY_CSS__*/", OVERLAY_CSS)
        .replace("/*__OVERLAY_JS__*/", OVERLAY_JS)
        .replace("__LOGO_SYMBOL__", &logo_symbol())
        .replace("__LANG__", lang)
        .replace("__THEME__", theme)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct OverlayPlacement {
    pub(super) x: i32,
    pub(super) y: i32,
    pub(super) rel_x: Option<f64>,
    pub(super) rel_y: Option<f64>,
    pub(super) work_rect: Option<(i32, i32, i32, i32)>,
}

impl OverlayPlacement {
    pub(super) fn from_prefs(prefs: &crate::i18n::Prefs) -> Option<Self> {
        let (x, y) = prefs.overlay_x.zip(prefs.overlay_y)?;
        let rel_x = prefs
            .overlay_rel_x
            .filter(|v| v.is_finite())
            .map(|v| v.clamp(0.0, 1.0));
        let rel_y = prefs
            .overlay_rel_y
            .filter(|v| v.is_finite())
            .map(|v| v.clamp(0.0, 1.0));
        let work_rect = prefs
            .overlay_work_rect
            .map(|[l, t, r, b]| (l, t, r, b))
            .filter(|&(l, t, r, b)| r > l && b > t);
        Some(Self {
            x,
            y,
            rel_x,
            rel_y,
            work_rect,
        })
    }

    pub(super) fn write_to_prefs(&self, prefs: &mut crate::i18n::Prefs) {
        prefs.overlay_x = Some(self.x);
        prefs.overlay_y = Some(self.y);
        prefs.overlay_rel_x = self.rel_x;
        prefs.overlay_rel_y = self.rel_y;
        prefs.overlay_work_rect = self.work_rect.map(|(l, t, r, b)| [l, t, r, b]);
    }
}

pub(super) fn is_valid_window_pos(x: i32, y: i32) -> bool {
    x > -30_000 && y > -30_000 && x < 100_000 && y < 100_000
}

fn round_rel(v: f64) -> f64 {
    (v.clamp(0.0, 1.0) * 10_000.0).round() / 10_000.0
}

pub(super) fn compute_relative_coords(
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    work: (i32, i32, i32, i32),
) -> (f64, f64) {
    let (l, t, r, b) = work;
    let avail_w = (r - l - w).max(0) as f64;
    let avail_h = (b - t - h).max(0) as f64;
    let rx = if avail_w > 0.0 {
        (x - l) as f64 / avail_w
    } else {
        0.0
    };
    let ry = if avail_h > 0.0 {
        (y - t) as f64 / avail_h
    } else {
        0.0
    };
    (round_rel(rx), round_rel(ry))
}

fn make_placement(x: i32, y: i32, w: i32, h: i32, work: (i32, i32, i32, i32)) -> OverlayPlacement {
    let (rel_x, rel_y) = compute_relative_coords(x, y, w, h, work);
    OverlayPlacement {
        x,
        y,
        rel_x: Some(rel_x),
        rel_y: Some(rel_y),
        work_rect: Some(work),
    }
}

fn find_desktop_host_hwnd() -> Option<HWND> {
    unsafe {
        let defview_w = to_wide("SHELLDLL_DefView");
        let shell = GetShellWindow();
        if !shell.is_null() && IsWindowVisible(shell) != 0 {
            let defview = FindWindowExW(shell, null_mut(), defview_w.as_ptr(), null());
            if !defview.is_null() {
                return Some(shell);
            }
        }

        let progman_w = to_wide("Progman");
        let workerw_w = to_wide("WorkerW");

        let progman = FindWindowW(progman_w.as_ptr(), null());
        if !progman.is_null() && IsWindowVisible(progman) != 0 {
            let defview = FindWindowExW(progman, null_mut(), defview_w.as_ptr(), null());
            if !defview.is_null() {
                return Some(progman);
            }
        }

        let mut worker = null_mut();
        loop {
            worker = FindWindowExW(null_mut(), worker, workerw_w.as_ptr(), null());
            if worker.is_null() {
                break;
            }
            if IsWindowVisible(worker) != 0 {
                let defview = FindWindowExW(worker, null_mut(), defview_w.as_ptr(), null());
                if !defview.is_null() {
                    return Some(worker);
                }
            }
        }

        if !shell.is_null() && IsWindowVisible(shell) != 0 {
            Some(shell)
        } else if !progman.is_null() && IsWindowVisible(progman) != 0 {
            Some(progman)
        } else {
            None
        }
    }
}

fn apply_toolwindow_style(hwnd: HWND) {
    if hwnd.is_null() {
        return;
    }
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let next = (ex | WS_EX_TOOLWINDOW) & !WS_EX_APPWINDOW;
        if next != ex {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next);
            SetWindowPos(
                hwnd,
                null_mut(),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
    }
}

fn set_window_pos_sync(hwnd: HWND, x: i32, y: i32) {
    if hwnd.is_null() {
        return;
    }
    unsafe {
        SetWindowPos(
            hwnd,
            null_mut(),
            x,
            y,
            0,
            0,
            SWP_NOZORDER | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
        );
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ZOrderTarget {
    Top,
    Bottom,
    After(isize),
}

fn select_desktop_zorder_target(
    prev_is_null: bool,
    next_is_null: bool,
    first_non_topmost_above_desktop: Option<isize>,
) -> ZOrderTarget {
    if let Some(target) = first_non_topmost_above_desktop {
        return ZOrderTarget::After(target);
    }
    if prev_is_null && next_is_null {
        ZOrderTarget::Bottom
    } else {
        ZOrderTarget::Top
    }
}

/// Each entry in `below_entries` is `(is_desktop, is_normal_visible)`.
fn is_layer_order_already_valid(
    desktop_seen_above: bool,
    below_entries: &[(bool, bool)],
) -> bool {
    if desktop_seen_above {
        return false;
    }
    for &(is_desktop, is_normal_visible) in below_entries {
        if is_desktop {
            break;
        }
        if is_normal_visible {
            return false;
        }
    }
    true
}

unsafe fn is_window_cloaked(hwnd: HWND) -> bool {
    let mut cloaked: DWORD = 0;
    let hr = DwmGetWindowAttribute(
        hwnd,
        DWMWA_CLOAKED,
        (&mut cloaked as *mut DWORD) as *mut std::ffi::c_void,
        std::mem::size_of::<DWORD>() as DWORD,
    );
    hr == 0 && cloaked != 0
}

unsafe fn is_normal_visible_window(hwnd: HWND) -> bool {
    if hwnd.is_null() || IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 {
        return false;
    }
    let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
    if (ex & (WS_EX_TOPMOST | WS_EX_TRANSPARENT)) != 0 {
        return false;
    }
    if (ex & WS_EX_TOOLWINDOW) != 0 && (ex & WS_EX_NOACTIVATE) != 0 {
        return false;
    }
    if is_window_cloaked(hwnd) {
        return false;
    }
    match get_window_rect_tuple(hwnd) {
        Some((l, t, r, b)) => (r - l) > 1 && (b - t) > 1,
        None => false,
    }
}

unsafe fn is_already_at_desktop_layer(hwnd: HWND, desktop: HWND) -> bool {
    let mut desktop_seen_above = false;
    let mut cur = GetWindow(hwnd, GW_HWNDPREV);
    let mut steps = 0usize;
    while !cur.is_null() && steps < 512 {
        steps += 1;
        if cur == desktop {
            desktop_seen_above = true;
            break;
        }
        cur = GetWindow(cur, GW_HWNDPREV);
    }

    let mut below_entries = Vec::new();
    let mut cur_below = GetWindow(hwnd, GW_HWNDNEXT);
    let mut below_steps = 0usize;
    while !cur_below.is_null() && below_steps < 512 {
        below_steps += 1;
        let is_desktop = cur_below == desktop;
        let is_normal = !is_desktop && is_normal_visible_window(cur_below);
        below_entries.push((is_desktop, is_normal));
        if is_desktop || is_normal {
            break;
        }
        cur_below = GetWindow(cur_below, GW_HWNDNEXT);
    }

    is_layer_order_already_valid(desktop_seen_above, &below_entries)
}

fn should_update_desktop_owner(current_owner: isize, desktop: isize) -> bool {
    desktop != 0 && current_owner != desktop
}

/// Attaches the overlay window's Win32 owner (`GWLP_HWNDPARENT`, not `SetParent`) to the
/// Desktop host (`Progman` / `WorkerW`) so "Show desktop" (`Win+D` / taskbar Show desktop)
/// atomically keeps the overlay above the desktop without hiding or flickering it.
fn attach_desktop_owner_for(hwnd: HWND, desktop: HWND) {
    if hwnd.is_null() || desktop.is_null() || hwnd == desktop {
        return;
    }
    unsafe {
        let current_owner = GetWindow(hwnd, GW_OWNER);
        if should_update_desktop_owner(current_owner as isize, desktop as isize) {
            SetWindowLongPtrW(hwnd, GWLP_HWNDPARENT, desktop as isize);
        }
    }
}

fn attach_desktop_owner(hwnd: HWND) {
    if let Some(desktop) = find_desktop_host_hwnd() {
        attach_desktop_owner_for(hwnd, desktop);
    }
}

fn detach_desktop_owner(hwnd: HWND) {
    if hwnd.is_null() {
        return;
    }
    unsafe {
        if !GetWindow(hwnd, GW_OWNER).is_null() {
            SetWindowLongPtrW(hwnd, GWLP_HWNDPARENT, 0);
        }
    }
}

fn place_above_desktop(hwnd: HWND) {
    if hwnd.is_null() {
        return;
    }
    unsafe {
        if IsIconic(hwnd) != 0 {
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        apply_toolwindow_style(hwnd);

        let Some(desktop) = find_desktop_host_hwnd() else {
            return;
        };
        attach_desktop_owner_for(hwnd, desktop);

        if is_already_at_desktop_layer(hwnd, desktop) {
            return;
        }

        let immediate_prev = GetWindow(desktop, GW_HWNDPREV);
        if !immediate_prev.is_null() && immediate_prev == hwnd {
            return;
        }
        let immediate_next = GetWindow(desktop, GW_HWNDNEXT);

        let mut first_non_topmost_above_desktop = None;
        let mut cur = immediate_prev;
        let mut steps = 0usize;
        while !cur.is_null() && steps < 512 {
            steps += 1;
            if cur != hwnd {
                let ex = GetWindowLongPtrW(cur, GWL_EXSTYLE);
                if (ex & WS_EX_TOPMOST) != 0 {
                    break;
                }
                first_non_topmost_above_desktop = Some(cur as isize);
                break;
            }
            cur = GetWindow(cur, GW_HWNDPREV);
        }

        let insert_after = match select_desktop_zorder_target(
            immediate_prev.is_null(),
            immediate_next.is_null(),
            first_non_topmost_above_desktop,
        ) {
            ZOrderTarget::Top => HWND_TOP,
            ZOrderTarget::Bottom => HWND_BOTTOM,
            ZOrderTarget::After(raw) => raw as HWND,
        };

        if insert_after != hwnd {
            SetWindowPos(
                hwnd,
                insert_after,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            );
        }
    }
}

fn get_window_rect_tuple(hwnd: HWND) -> Option<(i32, i32, i32, i32)> {
    if hwnd.is_null() {
        return None;
    }
    unsafe {
        let mut rc = RECT::default();
        if GetWindowRect(hwnd, &mut rc) != 0 {
            Some((rc.left, rc.top, rc.right, rc.bottom))
        } else {
            None
        }
    }
}

unsafe extern "system" fn enum_monitor_cb(
    hmon: HMONITOR,
    _hdc: HDC,
    _lprc: *mut RECT,
    dw_data: LPARAM,
) -> BOOL {
    let list = &mut *(dw_data as *mut Vec<(bool, (i32, i32, i32, i32))>);
    let mut mi = MONITORINFO::default();
    if GetMonitorInfoW(hmon, &mut mi) != 0 {
        let r = mi.rcWork;
        if r.right > r.left && r.bottom > r.top {
            let is_primary = (mi.dwFlags & MONITORINFOF_PRIMARY) != 0;
            list.push((is_primary, (r.left, r.top, r.right, r.bottom)));
        }
    }
    1
}

/// Returns usable work-area rects `(left, top, right, bottom)` in physical pixels,
/// sorted with the primary monitor first.
fn monitor_work_rects(window: Option<&Window>) -> Vec<(i32, i32, i32, i32)> {
    let mut collected: Vec<(bool, (i32, i32, i32, i32))> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(
            null_mut(),
            null(),
            enum_monitor_cb,
            (&mut collected as *mut Vec<(bool, (i32, i32, i32, i32))>) as LPARAM,
        );
    }
    if !collected.is_empty() {
        collected.sort_by_key(|(is_primary, _)| !*is_primary);
        return collected.into_iter().map(|(_, rect)| rect).collect();
    }

    let mut fallback = Vec::new();
    if let Some(win) = window {
        let primary_rect = win.primary_monitor().map(|m| {
            let p = m.position();
            let s = m.size();
            (p.x, p.y, p.x + s.width as i32, p.y + s.height as i32)
        });
        if let Some(pr) = primary_rect {
            if pr.2 > pr.0 && pr.3 > pr.1 {
                fallback.push(pr);
            }
        }
        for m in win.available_monitors() {
            let p = m.position();
            let s = m.size();
            let rect = (p.x, p.y, p.x + s.width as i32, p.y + s.height as i32);
            if rect.2 > rect.0 && rect.3 > rect.1 && !fallback.contains(&rect) {
                fallback.push(rect);
            }
        }
    }
    fallback
}

fn current_monitor_work_rect(hwnd: HWND, window: &Window) -> Option<(i32, i32, i32, i32)> {
    if !hwnd.is_null() {
        unsafe {
            let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            if !hmon.is_null() {
                let mut mi = MONITORINFO::default();
                if GetMonitorInfoW(hmon, &mut mi) != 0 {
                    let r = mi.rcWork;
                    if r.right > r.left && r.bottom > r.top {
                        return Some((r.left, r.top, r.right, r.bottom));
                    }
                }
            }
        }
    }
    monitor_work_rects(Some(window)).into_iter().next()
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

fn default_position_on_work(
    w: i32,
    h: i32,
    scale: f64,
    work: (i32, i32, i32, i32),
) -> (i32, i32) {
    let margin = (DEFAULT_MARGIN_PX as f64 * scale.clamp(0.5, 4.0)).round() as i32;
    let (l, t, r, b) = work;
    let x = (r - w - margin).clamp(l, (r - w).max(l));
    let y = (t + margin).clamp(t, (b - h).max(t));
    (x, y)
}

pub(super) fn resolve_overlay_position(
    saved: Option<OverlayPlacement>,
    w: i32,
    h: i32,
    scale: f64,
    monitors: &[(i32, i32, i32, i32)],
) -> (i32, i32) {
    if monitors.is_empty() {
        let margin = (DEFAULT_MARGIN_PX as f64 * scale.clamp(0.5, 4.0)).round() as i32;
        return (margin, margin);
    }
    let primary = monitors[0];

    let Some(p) = saved else {
        return default_position_on_work(w, h, scale, primary);
    };

    // 1. Same screen work area still attached -> preserve exact pixel position (clamped to fit).
    if let Some(sw) = p.work_rect {
        if monitors.contains(&sw) && is_valid_window_pos(p.x, p.y) {
            return clamp_position_to_rects(p.x, p.y, w, h, &[sw]);
        }
    }

    // 2. Screen size/DPI/layout changed -> map proportionally using relative coordinates.
    if let (Some(rx), Some(ry)) = (
        p.rel_x.filter(|v| v.is_finite()),
        p.rel_y.filter(|v| v.is_finite()),
    ) {
        let target = if monitors.len() > 1 && is_valid_window_pos(p.x, p.y) {
            let cx = p.x.saturating_add(w / 2);
            let cy = p.y.saturating_add(h / 2);
            monitors
                .iter()
                .copied()
                .find(|&(l, t, r, b)| cx >= l && cx < r && cy >= t && cy < b)
                .unwrap_or(primary)
        } else {
            primary
        };
        let (l, t, r, b) = target;
        let avail_w = (r - l - w).max(0) as f64;
        let avail_h = (b - t - h).max(0) as f64;
        let nx = l + (rx.clamp(0.0, 1.0) * avail_w).round() as i32;
        let ny = t + (ry.clamp(0.0, 1.0) * avail_h).round() as i32;
        return clamp_position_to_rects(nx, ny, w, h, &[target]);
    }

    // 3. Legacy prefs without relative coords -> recover valid position or reset to primary top-right.
    if is_valid_window_pos(p.x, p.y) {
        clamp_position_to_rects(p.x, p.y, w, h, monitors)
    } else {
        default_position_on_work(w, h, scale, primary)
    }
}

pub(super) fn clamp_logical_size_to_work(
    logical_w: f64,
    logical_h: f64,
    work_rect: (i32, i32, i32, i32),
    scale: f64,
) -> (f64, f64) {
    let eff_scale = scale.clamp(0.5, 4.0);
    let work_logical_w = (work_rect.2 - work_rect.0).max(0) as f64 / eff_scale;
    let work_logical_h = (work_rect.3 - work_rect.1).max(0) as f64 / eff_scale;
    let max_w = MAX_LOGICAL_W.min((work_logical_w - SCREEN_PADDING_LOGICAL).max(MIN_LOGICAL_W));
    let max_h = MAX_LOGICAL_H.min((work_logical_h - SCREEN_PADDING_LOGICAL).max(MIN_LOGICAL_H));
    (
        logical_w.clamp(MIN_LOGICAL_W, max_w),
        logical_h.clamp(MIN_LOGICAL_H, max_h),
    )
}

pub(super) fn compute_max_grid_height(work_rect: (i32, i32, i32, i32), scale: f64) -> u32 {
    let eff_scale = scale.clamp(0.5, 4.0);
    let work_logical_h = (work_rect.3 - work_rect.1).max(0) as f64 / eff_scale;
    ((work_logical_h - 96.0).floor() as i32).clamp(140, 348) as u32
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

pub(super) struct DesktopOverlay {
    pub(super) window: Window,
    pub(super) webview: WebView,
    pub(super) ready: bool,
    pub(super) visible: bool,
    pub(super) has_initial_layout: bool,
    pub(super) dragging: bool,
    last_logical_size: (f64, f64),
    saved_placement: Option<OverlayPlacement>,
    last_applied_json: String,
    last_max_grid_height: u32,
}

impl DesktopOverlay {
    pub(super) fn create(
        target: &EventLoopWindowTarget<UserEvent>,
        web_context: &mut WebContext,
        proxy: &EventLoopProxy<UserEvent>,
        lang: &str,
        theme: &str,
        saved_placement: Option<OverlayPlacement>,
        initial_collapsed: bool,
    ) -> Option<Self> {
        let init_size: (f64, f64) = if initial_collapsed {
            (60.0, 60.0)
        } else {
            (280.0, 140.0)
        };

        let initial_monitors = monitor_work_rects(None);
        let (pre_x, pre_y) = resolve_overlay_position(
            saved_placement,
            init_size.0.round() as i32,
            init_size.1.round() as i32,
            1.0,
            &initial_monitors,
        );

        let window = WindowBuilder::new()
            .with_title("Laptop Setup Overlay")
            .with_decorations(false)
            .with_transparent(true)
            .with_undecorated_shadow(false)
            .with_resizable(false)
            .with_minimizable(false)
            .with_maximizable(false)
            .with_skip_taskbar(true)
            .with_focused(false)
            .with_visible(false)
            .with_inner_size(LogicalSize::new(init_size.0, init_size.1))
            .with_position(PhysicalPosition::new(pre_x, pre_y))
            .build(target)
            .ok()?;

        let hwnd = window.hwnd() as HWND;
        apply_toolwindow_style(hwnd);
        attach_desktop_owner(hwnd);

        let scale = window.scale_factor();
        let monitors = monitor_work_rects(Some(&window));
        let (w, h) = if let Some(first) = monitors.first().copied() {
            clamp_logical_size_to_work(init_size.0, init_size.1, first, scale)
        } else {
            init_size
        };
        let phys_w = (w * scale).round() as i32;
        let phys_h = (h * scale).round() as i32;
        let (init_x, init_y) = resolve_overlay_position(
            saved_placement,
            phys_w,
            phys_h,
            scale,
            &monitors,
        );
        set_window_pos_sync(hwnd, init_x, init_y);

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
            has_initial_layout: false,
            dragging: false,
            last_logical_size: (w, h),
            saved_placement,
            last_applied_json: String::new(),
            last_max_grid_height: 0,
        })
    }

    pub(super) fn apply_state(&mut self, json: &str) {
        if self.last_applied_json == json {
            return;
        }
        self.last_applied_json.clear();
        self.last_applied_json.push_str(json);
        let _ = self
            .webview
            .evaluate_script(&format!("window.__applyOverlayState({});", json));
    }

    pub(super) fn max_grid_height(&self) -> u32 {
        let hwnd = self.window.hwnd() as HWND;
        let scale = self.window.scale_factor();
        if let Some(work) = current_monitor_work_rect(hwnd, &self.window) {
            compute_max_grid_height(work, scale)
        } else {
            348
        }
    }

    fn apply_resolved_position(&self) -> bool {
        let hwnd = self.window.hwnd() as HWND;
        let scale = self.window.scale_factor();
        let phys_w = (self.last_logical_size.0 * scale).round() as i32;
        let phys_h = (self.last_logical_size.1 * scale).round() as i32;
        let monitors = monitor_work_rects(Some(&self.window));
        let (nx, ny) =
            resolve_overlay_position(self.saved_placement, phys_w, phys_h, scale, &monitors);
        if let Some((cur_x, cur_y, _, _)) = get_window_rect_tuple(hwnd) {
            if cur_x == nx && cur_y == ny {
                return false;
            }
        }
        set_window_pos_sync(hwnd, nx, ny);
        true
    }

    pub(super) fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
        let hwnd = self.window.hwnd() as HWND;
        if visible {
            let prev_fg = unsafe { GetForegroundWindow() };
            attach_desktop_owner(hwnd);
            self.apply_resolved_position();
            // Keep tao's internal WindowFlags::VISIBLE in sync so later resizes never hide it.
            self.window.set_visible(true);
            apply_toolwindow_style(hwnd);
            place_above_desktop(hwnd);
            unsafe {
                if !prev_fg.is_null() && prev_fg != hwnd && GetForegroundWindow() == hwnd {
                    SetForegroundWindow(prev_fg);
                }
            }
        } else {
            detach_desktop_owner(hwnd);
            self.window.set_visible(false);
        }
    }

    /// Performs a synchronous native caption drag, clamps the final position to the
    /// nearest monitor work area, records the updated `OverlayPlacement`, and re-layers
    /// the overlay right above the desktop.
    pub(super) fn start_native_drag(&mut self) -> Option<OverlayPlacement> {
        let hwnd = self.window.hwnd() as HWND;
        self.dragging = true;
        unsafe {
            ReleaseCapture();
            SendMessageW(hwnd, WM_NCLBUTTONDOWN, HTCAPTION, 0);
        }
        self.dragging = false;

        if unsafe { IsIconic(hwnd) } != 0 {
            return None;
        }
        let (l, t, r, b) = get_window_rect_tuple(hwnd)?;
        if !is_valid_window_pos(l, t) {
            return None;
        }
        let w = (r - l).max(1);
        let h = (b - t).max(1);
        let monitors = monitor_work_rects(Some(&self.window));
        let (cx, cy) = clamp_position_to_rects(l, t, w, h, &monitors);
        if cx != l || cy != t {
            set_window_pos_sync(hwnd, cx, cy);
        }
        let work = current_monitor_work_rect(hwnd, &self.window)
            .or_else(|| monitors.first().copied())?;
        let placement = make_placement(cx, cy, w, h, work);
        self.saved_placement = Some(placement);
        place_above_desktop(hwnd);
        Some(placement)
    }

    /// Resizes the overlay window tightly around its rendered content.
    /// On the first layout after startup it hydrates directly to `saved_placement`
    /// without overwriting the user's saved position.
    pub(super) fn resize_anchored(
        &mut self,
        logical_w: f64,
        logical_h: f64,
    ) -> Option<OverlayPlacement> {
        let hwnd = self.window.hwnd() as HWND;
        let scale = self.window.scale_factor();
        let monitors = monitor_work_rects(Some(&self.window));
        let work_opt = current_monitor_work_rect(hwnd, &self.window)
            .or_else(|| monitors.first().copied());
        let (w, h) = match work_opt {
            Some(work) => clamp_logical_size_to_work(logical_w, logical_h, work, scale),
            None => (
                logical_w.clamp(MIN_LOGICAL_W, MAX_LOGICAL_W),
                logical_h.clamp(MIN_LOGICAL_H, MAX_LOGICAL_H),
            ),
        };
        let new_phys_w = (w * scale).round() as i32;
        let new_phys_h = (h * scale).round() as i32;

        if !self.has_initial_layout {
            self.has_initial_layout = true;
            self.last_logical_size = (w, h);
            self.window.set_inner_size(LogicalSize::new(w, h));
            let (nx, ny) = resolve_overlay_position(
                self.saved_placement,
                new_phys_w,
                new_phys_h,
                scale,
                &monitors,
            );
            set_window_pos_sync(hwnd, nx, ny);
            if self.visible {
                place_above_desktop(hwnd);
            }
            return None;
        }

        if (w - self.last_logical_size.0).abs() < 1.0 && (h - self.last_logical_size.1).abs() < 1.0
        {
            return None;
        }

        let (old_x, old_y, old_w, old_h) = match get_window_rect_tuple(hwnd) {
            Some((l, t, r, b)) if is_valid_window_pos(l, t) => (l, t, (r - l).max(1), (b - t).max(1)),
            _ => {
                let sz = self.window.outer_size();
                let pos = self.window.outer_position().ok()?;
                (pos.x, pos.y, sz.width as i32, sz.height as i32)
            }
        };

        self.last_logical_size = (w, h);
        self.window.set_inner_size(LogicalSize::new(w, h));

        let mut moved_placement = None;
        if let Some(work) = work_opt {
            let (nx, ny) = compute_anchored_position(
                (old_x, old_y),
                (old_w, old_h),
                (new_phys_w, new_phys_h),
                work,
            );
            if nx != old_x || ny != old_y {
                set_window_pos_sync(hwnd, nx, ny);
            }
            let p = make_placement(nx, ny, new_phys_w, new_phys_h, work);
            self.saved_placement = Some(p);
            moved_placement = Some(p);
        }
        if self.visible {
            place_above_desktop(hwnd);
        }
        moved_placement
    }

    /// Re-clamps size and position after a display resolution, work-area, or DPI change.
    /// Keeps `self.saved_placement` intact so reconnecting a previous monitor restores it.
    /// Returns `true` if size, position, or max grid height changed.
    pub(super) fn adapt_to_screen(&mut self) -> bool {
        let hwnd = self.window.hwnd() as HWND;
        let scale = self.window.scale_factor();
        let monitors = monitor_work_rects(Some(&self.window));
        let mut changed = false;
        if let Some(work) =
            current_monitor_work_rect(hwnd, &self.window).or_else(|| monitors.first().copied())
        {
            let (w, h) =
                clamp_logical_size_to_work(self.last_logical_size.0, self.last_logical_size.1, work, scale);
            if (w - self.last_logical_size.0).abs() >= 1.0
                || (h - self.last_logical_size.1).abs() >= 1.0
            {
                self.last_logical_size = (w, h);
                self.window.set_inner_size(LogicalSize::new(w, h));
                changed = true;
            }
            let next_max_h = compute_max_grid_height(work, scale);
            if next_max_h != self.last_max_grid_height {
                self.last_max_grid_height = next_max_h;
                changed = true;
            }
        }
        if self.apply_resolved_position() {
            changed = true;
        }
        if self.visible {
            place_above_desktop(hwnd);
        }
        changed
    }

    pub(super) fn ensure_desktop_layer(&mut self) {
        if !self.visible || self.dragging {
            return;
        }
        let hwnd = self.window.hwnd() as HWND;
        if unsafe { GetForegroundWindow() } == hwnd {
            return;
        }
        place_above_desktop(hwnd);
    }

    pub(super) fn capture_current_placement(&self) -> Option<OverlayPlacement> {
        if !self.visible || !self.has_initial_layout || self.dragging {
            return None;
        }
        let hwnd = self.window.hwnd() as HWND;
        unsafe {
            if IsIconic(hwnd) != 0 || IsWindowVisible(hwnd) == 0 {
                return None;
            }
        }
        let (l, t, r, b) = get_window_rect_tuple(hwnd)?;
        if !is_valid_window_pos(l, t) {
            return None;
        }
        let w = (r - l).max(1);
        let h = (b - t).max(1);
        let work = current_monitor_work_rect(hwnd, &self.window)
            .or_else(|| monitor_work_rects(Some(&self.window)).into_iter().next())?;
        Some(make_placement(l, t, w, h, work))
    }
}

impl Drop for DesktopOverlay {
    fn drop(&mut self) {
        detach_desktop_owner(self.window.hwnd() as HWND);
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

    #[test]
    fn test_resolve_overlay_position_preserves_exact_pixels_on_same_screen() {
        let work = (0, 0, 1920, 1032);
        let saved = make_placement(723, 311, 280, 180, work);
        let pos = resolve_overlay_position(Some(saved), 280, 180, 1.0, &[work]);
        assert_eq!(pos, (723, 311));
    }

    #[test]
    fn test_resolve_overlay_position_adapts_proportionally_to_smaller_screen() {
        let big = (0, 0, 2560, 1392);
        let small = (0, 0, 1366, 720);
        let w = 280;
        let h = 180;

        // Bottom-right stays bottom-right and fully inside small screen.
        let br = make_placement(big.2 - w, big.3 - h, w, h, big);
        assert_eq!(
            resolve_overlay_position(Some(br), w, h, 1.0, &[small]),
            (small.2 - w, small.3 - h)
        );

        // Top-left stays top-left.
        let tl = make_placement(0, 0, w, h, big);
        assert_eq!(
            resolve_overlay_position(Some(tl), w, h, 1.0, &[small]),
            (0, 0)
        );

        // Center maps proportionally to center.
        let cx = (big.2 - w) / 2;
        let cy = (big.3 - h) / 2;
        let center = make_placement(cx, cy, w, h, big);
        let (rx, ry) = resolve_overlay_position(Some(center), w, h, 1.0, &[small]);
        assert!((rx - (small.2 - w) / 2).abs() <= 1);
        assert!((ry - (small.3 - h) / 2).abs() <= 1);
        assert!(rx >= small.0 && rx + w <= small.2);
        assert!(ry >= small.1 && ry + h <= small.3);
    }

    #[test]
    fn test_resolve_overlay_position_recovers_corrupted_minimized_coords() {
        let primary = (0, 0, 1920, 1032);
        let corrupted = OverlayPlacement {
            x: -32000,
            y: -32000,
            rel_x: None,
            rel_y: None,
            work_rect: None,
        };
        let pos = resolve_overlay_position(Some(corrupted), 280, 180, 1.0, &[primary]);
        assert_eq!(pos, (1920 - 280 - DEFAULT_MARGIN_PX, DEFAULT_MARGIN_PX));
    }

    #[test]
    fn test_resolve_overlay_position_respects_work_area_and_primary_monitor() {
        let primary = (0, 0, 1920, 1032); // taskbar occupies bottom 48px
        let secondary = (1920, 0, 3840, 1032);
        let pos = resolve_overlay_position(None, 280, 180, 1.0, &[primary, secondary]);
        assert_eq!(pos, (1920 - 280 - DEFAULT_MARGIN_PX, DEFAULT_MARGIN_PX));

        // Legacy position overlapping taskbar on primary clamps up into rcWork.
        let legacy_on_taskbar = OverlayPlacement {
            x: 500,
            y: 1000,
            rel_x: None,
            rel_y: None,
            work_rect: None,
        };
        assert_eq!(
            resolve_overlay_position(Some(legacy_on_taskbar), 280, 180, 1.0, &[primary]),
            (500, 1032 - 180)
        );
    }

    #[test]
    fn test_clamp_logical_size_and_max_grid_height_for_small_screen() {
        // Tiny/high-DPI work area: 800x480 physical at 1.5x scale => ~533x320 logical.
        let tiny_work = (0, 0, 800, 480);
        let (cw, ch) = clamp_logical_size_to_work(440.0, 460.0, tiny_work, 1.5);
        assert!(cw <= 440.0);
        assert!(ch <= 320.0 - SCREEN_PADDING_LOGICAL + 0.5);
        assert_eq!(compute_max_grid_height(tiny_work, 1.5), 224);

        // Extremely short screen clamps grid height floor to 140.
        assert_eq!(compute_max_grid_height((0, 0, 800, 200), 1.0), 140);
        // Large screen caps grid height at 348.
        assert_eq!(compute_max_grid_height((0, 0, 1920, 1032), 1.0), 348);
    }

    #[test]
    fn test_select_desktop_zorder_target_uses_bottom_for_isolated_win11_band() {
        assert_eq!(
            select_desktop_zorder_target(true, true, None),
            ZOrderTarget::Bottom
        );
        assert_eq!(
            select_desktop_zorder_target(false, true, Some(0x1234)),
            ZOrderTarget::After(0x1234)
        );
        assert_eq!(
            select_desktop_zorder_target(false, true, None),
            ZOrderTarget::Top
        );
    }

    #[test]
    fn test_is_layer_order_already_valid() {
        // Directly above desktop -> already valid, skip SetWindowPos.
        assert!(is_layer_order_already_valid(false, &[(true, false)]));
        // Only hidden/helper windows between overlay and desktop -> already valid.
        assert!(is_layer_order_already_valid(
            false,
            &[(false, false), (true, false)]
        ));
        // Visible normal window below overlay before desktop -> must re-layer down.
        assert!(!is_layer_order_already_valid(
            false,
            &[(false, true), (true, false)]
        ));
        // Desktop sits above overlay (e.g. after Win+D) -> must re-layer up.
        assert!(!is_layer_order_already_valid(true, &[]));
        // Visible window below desktop is ignored once desktop is reached.
        assert!(is_layer_order_already_valid(
            false,
            &[(true, false), (false, true)]
        ));
    }

    #[test]
    fn test_should_update_desktop_owner() {
        assert!(should_update_desktop_owner(0, 0x1011E));
        assert!(should_update_desktop_owner(0x10000, 0x1011E));
        assert!(!should_update_desktop_owner(0x1011E, 0x1011E));
        assert!(!should_update_desktop_owner(0, 0));
    }
}
