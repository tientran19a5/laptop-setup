use crate::catalog::{AppSpec, APPS};
use crate::detector::{normalize_selected_install_dir, DetectionStatus};
use crate::installer::{install_app_async, scan_async, EventBus, WorkerEvent, WM_WORKER_EVENT};
use crate::win32::*;
use std::collections::VecDeque;
use std::ptr::{null, null_mut};

const ID_BTN_REFRESH: usize = 1;
const ID_BTN_BROWSE: usize = 2;
const ID_BTN_DEFAULT_DIR: usize = 3;
const ID_BTN_PRIMARY: usize = 4;
const ID_BTN_OPEN_DIR: usize = 5;

struct ButtonHit {
    id: usize,
    rect: RECT,
}

struct AppUiState {
    hwnd: HWND,
    edit_dir: HWND,
    edit_brush: HBRUSH,
    font_title: HFONT,
    font_sub: HFONT,
    font_card_title: HFONT,
    font_body: HFONT,
    font_bold: HFONT,
    font_mono: HFONT,
    dpi: u32,
    spec: &'static AppSpec,
    status: DetectionStatus,
    winget_version: Option<String>,
    winget_checked: bool,
    logs: VecDeque<String>,
    buttons: Vec<ButtonHit>,
    hover_btn: Option<usize>,
    bus: Option<EventBus>,
}

impl AppUiState {
    fn new(spec: &'static AppSpec) -> Self {
        let mut logs = VecDeque::new();
        logs.push_back("▶ Khởi động công cụ kiểm tra phần mềm...".to_string());
        Self {
            hwnd: null_mut(),
            edit_dir: null_mut(),
            edit_brush: unsafe { CreateSolidBrush(rgb(28, 33, 43)) },
            font_title: null_mut(),
            font_sub: null_mut(),
            font_card_title: null_mut(),
            font_body: null_mut(),
            font_bold: null_mut(),
            font_mono: null_mut(),
            dpi: 96,
            spec,
            status: DetectionStatus::Checking,
            winget_version: None,
            winget_checked: false,
            logs,
            buttons: Vec::new(),
            hover_btn: None,
            bus: None,
        }
    }

    fn s(&self, px: i32) -> i32 {
        (px * self.dpi as i32 + 48) / 96
    }

    fn create_fonts(&mut self) {
        self.destroy_fonts();
        self.font_title = make_font("Segoe UI", self.s(22), FW_BOLD);
        self.font_sub = make_font("Segoe UI", self.s(13), FW_NORMAL);
        self.font_card_title = make_font("Segoe UI", self.s(18), FW_BOLD);
        self.font_body = make_font("Segoe UI", self.s(13), FW_NORMAL);
        self.font_bold = make_font("Segoe UI", self.s(13), FW_SEMIBOLD);
        self.font_mono = make_font("Consolas", self.s(12), FW_NORMAL);

        if !self.edit_dir.is_null() {
            unsafe {
                SendMessageW(self.edit_dir, WM_SETFONT, self.font_mono as WPARAM, 1);
            }
        }
    }

    fn destroy_fonts(&mut self) {
        for f in [
            &mut self.font_title,
            &mut self.font_sub,
            &mut self.font_card_title,
            &mut self.font_body,
            &mut self.font_bold,
            &mut self.font_mono,
        ] {
            if !f.is_null() {
                unsafe {
                    DeleteObject(*f as HGDIOBJ);
                }
                *f = null_mut();
            }
        }
    }

    fn push_log(&mut self, line: String) {
        self.logs.push_back(line);
        while self.logs.len() > 60 {
            self.logs.pop_front();
        }
    }

    fn layout_controls(&self, client_w: i32) {
        if self.edit_dir.is_null() {
            return;
        }
        let pad = self.s(24);
        let card_x = pad;
        let card_w = (client_w - pad * 2).max(self.s(400));
        let card_y = self.s(86);

        let dir_y = card_y + self.s(154);
        let btn_w = self.s(86);
        let gap = self.s(8);
        let edit_x = card_x + self.s(18);
        let edit_w = (card_w - self.s(36) - btn_w * 2 - gap * 2).max(self.s(160));
        let edit_h = self.s(28);

        unsafe {
            MoveWindow(self.edit_dir, edit_x, dir_y, edit_w, edit_h, 1);
        }
    }

