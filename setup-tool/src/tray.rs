#![allow(non_snake_case)]
#![allow(non_camel_case_types)]
#![allow(clippy::upper_case_acronyms)]

use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};

use crate::win32::{
    reg_read_string, to_wide, BOOL, DWORD, HKEY, HKEY_CURRENT_USER, HWND, KEY_SET_VALUE, LPARAM,
    REG_SZ, UINT,
};

type HINSTANCE = *mut c_void;
type HICON = *mut c_void;
type HCURSOR = *mut c_void;
type HBRUSH = *mut c_void;
type HMENU = *mut c_void;
type HANDLE = *mut c_void;
type WPARAM = usize;
type LRESULT = isize;
type ATOM = u16;

const WM_NULL: UINT = 0x0000;
const WM_DESTROY: UINT = 0x0002;
const WM_CLOSE: UINT = 0x0010;
const WM_SETTINGCHANGE: UINT = 0x001A;
const WM_CONTEXTMENU: UINT = 0x007B;
const WM_DISPLAYCHANGE: UINT = 0x007E;
const WM_NCDESTROY: UINT = 0x0082;
const WM_TIMER: UINT = 0x0113;
const WM_LBUTTONUP: UINT = 0x0202;
const WM_LBUTTONDBLCLK: UINT = 0x0203;
const WM_RBUTTONUP: UINT = 0x0205;
const SPI_SETWORKAREA: WPARAM = 0x002F;
const EVENT_SYSTEM_FOREGROUND: DWORD = 0x0003;
const EVENT_SYSTEM_MINIMIZEEND: DWORD = 0x0017;
const WINEVENT_OUTOFCONTEXT: DWORD = 0x0000;
const TIMER_ZORDER_RECHECK: usize = 1;
const WM_APP: UINT = 0x8000;
const WM_HOTKEY: UINT = 0x0312;
const WM_TRAYICON: UINT = WM_APP + 1;
const WM_SHOW_EXISTING: UINT = WM_APP + 2;
const WM_EXIT_APP: UINT = WM_APP + 3;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const WS_OVERLAPPED: DWORD = 0x0000_0000;
const GWLP_USERDATA: i32 = -21;

const IMAGE_ICON: UINT = 1;
const LR_DEFAULTSIZE: UINT = 0x0040;
const IDI_APPLICATION: *const u16 = std::ptr::without_provenance(32512);

const NIM_ADD: DWORD = 0x0000_0000;
const NIM_DELETE: DWORD = 0x0000_0002;
const NIF_MESSAGE: UINT = 0x0000_0001;
const NIF_ICON: UINT = 0x0000_0002;
const NIF_TIP: UINT = 0x0000_0004;

const MF_STRING: UINT = 0x0000_0000;
const MF_GRAYED: UINT = 0x0000_0001;
const MF_CHECKED: UINT = 0x0000_0008;
const MF_SEPARATOR: UINT = 0x0000_0800;

const MOD_ALT: UINT = 0x0001;
const MOD_CONTROL: UINT = 0x0002;
const MOD_NOREPEAT: UINT = 0x4000;
const VK_SPACE: UINT = 0x20;
const HOTKEY_TOGGLE_OVERLAY: i32 = 1;

const TPM_RIGHTBUTTON: UINT = 0x0002;
const TPM_RETURNCMD: UINT = 0x0100;
const TPM_NONOTIFY: UINT = 0x0080;

const ERROR_ALREADY_EXISTS: DWORD = 183;
const MSGFLT_ALLOW: DWORD = 1;
const ASFW_ANY: DWORD = 0xFFFF_FFFF;
const SW_SHOW: i32 = 5;
const SW_RESTORE: i32 = 9;
const RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE_NAME: &str = "LaptopSetup";
const TRAY_CLASS_NAME: &str = "LaptopSetupTrayWindowClass";
const SINGLE_INSTANCE_MUTEX: &str = r"Local\LaptopSetupSingleInstanceMutex";

const ID_SHOW: usize = 1001;
const ID_EXIT: usize = 1002;
const ID_TOGGLE_OVERLAY: usize = 1003;
const ID_PIN_BASE: usize = 2000;

