#![allow(dead_code)]
#![allow(non_snake_case)]
#![allow(non_camel_case_types)]

use std::ffi::c_void;
use std::ptr::{null, null_mut};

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
pub const KEY_WOW64_64KEY: DWORD = 0x0100;
pub const KEY_WOW64_32KEY: DWORD = 0x0200;
pub const REG_SZ: DWORD = 1;
pub const REG_EXPAND_SZ: DWORD = 2;

pub const SW_SHOW: i32 = 5;
pub const BIF_RETURNONLYFSDIRS: UINT = 0x0001;
pub const BIF_NEWDIALOGSTYLE: UINT = 0x0040;
pub const COINIT_APARTMENTTHREADED: DWORD = 0x2;

pub const CF_UNICODETEXT: UINT = 13;
pub const GMEM_MOVEABLE: UINT = 0x0002;
pub const MB_OKCANCEL: UINT = 0x0000_0001;
pub const MB_ICONINFORMATION: UINT = 0x0000_0040;
pub const IDOK: i32 = 1;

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
struct VS_FIXEDFILEINFO {
    dwSignature: DWORD,
    dwStrucVersion: DWORD,
    dwFileVersionMS: DWORD,
    dwFileVersionLS: DWORD,
    dwProductVersionMS: DWORD,
    dwProductVersionLS: DWORD,
    dwFileFlagsMask: DWORD,
    dwFileFlags: DWORD,
    dwFileOS: DWORD,
    dwFileType: DWORD,
    dwFileSubtype: DWORD,
    dwFileDateMS: DWORD,
    dwFileDateLS: DWORD,
}

