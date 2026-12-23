#![cfg_attr(not(test), windows_subsystem = "windows")]

mod catalog;
mod detector;
mod i18n;
mod installer;
mod self_install;
mod terminal_setup;
mod tray;
mod ui;
mod updater;
mod win32;

use catalog::APPS;
use detector::{detect_app_with_ctx, DetectionStatus, ScanContext};
use serde::Serialize;

#[derive(Serialize)]
struct CliAppReport<'a> {
    id: &'a str,
    name: &'a str,
    installed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    install_dir: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    exe_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    method: Option<String>,
}

fn run_cli_check() {
    win32::attach_parent_console_if_needed();
    let ctx = ScanContext::capture();
    let reports: Vec<CliAppReport<'_>> = APPS
        .iter()
        .map(|app| match detect_app_with_ctx(app, Some(app.default_custom_dir), &ctx) {
            DetectionStatus::Installed {
                version,
                install_dir,
                exe_path,
                method,
            } => CliAppReport {
                id: app.id,
                name: app.name,
                installed: true,
                version: Some(version),
                install_dir: Some(install_dir),
                exe_path: Some(exe_path),
                method: Some(method),
            },
            _ => CliAppReport {
                id: app.id,
                name: app.name,
                installed: false,
                version: None,
                install_dir: None,
                exe_path: None,
                method: None,
            },
        })
        .collect();
    println!(
        "{}",
        serde_json::to_string(&reports).unwrap_or_else(|_| "[]".to_string())
    );
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if let Some(pos) = args.iter().position(|a| a == "--apply-update") {
        let code = match args.get(pos + 1) {
            Some(target) => updater::run_elevated_apply_update(std::path::Path::new(target)),
            None => 2,
        };
        std::process::exit(code);
    }

    if args.get(1).map(String::as_str) == Some("--remove-desktop-shortcuts") {
        let code = installer::run_elevated_remove_desktop_shortcuts(&args[2..]);
        std::process::exit(code);
    }

    if args.get(1).map(String::as_str) == Some("--repair-winrar-icons") {
        let code = match args.get(2) {
            Some(exe) => installer::run_elevated_repair_winrar_icons(std::path::Path::new(exe)),
            None => 2,
        };
        std::process::exit(code);
    }

    updater::cleanup_old_binary_async();

    if std::env::args().any(|a| a == "--check") {
        run_cli_check();
        return;
    }

    if std::env::args().any(|a| a == "--uninstall") {
        let prefs = i18n::load_prefs();
        i18n::set_english(i18n::resolve_lang(&prefs) == "en");
        self_install::run_uninstall_interactive();
        return;
    }

    let portable = std::env::args().any(|a| a == "--portable");
    let start_in_tray = std::env::args().any(|a| a == "--tray");
    let is_restarted = std::env::args().any(|a| a == "--restarted");
    let run_installed =
        portable || start_in_tray || is_restarted || self_install::is_running_from_installed();

    if !run_installed {
        ui::run_gui(false, true);
        return;
    }

    let _single_instance = match tray::acquire_single_instance(is_restarted) {
        Some(guard) => guard,
        None => return,
    };

    self_install::refresh_installed_version_if_applicable();
    ui::run_gui(start_in_tray, false);
}
