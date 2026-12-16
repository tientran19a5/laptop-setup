#![allow(non_snake_case)]

use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr::{null, null_mut};

use crate::detector::normalize_selected_install_dir;
use crate::installer::{sanitize_custom_dir, EventBus, WorkerEvent};
use crate::win32::{
    create_shell_shortcut, get_special_folder_path, reg_read_string, to_wide, CSIDL_DESKTOPDIRECTORY,
    CSIDL_PROGRAMS, DWORD, HKEY, HKEY_CURRENT_USER, HWND, IDOK, KEY_SET_VALUE, MB_ICONINFORMATION,
    MB_OKCANCEL, REG_SZ, UINT,
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const REG_DWORD: DWORD = 4;
const KEY_WRITE: DWORD = 0x0002_0006;
const UNINSTALL_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\LaptopSetup";
const LEGACY_LOCAL_SUBPATH: &str = r"Programs\Laptop Setup";
pub const DEFAULT_WIZARD_INSTALL_DIR: &str = r"C:\Installers\Laptop Setup";

#[derive(Debug, Clone)]
pub struct WizardInstallOptions {
    pub install_dir: String,
    pub desktop_shortcut: bool,
    pub start_menu_shortcut: bool,
    pub auto_start: bool,
}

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

pub fn registered_install_dir() -> Option<PathBuf> {
    let raw = reg_read_string(HKEY_CURRENT_USER, UNINSTALL_SUBKEY, "InstallLocation")?;
    let trimmed = raw
        .trim()
        .trim_matches('"')
        .trim_end_matches(['\\', '/']);
    if trimmed.is_empty() {
        return None;
    }
    Some(PathBuf::from(trimmed))
}

#[derive(Debug, Clone)]
pub struct ExistingInstallInfo {
    pub install_dir: String,
    pub version: String,
}

pub fn detect_existing_installation() -> Option<ExistingInstallInfo> {
    let dir = registered_install_dir()?;
    let s = dir.to_string_lossy().to_string();
    if s.to_ascii_lowercase()
        .ends_with(r"\appdata\local\programs\laptop setup")
    {
        return None;
    }
    let exe = dir.join("Laptop Setup.exe");
    if !exe.is_file() {
        return None;
    }
    let version = reg_read_string(HKEY_CURRENT_USER, UNINSTALL_SUBKEY, "DisplayVersion")
        .or_else(|| crate::win32::read_exe_file_version(&exe))
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string());
    Some(ExistingInstallInfo {
        install_dir: s,
        version,
    })
}

pub fn launch_existing_installation() -> bool {
    let Some(exe) = installed_exe_path().filter(|p| p.is_file()) else {
        return false;
    };
    Command::new(&exe).spawn().is_ok()
}

pub fn default_wizard_install_dir() -> String {
    if let Some(dir) = registered_install_dir() {
        let s = dir.to_string_lossy().to_string();
        if !s
            .to_ascii_lowercase()
            .ends_with(r"\appdata\local\programs\laptop setup")
        {
            return s;
        }
    }
    DEFAULT_WIZARD_INSTALL_DIR.to_string()
}

pub fn installed_exe_path() -> Option<PathBuf> {
    registered_install_dir().map(|d| d.join("Laptop Setup.exe"))
}

fn paths_equal(a: &Path, b: &Path) -> bool {
    if let (Ok(c1), Ok(c2)) = (fs::canonicalize(a), fs::canonicalize(b)) {
        return c1 == c2;
    }
    let norm = |p: &Path| {
        let s = p.to_string_lossy();
        s.strip_prefix(r"\\?\").unwrap_or(&s).to_string()
    };
    norm(a).eq_ignore_ascii_case(&norm(b))
}

pub fn is_running_from_installed() -> bool {
    let (Ok(cur), Some(target)) = (std::env::current_exe(), installed_exe_path()) else {
        return false;
    };
    target.is_file() && paths_equal(&cur, &target)
}

pub fn sibling_base_dir_from_installed() -> Option<String> {
    if !is_running_from_installed() {
        return None;
    }
    let cur = std::env::current_exe().ok()?;
    let parent = cur.parent()?.parent()?;
    let s = parent.to_string_lossy().trim().to_string();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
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
        if let (Some(dir), Some(exe)) = (registered_install_dir(), installed_exe_path()) {
            let _ = write_uninstall_entry(&dir, &exe);
        }
    }
}

