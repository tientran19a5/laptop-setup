use super::ffi::*;
use std::ptr::{null, null_mut};

pub(super) fn reg_query_string_handle(hkey: HKEY, value_w: &[u16]) -> Option<String> {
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

const WINRAR_PROGIDS: &[&str] = &["WinRAR", "WinRAR.ZIP", "WinRAR.REV"];

fn parse_default_icon_value(raw: &str) -> Option<(String, String)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (path_part, suffix) = match trimmed.rsplit_once(',') {
        Some((left, right)) if right.trim().parse::<i32>().is_ok() => {
            (left, format!(",{}", right.trim()))
        }
        _ => (trimmed, String::new()),
    };
    let clean_path = path_part.trim().trim_matches('"').trim();
    if clean_path.is_empty() {
        return None;
    }
    Some((clean_path.to_string(), suffix))
}

/// Computes a repaired `DefaultIcon` value when an existing WinRAR ProgID icon still points
/// to a deleted `WinRAR.exe` path. Leaves valid paths and custom `.ico`/`.dll` themes untouched.
pub fn compute_repaired_winrar_default_icon(
    current_val: &str,
    new_exe_path: &std::path::Path,
) -> Option<String> {
    let (old_path, index_suffix) = parse_default_icon_value(current_val)?;
    let is_winrar_exe = std::path::Path::new(&old_path)
        .file_name()
        .and_then(|s| s.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("winrar.exe"));
    if !is_winrar_exe || std::path::Path::new(&old_path).is_file() {
        return None;
    }
    let replacement = format!("{}{}", new_exe_path.display(), index_suffix);
    if replacement.eq_ignore_ascii_case(current_val.trim()) {
        None
    } else {
        Some(replacement)
    }
}

pub fn find_stale_winrar_default_icons(new_exe: &std::path::Path) -> Vec<(String, String)> {
    let mut repairs = Vec::new();
    for progid in WINRAR_PROGIDS {
        let subkey = format!(r"Software\Classes\{}\DefaultIcon", progid);
        if let Some(current_val) = reg_read_string(HKEY_LOCAL_MACHINE, &subkey, "") {
            if let Some(new_val) = compute_repaired_winrar_default_icon(&current_val, new_exe) {
                repairs.push((subkey, new_val));
            }
        }
    }
    repairs
}

pub fn apply_winrar_default_icon_repairs(new_exe: &std::path::Path) -> Result<usize, i32> {
    let stale = find_stale_winrar_default_icons(new_exe);
    if stale.is_empty() {
        return Ok(0);
    }

    let default_name = to_wide("");
    let mut updated = 0usize;
    for (subkey, new_val) in stale {
        let subkey_w = to_wide(&subkey);
        let mut hkey: HKEY = 0;
        let open_status = unsafe {
            RegOpenKeyExW(
                HKEY_LOCAL_MACHINE,
                subkey_w.as_ptr(),
                0,
                KEY_SET_VALUE | KEY_WOW64_64KEY,
                &mut hkey,
            )
        };
        if open_status != 0 {
            return Err(open_status);
        }

        let data_w = to_wide(&new_val);
        let data_bytes = (data_w.len() * std::mem::size_of::<u16>()) as DWORD;
        let write_status = unsafe {
            RegSetValueExW(
                hkey,
                default_name.as_ptr(),
                0,
                REG_SZ,
                data_w.as_ptr() as *const u8,
                data_bytes,
            )
        };
        unsafe {
            RegCloseKey(hkey);
        }
        if write_status != 0 {
            return Err(write_status);
        }
        updated += 1;
    }

    super::shell::notify_shell_associations_changed();
    Ok(updated)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn test_compute_repaired_winrar_default_icon_handles_stale_valid_and_custom_icons() {
        let new_exe = Path::new(r"C:\Installers\WinRAR\WinRAR.exe");
        assert_eq!(
            compute_repaired_winrar_default_icon(
                r"C:\Resources\Applications\WinRAR\WinRAR.exe,0",
                new_exe
            ),
            Some(r"C:\Installers\WinRAR\WinRAR.exe,0".to_string())
        );
        assert_eq!(
            compute_repaired_winrar_default_icon(r#""C:\Old\WinRAR\WinRAR.exe",1"#, new_exe),
            Some(r"C:\Installers\WinRAR\WinRAR.exe,1".to_string())
        );
        assert_eq!(
            compute_repaired_winrar_default_icon(r"C:\Themes\custom.ico,0", new_exe),
            None
        );

        let temp_dir = std::env::temp_dir().join(format!("laptop-setup-winrar-ico-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(&temp_dir).unwrap();
        let existing_exe = temp_dir.join("WinRAR.exe");
        std::fs::write(&existing_exe, b"MZ").unwrap();
        assert_eq!(
            compute_repaired_winrar_default_icon(&format!("{},0", existing_exe.display()), new_exe),
            None
        );
        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}