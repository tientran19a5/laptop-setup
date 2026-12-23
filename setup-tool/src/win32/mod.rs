#![allow(dead_code)]
#![allow(non_snake_case)]
#![allow(non_camel_case_types)]
#![allow(clippy::upper_case_acronyms)]

mod ffi;
mod registry;
mod shell;
mod version;

pub use ffi::{
    attach_parent_console_if_needed, expand_env_vars, to_wide, BOOL,
    CSIDL_COMMON_DESKTOPDIRECTORY, CSIDL_DESKTOPDIRECTORY, CSIDL_PROGRAMS, DWORD, HKEY,
    HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, HWND, IDOK, KEY_SET_VALUE, LPARAM, MB_ICONINFORMATION,
    MB_OKCANCEL, REG_SZ, UINT,
};
pub use registry::{
    apply_winrar_default_icon_repairs, broadcast_font_change, clean_stale_steam_hkcu_path,
    enumerate_uninstall_entries, find_stale_winrar_default_icons, is_webview2_installed,
    reg_read_string, reg_read_uninstall_entry, register_user_font, UninstallEntry,
};
pub use shell::{
    ask_install_webview2, browse_for_folder, copy_to_clipboard, create_shell_shortcut,
    get_special_folder_path, launch_executable_with_args, open_folder_in_explorer,
    run_elevated_and_wait, run_elevated_and_wait_visible, ElevatedRunError,
};
pub use version::{enumerate_appx_packages, read_exe_file_version, AppxPackageEntry};

#[cfg(test)]
mod tests {
    use super::*;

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

}