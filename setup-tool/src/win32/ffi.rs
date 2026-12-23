#![allow(dead_code)]
#![allow(non_snake_case)]
#![allow(non_camel_case_types)]
#![allow(clippy::upper_case_acronyms)]

use std::ffi::c_void;
use std::ptr::null_mut;

pub type HWND = *mut c_void;
pub type HINSTANCE = *mut c_void;
pub type HGLOBAL = *mut c_void;
pub type HKEY = isize;
pub type LPARAM = isize;
pub type UINT = u32;
pub type DWORD = u32;
pub type BOOL = i32;

pub const HKEY_CURRENT_USER: HKEY = 0x8000_0001_u32 as i32 as isize;
pub const HKEY_LOCAL_MACHINE: HKEY = 0x8000_0002_u32 as i32 as isize;

pub const KEY_READ: DWORD = 0x0002_0019;
pub const KEY_SET_VALUE: DWORD = 0x0002;
pub const KEY_WOW64_64KEY: DWORD = 0x0100;
pub const KEY_WOW64_32KEY: DWORD = 0x0200;
pub const REG_SZ: DWORD = 1;
pub const REG_EXPAND_SZ: DWORD = 2;
pub const REG_DWORD: DWORD = 4;

pub const SW_HIDE: i32 = 0;
pub const SW_SHOW: i32 = 5;
pub const SEE_MASK_NOCLOSEPROCESS: DWORD = 0x0000_0040;
pub const INFINITE: DWORD = 0xFFFF_FFFF;
pub const WAIT_TIMEOUT: DWORD = 0x0000_0102;
pub const ERROR_CANCELLED: DWORD = 1223;
pub const BIF_RETURNONLYFSDIRS: UINT = 0x0001;
pub const BIF_NEWDIALOGSTYLE: UINT = 0x0040;
pub const COINIT_APARTMENTTHREADED: DWORD = 0x2;
pub const CLSCTX_INPROC_SERVER: DWORD = 0x1;
pub const FOS_NOCHANGEDIR: DWORD = 0x0000_0008;
pub const FOS_PICKFOLDERS: DWORD = 0x0000_0020;
pub const FOS_FORCEFILESYSTEM: DWORD = 0x0000_0040;
pub const FOS_PATHMUSTEXIST: DWORD = 0x0000_0800;
pub const SIGDN_FILESYSPATH: u32 = 0x8005_8000;
pub const STD_OUTPUT_HANDLE: DWORD = 0xFFFF_FFF5;
pub const ATTACH_PARENT_PROCESS: DWORD = 0xFFFF_FFFF;
pub const CSIDL_PROGRAMS: i32 = 0x0002;
pub const CSIDL_DESKTOPDIRECTORY: i32 = 0x0010;
pub const CSIDL_COMMON_DESKTOPDIRECTORY: i32 = 0x0019;

pub const CF_UNICODETEXT: UINT = 13;
pub const GMEM_MOVEABLE: UINT = 0x0002;
pub const MB_OKCANCEL: UINT = 0x0000_0001;
pub const MB_ICONINFORMATION: UINT = 0x0000_0040;
pub const IDOK: i32 = 1;

#[repr(C)]
pub struct GUID {
    pub data1: u32,
    pub data2: u16,
    pub data3: u16,
    pub data4: [u8; 8],
}

pub(super) const CLSID_FILE_OPEN_DIALOG: GUID = GUID {
    data1: 0xDC1C_5A9C,
    data2: 0xE88A,
    data3: 0x4DDE,
    data4: [0xA5, 0xA1, 0x60, 0xF8, 0x2A, 0x20, 0xAE, 0xF7],
};

pub(super) const IID_I_FILE_OPEN_DIALOG: GUID = GUID {
    data1: 0xD57C_7288,
    data2: 0xD4AD,
    data3: 0x4768,
    data4: [0xBE, 0x02, 0x9D, 0x96, 0x95, 0x32, 0xD9, 0x60],
};

#[repr(C)]
pub struct BROWSEINFOW {
    pub hwndOwner: HWND,
    pub pidlRoot: *const c_void,
    pub pszDisplayName: *mut u16,
    pub lpszTitle: *const u16,
    pub ulFlags: UINT,
    pub lpfn: *const c_void,
    pub lParam: LPARAM,
    pub iImage: i32,
}

