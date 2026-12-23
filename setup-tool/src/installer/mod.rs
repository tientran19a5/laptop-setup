mod desktop_shortcuts;
mod download;
mod events;
mod fnm;
mod git;
mod install;
mod uninstall;
mod upgrades;

pub use desktop_shortcuts::run_elevated_remove_desktop_shortcuts;
pub use download::{bootstrap_webview2, ensure_winget_installed_async};
pub use events::{
    is_window_visible, scan_all_async, set_window_visible, start_background_app_watcher,
    trigger_silent_scan_async, EventBus, HintMap, WorkerEvent,
};
pub use git::{
    query_git_identity_async, save_git_identity_async, validate_git_identity, GitIdentity,
};
pub use install::{
    apply_terminal_setup_async, install_app_async, run_elevated_repair_winrar_icons,
    sanitize_custom_dir,
};
pub use uninstall::uninstall_app_async;
pub use upgrades::{check_winget_upgrades_async, is_upgrade_newer};

// Internal re-exports shared across sibling submodules (use super::...).
use download::clean_progress_line;
use events::{command_error, spawn_os_worker, BusyGuard, TempDirGuard};
use install::is_installer_ok_code;