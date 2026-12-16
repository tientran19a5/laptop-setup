#![allow(non_snake_case)]

use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr::{null, null_mut};

use crate::win32::{
    reg_read_string, to_wide, DWORD, HKEY, HKEY_CURRENT_USER, HWND, IDOK, KEY_SET_VALUE,
    MB_ICONINFORMATION, MB_OKCANCEL, REG_SZ, UINT,
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const REG_DWORD: DWORD = 4;
const KEY_WRITE: DWORD = 0x0002_0006;
const UNINSTALL_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\LaptopSetup";

#[link(name = "advapi32")]
extern "system" {
    fn RegCreateKeyExW(
        hKey: HKEY,
        lpSubKey: *const u16,
        Reserved: DWORD,
        lpClass: *const u16,
        dwOptions: DWORD,
        samDesired: DWORD,
        lpSecurityAttributes: *const std::ffi::c_void,
        phkResult: *mut HKEY,
        lpdwDisposition: *mut DWORD,
    ) -> i32;
    fn RegSetValueExW(
        hKey: HKEY,
        lpValueName: *const u16,
        Reserved: DWORD,
        dwType: DWORD,
        lpData: *const u8,
        cbData: DWORD,
    ) -> i32;
    fn RegDeleteKeyW(hKey: HKEY, lpSubKey: *const u16) -> i32;
    fn RegCloseKey(hKey: HKEY) -> i32;
}

#[link(name = "user32")]
extern "system" {
    fn MessageBoxW(hwnd: HWND, lpText: *const u16, lpCaption: *const u16, uType: UINT) -> i32;
}

pub fn install_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(|base| PathBuf::from(base).join("Programs").join("Laptop Setup"))
}

pub fn installed_exe_path() -> Option<PathBuf> {
    install_dir().map(|d| d.join("Laptop Setup.exe"))
}

pub fn is_installed() -> bool {
    let Some(exe) = installed_exe_path() else {
        return false;
    };
    exe.is_file() && reg_read_string(HKEY_CURRENT_USER, UNINSTALL_SUBKEY, "DisplayName").is_some()
}

pub fn is_running_from_installed() -> bool {
    let (Ok(cur), Some(target)) = (std::env::current_exe(), installed_exe_path()) else {
        return false;
    };
    if let (Ok(c1), Ok(c2)) = (fs::canonicalize(&cur), fs::canonicalize(&target)) {
        return c1 == c2;
    }
    let norm = |p: &Path| {
        let s = p.to_string_lossy();
        s.strip_prefix(r"\\?\").unwrap_or(&s).to_string()
    };
    norm(&cur).eq_ignore_ascii_case(&norm(&target))
}

fn reg_write_sz(hkey: HKEY, name: &str, value: &str) -> bool {
    let name_w = to_wide(name);
    let data_w = to_wide(value);
    let bytes = (data_w.len() * std::mem::size_of::<u16>()) as DWORD;
    unsafe {
        RegSetValueExW(
            hkey,
            name_w.as_ptr(),
            0,
            REG_SZ,
            data_w.as_ptr() as *const u8,
            bytes,
        ) == 0
    }
}

fn reg_write_dword(hkey: HKEY, name: &str, value: DWORD) -> bool {
    let name_w = to_wide(name);
    let bytes = value.to_le_bytes();
    unsafe {
        RegSetValueExW(
            hkey,
            name_w.as_ptr(),
            0,
            REG_DWORD,
            bytes.as_ptr(),
            std::mem::size_of::<DWORD>() as DWORD,
        ) == 0
    }
}

fn write_uninstall_entry(install_dir: &Path, exe_path: &Path) -> Result<(), String> {
    let subkey_w = to_wide(UNINSTALL_SUBKEY);
    let mut hkey: HKEY = 0;
    let status = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            subkey_w.as_ptr(),
            0,
            null(),
            0,
            KEY_WRITE | KEY_SET_VALUE,
            null(),
            &mut hkey,
            null_mut(),
        )
    };
    if status != 0 {
        return Err(crate::tr!(
            "Không thể ghi thông tin gỡ cài đặt vào Windows Registry.",
            "Could not write uninstall entry to Windows Registry."
        ));
    }

    let exe_str = exe_path.to_string_lossy().to_string();
    let dir_str = install_dir.to_string_lossy().to_string();
    let icon_str = format!("{},0", exe_str);
    let uninstall_str = format!("\"{}\" --uninstall", exe_str);

    let ok = reg_write_sz(hkey, "DisplayName", "Laptop Setup")
        && reg_write_sz(hkey, "DisplayVersion", env!("CARGO_PKG_VERSION"))
        && reg_write_sz(hkey, "Publisher", "Tien Tran")
        && reg_write_sz(hkey, "InstallLocation", &dir_str)
        && reg_write_sz(hkey, "DisplayIcon", &icon_str)
        && reg_write_sz(hkey, "UninstallString", &uninstall_str)
        && reg_write_dword(hkey, "NoModify", 1)
        && reg_write_dword(hkey, "NoRepair", 1);

    unsafe {
        RegCloseKey(hkey);
    }

    if ok {
        Ok(())
    } else {
        Err(crate::tr!(
            "Không thể hoàn tất đăng ký ứng dụng trong Windows.",
            "Failed to finish registering app in Windows."
        ))
    }
}