#[link(name = "kernel32")]
extern "system" {
    pub fn GetUserDefaultLocaleName(lpLocaleName: *mut u16, cchLocaleName: i32) -> i32;
    pub fn GlobalAlloc(uFlags: UINT, dwBytes: usize) -> HGLOBAL;
    pub fn GlobalLock(hMem: HGLOBAL) -> *mut c_void;
    pub fn GlobalUnlock(hMem: HGLOBAL) -> BOOL;
    pub fn GlobalFree(hMem: HGLOBAL) -> HGLOBAL;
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
    pub fn RegQueryValueExW(
        hKey: HKEY,
        lpValueName: *const u16,
        lpReserved: *mut DWORD,
        lpType: *mut DWORD,
        lpData: *mut u8,
        lpcbData: *mut DWORD,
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
}

#[link(name = "ole32")]
extern "system" {
    pub fn CoInitializeEx(pvReserved: *mut c_void, dwCoInit: DWORD) -> i32;
    pub fn CoUninitialize();
    pub fn CoTaskMemFree(pv: *mut c_void);
}

#[link(name = "shell32")]
extern "system" {
    pub fn SHBrowseForFolderW(lpbi: *mut BROWSEINFOW) -> *mut c_void;
    pub fn SHGetPathFromIDListW(pidl: *const c_void, pszPath: *mut u16) -> BOOL;
    pub fn ShellExecuteW(
        hwnd: HWND,
        lpOperation: *const u16,
        lpFile: *const u16,
        lpParameters: *const u16,
        lpDirectory: *const u16,
        nShowCmd: i32,
    ) -> HINSTANCE;
}

#[link(name = "version")]
extern "system" {
    fn GetFileVersionInfoSizeW(lptstrFilename: *const u16, lpdwHandle: *mut DWORD) -> DWORD;
    fn GetFileVersionInfoW(
        lptstrFilename: *const u16,
        dwHandle: DWORD,
        dwLen: DWORD,
        lpData: *mut c_void,
    ) -> BOOL;
    fn VerQueryValueW(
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

/// Expands Windows `%VAR%` environment placeholders using process env vars (case-insensitive).
pub fn expand_env_vars(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        if chars[i] == '%' {
            if let Some(rel_end) = chars[i + 1..].iter().position(|&c| c == '%') {
                let end = i + 1 + rel_end;
                let var_name: String = chars[i + 1..end].iter().collect();
                if !var_name.is_empty() {
                    if let Some(val) = get_env_case_insensitive(&var_name) {
                        out.push_str(&val);
                        i = end + 1;
                        continue;
                    }
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn get_env_case_insensitive(name: &str) -> Option<String> {
    if let Ok(val) = std::env::var(name) {
        return Some(val);
    }
    let target = name.to_lowercase();
    for (k, v) in std::env::vars() {
        if k.to_lowercase() == target {
            return Some(v);
        }
    }
    None
}

/// Reads a `REG_SZ` or `REG_EXPAND_SZ` string from Windows Registry, checking 64-bit then 32-bit view.
pub fn reg_read_string(root: HKEY, subkey: &str, value_name: &str) -> Option<String> {
    let subkey_w = to_wide(subkey);
    let value_w = to_wide(value_name);

    for view_flag in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
        let mut hkey: HKEY = 0;
        let status = unsafe {
            RegOpenKeyExW(
                root,
                subkey_w.as_ptr(),
                0,
                KEY_READ | view_flag,
                &mut hkey,
            )
        };
        if status != 0 {
            continue;
        }

        let mut data_type: DWORD = 0;
        let mut size_bytes: DWORD = 0;
        let q1 = unsafe {
            RegQueryValueExW(
                hkey,
                value_w.as_ptr(),
                null_mut(),
                &mut data_type,
                null_mut(),
                &mut size_bytes,
            )
        };

        if q1 != 0 || size_bytes == 0 || (data_type != REG_SZ && data_type != REG_EXPAND_SZ) {
            unsafe {
                RegCloseKey(hkey);
            }
            continue;
        }

        let mut buf: Vec<u16> = vec![0; (size_bytes as usize / 2) + 2];
        let mut actual_bytes: DWORD = (buf.len() * 2) as DWORD;
        let q2 = unsafe {
            RegQueryValueExW(
                hkey,
                value_w.as_ptr(),
                null_mut(),
                &mut data_type,
                buf.as_mut_ptr() as *mut u8,
                &mut actual_bytes,
            )
        };
        unsafe {
            RegCloseKey(hkey);
        }

        if q2 == 0 {
            let raw = from_wide(&buf).trim().to_string();
            if !raw.is_empty() {
                if data_type == REG_EXPAND_SZ || raw.contains('%') {
                    return Some(expand_env_vars(&raw));
                }
                return Some(raw);
            }
        }
    }

    None
}

pub fn browse_for_folder(title: &str) -> Option<String> {
    let title_w = to_wide(title);
    let mut display_buf = [0u16; 260];
    unsafe {
        let hr = CoInitializeEx(null_mut(), COINIT_APARTMENTTHREADED);
        let mut bi = BROWSEINFOW {
            hwndOwner: null_mut(),
            pidlRoot: null(),
            pszDisplayName: display_buf.as_mut_ptr(),
            lpszTitle: title_w.as_ptr(),
            ulFlags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE,
            lpfn: null(),
            lParam: 0,
            iImage: 0,
        };
        let pidl = SHBrowseForFolderW(&mut bi);
        let result = if !pidl.is_null() {
            let mut path_buf = [0u16; 1024];
            let ok = SHGetPathFromIDListW(pidl, path_buf.as_mut_ptr());
            CoTaskMemFree(pidl);
            if ok != 0 {
                let s = from_wide(&path_buf).trim().to_string();
                if s.is_empty() {
                    None
                } else {
                    Some(s)
                }
            } else {
                None
            }
        } else {
            None
        };
        if hr >= 0 {
            CoUninitialize();
        }
        result
    }
}

pub fn open_folder_in_explorer(path: &str) {
    let op = to_wide("open");
    let target = to_wide(path);
    unsafe {
        ShellExecuteW(
            null_mut(),
            op.as_ptr(),
            target.as_ptr(),
            null(),
            null(),
            SW_SHOW,
        );
    }
}

pub fn copy_to_clipboard(text: &str) -> bool {
    let wide = to_wide(text);
    let byte_len = wide.len() * 2;
    unsafe {
        if OpenClipboard(null_mut()) == 0 {
            return false;
        }
        EmptyClipboard();
        let hmem = GlobalAlloc(GMEM_MOVEABLE, byte_len);
        if hmem.is_null() {
            CloseClipboard();
            return false;
        }
        let ptr = GlobalLock(hmem) as *mut u16;
        if ptr.is_null() {
            GlobalFree(hmem);
            CloseClipboard();
            return false;
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
        GlobalUnlock(hmem);
        let ok = !SetClipboardData(CF_UNICODETEXT, hmem).is_null();
        if !ok {
            GlobalFree(hmem);
        }
        CloseClipboard();
        ok
    }
}

pub fn is_webview2_installed() -> bool {
    const CLIENT_KEY: &str =
        r"SOFTWARE\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}";
    const CLIENT_KEY_WOW: &str =
        r"SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}";

    for (root, key) in [
        (HKEY_LOCAL_MACHINE, CLIENT_KEY_WOW),
        (HKEY_LOCAL_MACHINE, CLIENT_KEY),
        (HKEY_CURRENT_USER, CLIENT_KEY),
    ] {
        if let Some(pv) = reg_read_string(root, key, "pv") {
            if !pv.is_empty() && pv != "0.0.0.0" {
                return true;
            }
        }
    }
    false
}

/// True when the Windows user locale is Vietnamese (`vi-VN`).
pub fn system_locale_is_vietnamese() -> bool {
    let mut buf = [0u16; 85];
    let len = unsafe { GetUserDefaultLocaleName(buf.as_mut_ptr(), buf.len() as i32) };
    if len <= 0 {
        return false;
    }
    from_wide(&buf).to_ascii_lowercase().starts_with("vi")
}

pub fn ask_install_webview2() -> bool {
    let vi = !crate::i18n::is_english();
    let msg = to_wide(if vi {
        "Máy Windows này chưa có Microsoft Edge WebView2 Runtime để hiển thị giao diện.\n\nBạn có muốn tự động tải và cài đặt WebView2 (~2 MB) ngay bây giờ không?"
    } else {
        "This Windows installation is missing the Microsoft Edge WebView2 Runtime needed to show the interface.\n\nDownload and install WebView2 (~2 MB) now?"
    });
    let caption = to_wide(if vi {
        "Laptop Setup — Thiếu WebView2 Runtime"
    } else {
        "Laptop Setup — WebView2 Runtime missing"
    });
    let ans = unsafe {
        MessageBoxW(
            null_mut(),
            msg.as_ptr(),
            caption.as_ptr(),
            MB_OKCANCEL | MB_ICONINFORMATION,
        )
    };
    ans == IDOK
}

/// Reads the PE `VS_FIXEDFILEINFO` version directly from an `.exe` file without spawning it.
pub fn read_exe_file_version(path: &std::path::Path) -> Option<String> {
    let path_w = to_wide(&path.to_string_lossy());
    unsafe {
        let mut handle: DWORD = 0;
        let size = GetFileVersionInfoSizeW(path_w.as_ptr(), &mut handle);
        if size == 0 {
            return None;
        }
        let mut buf = vec![0u8; size as usize];
        if GetFileVersionInfoW(path_w.as_ptr(), 0, size, buf.as_mut_ptr() as *mut c_void) == 0 {
            return None;
        }
        let root_w = to_wide("\\");
        let mut ffi_ptr: *mut c_void = null_mut();
        let mut ffi_len: UINT = 0;
        if VerQueryValueW(
            buf.as_ptr() as *const c_void,
            root_w.as_ptr(),
            &mut ffi_ptr,
            &mut ffi_len,
        ) == 0
            || ffi_ptr.is_null()
            || (ffi_len as usize) < std::mem::size_of::<VS_FIXEDFILEINFO>()
        {
            return None;
        }
        let ffi = &*(ffi_ptr as *const VS_FIXEDFILEINFO);
        if ffi.dwSignature != 0xFEEF_04BD {
            return None;
        }
        let major = (ffi.dwFileVersionMS >> 16) & 0xFFFF;
        let minor = ffi.dwFileVersionMS & 0xFFFF;
        let patch = (ffi.dwFileVersionLS >> 16) & 0xFFFF;
        let build = ffi.dwFileVersionLS & 0xFFFF;
        if major == 0 && minor == 0 && patch == 0 && build == 0 {
            return None;
        }
        if build == 0 {
            Some(format!("{}.{}.{}", major, minor, patch))
        } else {
            Some(format!("{}.{}.{}.{}", major, minor, patch, build))
        }
    }
}
