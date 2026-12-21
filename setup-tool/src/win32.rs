#![allow(dead_code)]
#![allow(non_snake_case)]
#![allow(non_camel_case_types)]
#![allow(clippy::upper_case_acronyms)]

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

const CLSID_FILE_OPEN_DIALOG: GUID = GUID {
    data1: 0xDC1C_5A9C,
    data2: 0xE88A,
    data3: 0x4DDE,
    data4: [0xA5, 0xA1, 0x60, 0xF8, 0x2A, 0x20, 0xAE, 0xF7],
};

const IID_I_FILE_OPEN_DIALOG: GUID = GUID {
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

fn reg_query_string_handle(hkey: HKEY, value_w: &[u16]) -> Option<String> {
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
        return None;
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
    if q2 != 0 {
        return None;
    }

    let raw = from_wide(&buf).trim().to_string();
    if raw.is_empty() {
        return None;
    }
    if data_type == REG_EXPAND_SZ || raw.contains('%') {
        Some(expand_env_vars(&raw))
    } else {
        Some(raw)
    }
}

fn reg_query_dword_handle(hkey: HKEY, value_w: &[u16]) -> Option<DWORD> {
    let mut data_type: DWORD = 0;
    let mut val: DWORD = 0;
    let mut size_bytes: DWORD = std::mem::size_of::<DWORD>() as DWORD;
    let status = unsafe {
        RegQueryValueExW(
            hkey,
            value_w.as_ptr(),
            null_mut(),
            &mut data_type,
            (&mut val as *mut DWORD) as *mut u8,
            &mut size_bytes,
        )
    };
    if status == 0 && data_type == REG_DWORD && size_bytes == 4 {
        Some(val)
    } else {
        None
    }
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
        let result = reg_query_string_handle(hkey, &value_w);
        unsafe {
            RegCloseKey(hkey);
        }
        if result.is_some() {
            return result;
        }
    }

    None
}

/// Removes orphaned `SteamPath` and `SteamExe` values under `HKCU\Software\Valve\Steam`
/// when `steam.exe` no longer exists at that path, preventing `SteamSetup.exe` from
/// silently reusing a deleted installation directory.
pub fn clean_stale_steam_hkcu_path() {
    let Some(steam_path) = reg_read_string(HKEY_CURRENT_USER, r"Software\Valve\Steam", "SteamPath")
    else {
        return;
    };
    if std::path::Path::new(&steam_path).join("steam.exe").is_file() {
        return;
    }

    let subkey_w = to_wide(r"Software\Valve\Steam");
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
    if status == 0 {
        for val_name in ["SteamPath", "SteamExe"] {
            let val_w = to_wide(val_name);
            unsafe {
                RegDeleteValueW(hkey, val_w.as_ptr());
            }
        }
        unsafe {
            RegCloseKey(hkey);
        }
    }
}

#[derive(Debug, Clone)]
pub struct UninstallEntry {
    pub subkey_name: String,
    pub is_hklm: bool,
    pub display_name: String,
    pub publisher: Option<String>,
    pub display_version: Option<String>,
    pub install_location: Option<String>,
    pub display_icon: Option<String>,
    pub uninstall_string: Option<String>,
    pub quiet_uninstall_string: Option<String>,
    pub windows_installer: bool,
}

fn read_uninstall_entry_from_handle(
    sub_hkey: HKEY,
    subkey_name: String,
    is_hklm: bool,
    allow_missing_display_name: bool,
) -> Option<UninstallEntry> {
    let val_display_name = to_wide("DisplayName");
    let val_publisher = to_wide("Publisher");
    let val_display_version = to_wide("DisplayVersion");
    let val_install_location = to_wide("InstallLocation");
    let val_display_icon = to_wide("DisplayIcon");
    let val_uninstall_string = to_wide("UninstallString");
    let val_quiet_uninstall_string = to_wide("QuietUninstallString");
    let val_windows_installer = to_wide("WindowsInstaller");

    let uninstall_string = reg_query_string_handle(sub_hkey, &val_uninstall_string);
    let quiet_uninstall_string = reg_query_string_handle(sub_hkey, &val_quiet_uninstall_string);
    let display_name = match reg_query_string_handle(sub_hkey, &val_display_name) {
        Some(name) => name,
        None if allow_missing_display_name
            && (uninstall_string.is_some() || quiet_uninstall_string.is_some()) =>
        {
            subkey_name.clone()
        }
        None => return None,
    };

    Some(UninstallEntry {
        subkey_name,
        is_hklm,
        display_name,
        publisher: reg_query_string_handle(sub_hkey, &val_publisher),
        display_version: reg_query_string_handle(sub_hkey, &val_display_version),
        install_location: reg_query_string_handle(sub_hkey, &val_install_location),
        display_icon: reg_query_string_handle(sub_hkey, &val_display_icon),
        uninstall_string,
        quiet_uninstall_string,
        windows_installer: reg_query_dword_handle(sub_hkey, &val_windows_installer) == Some(1),
    })
}

