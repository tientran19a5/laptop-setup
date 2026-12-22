use super::ffi::*;
use super::registry::reg_query_string_handle;
use std::ffi::c_void;
use std::ptr::null_mut;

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

}