pub fn refresh_installed_version_if_applicable() {
    if is_running_from_installed() {
        if let (Some(dir), Some(exe)) = (install_dir(), installed_exe_path()) {
            let _ = write_uninstall_entry(&dir, &exe);
        }
    }
}

fn ps_escape(s: &str) -> String {
    s.replace('\'', "''")
}

fn create_shortcuts(exe_path: &Path, install_dir: &Path) -> Result<(), String> {
    let exe_esc = ps_escape(&exe_path.to_string_lossy());
    let dir_esc = ps_escape(&install_dir.to_string_lossy());
    let script = format!(
        "$ws = New-Object -ComObject WScript.Shell; \
         foreach ($sp in @('Desktop', 'Programs')) {{ \
           $dir = [Environment]::GetFolderPath($sp); \
           if ($dir) {{ \
             $lnk = Join-Path $dir 'Laptop Setup.lnk'; \
             $sc = $ws.CreateShortcut($lnk); \
             $sc.TargetPath = '{exe}'; \
             $sc.WorkingDirectory = '{wd}'; \
             $sc.IconLocation = '{exe},0'; \
             $sc.Description = 'Laptop Setup'; \
             $sc.Save(); \
           }} \
         }}",
        exe = exe_esc,
        wd = dir_esc
    );

    let out = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            &script,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("PowerShell error: {}", e))?;

    if out.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if stderr.is_empty() {
            crate::tr!(
                "Không thể tạo shortcut trên Desktop / Start Menu.",
                "Could not create Desktop / Start Menu shortcuts."
            )
        } else {
            stderr
        })
    }
}

fn remove_shortcuts() {
    let script = "foreach ($sp in @('Desktop', 'Programs')) { \
        $dir = [Environment]::GetFolderPath($sp); \
        if ($dir) { \
          $lnk = Join-Path $dir 'Laptop Setup.lnk'; \
          Remove-Item -LiteralPath $lnk -Force -ErrorAction SilentlyContinue; \
        } \
      }";
    let _ = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            script,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
}

pub fn install_binary_and_registry_fast() -> Result<PathBuf, String> {
    let dir = install_dir().ok_or_else(|| {
        crate::tr!(
            "Không tìm thấy thư mục %LOCALAPPDATA%.",
            "Could not locate %LOCALAPPDATA%."
        )
    })?;
    let target_exe = installed_exe_path().ok_or_else(|| {
        crate::tr!(
            "Không xác định được đường dẫn cài đặt.",
            "Could not determine install path."
        )
    })?;

    fs::create_dir_all(&dir).map_err(|e| {
        crate::tr!(
            "Không thể tạo thư mục {}: {}",
            "Could not create folder {}: {}",
            dir.display(),
            e
        )
    })?;

    if !is_running_from_installed() {
        let cur_exe = std::env::current_exe().map_err(|e| {
            crate::tr!(
                "Không đọc được file thực thi hiện tại: {}",
                "Could not read current executable: {}",
                e
            )
        })?;
        fs::copy(&cur_exe, &target_exe).map_err(|e| {
            crate::tr!(
                "Không thể chép file vào {} (hãy đóng bản Laptop Setup đang chạy ngầm nếu có): {}",
                "Could not copy executable to {} (close any running Laptop Setup instance first): {}",
                target_exe.display(),
                e
            )
        })?;
    }

    write_uninstall_entry(&dir, &target_exe)?;

    if crate::tray::is_auto_start_enabled() {
        let _ = crate::tray::set_auto_start_enabled(true);
    }

    Ok(target_exe)
}

