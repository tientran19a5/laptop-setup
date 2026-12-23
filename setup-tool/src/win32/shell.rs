use super::ffi::*;
use std::ffi::c_void;
use std::ptr::{null, null_mut};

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

/// Notifies Windows Explorer that file-type associations or icons have changed.
pub fn notify_shell_associations_changed() {
    const SHCNE_ASSOCCHANGED: i32 = 0x0800_0000;
    const SHCNF_IDLIST: UINT = 0x0000;
    unsafe {
        SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, null(), null());
    }
}

/// Launches an executable, URL, or App Execution Alias (e.g. `wt.exe`, `pwsh.exe`) via `ShellExecuteW`.
pub fn launch_executable_with_args(
    target: &str,
    args: Option<&str>,
    working_dir: Option<&str>,
) -> bool {
    let verb = to_wide("open");
    let file = to_wide(target);
    let args_w = args
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(to_wide);
    let args_ptr = args_w.as_ref().map_or(null(), |v| v.as_ptr());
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
            args_ptr,
            dir_ptr,
            SW_SHOW,
        )
    };
    (res as usize) > 32
}

/// Launches an executable or App Execution Alias (e.g. `wt.exe`, `pwsh.exe`) via `ShellExecuteW`.
pub fn launch_executable(target: &str, working_dir: Option<&str>) -> bool {
    launch_executable_with_args(target, None, working_dir)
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