fn apply_shortcuts(
    exe_path: &Path,
    install_dir: &Path,
    desktop: bool,
    start_menu: bool,
) -> Result<(), String> {
    for (csidl, enabled) in [
        (CSIDL_DESKTOPDIRECTORY, desktop),
        (CSIDL_PROGRAMS, start_menu),
    ] {
        let Some(dir) = get_special_folder_path(csidl) else {
            continue;
        };
        let lnk = dir.join("Laptop Setup.lnk");
        if enabled {
            create_shell_shortcut(&lnk, exe_path, install_dir, "Laptop Setup").map_err(|e| {
                crate::tr!(
                    "Không thể tạo shortcut ({}): {}",
                    "Could not create shortcut ({}): {}",
                    lnk.display(),
                    e
                )
            })?;
        } else {
            let _ = fs::remove_file(&lnk);
        }
    }
    Ok(())
}

fn remove_shortcuts() {
    for csidl in [CSIDL_DESKTOPDIRECTORY, CSIDL_PROGRAMS] {
        if let Some(dir) = get_special_folder_path(csidl) {
            let _ = fs::remove_file(dir.join("Laptop Setup.lnk"));
        }
    }
}

fn cleanup_legacy_localappdata_copy(chosen_dir: &Path) {
    let Some(local_appdata) = std::env::var_os("LOCALAPPDATA") else {
        return;
    };
    let legacy_dir = PathBuf::from(local_appdata).join(LEGACY_LOCAL_SUBPATH);
    if !legacy_dir.is_dir() || paths_equal(&legacy_dir, chosen_dir) {
        return;
    }
    let _ = fs::remove_file(legacy_dir.join("Laptop Setup.exe"));
    let _ = fs::remove_file(legacy_dir.join("Laptop Setup.exe.old"));
    let _ = fs::remove_dir(&legacy_dir);
}