#[repr(C)]
pub(super) struct VS_FIXEDFILEINFO {
    pub(super) dwSignature: DWORD,
    pub(super) dwStrucVersion: DWORD,
    pub(super) dwFileVersionMS: DWORD,
    pub(super) dwFileVersionLS: DWORD,
    pub(super) dwProductVersionMS: DWORD,
    pub(super) dwProductVersionLS: DWORD,
    pub(super) dwFileFlagsMask: DWORD,
    pub(super) dwFileFlags: DWORD,
    pub(super) dwFileOS: DWORD,
    pub(super) dwFileType: DWORD,
    pub(super) dwFileSubtype: DWORD,
    pub(super) dwFileDateMS: DWORD,
    pub(super) dwFileDateLS: DWORD,
}

#[link(name = "kernel32")]
extern "system" {
    pub fn GetUserDefaultLocaleName(lpLocaleName: *mut u16, cchLocaleName: i32) -> i32;
    pub fn ExpandEnvironmentStringsW(lpSrc: *const u16, lpDst: *mut u16, nSize: DWORD) -> DWORD;
    pub fn GetStdHandle(nStdHandle: DWORD) -> *mut c_void;
    pub fn AttachConsole(dwProcessId: DWORD) -> BOOL;
    pub fn GlobalAlloc(uFlags: UINT, dwBytes: usize) -> HGLOBAL;
    pub fn GlobalLock(hMem: HGLOBAL) -> *mut c_void;
    pub fn GlobalUnlock(hMem: HGLOBAL) -> BOOL;
    pub fn GlobalFree(hMem: HGLOBAL) -> HGLOBAL;
    pub fn WaitForSingleObject(hHandle: *mut c_void, dwMilliseconds: DWORD) -> DWORD;
    pub fn GetExitCodeProcess(hProcess: *mut c_void, lpExitCode: *mut DWORD) -> BOOL;
    pub fn CloseHandle(hObject: *mut c_void) -> BOOL;
    pub fn GetLastError() -> DWORD;
}

#[link(name = "advapi32")]
extern "system" {
    pub fn RegOpenKeyExW(
        hKey: HKEY,
        lpSubKey: *const u16,
        ulOptions: DWORD,
        samDesired: DWORD,
        phkResult: *mut HKEY,
    ) -> i32;
    pub fn RegEnumKeyExW(
        hKey: HKEY,
        dwIndex: DWORD,
        lpName: *mut u16,
        lpcchName: *mut DWORD,
        lpReserved: *mut DWORD,
        lpClass: *mut u16,
        lpcchClass: *mut DWORD,
        lpftLastWriteTime: *mut c_void,
    ) -> i32;
    pub fn RegQueryValueExW(
        hKey: HKEY,
        lpValueName: *const u16,
        lpReserved: *mut DWORD,
        lpType: *mut DWORD,
        lpData: *mut u8,
        lpcbData: *mut DWORD,
    ) -> i32;
    pub fn RegDeleteValueW(hKey: HKEY, lpValueName: *const u16) -> i32;
    pub fn RegCreateKeyExW(
        hKey: HKEY,
        lpSubKey: *const u16,
        Reserved: DWORD,
        lpClass: *const u16,
        dwOptions: DWORD,
        samDesired: DWORD,
        lpSecurityAttributes: *const c_void,
        phkResult: *mut HKEY,
        lpdwDisposition: *mut DWORD,
    ) -> i32;
    pub fn RegSetValueExW(
        hKey: HKEY,
        lpValueName: *const u16,
        Reserved: DWORD,
        dwType: DWORD,
        lpData: *const u8,
        cbData: DWORD,
    ) -> i32;
    pub fn RegCloseKey(hKey: HKEY) -> i32;
}

#[link(name = "user32")]
extern "system" {
    pub fn OpenClipboard(hWndNewOwner: HWND) -> BOOL;
    pub fn EmptyClipboard() -> BOOL;
    pub fn SetClipboardData(uFormat: UINT, hMem: HGLOBAL) -> HGLOBAL;
    pub fn CloseClipboard() -> BOOL;
    pub fn MessageBoxW(
        hWnd: HWND,
        lpText: *const u16,
        lpCaption: *const u16,
        uType: UINT,
    ) -> i32;
    pub fn SendNotifyMessageW(hWnd: HWND, Msg: UINT, wParam: usize, lParam: isize) -> BOOL;
}