#[repr(C)]
struct GUID {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

#[repr(C)]
struct POINT {
    x: i32,
    y: i32,
}

#[repr(C)]
struct MSG {
    hwnd: HWND,
    message: UINT,
    wParam: WPARAM,
    lParam: LPARAM,
    time: DWORD,
    pt: POINT,
}

#[repr(C)]
struct WNDCLASSW {
    style: UINT,
    lpfnWndProc: unsafe extern "system" fn(HWND, UINT, WPARAM, LPARAM) -> LRESULT,
    cbClsExtra: i32,
    cbWndExtra: i32,
    hInstance: HINSTANCE,
    hIcon: HICON,
    hCursor: HCURSOR,
    hbrBackground: HBRUSH,
    lpszMenuName: *const u16,
    lpszClassName: *const u16,
}

#[repr(C)]
struct NOTIFYICONDATAW {
    cbSize: DWORD,
    hWnd: HWND,
    uID: UINT,
    uFlags: UINT,
    uCallbackMessage: UINT,
    hIcon: HICON,
    szTip: [u16; 128],
    dwState: DWORD,
    dwStateMask: DWORD,
    szInfo: [u16; 256],
    uTimeoutOrVersion: UINT,
    szInfoTitle: [u16; 64],
    dwInfoFlags: DWORD,
    guidItem: GUID,
    hBalloonIcon: HICON,
}

impl Default for NOTIFYICONDATAW {
    fn default() -> Self {
        Self {
            cbSize: std::mem::size_of::<Self>() as DWORD,
            hWnd: null_mut(),
            uID: 1,
            uFlags: 0,
            uCallbackMessage: 0,
            hIcon: null_mut(),
            szTip: [0; 128],
            dwState: 0,
            dwStateMask: 0,
            szInfo: [0; 256],
            uTimeoutOrVersion: 0,
            szInfoTitle: [0; 64],
            dwInfoFlags: 0,
            guidItem: GUID {
                data1: 0,
                data2: 0,
                data3: 0,
                data4: [0; 8],
            },
            hBalloonIcon: null_mut(),
        }
    }
}

#[link(name = "kernel32")]
extern "system" {
    fn GetModuleHandleW(lpModuleName: *const u16) -> HINSTANCE;
    fn CreateMutexW(
        lpMutexAttributes: *const c_void,
        bInitialOwner: BOOL,
        lpName: *const u16,
    ) -> HANDLE;
    fn GetLastError() -> DWORD;
    fn GetCurrentThreadId() -> DWORD;
    fn CloseHandle(hObject: HANDLE) -> BOOL;
}

#[link(name = "user32")]
extern "system" {
    fn RegisterClassW(lpWndClass: *const WNDCLASSW) -> ATOM;
    fn CreateWindowExW(
        dwExStyle: DWORD,
        lpClassName: *const u16,
        lpWindowName: *const u16,
        dwStyle: DWORD,
        x: i32,
        y: i32,
        nWidth: i32,
        nHeight: i32,
        hWndParent: HWND,
        hMenu: HMENU,
        hInstance: HINSTANCE,
        lpParam: *const c_void,
    ) -> HWND;
    fn DefWindowProcW(hwnd: HWND, msg: UINT, wParam: WPARAM, lParam: LPARAM) -> LRESULT;
    fn GetMessageW(lpMsg: *mut MSG, hWnd: HWND, wMsgFilterMin: UINT, wMsgFilterMax: UINT) -> BOOL;
    fn TranslateMessage(lpMsg: *const MSG) -> BOOL;
    fn DispatchMessageW(lpMsg: *const MSG) -> LRESULT;
    fn PostQuitMessage(nExitCode: i32);
    fn PostMessageW(hwnd: HWND, msg: UINT, wParam: WPARAM, lParam: LPARAM) -> BOOL;
    fn DestroyWindow(hwnd: HWND) -> BOOL;
    fn FindWindowW(lpClassName: *const u16, lpWindowName: *const u16) -> HWND;
    fn SetForegroundWindow(hwnd: HWND) -> BOOL;
    fn AllowSetForegroundWindow(dwProcessId: DWORD) -> BOOL;
    fn ShowWindow(hwnd: HWND, nCmdShow: i32) -> BOOL;
    fn IsIconic(hwnd: HWND) -> BOOL;
    fn BringWindowToTop(hwnd: HWND) -> BOOL;
    fn GetForegroundWindow() -> HWND;
    fn GetWindowThreadProcessId(hwnd: HWND, lpdwProcessId: *mut DWORD) -> DWORD;
    fn AttachThreadInput(idAttach: DWORD, idAttachTo: DWORD, fAttach: BOOL) -> BOOL;
    fn RegisterWindowMessageW(lpString: *const u16) -> UINT;
    fn SetWindowLongPtrW(hwnd: HWND, nIndex: i32, dwNewLong: isize) -> isize;
    fn GetWindowLongPtrW(hwnd: HWND, nIndex: i32) -> isize;
    fn LoadImageW(
        hInst: HINSTANCE,
        name: *const u16,
        type_: UINT,
        cx: i32,
        cy: i32,
        fuLoad: UINT,
    ) -> HANDLE;
    fn LoadIconW(hInstance: HINSTANCE, lpIconName: *const u16) -> HICON;
    fn DestroyIcon(hIcon: HICON) -> BOOL;
    fn CreatePopupMenu() -> HMENU;
    fn AppendMenuW(hMenu: HMENU, uFlags: UINT, uIDNewItem: usize, lpNewItem: *const u16) -> BOOL;
    fn SetMenuDefaultItem(hMenu: HMENU, uItem: UINT, fByPos: UINT) -> BOOL;
    fn TrackPopupMenuEx(
        hMenu: HMENU,
        uFlags: UINT,
        x: i32,
        y: i32,
        hwnd: HWND,
        lptpm: *const c_void,
    ) -> BOOL;
    fn DestroyMenu(hMenu: HMENU) -> BOOL;
    fn GetCursorPos(lpPoint: *mut POINT) -> BOOL;
    fn ChangeWindowMessageFilterEx(
        hwnd: HWND,
        message: UINT,
        action: DWORD,
        pChangeFilterStruct: *mut c_void,
    ) -> BOOL;
    fn RegisterHotKey(hWnd: HWND, id: i32, fsModifiers: UINT, vk: UINT) -> BOOL;
    fn UnregisterHotKey(hWnd: HWND, id: i32) -> BOOL;
    fn SetWinEventHook(
        eventMin: DWORD,
        eventMax: DWORD,
        hmodWinEventProc: HINSTANCE,
        pfnWinEventProc: unsafe extern "system" fn(
            HANDLE,
            DWORD,
            HWND,
            i32,
            i32,
            DWORD,
            DWORD,
        ),
        idProcess: DWORD,
        idThread: DWORD,
        dwFlags: DWORD,
    ) -> HANDLE;
    fn UnhookWinEvent(hWinEventHook: HANDLE) -> BOOL;
    fn SetTimer(hWnd: HWND, nIDEvent: usize, uElapse: UINT, lpTimerFunc: *const c_void) -> usize;
    fn KillTimer(hWnd: HWND, uIDEvent: usize) -> BOOL;
    fn GetClassNameW(hWnd: HWND, lpClassName: *mut u16, nMaxCount: i32) -> i32;
}

#[link(name = "shell32")]
extern "system" {
    fn Shell_NotifyIconW(dwMessage: DWORD, lpData: *const NOTIFYICONDATAW) -> BOOL;
}

#[link(name = "advapi32")]
extern "system" {
    fn RegOpenKeyExW(
        hKey: HKEY,
        lpSubKey: *const u16,
        ulOptions: DWORD,
        samDesired: DWORD,
        phkResult: *mut HKEY,
    ) -> i32;
    fn RegSetValueExW(
        hKey: HKEY,
        lpValueName: *const u16,
        Reserved: DWORD,
        dwType: DWORD,
        lpData: *const u8,
        cbData: DWORD,
    ) -> i32;
    fn RegDeleteValueW(hKey: HKEY, lpValueName: *const u16) -> i32;
    fn RegCloseKey(hKey: HKEY) -> i32;
}

#[derive(Debug, Clone)]
pub enum TrayAction {
    ShowWindow,
    ToggleOverlay,
    TaskbarRecreated,
    DisplayChanged,
    DesktopZOrderSync,
    LaunchApp(String),
    Exit,
}

#[derive(Debug, Clone, Default)]
pub struct TrayMenuState {
    pub english: bool,
    pub overlay_enabled: bool,
    pub pinned: Vec<(String, String, bool)>,
}

thread_local! {
    static TRAY_HOOK_HWND: std::cell::Cell<isize> = const { std::cell::Cell::new(0) };
}

struct TrayContext {
    state: Arc<Mutex<TrayMenuState>>,
    on_action: Box<dyn Fn(TrayAction) + Send + Sync>,
    hicon: HICON,
    taskbar_created_msg: UINT,
    fg_hook: HANDLE,
    min_end_hook: HANDLE,
}

unsafe extern "system" fn win_event_proc(
    _hook: HANDLE,
    _event: DWORD,
    hwnd: HWND,
    _id_object: i32,
    _id_child: i32,
    _id_event_thread: DWORD,
    _event_time: DWORD,
) {
    let tray_raw = TRAY_HOOK_HWND.with(|c| c.get());
    if tray_raw == 0 {
        return;
    }
    let tray_hwnd = tray_raw as HWND;
    let ctx_ptr = GetWindowLongPtrW(tray_hwnd, GWLP_USERDATA) as *mut TrayContext;
    if ctx_ptr.is_null() {
        return;
    }
    let ctx = &*ctx_ptr;
    (ctx.on_action)(TrayAction::DesktopZOrderSync);

    if !hwnd.is_null() {
        let mut buf = [0u16; 64];
        let len = GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        if len > 0 {
            let cls = String::from_utf16_lossy(&buf[..len as usize]);
            if matches!(
                cls.as_str(),
                "Progman" | "WorkerW" | "SHELLDLL_DefView" | "Shell_TrayWnd"
            ) {
                let _ = SetTimer(tray_hwnd, TIMER_ZORDER_RECHECK, 120, null());
            }
        }
    }
}

pub struct TrayHandle {
    hwnd: AtomicIsize,
    state: Arc<Mutex<TrayMenuState>>,
}

impl TrayHandle {
    pub fn start<F>(initial_state: TrayMenuState, on_action: F) -> Option<Self>
    where
        F: Fn(TrayAction) + Send + Sync + 'static,
    {
        let state = Arc::new(Mutex::new(initial_state));
        let thread_state = Arc::clone(&state);
        let (tx, rx) = mpsc::channel::<isize>();

        std::thread::spawn(move || unsafe {
            let hinst = GetModuleHandleW(null());
            let class_w = to_wide(TRAY_CLASS_NAME);
            let wc = WNDCLASSW {
                style: 0,
                lpfnWndProc: tray_wnd_proc,
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinst,
                hIcon: null_mut(),
                hCursor: null_mut(),
                hbrBackground: null_mut(),
                lpszMenuName: null(),
                lpszClassName: class_w.as_ptr(),
            };
            RegisterClassW(&wc);

            let title_w = to_wide("Laptop Setup Tray");
            let hwnd = CreateWindowExW(
                0,
                class_w.as_ptr(),
                title_w.as_ptr(),
                WS_OVERLAPPED,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                hinst,
                null(),
            );
            if hwnd.is_null() {
                let _ = tx.send(0);
                return;
            }
            let _ = ChangeWindowMessageFilterEx(hwnd, WM_SHOW_EXISTING, MSGFLT_ALLOW, null_mut());
            let _ = ChangeWindowMessageFilterEx(hwnd, WM_EXIT_APP, MSGFLT_ALLOW, null_mut());

            let mut hicon = LoadImageW(
                hinst,
                std::ptr::without_provenance::<u16>(1),
                IMAGE_ICON,
                0,
                0,
                LR_DEFAULTSIZE,
            ) as HICON;
            if hicon.is_null() {
                hicon = LoadIconW(null_mut(), IDI_APPLICATION);
            }

            let taskbar_msg_w = to_wide("TaskbarCreated");
            let taskbar_created_msg = RegisterWindowMessageW(taskbar_msg_w.as_ptr());

            TRAY_HOOK_HWND.with(|c| c.set(hwnd as isize));
            let fg_hook = SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                null_mut(),
                win_event_proc,
                0,
                0,
                WINEVENT_OUTOFCONTEXT,
            );
            let min_end_hook = SetWinEventHook(
                EVENT_SYSTEM_MINIMIZEEND,
                EVENT_SYSTEM_MINIMIZEEND,
                null_mut(),
                win_event_proc,
                0,
                0,
                WINEVENT_OUTOFCONTEXT,
            );

            let ctx = Box::new(TrayContext {
                state: thread_state,
                on_action: Box::new(on_action),
                hicon,
                taskbar_created_msg,
                fg_hook,
                min_end_hook,
            });
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(ctx) as isize);

            add_tray_icon(hwnd, hicon);
            let _ = RegisterHotKey(
                hwnd,
                HOTKEY_TOGGLE_OVERLAY,
                MOD_CONTROL | MOD_ALT | MOD_NOREPEAT,
                VK_SPACE,
            );
            let _ = tx.send(hwnd as isize);

            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        });