    fn trigger_scan(&mut self) {
        if self.status.is_busy() && !matches!(self.status, DetectionStatus::Checking) {
            return;
        }
        self.status = DetectionStatus::Checking;
        self.push_log(format!("▶ Đang kiểm tra trạng thái {}...", self.spec.name));
        let custom_dir = get_window_text(self.edit_dir);
        if let Some(bus) = self.bus.clone() {
            scan_async(self.spec, custom_dir, bus);
        }
        unsafe {
            InvalidateRect(self.hwnd, null(), 0);
        }
    }

    fn trigger_install(&mut self) {
        if self.status.is_busy() {
            return;
        }
        let custom_dir = get_window_text(self.edit_dir);
        self.status = DetectionStatus::Installing("Đang chuẩn bị cài đặt...".to_string());
        unsafe {
            EnableWindow(self.edit_dir, 0);
        }
        if let Some(bus) = self.bus.clone() {
            install_app_async(self.spec, custom_dir, bus);
        }
        unsafe {
            InvalidateRect(self.hwnd, null(), 0);
        }
    }

    fn handle_button(&mut self, id: usize) {
        match id {
            ID_BTN_REFRESH => {
                self.trigger_scan();
            }
            ID_BTN_BROWSE => {
                if self.status.is_busy() {
                    return;
                }
                if let Some(picked) =
                    browse_for_folder(self.hwnd, "Chọn thư mục cài đặt Visual Studio Code")
                {
                    let normalized =
                        normalize_selected_install_dir(&picked, self.spec.folder_leaf_name);
                    set_window_text(self.edit_dir, &normalized);
                    self.push_log(format!("ℹ Đã chọn thư mục cài đặt: {}", normalized));
                    unsafe {
                        InvalidateRect(self.hwnd, null(), 0);
                    }
                }
            }
            ID_BTN_DEFAULT_DIR => {
                if self.status.is_busy() {
                    return;
                }
                set_window_text(self.edit_dir, "");
                self.push_log(
                    "ℹ Đã xóa đường dẫn tùy chỉnh (sẽ dùng thư mục mặc định của Windows)."
                        .to_string(),
                );
                unsafe {
                    InvalidateRect(self.hwnd, null(), 0);
                }
            }
            ID_BTN_PRIMARY => {
                self.trigger_install();
            }
            ID_BTN_OPEN_DIR => {
                if let DetectionStatus::Installed { install_dir, .. } = &self.status {
                    open_folder_in_explorer(install_dir);
                }
            }
            _ => {}
        }
    }

    fn process_events(&mut self) {
        let Some(bus) = &self.bus else { return };
        let events = bus.drain();
        if events.is_empty() {
            return;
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
                WorkerEvent::Log(msg) => {
                    self.push_log(msg);
                }
                WorkerEvent::InstallFinished { app_id, status } => {
                    if app_id == self.spec.id {
                        self.status = status;
                        unsafe {
                            EnableWindow(self.edit_dir, 1);
                        }
                    }
                }
            }
        }

