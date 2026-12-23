use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone)]
pub(super) enum UserEvent {
    WorkerWake,
    IpcMessage(String),
    OverlayIpcMessage(String),
    Tray(crate::tray::TrayAction),
}

#[derive(Debug, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub(super) enum OverlayIpcCommand {
    Ready,
    LaunchApp {
        app_id: String,
    },
    StartDrag,
    SetCollapsed {
        collapsed: bool,
    },
    Resize {
        width: f64,
        height: f64,
    },
    OpenMainApp {
        #[serde(default)]
        focus_app_id: Option<String>,
    },
    HideOverlay,
}

#[derive(Debug, Serialize)]
pub(super) struct OverlayAppItem<'a> {
    pub(super) app_id: &'a str,
    pub(super) name: &'a str,
    pub(super) icon_svg: &'a str,
    pub(super) installed: bool,
    pub(super) pinned: bool,
}

#[derive(Debug, Serialize)]
pub(super) struct OverlayPayload<'a> {
    pub(super) lang: &'a str,
    pub(super) theme: &'a str,
    pub(super) collapsed: bool,
    pub(super) using_fallback: bool,
    pub(super) max_grid_height: u32,
    pub(super) apps: Vec<OverlayAppItem<'a>>,
}

#[derive(Debug, Deserialize)]
pub(super) struct BatchInstallTarget {
    pub(super) app_id: String,
    pub(super) custom_dir: String,
    #[serde(default)]
    pub(super) node_version: Option<String>,
    #[serde(default)]
    pub(super) user_edited: bool,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub(super) enum IpcCommand {
    Ready,
    RefreshAll {
        custom_dirs: HashMap<String, String>,
    },
    BrowseDir {
        app_id: String,
    },
    ResetDir {
        app_id: String,
    },
    BrowseRootDir,
    Install {
        app_id: String,
        custom_dir: String,
        #[serde(default)]
        node_version: Option<String>,
        #[serde(default)]
        user_edited: bool,
        #[serde(default)]
        git_user_name: Option<String>,
        #[serde(default)]
        git_user_email: Option<String>,
        #[serde(default)]
        terminal_starting_dir: Option<String>,
        #[serde(default)]
        terminal_font_size: Option<String>,
        #[serde(default)]
        terminal_line_height: Option<String>,
    },
    InstallBatch {
        targets: Vec<BatchInstallTarget>,
        #[serde(default)]
        git_user_name: Option<String>,
        #[serde(default)]
        git_user_email: Option<String>,
        #[serde(default)]
        terminal_starting_dir: Option<String>,
        #[serde(default)]
        terminal_font_size: Option<String>,
        #[serde(default)]
        terminal_line_height: Option<String>,
    },
    Uninstall {
        app_id: String,
    },
    UninstallBatch {
        app_ids: Vec<String>,
    },
    CancelQueued {
        app_id: String,
    },
    CancelAllQueued,
    SaveGitConfig {
        user_name: String,
        user_email: String,
    },
    SetGitDraft {
        user_name: String,
        user_email: String,
    },
    SetTerminalDraft {
        starting_dir: String,
        #[serde(default)]
        font_size: Option<String>,
        #[serde(default)]
        line_height: Option<String>,
    },
    BrowseTerminalDir,
    ApplyTerminalSetup {
        starting_dir: String,
        #[serde(default)]
        font_size: Option<String>,
        #[serde(default)]
        line_height: Option<String>,
    },
    OpenDir {
        app_id: String,
    },
    LaunchApp {
        app_id: String,
    },
    TogglePin {
        app_id: String,
    },
    SelfUpdate,
    WizardBrowse {
        current_dir: String,
    },
    WizardInstall {
        install_dir: String,
        desktop_shortcut: bool,
        start_menu_shortcut: bool,
        auto_start: bool,
    },
    WizardCancel,
    WizardOpenExisting,
    WizardUninstall,
    InstallWinget,
    SetPrefs {
        lang: Option<String>,
        theme: Option<String>,
        #[serde(default)]
        minimize_to_tray: Option<bool>,
        #[serde(default)]
        auto_start: Option<bool>,
        #[serde(default)]
        overlay_enabled: Option<bool>,
        #[serde(default)]
        create_desktop_shortcuts: Option<bool>,
    },
    CopyLogs,
}

#[derive(Debug, Serialize)]
pub(super) struct AppCardPayload<'a> {
    pub(super) app_id: &'a str,
    pub(super) name: &'a str,
    pub(super) icon_svg: &'a str,
    pub(super) category: &'a str,
    pub(super) category_en: &'a str,
    pub(super) winget_id: &'a str,
    pub(super) description: &'a str,
    pub(super) description_en: &'a str,
    pub(super) folder_leaf_name: &'a str,
    pub(super) default_dir: &'a str,
    pub(super) custom_dir: &'a str,
    pub(super) is_msix: bool,
    pub(super) custom_dir_supported: bool,
    pub(super) pinned: bool,
    pub(super) status_kind: &'a str,
    pub(super) version: Option<&'a str>,
    pub(super) available_version: Option<&'a str>,
    pub(super) install_dir: Option<&'a str>,
    pub(super) method: Option<&'a str>,
    pub(super) step_text: Option<&'a str>,
    pub(super) percent: Option<u8>,
    pub(super) error_text: Option<&'a str>,
}