pub fn run_wizard_install_async(opts: WizardInstallOptions, bus: EventBus) {
    let sanitized = match sanitize_custom_dir(&opts.install_dir) {
        Ok(Some(d)) => d,
        Ok(None) => {
            bus.push(WorkerEvent::WizardFinished(Err(crate::tr!(
                "Vui lòng chọn thư mục cài đặt hợp lệ.",
                "Please choose a valid destination folder."
            ))));
            return;
        }
        Err(err) => {
            bus.push(WorkerEvent::WizardFinished(Err(err)));
            return;
        }
    };
    let target_dir_str = normalize_selected_install_dir(&sanitized, "Laptop Setup");

    std::thread::spawn(move || {
        bus.push(WorkerEvent::WizardProgress {
            step: crate::tr!(
                "Đang đóng tiến trình cũ & chuẩn bị thư mục...",
                "Closing running instance & preparing folder..."
            ),
            percent: 15,
        });

        let prev_dir = registered_install_dir();
        let target_dir = PathBuf::from(&target_dir_str);
        crate::tray::request_existing_exit();
        cleanup_legacy_localappdata_copy(&target_dir);
        if let Some(ref old_dir) = prev_dir {
            if !paths_equal(old_dir, &target_dir) {
                let _ = fs::remove_file(old_dir.join("Laptop Setup.exe"));
                let _ = fs::remove_file(old_dir.join("Laptop Setup.exe.old"));
                let _ = fs::remove_dir(old_dir);
            }
        }

        if let Err(e) = fs::create_dir_all(&target_dir) {
            bus.push(WorkerEvent::WizardFinished(Err(crate::tr!(
                "Không thể tạo thư mục {}: {}",
                "Could not create folder {}: {}",
                target_dir.display(),
                e
            ))));
            return;
        }

        bus.push(WorkerEvent::WizardProgress {
            step: crate::tr!(
                "Đang cài đặt Laptop Setup.exe...",
                "Installing Laptop Setup.exe..."
            ),
            percent: 45,
        });

        let target_exe = target_dir.join("Laptop Setup.exe");
        let cur_exe = match std::env::current_exe() {
            Ok(p) => p,
            Err(e) => {
                bus.push(WorkerEvent::WizardFinished(Err(crate::tr!(
                    "Không đọc được file thực thi hiện tại: {}",
                    "Could not read current executable: {}",
                    e
                ))));
                return;
            }
        };

        if !paths_equal(&cur_exe, &target_exe) {
            let mut copy_err = None;
            for attempt in 0..6 {
                match fs::copy(&cur_exe, &target_exe) {
                    Ok(_) => {
                        copy_err = None;
                        break;
                    }
                    Err(e) if attempt + 1 < 6 => {
                        copy_err = Some(e);
                        std::thread::sleep(std::time::Duration::from_millis(150));
                    }
                    Err(e) => {
                        copy_err = Some(e);
                    }
                }
            }
            if let Some(e) = copy_err {
                bus.push(WorkerEvent::WizardFinished(Err(crate::tr!(
                    "Không thể chép file vào {} (hãy đóng bản đang chạy nếu có): {}",
                    "Could not copy executable to {} (close any running instance first): {}",
                    target_exe.display(),
                    e
                ))));
                return;
            }
        }

        if let Err(err) = write_uninstall_entry(&target_dir, &target_exe) {
            bus.push(WorkerEvent::WizardFinished(Err(err)));
            return;
        }

        bus.push(WorkerEvent::WizardProgress {
            step: crate::tr!(
                "Đang thiết lập lối tắt Desktop & Start Menu...",
                "Configuring Desktop & Start Menu shortcuts..."
            ),
            percent: 75,
        });

        if let Err(err) = apply_shortcuts(
            &target_exe,
            &target_dir,
            opts.desktop_shortcut,
            opts.start_menu_shortcut,
        ) {
            bus.push(WorkerEvent::WizardFinished(Err(err)));
            return;
        }

        let _ = crate::tray::set_auto_start_enabled(opts.auto_start);

        let mut prefs = crate::i18n::load_prefs();
        if let Some(parent) = target_dir.parent() {
            let p_str = parent.to_string_lossy().trim().to_string();
            if !p_str.is_empty() {
                prefs.launch_dir = Some(p_str);
            }
        }
        prefs.base_dir = None;
        prefs.lang = None;
        crate::i18n::save_prefs(&prefs);

        bus.push(WorkerEvent::WizardProgress {
            step: crate::tr!(
                "Hoàn tất! Đang khởi chạy Laptop Setup...",
                "Complete! Launching Laptop Setup..."
            ),
            percent: 100,
        });

        if let Err(e) = Command::new(&target_exe).arg("--restarted").spawn() {
            bus.push(WorkerEvent::WizardFinished(Err(crate::tr!(
                "Đã cài xong nhưng không khởi chạy được ứng dụng: {}",
                "Installed, but could not launch the application: {}",
                e
            ))));
            return;
        }

        std::thread::sleep(std::time::Duration::from_millis(180));
        bus.push(WorkerEvent::WizardFinished(Ok(())));
    });
}