        unsafe {
            InvalidateRect(self.hwnd, null(), 0);
        }
    }

    fn paint(&mut self, hdc: HDC, client: RECT) {
        self.buttons.clear();
        let w = client.right - client.left;
        let h = client.bottom - client.top;
        if w <= 0 || h <= 0 {
            return;
        }

        let mem_dc = unsafe { CreateCompatibleDC(hdc) };
        let mem_bmp = unsafe { CreateCompatibleBitmap(hdc, w, h) };
        let old_bmp = unsafe { SelectObject(mem_dc, mem_bmp as HGDIOBJ) };
        unsafe {
            SetBkMode(mem_dc, TRANSPARENT);
        }

        // Palette
        let bg_main = rgb(15, 19, 26);
        let bg_card = rgb(23, 28, 38);
        let bg_console = rgb(11, 14, 20);
        let border_card = rgb(44, 52, 68);
        let text_primary = rgb(241, 245, 249);
        let text_muted = rgb(148, 163, 184);
        let accent_blue = rgb(59, 130, 246);
        let accent_green = rgb(34, 197, 94);
        let accent_amber = rgb(245, 158, 11);
        let accent_red = rgb(239, 68, 68);

        fill_rect_solid(mem_dc, client, bg_main);

        let pad = self.s(24);

        // Header
        draw_text(
            mem_dc,
            "Laptop App Setup",
            RECT {
                left: pad,
                top: self.s(18),
                right: w - self.s(290),
                bottom: self.s(46),
            },
            self.font_title,
            text_primary,
            DT_LEFT | DT_SINGLELINE | DT_VCENTER,
        );
        draw_text(
            mem_dc,
            "Kiểm tra & cài đặt nhanh ứng dụng sau khi cài lại Windows",
            RECT {
                left: pad,
                top: self.s(46),
                right: w - self.s(290),
                bottom: self.s(68),
            },
            self.font_sub,
            text_muted,
            DT_LEFT | DT_SINGLELINE | DT_VCENTER,
        );

        // Winget badge
        let wg_text = if !self.winget_checked {
            "Winget: Đang kiểm tra...".to_string()
        } else if let Some(v) = &self.winget_version {
            format!("Winget: {}", v)
        } else {
            "Winget: Chưa có (Dùng tải trực tiếp)".to_string()
        };
        let wg_bg = if self.winget_version.is_some() {
            rgb(20, 48, 38)
        } else {
            rgb(44, 38, 22)
        };
        let wg_fg = if self.winget_version.is_some() {
            rgb(110, 231, 183)
        } else {
            rgb(252, 211, 77)
        };
        let wg_rect = RECT {
            left: w - pad - self.s(270),
            top: self.s(24),
            right: w - pad - self.s(122),
            bottom: self.s(54),
        };
        draw_round_box(mem_dc, wg_rect, wg_bg, border_card, self.s(10));
        draw_text(
            mem_dc,
            &wg_text,
            wg_rect,
            self.font_body,
            wg_fg,
            DT_CENTER | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS,
        );

        // Refresh button
        let refresh_rect = RECT {
            left: w - pad - self.s(114),
            top: self.s(24),
            right: w - pad,
            bottom: self.s(54),
        };
        let refresh_bg = if self.hover_btn == Some(ID_BTN_REFRESH) {
            rgb(45, 55, 72)
        } else {
            rgb(31, 38, 51)
        };
        draw_round_box(mem_dc, refresh_rect, refresh_bg, border_card, self.s(10));
        draw_text(
            mem_dc,
            "↻ Kiểm tra lại",
            refresh_rect,
            self.font_bold,
            text_primary,
            DT_CENTER | DT_SINGLELINE | DT_VCENTER,
        );
        self.buttons.push(ButtonHit {
            id: ID_BTN_REFRESH,
            rect: refresh_rect,
        });

        // Main App Card
        let card_x = pad;
        let card_y = self.s(86);
        let card_w = (w - pad * 2).max(self.s(400));
        let card_h = self.s(262);
        let card_rect = RECT {
            left: card_x,
            top: card_y,
            right: card_x + card_w,
            bottom: card_y + card_h,
        };
        draw_round_box(mem_dc, card_rect, bg_card, border_card, self.s(14));

        // Card Title & ID
        draw_text(
            mem_dc,
            self.spec.name,
            RECT {
                left: card_x + self.s(18),
                top: card_y + self.s(16),
                right: card_x + card_w - self.s(240),
                bottom: card_y + self.s(42),
            },
            self.font_card_title,
            text_primary,
            DT_LEFT | DT_SINGLELINE | DT_VCENTER,
        );
        draw_text(
            mem_dc,
            &format!("{}  •  Winget ID: {}", self.spec.category, self.spec.winget_id),
            RECT {
                left: card_x + self.s(18),
                top: card_y + self.s(42),
                right: card_x + card_w - self.s(240),
                bottom: card_y + self.s(62),
            },
            self.font_body,
            text_muted,
            DT_LEFT | DT_SINGLELINE | DT_VCENTER,
        );

        // Status Pill
        let (pill_text, pill_bg, pill_fg) = match &self.status {
            DetectionStatus::Checking => (
                "↻ Đang kiểm tra...".to_string(),
                rgb(23, 39, 68),
                rgb(147, 197, 253),
            ),
            DetectionStatus::Installed { version, .. } => (
                format!("● Đã cài đặt (v{})", version),
                rgb(18, 52, 36),
                rgb(110, 231, 183),
            ),
            DetectionStatus::NotInstalled => (
                "○ Chưa cài đặt".to_string(),
                rgb(56, 39, 15),
                rgb(252, 211, 77),
            ),
            DetectionStatus::Installing(_) => (
                "↻ Đang cài đặt...".to_string(),
                rgb(23, 39, 68),
                rgb(147, 197, 253),
            ),
            DetectionStatus::Failed(_) => (
                "✖ Cài đặt thất bại".to_string(),
                rgb(61, 22, 27),
                rgb(252, 165, 165),
            ),
        };
        let pill_rect = RECT {
            left: card_x + card_w - self.s(226),
            top: card_y + self.s(18),
            right: card_x + card_w - self.s(18),
            bottom: card_y + self.s(48),
        };
        draw_round_box(mem_dc, pill_rect, pill_bg, border_card, self.s(14));
        draw_text(
            mem_dc,
            &pill_text,
            pill_rect,
            self.font_bold,
            pill_fg,
            DT_CENTER | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS,
        );

        // Description
        draw_text(
            mem_dc,
            self.spec.description,
            RECT {
                left: card_x + self.s(18),
                top: card_y + self.s(68),
                right: card_x + card_w - self.s(18),
                bottom: card_y + self.s(90),
            },
            self.font_body,
            text_muted,
            DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS,
        );

        // Info detail box
        let info_line = match &self.status {
            DetectionStatus::Installed {
                version,
                install_dir,
                method,
                ..
            } => format!(
                "Phiên bản: {}   |   Nhận diện: {}   |   Thư mục: {}",
                version, method, install_dir
            ),
            DetectionStatus::Installing(step) => format!("Tiến trình: {}", step),
            DetectionStatus::Failed(err) => format!("Lỗi: {}", err),
            DetectionStatus::NotInstalled => {
                "Trạng thái: Chưa tìm thấy Visual Studio Code trên máy. Bấm nút bên dưới để tự động tải & cài."
                    .to_string()
            }
            DetectionStatus::Checking => "Đang quét Registry, thư mục cài đặt và biến môi trường PATH...".to_string(),
        };
        let info_color = match &self.status {
            DetectionStatus::Installed { .. } => rgb(167, 243, 208),
            DetectionStatus::Failed(_) => accent_red,
            DetectionStatus::NotInstalled => accent_amber,
            _ => rgb(147, 197, 253),
        };
        let info_rect = RECT {
            left: card_x + self.s(18),
            top: card_y + self.s(94),
            right: card_x + card_w - self.s(18),
            bottom: card_y + self.s(122),
        };
        draw_round_box(mem_dc, info_rect, rgb(17, 21, 29), border_card, self.s(8));
        draw_text(
            mem_dc,
            &info_line,
            RECT {
                left: info_rect.left + self.s(10),
                top: info_rect.top,
                right: info_rect.right - self.s(10),
                bottom: info_rect.bottom,
            },
            self.font_body,
            info_color,
            DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS,
        );

        // Install Dir Label
        draw_text(
            mem_dc,
            "Thư mục cài đặt (để trống = dùng thư mục mặc định của Windows):",
            RECT {
                left: card_x + self.s(18),
                top: card_y + self.s(130),
                right: card_x + card_w - self.s(18),
                bottom: card_y + self.s(150),
            },
            self.font_body,
            text_muted,
            DT_LEFT | DT_SINGLELINE | DT_VCENTER,
        );

        // Browse & Default buttons next to EDIT box
        let dir_y = card_y + self.s(154);
        let btn_w = self.s(86);
        let gap = self.s(8);
        let edit_h = self.s(28);
        let default_btn_rect = RECT {
            left: card_x + card_w - self.s(18) - btn_w,
            top: dir_y,
            right: card_x + card_w - self.s(18),
            bottom: dir_y + edit_h,
        };
        let browse_btn_rect = RECT {
            left: default_btn_rect.left - gap - btn_w,
            top: dir_y,
            right: default_btn_rect.left - gap,
            bottom: dir_y + edit_h,
        };

        let browse_bg = if self.hover_btn == Some(ID_BTN_BROWSE) {
            rgb(45, 55, 72)
        } else {
            rgb(31, 38, 51)
        };
        draw_round_box(mem_dc, browse_btn_rect, browse_bg, border_card, self.s(8));
        draw_text(
            mem_dc,
            "Chọn...",
            browse_btn_rect,
            self.font_bold,
            text_primary,
            DT_CENTER | DT_SINGLELINE | DT_VCENTER,
        );
        self.buttons.push(ButtonHit {
            id: ID_BTN_BROWSE,
            rect: browse_btn_rect,
        });

        let def_bg = if self.hover_btn == Some(ID_BTN_DEFAULT_DIR) {
            rgb(45, 55, 72)
        } else {
            rgb(31, 38, 51)
        };
        draw_round_box(mem_dc, default_btn_rect, def_bg, border_card, self.s(8));
        draw_text(
            mem_dc,
            "Mặc định",
            default_btn_rect,
            self.font_bold,
            text_muted,
            DT_CENTER | DT_SINGLELINE | DT_VCENTER,
        );
        self.buttons.push(ButtonHit {
            id: ID_BTN_DEFAULT_DIR,
            rect: default_btn_rect,
        });

        // Action Row
        let action_y = card_y + self.s(198);
        let action_h = self.s(42);
        let busy = self.status.is_busy();

        if self.status.is_installed() {
            let open_rect = RECT {
                left: card_x + self.s(18),
                top: action_y,
                right: card_x + self.s(216),
                bottom: action_y + action_h,
            };
            let open_bg = if self.hover_btn == Some(ID_BTN_OPEN_DIR) {
                rgb(37, 99, 235)
            } else {
                accent_blue
            };
            draw_round_box(mem_dc, open_rect, open_bg, open_bg, self.s(10));
            draw_text(
                mem_dc,
                "📂 Mở thư mục cài đặt",
                open_rect,
                self.font_bold,
                rgb(255, 255, 255),
                DT_CENTER | DT_SINGLELINE | DT_VCENTER,
            );
            self.buttons.push(ButtonHit {
                id: ID_BTN_OPEN_DIR,
                rect: open_rect,
            });

            let reinstall_rect = RECT {
                left: open_rect.right + self.s(12),
                top: action_y,
                right: open_rect.right + self.s(196),
                bottom: action_y + action_h,
            };
            let re_bg = if self.hover_btn == Some(ID_BTN_PRIMARY) {
                rgb(45, 55, 72)
            } else {
                rgb(31, 38, 51)
            };
            draw_round_box(mem_dc, reinstall_rect, re_bg, border_card, self.s(10));
            draw_text(
                mem_dc,
                "⬆ Cài lại / Cập nhật",
                reinstall_rect,
                self.font_bold,
                text_primary,
                DT_CENTER | DT_SINGLELINE | DT_VCENTER,
            );
            self.buttons.push(ButtonHit {
                id: ID_BTN_PRIMARY,
                rect: reinstall_rect,
            });
        } else {
            let install_rect = RECT {
                left: card_x + self.s(18),
                top: action_y,
                right: card_x + self.s(254),
                bottom: action_y + action_h,
            };
            let primary_bg = if busy {
                rgb(45, 55, 72)
            } else if self.hover_btn == Some(ID_BTN_PRIMARY) {
                rgb(22, 163, 74)
            } else {
                accent_green
            };
            let label = if busy {
                "↻ Đang xử lý..."
            } else {
                "⬇ Tải & Cài đặt VS Code"
            };
            draw_round_box(mem_dc, install_rect, primary_bg, primary_bg, self.s(10));
            draw_text(
                mem_dc,
                label,
                install_rect,
                self.font_bold,
                if busy { text_muted } else { rgb(10, 20, 14) },
                DT_CENTER | DT_SINGLELINE | DT_VCENTER,
            );
            if !busy {
                self.buttons.push(ButtonHit {
                    id: ID_BTN_PRIMARY,
                    rect: install_rect,
                });
            }

            draw_text(
                mem_dc,
                "Tự động thêm PATH & menu chuột phải 'Open with Code'",
                RECT {
                    left: install_rect.right + self.s(14),
                    top: action_y,
                    right: card_x + card_w - self.s(18),
                    bottom: action_y + action_h,
                },
                self.font_body,
                text_muted,
                DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS,
            );
        }

        // Bottom Activity Log Panel
        let log_top = card_y + card_h + self.s(18);
        let log_bottom = (h - self.s(20)).max(log_top + self.s(80));
        let log_rect = RECT {
            left: pad,
            top: log_top,
            right: w - pad,
            bottom: log_bottom,
        };
        draw_round_box(mem_dc, log_rect, bg_console, border_card, self.s(12));
        draw_text(
            mem_dc,
            "NHẬT KÝ HOẠT ĐỘNG",
            RECT {
                left: log_rect.left + self.s(14),
                top: log_rect.top + self.s(10),
                right: log_rect.right - self.s(14),
                bottom: log_rect.top + self.s(28),
            },
            self.font_bold,
            text_muted,
            DT_LEFT | DT_SINGLELINE | DT_VCENTER,
        );

        let line_h = self.s(19);
        let avail_h = (log_rect.bottom - log_rect.top - self.s(38)).max(line_h);
        let max_lines = (avail_h / line_h).max(1) as usize;
        let start = self.logs.len().saturating_sub(max_lines);
        let mut y = log_rect.top + self.s(32);
        for line in self.logs.iter().skip(start) {
            let color = if line.starts_with('✔') {
                rgb(110, 231, 183)
            } else if line.starts_with('✖') {
                rgb(252, 165, 165)
            } else if line.starts_with('⚠') {
                rgb(252, 211, 77)
            } else {
                rgb(203, 213, 225)
            };
            draw_text(
                mem_dc,
                line,
                RECT {
                    left: log_rect.left + self.s(14),
                    top: y,
                    right: log_rect.right - self.s(14),
                    bottom: y + line_h,
                },
                self.font_mono,
                color,
                DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS,
            );
            y += line_h;
        }

        unsafe {
            BitBlt(hdc, 0, 0, w, h, mem_dc, 0, 0, SRCCOPY);
            SelectObject(mem_dc, old_bmp);
            DeleteObject(mem_bmp as HGDIOBJ);
            DeleteDC(mem_dc);
        }
    }
}