pub fn reg_read_uninstall_entry(root: HKEY, subkey_path: &str) -> Option<UninstallEntry> {
    let subkey_w = to_wide(subkey_path);
    let subkey_name = subkey_path
        .rsplit('\\')
        .next()
        .unwrap_or(subkey_path)
        .to_string();
    let is_hklm = root == HKEY_LOCAL_MACHINE;

    for view_flag in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
        let mut sub_hkey: HKEY = 0;
        let status = unsafe {
            RegOpenKeyExW(
                root,
                subkey_w.as_ptr(),
                0,
                KEY_READ | view_flag,
                &mut sub_hkey,
            )
        };
        if status != 0 {
            continue;
        }
        let entry = read_uninstall_entry_from_handle(sub_hkey, subkey_name.clone(), is_hklm, true);
        unsafe {
            RegCloseKey(sub_hkey);
        }
        if entry.is_some() {
            return entry;
        }
    }
    None
}

/// Enumerates all `Uninstall` entries across HKCU (64-bit + 32-bit) and HKLM (64-bit + 32-bit) in one pass.
pub fn enumerate_uninstall_entries() -> Vec<UninstallEntry> {
    let uninstall_w = to_wide(r"Software\Microsoft\Windows\CurrentVersion\Uninstall");
    let val_display_name = to_wide("DisplayName");
    let val_publisher = to_wide("Publisher");
    let val_display_version = to_wide("DisplayVersion");
    let val_install_location = to_wide("InstallLocation");
    let val_display_icon = to_wide("DisplayIcon");
    let val_uninstall_string = to_wide("UninstallString");
    let val_quiet_uninstall_string = to_wide("QuietUninstallString");
    let val_windows_installer = to_wide("WindowsInstaller");

    let mut entries = Vec::new();
    let mut name_buf = [0u16; 256];

    for (root, view_flag) in [
        (HKEY_CURRENT_USER, KEY_WOW64_64KEY),
        (HKEY_CURRENT_USER, KEY_WOW64_32KEY),
        (HKEY_LOCAL_MACHINE, KEY_WOW64_64KEY),
        (HKEY_LOCAL_MACHINE, KEY_WOW64_32KEY),
    ] {
        let is_hklm = root == HKEY_LOCAL_MACHINE;
        let mut parent_hkey: HKEY = 0;
        let open_res = unsafe {
            RegOpenKeyExW(
                root,
                uninstall_w.as_ptr(),
                0,
                KEY_READ | view_flag,
                &mut parent_hkey,
            )
        };
        if open_res != 0 {
            continue;
        }

        let mut index: DWORD = 0;
        loop {
            let mut name_len: DWORD = name_buf.len() as DWORD;
            let enum_res = unsafe {
                RegEnumKeyExW(
                    parent_hkey,
                    index,
                    name_buf.as_mut_ptr(),
                    &mut name_len,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    null_mut(),
                )
            };
            if enum_res == 259 {
                break;
            }
            index += 1;
            if enum_res != 0 {
                continue;
            }

            let subkey_name = String::from_utf16_lossy(&name_buf[..name_len as usize]);
            let mut sub_hkey: HKEY = 0;
            let sub_open = unsafe {
                RegOpenKeyExW(
                    parent_hkey,
                    name_buf.as_ptr(),
                    0,
                    KEY_READ | view_flag,
                    &mut sub_hkey,
                )
            };
            if sub_open != 0 {
                continue;
            }

            if let Some(display_name) = reg_query_string_handle(sub_hkey, &val_display_name) {
                entries.push(UninstallEntry {
                    subkey_name,
                    is_hklm,
                    display_name,
                    publisher: reg_query_string_handle(sub_hkey, &val_publisher),
                    display_version: reg_query_string_handle(sub_hkey, &val_display_version),
                    install_location: reg_query_string_handle(sub_hkey, &val_install_location),
                    display_icon: reg_query_string_handle(sub_hkey, &val_display_icon),
                    uninstall_string: reg_query_string_handle(sub_hkey, &val_uninstall_string),
                    quiet_uninstall_string: reg_query_string_handle(
                        sub_hkey,
                        &val_quiet_uninstall_string,
                    ),
                    windows_installer: reg_query_dword_handle(sub_hkey, &val_windows_installer)
                        == Some(1),
                });
            }

            unsafe {
                RegCloseKey(sub_hkey);
            }
        }

        unsafe {
            RegCloseKey(parent_hkey);
        }
    }

    entries
}