pub fn run_wizard_uninstall_async(bus: EventBus) {
    std::thread::spawn(move || {
        bus.push(WorkerEvent::WizardProgress {
            step: crate::tr!(
                "Đang đóng Laptop Setup đang chạy...",
                "Closing running Laptop Setup..."
            ),
            percent: 25,
        });
        crate::tray::request_existing_exit();

        bus.push(WorkerEvent::WizardProgress {
            step: crate::tr!(
                "Đang xóa shortcut & mục khởi động...",
                "Removing shortcuts & startup entry..."
            ),
            percent: 60,
        });
        remove_shortcuts();
        let _ = crate::tray::set_auto_start_enabled(false);

        bus.push(WorkerEvent::WizardProgress {
            step: crate::tr!(
                "Đang gỡ bỏ tệp ứng dụng...",
                "Removing application files..."
            ),
            percent: 90,
        });

        if let Some(dir) = registered_install_dir() {
            let exe = dir.join("Laptop Setup.exe");
            if exe.is_file() {
                let mut remove_err = None;
                for attempt in 0..6 {
                    match fs::remove_file(&exe) {
                        Ok(()) => {
                            remove_err = None;
                            break;
                        }
                        Err(e) if attempt + 1 < 6 => {
                            remove_err = Some(e);
                            std::thread::sleep(std::time::Duration::from_millis(150));
                        }
                        Err(e) => {
                            remove_err = Some(e);
                        }
                    }
                }
                if exe.is_file() {
                    let msg = remove_err
                        .map(|e| e.to_string())
                        .unwrap_or_else(|| "File is still in use".to_string());
                    bus.push(WorkerEvent::WizardUninstalled(Err(crate::tr!(
                        "Không thể xóa Laptop Setup.exe (tệp đang được sử dụng): {}",
                        "Could not remove Laptop Setup.exe (file is still in use): {}",
                        msg
                    ))));
                    return;
                }
            }
            let _ = fs::remove_file(dir.join("Laptop Setup.exe.old"));
            let _ = fs::remove_dir(&dir);
        }

        cleanup_legacy_localappdata_copy(Path::new(""));
        let subkey_w = to_wide(UNINSTALL_SUBKEY);
        unsafe {
            RegDeleteKeyW(HKEY_CURRENT_USER, subkey_w.as_ptr());
        }

        bus.push(WorkerEvent::WizardProgress {
            step: crate::tr!("Đã gỡ cài đặt.", "Uninstalled."),
            percent: 100,
        });
        bus.push(WorkerEvent::WizardUninstalled(Ok(())));
    });
}

pub fn run_uninstall_interactive() {
    let title = to_wide("Laptop Setup");
    let body = to_wide(&crate::tr!(
        "Gỡ cài đặt Laptop Setup khỏi máy tính (xóa shortcut Desktop, Start Menu và Laptop Setup.exe)?",
        "Uninstall Laptop Setup from this PC (removes Desktop & Start Menu shortcuts and Laptop Setup.exe)?"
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

    let install_dir = registered_install_dir().or_else(|| {
        std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.to_path_buf()))
    });

    crate::tray::request_existing_exit();
    std::thread::sleep(std::time::Duration::from_millis(250));

    remove_shortcuts();
    let _ = crate::tray::set_auto_start_enabled(false);

    let subkey_w = to_wide(UNINSTALL_SUBKEY);
    unsafe {
        RegDeleteKeyW(HKEY_CURRENT_USER, subkey_w.as_ptr());
    }

    if let Some(dir) = install_dir {
        let dir_s = dir.to_string_lossy();
        let cmd_str = format!(
            "ping 127.0.0.1 -n 2 >nul & del /F /Q \"{0}\\Laptop Setup.exe\" \"{0}\\Laptop Setup.exe.old\" 2>nul & rmdir \"{0}\" 2>nul",
            dir_s
        );
        let _ = Command::new("cmd.exe")
            .args(["/C", &cmd_str])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    }
}

#[cfg(test)]
mod tests {
    use super::DEFAULT_WIZARD_INSTALL_DIR;
    use crate::detector::normalize_selected_install_dir;

    #[test]
    fn test_wizard_install_dir_normalization() {
        assert_eq!(DEFAULT_WIZARD_INSTALL_DIR, r"C:\Installers\Laptop Setup");
        assert_eq!(
            normalize_selected_install_dir(r"C:\Installers", "Laptop Setup"),
            r"C:\Installers\Laptop Setup"
        );
        assert_eq!(
            normalize_selected_install_dir(r"D:\Apps\Laptop Setup", "Laptop Setup"),
            r"D:\Apps\Laptop Setup"
        );
    }
}