#[link(name = "gdi32")]
extern "system" {
    pub fn AddFontResourceW(lpFileName: *const u16) -> i32;
}

#[link(name = "ole32")]
extern "system" {
    pub fn CoInitializeEx(pvReserved: *mut c_void, dwCoInit: DWORD) -> i32;
    pub fn CoCreateInstance(
        rclsid: *const GUID,
        pUnkOuter: *mut c_void,
        dwClsContext: DWORD,
        riid: *const GUID,
        ppv: *mut *mut c_void,
    ) -> i32;
    pub fn CoUninitialize();
    pub fn CoTaskMemFree(pv: *mut c_void);
}

#[repr(C)]
pub struct SHELLEXECUTEINFOW {
    pub cbSize: DWORD,
    pub fMask: DWORD,
    pub hwnd: HWND,
    pub lpVerb: *const u16,
    pub lpFile: *const u16,
    pub lpParameters: *const u16,
    pub lpDirectory: *const u16,
    pub nShow: i32,
    pub hInstApp: HINSTANCE,
    pub lpIDList: *mut c_void,
    pub lpClass: *const u16,
    pub hkeyClass: HKEY,
    pub dwHotKey: DWORD,
    pub hIconOrMonitor: *mut c_void,
    pub hProcess: *mut c_void,
}

#[link(name = "shell32")]
extern "system" {
    pub fn SHBrowseForFolderW(lpbi: *mut BROWSEINFOW) -> *mut c_void;
    pub fn SHGetPathFromIDListW(pidl: *const c_void, pszPath: *mut u16) -> BOOL;
    pub fn SHGetFolderPathW(
        hwnd: HWND,
        csidl: i32,
        hToken: *mut c_void,
        dwFlags: DWORD,
        pszPath: *mut u16,
    ) -> i32;
    pub fn ShellExecuteW(
        hwnd: HWND,
        lpOperation: *const u16,
        lpFile: *const u16,
        lpParameters: *const u16,
        lpDirectory: *const u16,
        nShowCmd: i32,
    ) -> HINSTANCE;
    pub fn ShellExecuteExW(pExecInfo: *mut SHELLEXECUTEINFOW) -> BOOL;
    pub fn SHChangeNotify(
        wEventId: i32,
        uFlags: UINT,
        dwItem1: *const c_void,
        dwItem2: *const c_void,
    );
}

#[link(name = "version")]
extern "system" {
    pub(super) fn GetFileVersionInfoSizeW(lptstrFilename: *const u16, lpdwHandle: *mut DWORD) -> DWORD;
    pub(super) fn GetFileVersionInfoW(
        lptstrFilename: *const u16,
        dwHandle: DWORD,
        dwLen: DWORD,
        lpData: *mut c_void,
    ) -> BOOL;
    pub(super) fn VerQueryValueW(
        pBlock: *const c_void,
        lpSubBlock: *const u16,
        lplpBuffer: *mut *mut c_void,
        puLen: *mut UINT,
    ) -> BOOL;
}

pub fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn from_wide(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

/// Attaches stdout to the parent console in interactive terminals without clobbering piped stdout.
pub fn attach_parent_console_if_needed() {
    const INVALID_HANDLE_VALUE: *mut c_void = (-1isize) as *mut c_void;
    unsafe {
        let stdout = GetStdHandle(STD_OUTPUT_HANDLE);
        if stdout.is_null() || stdout == INVALID_HANDLE_VALUE {
            let _ = AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

/// Expands Windows `%VAR%` environment placeholders natively via `ExpandEnvironmentStringsW`.
pub fn expand_env_vars(input: &str) -> String {
    if !input.contains('%') {
        return input.to_string();
    }
    let src = to_wide(input);
    unsafe {
        let needed = ExpandEnvironmentStringsW(src.as_ptr(), null_mut(), 0);
        if needed == 0 {
            return input.to_string();
        }
        let mut buf = vec![0u16; needed as usize];
        let written = ExpandEnvironmentStringsW(src.as_ptr(), buf.as_mut_ptr(), needed);
        if written > 0 && written <= needed {
            from_wide(&buf)
        } else {
            input.to_string()
        }
    }
}