#[derive(Debug, Serialize)]
pub(super) struct DashboardPayload<'a> {
    pub(super) lang: &'a str,
    pub(super) theme: &'a str,
    pub(super) app_version: &'a str,
    pub(super) update_available: bool,
    pub(super) update_remote_version: Option<&'a str>,
    pub(super) update_in_progress: bool,
    pub(super) update_error: Option<&'a str>,
    pub(super) winget_checked: bool,
    pub(super) winget_version: Option<&'a str>,
    pub(super) base_dir: &'a str,
    pub(super) git_user_name: Option<&'a str>,
    pub(super) git_user_email: Option<&'a str>,
    pub(super) git_draft_name: &'a str,
    pub(super) git_draft_email: &'a str,
    pub(super) git_config_saving: bool,
    pub(super) git_config_error: Option<&'a str>,
    pub(super) git_config_saved_seq: u64,
    pub(super) terminal_font_ok: bool,
    pub(super) terminal_starship_ok: bool,
    pub(super) terminal_wt_ok: bool,
    pub(super) terminal_dev_dir_ok: bool,
    pub(super) terminal_starting_dir: &'a str,
    pub(super) terminal_draft_dir: &'a str,
    pub(super) terminal_font_size: u16,
    pub(super) terminal_line_height: &'a str,
    pub(super) terminal_draft_font_size: &'a str,
    pub(super) terminal_draft_line_height: &'a str,
    pub(super) terminal_saving: bool,
    pub(super) terminal_error: Option<&'a str>,
    pub(super) terminal_saved_seq: u64,
    pub(super) pinned_apps: Vec<&'a str>,
    pub(super) minimize_to_tray: bool,
    pub(super) auto_start: bool,
    pub(super) overlay_enabled: bool,
    pub(super) create_desktop_shortcuts: bool,
    pub(super) setup_mode: bool,
    pub(super) wizard_dir: &'a str,
    pub(super) wizard_installing: bool,
    pub(super) wizard_step: Option<&'a str>,
    pub(super) wizard_percent: u8,
    pub(super) wizard_error: Option<&'a str>,
    pub(super) wizard_installed: bool,
    pub(super) wizard_installed_dir: Option<&'a str>,
    pub(super) wizard_installed_version: Option<&'a str>,
    pub(super) wizard_uninstalled_notice: bool,
    pub(super) apps: Vec<AppCardPayload<'a>>,
    pub(super) logs: Vec<&'a str>,
    pub(super) log_seq: u64,
}