#[derive(Debug, Clone)]
pub struct AppxPackageEntry {
    pub full_name: String,
    pub version: String,
    pub root_folder: String,
}

/// Parses version from an AppX `PackageFullName` (e.g. `Microsoft.PowerShell_7.7.1.0_x64__8wekyb3d8bbwe` -> `7.7.1`).
pub fn parse_appx_version_from_full_name(full_name: &str) -> Option<String> {
    let mut parts = full_name.split('_');
    let _pkg_name = parts.next()?;
    let raw_ver = parts.next()?.trim();
    if raw_ver.is_empty() || !raw_ver.chars().next()?.is_ascii_digit() {
        return None;
    }
    let segs: Vec<&str> = raw_ver.split('.').collect();
    if segs.len() == 4 && segs[3] == "0" {
        Some(segs[..3].join("."))
    } else {
        Some(raw_ver.to_string())
    }
}

/// Enumerates installed MSIX/AppX packages registered for the current user.
pub fn enumerate_appx_packages() -> Vec<AppxPackageEntry> {
    let subkey_w = to_wide(
        r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\Repository\Packages",
    );
    let val_root = to_wide("PackageRootFolder");

    let mut parent_hkey: HKEY = 0;
    let open_res = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            subkey_w.as_ptr(),
            0,
            KEY_READ,
            &mut parent_hkey,
        )
    };
    if open_res != 0 {
        return Vec::new();
    }

    let mut entries = Vec::new();
    let mut name_buf = [0u16; 256];
    let mut index: DWORD = 0;
    loop {
        let mut name_len: DWORD = name_buf.len() as DWORD;
        let enum_res = unsafe {
            RegEnumKeyExW(
                parent_hkey,
                index,
                name_buf.as_mut_ptr(),
                &mut name_len,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
            )
        };
        if enum_res == 259 {
            break;
        }
        index += 1;
        if enum_res != 0 {
            continue;
        }

        let full_name = String::from_utf16_lossy(&name_buf[..name_len as usize]);
        let mut sub_hkey: HKEY = 0;
        if unsafe { RegOpenKeyExW(parent_hkey, name_buf.as_ptr(), 0, KEY_READ, &mut sub_hkey) }
            != 0
        {
            continue;
        }
        if let Some(root_folder) = reg_query_string_handle(sub_hkey, &val_root) {
            let version = parse_appx_version_from_full_name(&full_name).unwrap_or_default();
            entries.push(AppxPackageEntry {
                full_name,
                version,
                root_folder,
            });
        }
        unsafe {
            RegCloseKey(sub_hkey);
        }
    }
    unsafe {
        RegCloseKey(parent_hkey);
    }
    entries
}

/// Registers a per-user font in `HKCU\Software\Microsoft\Windows NT\CurrentVersion\Fonts` and loads it into GDI.
pub fn register_user_font(display_name: &str, font_file_path: &str) -> bool {
    let subkey_w = to_wide(r"Software\Microsoft\Windows NT\CurrentVersion\Fonts");
    let mut hkey: HKEY = 0;
    let mut disp: DWORD = 0;
    let status = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            subkey_w.as_ptr(),
            0,
            null(),
            0,
            KEY_SET_VALUE,
            null(),
            &mut hkey,
            &mut disp,
        )
    };
    if status != 0 {
        return false;
    }

    let name_w = to_wide(display_name);
    let data_w = to_wide(font_file_path);
    let data_bytes = (data_w.len() * std::mem::size_of::<u16>()) as DWORD;
    let set_res = unsafe {
        RegSetValueExW(
            hkey,
            name_w.as_ptr(),
            0,
            REG_SZ,
            data_w.as_ptr() as *const u8,
            data_bytes,
        )
    };
    unsafe {
        RegCloseKey(hkey);
        AddFontResourceW(data_w.as_ptr());
    }
    set_res == 0
}

