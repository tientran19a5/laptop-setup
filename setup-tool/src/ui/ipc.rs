use super::controller::{build_tray_state, launch_app_by_id, AppController};
use super::protocol::{BatchInstallTarget, IpcCommand};
use super::{theme_background, theme_enum, window_title};
use crate::detector::{normalize_selected_install_dir, DetectionStatus};
use crate::installer::{
    apply_terminal_setup_async, save_git_identity_async, validate_git_identity,
};
use crate::terminal_setup::{
    resolve_pwsh_profile_path, resolve_wt_settings_path, validate_starting_dir,
    validate_terminal_typography,
};
use crate::win32::{browse_for_folder, copy_to_clipboard, open_folder_in_explorer};
use std::collections::HashMap;
use std::path::PathBuf;
use tao::event_loop::ControlFlow;
use tao::platform::windows::WindowExtWindows;
use tao::window::Window;
use wry::WebView;

pub(super) struct IpcContext<'a> {
    pub(super) controller: &'a mut AppController,
    pub(super) prefs: &'a mut crate::i18n::Prefs,
    pub(super) window: &'a Window,
    pub(super) webview: &'a WebView,
    pub(super) tray_handle: &'a Option<crate::tray::TrayHandle>,
    pub(super) temp_cleanup_dir: &'a Option<PathBuf>,
    pub(super) shown: &'a mut bool,
    pub(super) control_flow: &'a mut ControlFlow,
}