fn make_font(face: &str, height: i32, weight: i32) -> HFONT {
    let face_w = to_wide(face);
    unsafe {
        CreateFontW(
            -height,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            DEFAULT_PITCH,
            face_w.as_ptr(),
        )
    }
}

fn fill_rect_solid(hdc: HDC, rect: RECT, color: COLORREF) {
    unsafe {
        let brush = CreateSolidBrush(color);
        FillRect(hdc, &rect, brush);
        DeleteObject(brush as HGDIOBJ);
    }
}

fn draw_round_box(hdc: HDC, rect: RECT, fill: COLORREF, border: COLORREF, radius: i32) {
    unsafe {
        let brush = CreateSolidBrush(fill);
        let pen = CreatePen(PS_SOLID, 1, border);
        let old_b = SelectObject(hdc, brush as HGDIOBJ);
        let old_p = SelectObject(hdc, pen as HGDIOBJ);
        RoundRect(hdc, rect.left, rect.top, rect.right, rect.bottom, radius, radius);
        SelectObject(hdc, old_b);
        SelectObject(hdc, old_p);
        DeleteObject(brush as HGDIOBJ);
        DeleteObject(pen as HGDIOBJ);
    }
}

fn draw_text(hdc: HDC, text: &str, mut rect: RECT, font: HFONT, color: COLORREF, flags: UINT) {
    let w = to_wide(text);
    unsafe {
        let old_f = SelectObject(hdc, font as HGDIOBJ);
        SetTextColor(hdc, color);
        DrawTextW(hdc, w.as_ptr(), -1, &mut rect, flags);
        SelectObject(hdc, old_f);
    }
}