pub fn install_to_pc() -> Result<PathBuf, String> {
    let target_exe = install_binary_and_registry_fast()?;
    if let Some(dir) = install_dir() {
        create_shortcuts(&target_exe, &dir)?;
    }
    Ok(target_exe)
}

pub fn ensure_shortcuts_async() {
    let (Some(dir), Some(exe)) = (install_dir(), installed_exe_path()) else {
        return;
    };
    if !exe.is_file() {
        return;
    }
    std::thread::spawn(move || {
        let _ = create_shortcuts(&exe, &dir);
    });
}

pub fn capture_launch_dir_if_external() -> Option<String> {
    if is_running_from_installed() {
        return None;
    }
    let exe = std::env::current_exe().ok()?;
    let parent = exe.parent()?;
    let dir = parent.to_string_lossy().trim().to_string();
    if dir.is_empty() {
        return None;
    }
    let temp = std::env::temp_dir()
        .to_string_lossy()
        .trim_end_matches(['\\', '/'])
        .to_string();
    if !temp.is_empty() && dir.trim_end_matches(['\\', '/']).eq_ignore_ascii_case(&temp) {
        return None;
    }
    Some(dir)
}

/// When launched from outside `%LOCALAPPDATA%\Programs\Laptop Setup\Laptop Setup.exe`
/// (e.g. straight from `Downloads`), silently installs itself, creates Desktop & Start Menu
/// shortcuts, registers Windows Uninstall metadata, spawns the installed `Laptop Setup.exe`,
/// and returns `true` so the launcher process can exit immediately.
pub fn auto_install_and_relaunch() -> bool {
    if is_running_from_installed() {
        return false;
    }

    if let Some(dir) = capture_launch_dir_if_external() {
        let mut prefs = crate::i18n::load_prefs();
        prefs.launch_dir = Some(dir);
        crate::i18n::save_prefs(&prefs);
    }

    // If an older installed instance is running in the tray, ask it to close so the exe can be updated.
    crate::tray::request_existing_exit();
    let mut installed_exe = None;
    for attempt in 0..8 {
        match install_binary_and_registry_fast() {
            Ok(exe) => {
                installed_exe = Some(exe);
                break;
            }
            Err(_) if attempt + 1 < 8 => {
                std::thread::sleep(std::time::Duration::from_millis(150));
            }
            Err(_) => return false,
        }
    }

    let Some(exe) = installed_exe else {
        return false;
    };

    Command::new(&exe)
        .arg("--restarted")
        .spawn()
        .is_ok()
}

pub fn run_uninstall_interactive() {
    let title = to_wide("Laptop Setup");
    let body = to_wide(&crate::tr!(
        "Gỡ cài đặt Laptop Setup khỏi máy tính (xóa shortcut Desktop, Start Menu và thư mục cài đặt)?",
        "Uninstall Laptop Setup from this PC (removes Desktop & Start Menu shortcuts and install folder)?"
    ));
    let res = unsafe {
        MessageBoxW(
            null_mut(),
            body.as_ptr(),
            title.as_ptr(),
            MB_OKCANCEL | MB_ICONINFORMATION,
        )
    };
    if res != IDOK {
        return;
    }

    crate::tray::request_existing_exit();
    std::thread::sleep(std::time::Duration::from_millis(250));

    remove_shortcuts();
    let _ = crate::tray::set_auto_start_enabled(false);

    let subkey_w = to_wide(UNINSTALL_SUBKEY);
    unsafe {
        RegDeleteKeyW(HKEY_CURRENT_USER, subkey_w.as_ptr());
    }

    if let Some(dir) = install_dir() {
        let cmd_str = format!(
            "ping 127.0.0.1 -n 2 >nul & rmdir /S /Q \"{}\"",
            dir.to_string_lossy()
        );
        let _ = Command::new("cmd.exe")
            .args(["/C", &cmd_str])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    }
}

#[cfg(test)]
mod tests {
    use super::installed_exe_path;

    #[test]
    fn test_installed_exe_path_uses_laptop_setup_name() {
        if let Some(p) = installed_exe_path() {
            let s = p.to_string_lossy().replace('/', "\\");
            assert!(s.ends_with(r"Laptop Setup\Laptop Setup.exe"));
        }
    }
}