        let hwnd_raw = rx.recv().ok()?;
        if hwnd_raw == 0 {
            return None;
        }
        Some(Self {
            hwnd: AtomicIsize::new(hwnd_raw),
            state,
        })
    }

    pub fn update_state(&self, new_state: TrayMenuState) {
        if let Ok(mut guard) = self.state.lock() {
            *guard = new_state;
        }
    }

    pub fn destroy(&self) {
        let raw = self.hwnd.swap(0, Ordering::SeqCst);
        if raw != 0 {
            unsafe {
                PostMessageW(raw as HWND, WM_CLOSE, 0, 0);
            }
        }
    }
}

impl Drop for TrayHandle {
    fn drop(&mut self) {
        self.destroy();
    }
}

unsafe fn add_tray_icon(hwnd: HWND, hicon: HICON) {
    let mut nid = NOTIFYICONDATAW {
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
        uCallbackMessage: WM_TRAYICON,
        hIcon: hicon,
        ..Default::default()
    };
    let tip = to_wide("Laptop Setup");
    let copy_len = tip.len().min(nid.szTip.len());
    nid.szTip[..copy_len].copy_from_slice(&tip[..copy_len]);
    Shell_NotifyIconW(NIM_ADD, &nid);
}

unsafe fn remove_tray_icon(hwnd: HWND) {
    let nid = NOTIFYICONDATAW {
        hWnd: hwnd,
        uID: 1,
        ..Default::default()
    };
    Shell_NotifyIconW(NIM_DELETE, &nid);
}