pub(super) fn handle_ipc_command(cmd: IpcCommand, ctx: &mut IpcContext<'_>) {
    let controller = &mut *ctx.controller;
    let prefs = &mut *ctx.prefs;
    let window = ctx.window;
    let webview = ctx.webview;
    let tray_handle = ctx.tray_handle;
    let temp_cleanup_dir = ctx.temp_cleanup_dir;
    let shown = &mut *ctx.shown;
    let control_flow = &mut *ctx.control_flow;
                    match cmd {
                        IpcCommand::Ready => {
                            if !*shown {
                                *shown = true;
                                crate::installer::set_window_visible(true);
                                window.set_visible(true);
                                window.set_focus();
                                crate::tray::bring_window_to_front(window.hwnd() as crate::win32::HWND);
                                *control_flow = ControlFlow::Wait;
                            }
                            controller.drain_worker_events();
                            let json = controller.to_json();
                            let _ =
                                webview.evaluate_script(&format!("window.__applyState({});", json));
                        }
                        IpcCommand::RefreshAll { custom_dirs } => {
                            for item in &mut controller.items {
                                if let Some(dir) = custom_dirs.get(item.spec.id) {
                                    item.custom_dir = dir.clone();
                                    item.user_customized_dir = dir != &item.default_dir;
                                }
                            }
                            controller.sync_hints();
                            controller.trigger_scan_all();
                            let json = controller.to_json();
                            let _ =
                                webview.evaluate_script(&format!("window.__applyState({});", json));
                        }
                        IpcCommand::BrowseDir { app_id } => {
                            let target_meta = controller
                                .items
                                .iter()
                                .find(|i| i.spec.id == app_id)
                                .map(|i| (i.spec.name, i.spec.folder_leaf_name));
                            if let Some((app_name, leaf_name)) = target_meta {
                                let prompt = crate::tr!("Chọn thư mục cài đặt {}", "Choose the install folder for {}", app_name);
                                if let Some(picked) = browse_for_folder(window.hwnd() as crate::win32::HWND, &prompt) {
                                    let normalized =
                                        normalize_selected_install_dir(&picked, leaf_name);
                                    if let Some(item) = controller
                                        .items
                                        .iter_mut()
                                        .find(|i| i.spec.id == app_id)
                                    {
                                        item.custom_dir = normalized.clone();
                                        item.user_customized_dir = true;
                                    }
                                    controller.sync_hints();
                                    controller.push_log(crate::tr!(
                                        "ℹ [{}] Đã chọn thư mục đích: {}",
                                        "ℹ [{}] Target folder selected: {}",
                                        app_name, normalized
                                    ));
                                    if let (Ok(id_j), Ok(dir_j)) = (
                                        serde_json::to_string(&app_id),
                                        serde_json::to_string(&normalized),
                                    ) {
                                        let _ = webview.evaluate_script(&format!(
                                            "window.__setCustomDir({}, {});",
                                            id_j, dir_j
                                        ));
                                    }
                                    let json = controller.to_json();
                                    let _ = webview.evaluate_script(&format!(
                                        "window.__applyState({});",
                                        json
                                    ));
                                }
                            }
                        }
                        IpcCommand::ResetDir { app_id } => {
                            if let Some(item) = controller
                                .items
                                .iter_mut()
                                .find(|i| i.spec.id == app_id)
                            {
                                item.custom_dir = item.default_dir.clone();
                                item.user_customized_dir = false;
                                let reset_dir = item.custom_dir.clone();
                                if let (Ok(id_j), Ok(dir_j)) = (
                                    serde_json::to_string(&app_id),
                                    serde_json::to_string(&reset_dir),
                                ) {
                                    let _ = webview.evaluate_script(&format!(
                                        "window.__resetCustomDir({}, {});",
                                        id_j, dir_j
                                    ));
                                }
                            }
                            controller.sync_hints();
                            let json = controller.to_json();
                            let _ =
                                webview.evaluate_script(&format!("window.__applyState({});", json));
                        }
                        IpcCommand::BrowseRootDir => {
                            if let Some(picked) = browse_for_folder(
                                window.hwnd() as crate::win32::HWND,
                                &crate::tr!(
                                "Chọn thư mục gốc chung cho tất cả ứng dụng (ví dụ C:\\Installers)",
                                "Choose a common base folder for all apps (for example C:\\Installers)"
                            ),
                            ) {
                                let base = picked.trim().trim_end_matches(['\\', '/']).to_string();
                                if !base.is_empty() {
                                    controller.base_dir = base.clone();
                                    prefs.base_dir = Some(base.clone());
                                    crate::i18n::save_prefs(prefs);

                                    let mut updates: HashMap<String, String> = HashMap::new();
                                    for item in &mut controller.items {
                                        let full = format!(
                                            r"{}\{}",
                                            base, item.spec.folder_leaf_name
                                        );
                                        item.default_dir = full.clone();
                                        if !item.status.is_busy() {
                                            item.custom_dir = full.clone();
                                            item.user_customized_dir = false;
                                            updates.insert(item.spec.id.to_string(), full);
                                        }
                                    }
                                    controller.sync_hints();
                                    controller.push_log(crate::tr!(
                                        "ℹ Đã đặt thư mục gốc chung: {}\\<Tên ứng dụng>",
                                        "ℹ Base folder set to: {}\\<App name>",
                                        base
                                    ));
                                    if let Ok(map_json) = serde_json::to_string(&updates) {
                                        let _ = webview.evaluate_script(&format!(
                                            "window.__applyBulkDirs({});",
                                            map_json
                                        ));
                                    }
                                    let json = controller.to_json();
                                    let _ = webview.evaluate_script(&format!(
                                        "window.__applyState({});",
                                        json
                                    ));
                                }
                            }
                        }
                        IpcCommand::Install {
                            app_id,
                            custom_dir,
                            node_version,
                            user_edited,
                            git_user_name,
                            git_user_email,
                            terminal_starting_dir,
                            terminal_font_size,
                            terminal_line_height,
                        } => {
                            if matches!(app_id.as_str(), "terminal" | "powershell" | "starship")
                                && (terminal_starting_dir.is_some()
                                    || terminal_font_size.is_some()
                                    || terminal_line_height.is_some())
                            {
                                let cur_dir = terminal_starting_dir
                                    .unwrap_or_else(|| controller.terminal_draft_dir.clone());
                                controller.update_terminal_draft_and_prefs(
                                    prefs,
                                    &cur_dir,
                                    terminal_font_size.as_deref(),
                                    terminal_line_height.as_deref(),
                                );
                            }
                            let mut allow_install = true;
                            if app_id == "git" {
                                if git_user_name.is_some() || git_user_email.is_some() {
                                    controller.update_git_draft_and_prefs(
                                        prefs,
                                        git_user_name.as_deref().unwrap_or(""),
                                        git_user_email.as_deref().unwrap_or(""),
                                    );
                                }
                                match validate_git_identity(
                                    &controller.git_draft_name,
                                    &controller.git_draft_email,
                                    false,
                                ) {
                                    Ok(_) => controller.git_config_error = None,
                                    Err(err) => {
                                        controller.git_config_error = Some(err.clone());
                                        controller.push_log(format!("✖ [Git] {}", err));
                                        allow_install = false;
                                    }
                                }
                            }
                            if allow_install {
                                controller.enqueue_install(
                                    &app_id,
                                    custom_dir,
                                    node_version,
                                    user_edited,
                                );
                            }
                            let json = controller.to_json();
                            let _ =
                                webview.evaluate_script(&format!("window.__applyState({});", json));
                        }
                        IpcCommand::InstallBatch {
                            targets,
                            git_user_name,
                            git_user_email,
                            terminal_starting_dir,
                            terminal_font_size,
                            terminal_line_height,
                        } => {
                            if terminal_starting_dir.is_some()
                                || terminal_font_size.is_some()
                                || terminal_line_height.is_some()
                            {
                                let cur_dir = terminal_starting_dir
                                    .unwrap_or_else(|| controller.terminal_draft_dir.clone());
                                controller.update_terminal_draft_and_prefs(
                                    prefs,
                                    &cur_dir,
                                    terminal_font_size.as_deref(),
                                    terminal_line_height.as_deref(),
                                );
                            }
                            let has_git = targets.iter().any(|t| t.app_id == "git");
                            let mut git_valid = true;
                            if has_git {
                                if git_user_name.is_some() || git_user_email.is_some() {
                                    controller.update_git_draft_and_prefs(
                                        prefs,
                                        git_user_name.as_deref().unwrap_or(""),
                                        git_user_email.as_deref().unwrap_or(""),
                                    );
                                }
                                match validate_git_identity(
                                    &controller.git_draft_name,
                                    &controller.git_draft_email,
                                    false,
                                ) {
                                    Ok(_) => controller.git_config_error = None,
                                    Err(err) => {
                                        controller.git_config_error = Some(err.clone());
                                        controller.push_log(format!("✖ [Git] {}", err));
                                        git_valid = false;
                                    }
                                }
                            }
                            let valid_targets: Vec<BatchInstallTarget> = targets
                                .into_iter()
                                .filter(|t| git_valid || t.app_id != "git")
                                .collect();
                            let count = valid_targets.len();
                            if count > 0 {
                                controller.push_log(crate::tr!(
                                    "▶ Đã thêm {} ứng dụng vào hàng đợi cài đặt tuần tự...",
                                    "▶ Added {} apps to the sequential install queue...",
                                    count
                                ));
                                for t in valid_targets {
                                    controller.enqueue_install(
                                        &t.app_id,
                                        t.custom_dir,
                                        t.node_version,
                                        t.user_edited,
                                    );
                                }
                            }
                            if count > 0 || !git_valid {
                                let json = controller.to_json();
                                let _ = webview
                                    .evaluate_script(&format!("window.__applyState({});", json));
                            }
                        }
                        IpcCommand::Uninstall { app_id } => {
                            if controller.enqueue_uninstall(&app_id) {
                                let json = controller.to_json();
                                let _ = webview
                                    .evaluate_script(&format!("window.__applyState({});", json));
                            }
                        }
                        IpcCommand::UninstallBatch { app_ids } => {
                            let eligible_count = app_ids
                                .iter()
                                .filter(|id| {
                                    controller.items.iter().any(|i| {
                                        i.spec.id == id.as_str()
                                            && !i.status.is_busy()
                                            && i.status.is_installed()
                                    })
                                })
                                .count();
                            if eligible_count > 0 {
                                controller.push_log(crate::tr!(
                                    "▶ Đã thêm {} ứng dụng vào hàng đợi gỡ cài đặt tuần tự...",
                                    "▶ Added {} apps to the sequential uninstall queue...",
                                    eligible_count
                                ));
                                for app_id in app_ids {
                                    controller.enqueue_uninstall(&app_id);
                                }
                                let json = controller.to_json();
                                let _ = webview
                                    .evaluate_script(&format!("window.__applyState({});", json));
                            }
                        }
                        IpcCommand::CancelQueued { app_id } => {
                            if controller.cancel_queued(&app_id) {
                                let json = controller.to_json();
                                let _ = webview
                                    .evaluate_script(&format!("window.__applyState({});", json));
                            }
                        }
                        IpcCommand::CancelAllQueued => {
                            if controller.cancel_all_queued() > 0 {
                                let json = controller.to_json();
                                let _ = webview
                                    .evaluate_script(&format!("window.__applyState({});", json));
                            }
                        }
                        IpcCommand::SetGitDraft {
                            user_name,
                            user_email,
                        } => {
                            controller.update_git_draft_and_prefs(
                                prefs,
                                &user_name,
                                &user_email,
                            );
                            if validate_git_identity(
                                &controller.git_draft_name,
                                &controller.git_draft_email,
                                false,
                            )
                            .is_ok()
                            {
                                controller.git_config_error = None;
                            }
                            let json = controller.to_json();
                            let _ =
                                webview.evaluate_script(&format!("window.__applyState({});", json));
                        }
                        IpcCommand::SaveGitConfig {
                            user_name,
                            user_email,
                        } => {
                            controller.update_git_draft_and_prefs(
                                prefs,
                                &user_name,
                                &user_email,
                            );
                            match validate_git_identity(
                                &controller.git_draft_name,
                                &controller.git_draft_email,
                                true,
                            ) {
                                Err(err) => {
                                    controller.git_config_error = Some(err.clone());
                                    controller.push_log(format!("✖ [Git] {}", err));
                                }
                                Ok((name_opt, email_opt)) => {
                                    if !controller.git_config_saving {
                                        let git_exe = controller
                                            .items
                                            .iter()
                                            .find(|i| i.spec.id == "git")
                                            .and_then(|i| match &i.status {
                                                DetectionStatus::Installed { exe_path, .. } => {
                                                    Some(PathBuf::from(exe_path))
                                                }
                                                _ => None,
                                            });
                                        if let Some(exe) = git_exe {
                                            controller.git_config_saving = true;
                                            controller.git_config_error = None;
                                            save_git_identity_async(
                                                exe,
                                                name_opt,
                                                email_opt,
                                                controller.bus.clone(),
                                            );
                                        } else {
                                            let err = crate::tr!(
                                                "Git chưa được cài đặt trên máy.",
                                                "Git is not installed on this PC."
                                            );
                                            controller.git_config_error = Some(err);
                                        }
                                    }
                                }
                            }
                            let json = controller.to_json();
                            let _ =
                                webview.evaluate_script(&format!("window.__applyState({});", json));
                        }
                        IpcCommand::SetTerminalDraft {
                            starting_dir,
                            font_size,
                            line_height,
                        } => {
                            controller.update_terminal_draft_and_prefs(
                                prefs,
                                &starting_dir,
                                font_size.as_deref(),
                                line_height.as_deref(),
                            );
                            if validate_starting_dir(&controller.terminal_draft_dir).is_ok()
                                && validate_terminal_typography(
                                    &controller.terminal_draft_font_size,
                                    &controller.terminal_draft_line_height,
                                )
                                .is_ok()
                            {
                                controller.terminal_error = None;
                            }
                            let json = controller.to_json();
                            let _ =
                                webview.evaluate_script(&format!("window.__applyState({});", json));
                        }
                        IpcCommand::BrowseTerminalDir => {
                            let prompt = crate::tr!(
                                "Chọn thư mục mặc định khi mở Terminal (ví dụ C:\\Users\\...\\dev)",
                                "Choose the default starting folder for Terminal (e.g. C:\\Users\\...\\dev)"
                            );
                            if let Some(picked) =
                                browse_for_folder(window.hwnd() as crate::win32::HWND, &prompt)
                            {
                                let chosen = match validate_starting_dir(&picked) {
                                    Ok((disp, _, _)) => disp,
                                    Err(_) => picked.trim().to_string(),
                                };
                                controller.update_terminal_draft_and_prefs(
                                    prefs, &chosen, None, None,
                                );
                                controller.terminal_error = None;
                                if let Ok(dir_j) = serde_json::to_string(&chosen) {
                                    let _ = webview.evaluate_script(&format!(
                                        "window.__setTerminalDir({});",
                                        dir_j
                                    ));
                                }
                                let json = controller.to_json();
                                let _ = webview
                                    .evaluate_script(&format!("window.__applyState({});", json));
                            }
                        }
                        IpcCommand::ApplyTerminalSetup {
                            starting_dir,
                            font_size,
                            line_height,
                        } => {
                            controller.update_terminal_draft_and_prefs(
                                prefs,
                                &starting_dir,
                                font_size.as_deref(),
                                line_height.as_deref(),
                            );
                            let dir_res = validate_starting_dir(&controller.terminal_draft_dir);
                            let typo_res = validate_terminal_typography(
                                &controller.terminal_draft_font_size,
                                &controller.terminal_draft_line_height,
                            );
                            match (dir_res, typo_res) {
                                (Err(err), _) | (_, Err(err)) => {
                                    controller.terminal_error = Some(err.clone());
                                    controller.push_log(format!("✖ [Terminal] {}", err));
                                }
                                (Ok((disp, _, _)), Ok((sz, lh))) => {
                                    if !controller.terminal_saving {
                                        controller.terminal_saving = true;
                                        controller.terminal_error = None;
                                        apply_terminal_setup_async(
                                            disp,
                                            sz.to_string(),
                                            lh,
                                            controller.bus.clone(),
                                        );
                                    }
                                }
                            }
                            let json = controller.to_json();
                            let _ =
                                webview.evaluate_script(&format!("window.__applyState({});", json));
                        }
                        IpcCommand::OpenDir { app_id } => {
                            if let Some(item) =
                                controller.items.iter().find(|i| i.spec.id == app_id)
                            {
                                if let DetectionStatus::Installed { install_dir, .. } =
                                    &item.status
                                {
                                    let is_windows_apps = install_dir
                                        .to_ascii_lowercase()
                                        .contains(r"\windowsapps\");
                                    if is_windows_apps && app_id == "terminal" {
                                        let wt_dir = resolve_wt_settings_path()
                                            .parent()
                                            .map(|p| p.to_path_buf());
                                        if let Some(d) = wt_dir.filter(|d| d.is_dir()) {
                                            open_folder_in_explorer(&d.to_string_lossy());
                                        } else {
                                            open_folder_in_explorer(install_dir);
                                        }
                                    } else if is_windows_apps && app_id == "powershell" {
                                        let ps_dir = resolve_pwsh_profile_path()
                                            .parent()
                                            .map(|p| p.to_path_buf());
                                        if let Some(d) = ps_dir.filter(|d| d.is_dir()) {
                                            open_folder_in_explorer(&d.to_string_lossy());
                                        } else {
                                            open_folder_in_explorer(install_dir);
                                        }
                                    } else {
                                        open_folder_in_explorer(install_dir);
                                    }
                                }
                            }
                        }
                        IpcCommand::LaunchApp { app_id } => {
                            launch_app_by_id(controller, &app_id);
                            let json = controller.to_json();
                            let _ =
                                webview.evaluate_script(&format!("window.__applyState({});", json));
                        }
                        IpcCommand::TogglePin { app_id } => {
                            controller.toggle_pin(&app_id);
                            prefs.pinned_apps = controller.pinned_apps.clone();
                            crate::i18n::save_prefs(prefs);
                            if let Some(ref th) = tray_handle {
                                th.update_state(build_tray_state(controller));
                            }
                            let json = controller.to_json();
                            let _ =
                                webview.evaluate_script(&format!("window.__applyState({});", json));
                        }
                        IpcCommand::SetPrefs {
                            lang,
                            theme,
                            minimize_to_tray,
                            auto_start,
                            overlay_enabled,
                            create_desktop_shortcuts,
                        } => {
                            if let Some(l) = lang.as_deref().and_then(crate::i18n::normalize_lang) {
                                crate::i18n::set_english(l == "en");
                                controller.lang = l.to_string();
                                prefs.lang = Some(l.to_string());
                                window.set_title(&window_title());
                                if let Some(ref th) = tray_handle {
                                    th.update_state(build_tray_state(controller));
                                }
                            }
                            if let Some(t) = theme.as_deref().and_then(crate::i18n::normalize_theme)
                            {
                                controller.theme = t.to_string();
                                prefs.theme = Some(t.to_string());
                                window.set_theme(Some(theme_enum(t)));
                                let _ = webview.set_background_color(theme_background(t));
                            }
                            if let Some(m) = minimize_to_tray {
                                controller.minimize_to_tray = m;
                                prefs.minimize_to_tray = Some(m);
                            }
                            if let Some(a) = auto_start {
                                crate::tray::set_auto_start_enabled(a);
                                controller.auto_start = crate::tray::is_auto_start_enabled();
                            }
                            if let Some(o) = overlay_enabled {
                                controller.overlay_enabled = o;
                                prefs.overlay_enabled = Some(o);
                                if let Some(ref th) = tray_handle {
                                    th.update_state(build_tray_state(controller));
                                }
                            }
                            if let Some(d) = create_desktop_shortcuts {
                                controller.create_desktop_shortcuts = d;
                                prefs.create_desktop_shortcuts = Some(d);
                            }
                            crate::i18n::save_prefs(prefs);
                            let json = controller.to_json();
                            let _ =
                                webview.evaluate_script(&format!("window.__applyState({});", json));
                        }
                        IpcCommand::SelfUpdate => {
                            controller.trigger_self_update();
                            let json = controller.to_json();
                            let _ =
                                webview.evaluate_script(&format!("window.__applyState({});", json));
                        }
                        IpcCommand::WizardBrowse { current_dir } => {
                            let _ = current_dir;
                            let prompt = crate::tr!(
                                "Chọn thư mục cài đặt Laptop Setup",
                                "Choose install folder for Laptop Setup"
                            );
                            if let Some(picked) =
                                browse_for_folder(window.hwnd() as crate::win32::HWND, &prompt)
                            {
                                let normalized =
                                    normalize_selected_install_dir(&picked, "Laptop Setup");
                                controller.wizard_dir = normalized.clone();
                                if let Ok(dir_j) = serde_json::to_string(&normalized) {
                                    let _ = webview.evaluate_script(&format!(
                                        "window.__setWizardDir({});",
                                        dir_j
                                    ));
                                }
                                let json = controller.to_json();
                                let _ = webview
                                    .evaluate_script(&format!("window.__applyState({});", json));
                            }
                        }
                        IpcCommand::WizardInstall {
                            install_dir,
                            desktop_shortcut,
                            start_menu_shortcut,
                            auto_start,
                        } => {
                            if !controller.wizard_installing {
                                controller.wizard_dir = install_dir.clone();
                                controller.wizard_installing = true;
                                controller.wizard_error = None;
                                controller.wizard_uninstalled_notice = false;
                                controller.wizard_percent = 5;
                                crate::self_install::run_wizard_install_async(
                                    crate::self_install::WizardInstallOptions {
                                        install_dir,
                                        desktop_shortcut,
                                        start_menu_shortcut,
                                        auto_start,
                                    },
                                    controller.bus.clone(),
                                );
                                let json = controller.to_json();
                                let _ = webview
                                    .evaluate_script(&format!("window.__applyState({});", json));
                            }
                        }
                        IpcCommand::WizardCancel => {
                            if !controller.wizard_installing {
                                if let Some(ref dir) = temp_cleanup_dir {
                                    let _ = std::fs::remove_dir_all(dir);
                                }
                                *control_flow = ControlFlow::Exit;
                            }
                        }
                        IpcCommand::WizardOpenExisting => {
                            if crate::self_install::launch_existing_installation() {
                                if let Some(ref dir) = temp_cleanup_dir {
                                    let _ = std::fs::remove_dir_all(dir);
                                }
                                *control_flow = ControlFlow::Exit;
                            }
                        }
                        IpcCommand::WizardUninstall => {
                            if !controller.wizard_installing {
                                controller.wizard_installing = true;
                                controller.wizard_error = None;
                                controller.wizard_uninstalled_notice = false;
                                controller.wizard_percent = 10;
                                crate::self_install::run_wizard_uninstall_async(
                                    controller.bus.clone(),
                                );
                                let json = controller.to_json();
                                let _ = webview
                                    .evaluate_script(&format!("window.__applyState({});", json));
                            }
                        }
                        IpcCommand::InstallWinget => {
                            if controller.winget_version.is_none() {
                                crate::installer::ensure_winget_installed_async(
                                    controller.bus.clone(),
                                );
                            }
                        }
                        IpcCommand::CopyLogs => {
                            let all_logs: Vec<&str> =
                                controller.logs.iter().map(|s| s.as_str()).collect();
                            copy_to_clipboard(&all_logs.join("\r\n"));
                        }
                    }
}