pub fn broadcast_font_change() {
    const HWND_BROADCAST: HWND = 0xFFFFusize as HWND;
    const WM_FONTCHANGE: UINT = 0x001D;
    unsafe {
        SendNotifyMessageW(HWND_BROADCAST, WM_FONTCHANGE, 0, 0);
    }
}

unsafe fn com_vtable_slot<T: Copy>(obj: *mut c_void, slot: usize) -> T {
    debug_assert_eq!(std::mem::size_of::<T>(), std::mem::size_of::<usize>());
    let vtbl = *(obj as *const *const usize);
    std::mem::transmute_copy(&*vtbl.add(slot))
}

unsafe fn com_release(obj: *mut c_void) {
    if !obj.is_null() {
        let release: extern "system" fn(*mut c_void) -> u32 = com_vtable_slot(obj, 2);
        release(obj);
    }
}

unsafe fn browse_modern_file_dialog(owner: HWND, title_w: &[u16]) -> Result<Option<String>, ()> {
    let mut dialog: *mut c_void = null_mut();
    let hr = CoCreateInstance(
        &CLSID_FILE_OPEN_DIALOG,
        null_mut(),
        CLSCTX_INPROC_SERVER,
        &IID_I_FILE_OPEN_DIALOG,
        &mut dialog,
    );
    if hr < 0 || dialog.is_null() {
        return Err(());
    }

    let get_options: extern "system" fn(*mut c_void, *mut DWORD) -> i32 =
        com_vtable_slot(dialog, 10);
    let set_options: extern "system" fn(*mut c_void, DWORD) -> i32 = com_vtable_slot(dialog, 9);
    let set_title: extern "system" fn(*mut c_void, *const u16) -> i32 =
        com_vtable_slot(dialog, 17);
    let show: extern "system" fn(*mut c_void, HWND) -> i32 = com_vtable_slot(dialog, 3);
    let get_result: extern "system" fn(*mut c_void, *mut *mut c_void) -> i32 =
        com_vtable_slot(dialog, 20);

    let mut opts: DWORD = 0;
    if get_options(dialog, &mut opts) >= 0 {
        let _ = set_options(
            dialog,
            opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | FOS_NOCHANGEDIR,
        );
    }
    let _ = set_title(dialog, title_w.as_ptr());

    let show_hr = show(dialog, owner);
    if show_hr < 0 {
        com_release(dialog);
        return Ok(None);
    }

    let mut shell_item: *mut c_void = null_mut();
    let res_hr = get_result(dialog, &mut shell_item);
    com_release(dialog);
    if res_hr < 0 || shell_item.is_null() {
        return Ok(None);
    }

    let get_display_name: extern "system" fn(*mut c_void, u32, *mut *mut u16) -> i32 =
        com_vtable_slot(shell_item, 5);
    let mut path_ptr: *mut u16 = null_mut();
    let name_hr = get_display_name(shell_item, SIGDN_FILESYSPATH, &mut path_ptr);
    com_release(shell_item);
    if name_hr < 0 || path_ptr.is_null() {
        return Ok(None);
    }

    let mut len = 0usize;
    while *path_ptr.add(len) != 0 {
        len += 1;
    }
    let slice = std::slice::from_raw_parts(path_ptr, len);
    let path = String::from_utf16_lossy(slice).trim().to_string();
    CoTaskMemFree(path_ptr as *mut c_void);
    if path.is_empty() {
        Ok(None)
    } else {
        Ok(Some(path))
    }
}