fn pt_in_rect(rect: &RECT, x: i32, y: i32) -> bool {
    x >= rect.left && x <= rect.right && y >= rect.top && y <= rect.bottom
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: UINT, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_CREATE {
        let cs = lparam as *const CREATESTRUCTW;
        if !cs.is_null() && !(*cs).lpCreateParams.is_null() {
            let state_ptr = (*cs).lpCreateParams as *mut AppUiState;
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);
            let state = &mut *state_ptr;
            state.hwnd = hwnd;
            state.dpi = GetDpiForWindow(hwnd).max(96);

            let edit_cls = to_wide("EDIT");
            let init_dir = to_wide(state.spec.default_custom_dir);
            let hinst = GetModuleHandleW(null());
            state.edit_dir = CreateWindowExW(
                WS_EX_CLIENTEDGE,
                edit_cls.as_ptr(),
                init_dir.as_ptr(),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | ES_AUTOHSCROLL,
                0,
                0,
                100,
                28,
                hwnd,
                null_mut(),
                hinst,
                null_mut(),
            );
            state.create_fonts();
            let mut rc = RECT::default();
            GetClientRect(hwnd, &mut rc);
            state.layout_controls(rc.right - rc.left);
            state.bus = Some(EventBus::new(hwnd));
            state.trigger_scan();
        }
        return 0;
    }

    let state_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut AppUiState;
    if state_ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let state = &mut *state_ptr;

    match msg {
        WM_GETMINMAXINFO => {
            let mmi = &mut *(lparam as *mut MINMAXINFO);
            mmi.ptMinTrackSize.x = state.s(680);
            mmi.ptMinTrackSize.y = state.s(500);
            0
        }
        WM_SIZE => {
            let w = (lparam & 0xFFFF) as i16 as i32;
            state.layout_controls(w);
            InvalidateRect(hwnd, null(), 0);
            0
        }
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            let mut ps = std::mem::zeroed::<PAINTSTRUCT>();
            let hdc = BeginPaint(hwnd, &mut ps);
            let mut rc = RECT::default();
            GetClientRect(hwnd, &mut rc);
            state.paint(hdc, rc);
            EndPaint(hwnd, &ps);
            0
        }
        WM_CTLCOLOREDIT => {
            let hdc = wparam as HDC;
            SetTextColor(hdc, rgb(241, 245, 249));
            SetBkColor(hdc, rgb(28, 33, 43));
            state.edit_brush as LRESULT
        }
        WM_MOUSEMOVE => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            let hit = state
                .buttons
                .iter()
                .find(|b| pt_in_rect(&b.rect, x, y))
                .map(|b| b.id);
            if hit != state.hover_btn {
                state.hover_btn = hit;
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        WM_SETCURSOR => {
            if (wparam as HWND) == hwnd
                && (lparam & 0xFFFF) == HTCLIENT
                && state.hover_btn.is_some()
            {
                SetCursor(LoadCursorW(null_mut(), IDC_HAND as *const u16));
                return 1;
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_LBUTTONDOWN => {
            SetFocus(hwnd);
            0
        }
        WM_LBUTTONUP => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            if let Some(id) = state
                .buttons
                .iter()
                .find(|b| pt_in_rect(&b.rect, x, y))
                .map(|b| b.id)
            {
                state.handle_button(id);
            }
            0
        }
        WM_WORKER_EVENT => {
            state.process_events();
            0
        }
        WM_DESTROY => {
            state.destroy_fonts();
            if !state.edit_brush.is_null() {
                DeleteObject(state.edit_brush as HGDIOBJ);
                state.edit_brush = null_mut();
            }
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

pub fn run_gui() {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    let hinst = unsafe { GetModuleHandleW(null()) };
    let class_name = to_wide("LaptopAppSetupWindow");
    let title = to_wide("Laptop App Setup — Quản lý cài đặt phần mềm");

    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as UINT,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinst,
        hIcon: null_mut(),
        hCursor: unsafe { LoadCursorW(null_mut(), IDC_ARROW as *const u16) },
        hbrBackground: unsafe { GetStockObject(NULL_BRUSH) as HBRUSH },
        lpszMenuName: null(),
        lpszClassName: class_name.as_ptr(),
        hIconSm: null_mut(),
    };

    unsafe {
        RegisterClassExW(&wc);
    }

    let mut state = Box::new(AppUiState::new(&APPS[0]));
    let state_raw: *mut AppUiState = &mut *state;

    let sys_dpi = unsafe { GetDpiForSystem() }.max(96) as i32;
    let screen_w = unsafe { GetSystemMetrics(SM_CXSCREEN) };
    let screen_h = unsafe { GetSystemMetrics(SM_CYSCREEN) };
    let win_w = (820 * sys_dpi + 48) / 96;
    let win_h = (560 * sys_dpi + 48) / 96;
    let pos_x = ((screen_w - win_w) / 2).max(40);
    let pos_y = ((screen_h - win_h) / 2).max(40);

    let hwnd = unsafe {
        CreateWindowExW(
            0,
            class_name.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            pos_x,
            pos_y,
            win_w,
            win_h,
            null_mut(),
            null_mut(),
            hinst,
            state_raw as *mut std::ffi::c_void,
        )
    };

    if hwnd.is_null() {
        return;
    }

    enable_dark_titlebar(hwnd);
    unsafe {
        ShowWindow(hwnd, SW_SHOW);
        UpdateWindow(hwnd);
    }

    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    drop(state);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_gui_window_creation_and_paint() {
        let hinst = unsafe { GetModuleHandleW(null()) };
        let class_name = to_wide("LaptopAppSetupTestWindow");
        let title = to_wide("Test Window");

        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as UINT,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: null_mut(),
            hCursor: unsafe { LoadCursorW(null_mut(), IDC_ARROW as *const u16) },
            hbrBackground: unsafe { GetStockObject(NULL_BRUSH) as HBRUSH },
            lpszMenuName: null(),
            lpszClassName: class_name.as_ptr(),
            hIconSm: null_mut(),
        };

        unsafe {
            RegisterClassExW(&wc);
        }

        let mut state = Box::new(AppUiState::new(&APPS[0]));
        let state_raw: *mut AppUiState = &mut *state;

        let hwnd = unsafe {
            CreateWindowExW(
                0,
                class_name.as_ptr(),
                title.as_ptr(),
                WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
                100,
                100,
                820,
                560,
                null_mut(),
                null_mut(),
                hinst,
                state_raw as *mut std::ffi::c_void,
            )
        };

        assert!(!hwnd.is_null(), "CreateWindowExW returned null");
        assert_eq!(state.hwnd, hwnd, "WM_CREATE did not bind AppUiState");
        assert!(!state.edit_dir.is_null(), "Child EDIT control was not created");

        unsafe {
            ShowWindow(hwnd, SW_SHOW);
            UpdateWindow(hwnd);
            assert_ne!(IsWindowVisible(hwnd), 0, "Window should be visible");
            DestroyWindow(hwnd);
        }
    }
}
