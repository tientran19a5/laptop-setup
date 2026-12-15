#![cfg_attr(not(test), windows_subsystem = "windows")]

mod catalog;
mod detector;
mod i18n;
mod installer;
mod ui;
mod updater;
mod win32;

use catalog::APPS;
use detector::{detect_app, DetectionStatus};

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out
}

fn run_cli_check() {
    let mut items = Vec::new();
    for app in APPS {
        let status = detect_app(app, Some(app.default_custom_dir));
        let item = match status {
            DetectionStatus::Installed {
                version,
                install_dir,
                exe_path,
                method,
            } => format!(
                "{{\"id\":\"{}\",\"name\":\"{}\",\"installed\":true,\"version\":\"{}\",\"install_dir\":\"{}\",\"exe_path\":\"{}\",\"method\":\"{}\"}}",
                json_escape(app.id),
                json_escape(app.name),
                json_escape(&version),
                json_escape(&install_dir),
                json_escape(&exe_path),
                json_escape(&method),
            ),
            _ => format!(
                "{{\"id\":\"{}\",\"name\":\"{}\",\"installed\":false}}",
                json_escape(app.id),
                json_escape(app.name),
            ),
        };
        items.push(item);
    }
    println!("[{}]", items.join(","));
}

fn main() {
    updater::cleanup_old_binary_async();

    if std::env::args().any(|a| a == "--check") {
        run_cli_check();
        return;
    }

    ui::run_gui();
}