unsafe fn show_context_menu(hwnd: HWND, ctx: &TrayContext) {
    let snapshot = ctx
        .state
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default();

    let hmenu = CreatePopupMenu();
    if hmenu.is_null() {
        return;
    }

    let open_lbl = to_wide(if snapshot.english {
        "Open Laptop Setup"
    } else {
        "Mở Laptop Setup"
    });
    AppendMenuW(hmenu, MF_STRING, ID_SHOW, open_lbl.as_ptr());
    SetMenuDefaultItem(hmenu, ID_SHOW as UINT, 0);

    let overlay_lbl = to_wide(if snapshot.english {
        "Desktop Overlay\tCtrl+Alt+Space"
    } else {
        "Overlay ngoài Desktop\tCtrl+Alt+Space"
    });
    let overlay_flags = MF_STRING | if snapshot.overlay_enabled { MF_CHECKED } else { 0 };
    AppendMenuW(hmenu, overlay_flags, ID_TOGGLE_OVERLAY, overlay_lbl.as_ptr());

    if !snapshot.pinned.is_empty() {
        AppendMenuW(hmenu, MF_SEPARATOR, 0, null());
        for (i, (_app_id, name, installed)) in snapshot.pinned.iter().enumerate() {
            let item_w = to_wide(name);
            let flags = MF_STRING | if *installed { 0 } else { MF_GRAYED };
            AppendMenuW(hmenu, flags, ID_PIN_BASE + i, item_w.as_ptr());
        }
    }

    AppendMenuW(hmenu, MF_SEPARATOR, 0, null());
    let exit_lbl = to_wide(if snapshot.english { "Exit" } else { "Thoát" });
    AppendMenuW(hmenu, MF_STRING, ID_EXIT, exit_lbl.as_ptr());

    let mut pt = POINT { x: 0, y: 0 };
    GetCursorPos(&mut pt);
    SetForegroundWindow(hwnd);
    let cmd = TrackPopupMenuEx(
        hmenu,
        TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY,
        pt.x,
        pt.y,
        hwnd,
        null(),
    ) as usize;
    PostMessageW(hwnd, WM_NULL, 0, 0);
    DestroyMenu(hmenu);

    if cmd == ID_SHOW {
        (ctx.on_action)(TrayAction::ShowWindow);
    } else if cmd == ID_TOGGLE_OVERLAY {
        (ctx.on_action)(TrayAction::ToggleOverlay);
    } else if cmd == ID_EXIT {
        (ctx.on_action)(TrayAction::Exit);
    } else if cmd >= ID_PIN_BASE {
        let idx = cmd - ID_PIN_BASE;
        if let Some((app_id, _, true)) = snapshot.pinned.get(idx) {
            (ctx.on_action)(TrayAction::LaunchApp(app_id.clone()));
        }
    }
}