pub fn browse_for_folder(owner: HWND, title: &str) -> Option<String> {
    let title_w = to_wide(title);
    let mut display_buf = [0u16; 260];
    unsafe {
        let hr = CoInitializeEx(null_mut(), COINIT_APARTMENTTHREADED);
        let result = match browse_modern_file_dialog(owner, &title_w) {
            Ok(picked) => picked,
            Err(()) => {
                let mut bi = BROWSEINFOW {
                    hwndOwner: owner,
                    pidlRoot: null(),
                    pszDisplayName: display_buf.as_mut_ptr(),
                    lpszTitle: title_w.as_ptr(),
                    ulFlags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE,
                    lpfn: null(),
                    lParam: 0,
                    iImage: 0,
                };
                let pidl = SHBrowseForFolderW(&mut bi);
                if !pidl.is_null() {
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
                }
            }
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

/// Launches an executable or App Execution Alias (e.g. `wt.exe`, `pwsh.exe`) via `ShellExecuteW`.
pub fn launch_executable(target: &str, working_dir: Option<&str>) -> bool {
    let verb = to_wide("open");
    let file = to_wide(target);
    let dir_w = working_dir
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(to_wide);
    let dir_ptr = dir_w.as_ref().map_or(null(), |v| v.as_ptr());
    let res = unsafe {
        ShellExecuteW(
            null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            null(),
            dir_ptr,
            SW_SHOW,
        )
    };
    (res as usize) > 32
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ElevatedRunError {
    Cancelled,
    TimedOut,
    Failed(String),
}

/// Runs a process with UAC elevation (`"runas"`, `SW_HIDE`) and waits up to `timeout_ms`.
pub fn run_elevated_and_wait(
    file: &str,
    params: &str,
    working_dir: Option<&str>,
    timeout_ms: DWORD,
) -> Result<Option<i32>, ElevatedRunError> {
    run_elevated_and_wait_with_show(file, params, working_dir, timeout_ms, SW_HIDE)
}

pub fn run_elevated_and_wait_visible(
    file: &str,
    params: &str,
    working_dir: Option<&str>,
    timeout_ms: DWORD,
) -> Result<Option<i32>, ElevatedRunError> {
    run_elevated_and_wait_with_show(file, params, working_dir, timeout_ms, SW_SHOW)
}

fn run_elevated_and_wait_with_show(
    file: &str,
    params: &str,
    working_dir: Option<&str>,
    timeout_ms: DWORD,
    show_mode: i32,
) -> Result<Option<i32>, ElevatedRunError> {
    let verb_w = to_wide("runas");
    let file_w = to_wide(file.trim().trim_matches('"'));
    let params_trimmed = params.trim();
    let params_w = (!params_trimmed.is_empty()).then(|| to_wide(params_trimmed));
    let dir_w = working_dir
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(to_wide);

    let mut sei = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as DWORD,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        hwnd: null_mut(),
        lpVerb: verb_w.as_ptr(),
        lpFile: file_w.as_ptr(),
        lpParameters: params_w.as_ref().map_or(null(), |v| v.as_ptr()),
        lpDirectory: dir_w.as_ref().map_or(null(), |v| v.as_ptr()),
        nShow: show_mode,
        hInstApp: null_mut(),
        lpIDList: null_mut(),
        lpClass: null(),
        hkeyClass: 0,
        dwHotKey: 0,
        hIconOrMonitor: null_mut(),
        hProcess: null_mut(),
    };

    let ok = unsafe { ShellExecuteExW(&mut sei) };
    if ok == 0 {
        let err = unsafe { GetLastError() };
        if err == ERROR_CANCELLED {
            return Err(ElevatedRunError::Cancelled);
        }
        return Err(ElevatedRunError::Failed(format!(
            "ShellExecuteExW failed (code {})",
            err
        )));
    }

    if sei.hProcess.is_null() {
        return Ok(None);
    }

    let wait_res = unsafe { WaitForSingleObject(sei.hProcess, timeout_ms) };
    if wait_res == WAIT_TIMEOUT {
        unsafe {
            CloseHandle(sei.hProcess);
        }
        return Err(ElevatedRunError::TimedOut);
    }

    let mut exit_code: DWORD = 0;
    let got_code = unsafe { GetExitCodeProcess(sei.hProcess, &mut exit_code) };
    unsafe {
        CloseHandle(sei.hProcess);
    }
    if got_code != 0 {
        Ok(Some(exit_code as i32))
    } else {
        Ok(None)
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

fn format_fixed_version(ms: DWORD, ls: DWORD) -> Option<String> {
    let major = (ms >> 16) & 0xFFFF;
    let minor = ms & 0xFFFF;
    let patch = (ls >> 16) & 0xFFFF;
    let build = ls & 0xFFFF;
    if major == 0 && minor == 0 && patch == 0 && build == 0 {
        return None;
    }
    if build == 0 {
        Some(format!("{}.{}.{}", major, minor, patch))
    } else {
        Some(format!("{}.{}.{}.{}", major, minor, patch, build))
    }
}

pub fn resolve_pe_version(
    file_ms: DWORD,
    file_ls: DWORD,
    prod_ms: DWORD,
    prod_ls: DWORD,
) -> Option<String> {
    format_fixed_version(file_ms, file_ls).or_else(|| format_fixed_version(prod_ms, prod_ls))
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
        resolve_pe_version(
            ffi.dwFileVersionMS,
            ffi.dwFileVersionLS,
            ffi.dwProductVersionMS,
            ffi.dwProductVersionLS,
        )
    }
}

pub fn get_special_folder_path(csidl: i32) -> Option<std::path::PathBuf> {
    let mut buf = [0u16; 260];
    let hr = unsafe { SHGetFolderPathW(null_mut(), csidl, null_mut(), 0, buf.as_mut_ptr()) };
    if hr != 0 {
        return None;
    }
    let path_str = from_wide(&buf);
    if path_str.trim().is_empty() {
        None
    } else {
        Some(std::path::PathBuf::from(path_str))
    }
}

const CLSID_SHELL_LINK: GUID = GUID {
    data1: 0x0002_1401,
    data2: 0x0000,
    data3: 0x0000,
    data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
};

const IID_I_SHELL_LINK_W: GUID = GUID {
    data1: 0x0002_14F9,
    data2: 0x0000,
    data3: 0x0000,
    data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
};

const IID_I_PERSIST_FILE: GUID = GUID {
    data1: 0x0000_010B,
    data2: 0x0000,
    data3: 0x0000,
    data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
};

#[repr(C)]
struct IShellLinkWVtbl {
    query_interface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    _get_path: *const c_void,
    _get_id_list: *const c_void,
    _set_id_list: *const c_void,
    _get_description: *const c_void,
    set_description: unsafe extern "system" fn(*mut c_void, *const u16) -> i32,
    _get_working_directory: *const c_void,
    set_working_directory: unsafe extern "system" fn(*mut c_void, *const u16) -> i32,
    _get_arguments: *const c_void,
    _set_arguments: *const c_void,
    _get_hotkey: *const c_void,
    _set_hotkey: *const c_void,
    _get_show_cmd: *const c_void,
    _set_show_cmd: *const c_void,
    _get_icon_location: *const c_void,
    set_icon_location: unsafe extern "system" fn(*mut c_void, *const u16, i32) -> i32,
    _set_relative_path: *const c_void,
    _resolve: *const c_void,
    set_path: unsafe extern "system" fn(*mut c_void, *const u16) -> i32,
}

#[repr(C)]
struct IPersistFileVtbl {
    query_interface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    _get_class_id: *const c_void,
    _is_dirty: *const c_void,
    _load: *const c_void,
    save: unsafe extern "system" fn(*mut c_void, *const u16, BOOL) -> i32,
}

/// Creates a Windows `.lnk` shortcut natively via COM (`IShellLinkW` + `IPersistFile`).
pub fn create_shell_shortcut(
    lnk_path: &std::path::Path,
    target_exe: &std::path::Path,
    working_dir: &std::path::Path,
    description: &str,
) -> Result<(), String> {
    const RPC_E_CHANGED_MODE: i32 = -2_147_417_850;
    unsafe {
        let hr_init = CoInitializeEx(null_mut(), COINIT_APARTMENTTHREADED);
        if hr_init < 0 && hr_init != RPC_E_CHANGED_MODE {
            return Err(format!("CoInitializeEx failed (0x{:08X})", hr_init as u32));
        }

        let mut sl_ptr: *mut c_void = null_mut();
        let hr_create = CoCreateInstance(
            &CLSID_SHELL_LINK,
            null_mut(),
            CLSCTX_INPROC_SERVER,
            &IID_I_SHELL_LINK_W,
            &mut sl_ptr,
        );
        if hr_create < 0 || sl_ptr.is_null() {
            if hr_init >= 0 {
                CoUninitialize();
            }
            return Err(format!("CoCreateInstance(ShellLink) failed (0x{:08X})", hr_create as u32));
        }

        let sl_vtbl = &*(*(sl_ptr as *const *const IShellLinkWVtbl));
        let target_w = to_wide(&target_exe.to_string_lossy());
        let wd_w = to_wide(&working_dir.to_string_lossy());
        let desc_w = to_wide(description);
        let lnk_w = to_wide(&lnk_path.to_string_lossy());

        let _ = (sl_vtbl.set_path)(sl_ptr, target_w.as_ptr());
        let _ = (sl_vtbl.set_working_directory)(sl_ptr, wd_w.as_ptr());
        let _ = (sl_vtbl.set_icon_location)(sl_ptr, target_w.as_ptr(), 0);
        let _ = (sl_vtbl.set_description)(sl_ptr, desc_w.as_ptr());

        let mut pf_ptr: *mut c_void = null_mut();
        let hr_qi = (sl_vtbl.query_interface)(sl_ptr, &IID_I_PERSIST_FILE, &mut pf_ptr);
        let hr_save = if hr_qi >= 0 && !pf_ptr.is_null() {
            let pf_vtbl = &*(*(pf_ptr as *const *const IPersistFileVtbl));
            let res = (pf_vtbl.save)(pf_ptr, lnk_w.as_ptr(), 1);
            (pf_vtbl.release)(pf_ptr);
            res
        } else {
            hr_qi
        };

        (sl_vtbl.release)(sl_ptr);
        if hr_init >= 0 {
            CoUninitialize();
        }

        if hr_save >= 0 && lnk_path.is_file() {
            Ok(())
        } else {
            Err(format!("IPersistFile::Save failed (0x{:08X})", hr_save as u32))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_format_fixed_version_and_product_fallback() {
        assert_eq!(
            resolve_pe_version(0x0001_0002, 0x0003_0000, 0, 0),
            Some("1.2.3".to_string())
        );
        assert_eq!(
            resolve_pe_version(0x0001_0002, 0x0003_0004, 0, 0),
            Some("1.2.3.4".to_string())
        );
        assert_eq!(resolve_pe_version(0, 0, 0, 0), None);
        assert_eq!(
            resolve_pe_version(0, 0, 0x001A_000B, 0),
            Some("26.11.0".to_string())
        );
    }

    #[test]
    fn test_expand_env_vars_fast_path_and_unset() {
        assert_eq!(
            expand_env_vars(r"C:\Installers\Anki"),
            r"C:\Installers\Anki"
        );
        std::env::set_var("LAPTOP_SETUP_W32_TEST", r"C:\FastPath");
        assert_eq!(
            expand_env_vars(r"%laptop_setup_w32_test%\Apps"),
            r"C:\FastPath\Apps"
        );
        assert_eq!(
            expand_env_vars(r"%UNSET_XYZ_VAR_999%\Apps"),
            r"%UNSET_XYZ_VAR_999%\Apps"
        );
    }

    #[test]
    fn test_parse_appx_version_from_full_name() {
        assert_eq!(
            parse_appx_version_from_full_name("Microsoft.PowerShell_7.7.1.0_x64__8wekyb3d8bbwe"),
            Some("7.7.1".to_string())
        );
        assert_eq!(
            parse_appx_version_from_full_name(
                "Microsoft.WindowsTerminal_1.25.3131.0_x64__8wekyb3d8bbwe"
            ),
            Some("1.25.3131".to_string())
        );
        assert_eq!(
            parse_appx_version_from_full_name("Microsoft.PowerShell_neutral_~_8wekyb3d8bbwe"),
            None
        );
    }

    #[test]
    fn test_create_shell_shortcut_writes_valid_lnk_file() {
        let lnk = std::env::temp_dir().join(format!("laptop-setup-lnk-{}.lnk", std::process::id()));
        let _ = std::fs::remove_file(&lnk);
        let exe = std::env::current_exe().unwrap();
        let dir = exe.parent().unwrap();
        create_shell_shortcut(&lnk, &exe, dir, "Laptop Setup Test").unwrap();
        let bytes = std::fs::read(&lnk).unwrap();
        let _ = std::fs::remove_file(&lnk);
        assert!(bytes.len() > 20);
        assert_eq!(&bytes[..4], &[0x4C, 0x00, 0x00, 0x00]);
    }

    #[test]
    fn test_shellexecuteinfow_size_matches_win32_x64() {
        assert_eq!(std::mem::size_of::<SHELLEXECUTEINFOW>(), 112);
    }
}