unsafe extern "system" fn tray_wnd_proc(
    hwnd: HWND,
    msg: UINT,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ctx_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut TrayContext;
    if !ctx_ptr.is_null() {
        let ctx = &*ctx_ptr;
        if ctx.taskbar_created_msg != 0 && msg == ctx.taskbar_created_msg {
            add_tray_icon(hwnd, ctx.hicon);
            (ctx.on_action)(TrayAction::TaskbarRecreated);
            return 0;
        }
        match msg {
            WM_HOTKEY => {
                if wparam == HOTKEY_TOGGLE_OVERLAY as usize {
                    (ctx.on_action)(TrayAction::ToggleOverlay);
                }
                return 0;
            }
            WM_TRAYICON => {
                let mouse_msg = (lparam as u32) & 0xFFFF;
                if mouse_msg == WM_LBUTTONUP || mouse_msg == WM_LBUTTONDBLCLK {
                    (ctx.on_action)(TrayAction::ShowWindow);
                } else if mouse_msg == WM_RBUTTONUP || mouse_msg == WM_CONTEXTMENU {
                    show_context_menu(hwnd, ctx);
                }
                return 0;
            }
            WM_SHOW_EXISTING => {
                (ctx.on_action)(TrayAction::ShowWindow);
                return 0;
            }
            WM_EXIT_APP => {
                (ctx.on_action)(TrayAction::Exit);
                return 0;
            }
            WM_DISPLAYCHANGE => {
                (ctx.on_action)(TrayAction::DisplayChanged);
                return 0;
            }
            WM_SETTINGCHANGE => {
                if wparam == 0 || wparam == SPI_SETWORKAREA {
                    (ctx.on_action)(TrayAction::DisplayChanged);
                }
                return 0;
            }
            WM_TIMER => {
                if wparam == TIMER_ZORDER_RECHECK {
                    let _ = KillTimer(hwnd, TIMER_ZORDER_RECHECK);
                    (ctx.on_action)(TrayAction::DesktopZOrderSync);
                }
                return 0;
            }
            WM_CLOSE => {
                let _ = KillTimer(hwnd, TIMER_ZORDER_RECHECK);
                if !ctx.fg_hook.is_null() {
                    let _ = UnhookWinEvent(ctx.fg_hook);
                }
                if !ctx.min_end_hook.is_null() {
                    let _ = UnhookWinEvent(ctx.min_end_hook);
                }
                TRAY_HOOK_HWND.with(|c| c.set(0));
                let _ = UnregisterHotKey(hwnd, HOTKEY_TOGGLE_OVERLAY);
                remove_tray_icon(hwnd);
                if !ctx.hicon.is_null() {
                    DestroyIcon(ctx.hicon);
                }
                DestroyWindow(hwnd);
                return 0;
            }
            WM_NCDESTROY => {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(ctx_ptr));
                return 0;
            }
            _ => {}
        }
    }
    if msg == WM_DESTROY {
        PostQuitMessage(0);
        return 0;
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

static ACTIVE_MUTEX_HANDLE: AtomicIsize = AtomicIsize::new(0);

pub fn release_single_instance_mutex() {
    let raw = ACTIVE_MUTEX_HANDLE.swap(0, Ordering::SeqCst);
    if raw != 0 {
        unsafe {
            CloseHandle(raw as HANDLE);
        }
    }
}

pub struct SingleInstanceGuard;

impl SingleInstanceGuard {
    fn from_handle(handle: HANDLE) -> Self {
        let prev = ACTIVE_MUTEX_HANDLE.swap(handle as isize, Ordering::SeqCst);
        if prev != 0 {
            unsafe {
                CloseHandle(prev as HANDLE);
            }
        }
        Self
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        release_single_instance_mutex();
    }
}

fn force_kill_other_instances() -> bool {
    use std::os::windows::process::CommandExt;
    let filter = format!("PID ne {}", std::process::id());
    let mut killed = false;
    for image_name in ["Laptop Setup.exe", "laptop-setup.exe"] {
        let ok = std::process::Command::new("taskkill.exe")
            .args(["/F", "/FI", &filter, "/IM", image_name])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        killed |= ok;
    }
    killed
}

fn is_single_instance_mutex_held() -> bool {
    let mutex_w = to_wide(SINGLE_INSTANCE_MUTEX);
    let handle = unsafe { CreateMutexW(null(), 0, mutex_w.as_ptr()) };
    if handle.is_null() {
        return false;
    }
    let held = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    unsafe {
        CloseHandle(handle);
    }
    held
}

pub fn acquire_single_instance(wait_for_restart: bool) -> Option<SingleInstanceGuard> {
    let mutex_w = to_wide(SINGLE_INSTANCE_MUTEX);
    let max_tries = if wait_for_restart { 40 } else { 1 };
    for attempt in 0..max_tries {
        let handle = unsafe { CreateMutexW(null(), 0, mutex_w.as_ptr()) };
        if handle.is_null() {
            return Some(SingleInstanceGuard);
        }
        let err = unsafe { GetLastError() };
        if err != ERROR_ALREADY_EXISTS {
            return Some(SingleInstanceGuard::from_handle(handle));
        }
        unsafe {
            CloseHandle(handle);
        }
        if wait_for_restart && attempt + 1 < max_tries {
            std::thread::sleep(std::time::Duration::from_millis(150));
        }
    }

    if !wait_for_restart {
        let class_w = to_wide(TRAY_CLASS_NAME);
        let mut existing = null_mut();
        for _ in 0..5 {
            existing = unsafe { FindWindowW(class_w.as_ptr(), null()) };
            if !existing.is_null() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(80));
        }
        if !existing.is_null() {
            unsafe {
                AllowSetForegroundWindow(ASFW_ANY);
                PostMessageW(existing, WM_SHOW_EXISTING, 0, 0);
            }
            return None;
        }

        // An orphaned/zombie instance holds the mutex without a tray window: clear it and recover.
        if force_kill_other_instances() {
            std::thread::sleep(std::time::Duration::from_millis(120));
        }
        let handle = unsafe { CreateMutexW(null(), 0, mutex_w.as_ptr()) };
        if !handle.is_null() && unsafe { GetLastError() } != ERROR_ALREADY_EXISTS {
            return Some(SingleInstanceGuard::from_handle(handle));
        }
        if !handle.is_null() {
            unsafe {
                CloseHandle(handle);
            }
        }
        return Some(SingleInstanceGuard);
    }

    // Restarted process waited up to 6s and the old process still didn't exit cleanly: force-close it so the new version always opens.
    request_existing_exit();
    let handle = unsafe { CreateMutexW(null(), 0, mutex_w.as_ptr()) };
    if !handle.is_null() && unsafe { GetLastError() } != ERROR_ALREADY_EXISTS {
        return Some(SingleInstanceGuard::from_handle(handle));
    }
    if !handle.is_null() {
        unsafe {
            CloseHandle(handle);
        }
    }
    Some(SingleInstanceGuard)
}

pub fn is_auto_start_enabled() -> bool {
    reg_read_string(HKEY_CURRENT_USER, RUN_SUBKEY, RUN_VALUE_NAME)
        .map(|v| !v.trim().is_empty())
        .unwrap_or(false)
}

pub fn set_auto_start_enabled(enabled: bool) -> bool {
    let subkey_w = to_wide(RUN_SUBKEY);
    let value_w = to_wide(RUN_VALUE_NAME);
    let mut hkey: HKEY = 0;
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            subkey_w.as_ptr(),
            0,
            KEY_SET_VALUE,
            &mut hkey,
        )
    };
    if status != 0 {
        return false;
    }

    let ok = if enabled {
        let exe_opt = crate::self_install::installed_exe_path()
            .filter(|p| p.is_file())
            .or_else(|| std::env::current_exe().ok());
        if let Some(exe) = exe_opt {
            let cmd = format!("\"{}\" --tray", exe.to_string_lossy());
            let data_w = to_wide(&cmd);
            let byte_len = (data_w.len() * std::mem::size_of::<u16>()) as DWORD;
            unsafe {
                RegSetValueExW(
                    hkey,
                    value_w.as_ptr(),
                    0,
                    REG_SZ,
                    data_w.as_ptr() as *const u8,
                    byte_len,
                ) == 0
            }
        } else {
            false
        }
    } else {
        let res = unsafe { RegDeleteValueW(hkey, value_w.as_ptr()) };
        // ERROR_SUCCESS (0) or ERROR_FILE_NOT_FOUND (2) both mean value is absent
        res == 0 || res == 2
    };

    unsafe {
        RegCloseKey(hkey);
    }
    ok
}

pub fn bring_window_to_front(hwnd: crate::win32::HWND) {
    if !hwnd.is_null() {
        unsafe {
            let show_cmd = if IsIconic(hwnd as HWND) != 0 {
                SW_RESTORE
            } else {
                SW_SHOW
            };
            ShowWindow(hwnd as HWND, show_cmd);
            BringWindowToTop(hwnd as HWND);
            if SetForegroundWindow(hwnd as HWND) == 0 {
                let fg = GetForegroundWindow();
                if !fg.is_null() {
                    let fg_tid = GetWindowThreadProcessId(fg, null_mut());
                    let cur_tid = GetCurrentThreadId();
                    if fg_tid != 0 && cur_tid != 0 && fg_tid != cur_tid {
                        let attached = AttachThreadInput(cur_tid, fg_tid, 1) != 0;
                        BringWindowToTop(hwnd as HWND);
                        SetForegroundWindow(hwnd as HWND);
                        if attached {
                            AttachThreadInput(cur_tid, fg_tid, 0);
                        }
                    }
                }
            }
        }
    }
}

pub fn request_existing_exit() {
    let class_w = to_wide(TRAY_CLASS_NAME);
    let existing = unsafe { FindWindowW(class_w.as_ptr(), null()) };
    if !existing.is_null() {
        unsafe {
            PostMessageW(existing, WM_EXIT_APP, 0, 0);
        }
        for _ in 0..15 {
            std::thread::sleep(std::time::Duration::from_millis(80));
            if unsafe { FindWindowW(class_w.as_ptr(), null()) }.is_null()
                && !is_single_instance_mutex_held()
            {
                return;
            }
        }
    } else if !is_single_instance_mutex_held() {
        return;
    }

    if force_kill_other_instances() {
        for _ in 0..8 {
            std::thread::sleep(std::time::Duration::from_millis(100));
            if !is_single_instance_mutex_held() {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::NOTIFYICONDATAW;

    #[test]
    fn test_notify_icon_data_size_matches_win32_x64() {
        if cfg!(target_pointer_width = "64") {
            assert_eq!(std::mem::size_of::<NOTIFYICONDATAW>(), 976);
        }
    }
}
