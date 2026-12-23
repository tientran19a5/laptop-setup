use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

static ENGLISH: AtomicBool = AtomicBool::new(false);

pub fn is_english() -> bool {
    ENGLISH.load(Ordering::Relaxed)
}

pub fn set_english(value: bool) {
    ENGLISH.store(value, Ordering::Relaxed);
}

/// Formats a message in the active UI language: `tr!("tiếng Việt {}", "English {}", arg)`.
#[macro_export]
macro_rules! tr {
    ($vi:literal, $en:literal $(, $arg:expr)* $(,)?) => {
        if $crate::i18n::is_english() {
            format!($en $(, $arg)*)
        } else {
            format!($vi $(, $arg)*)
        }
    };
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Prefs {
    pub lang: Option<String>,
    pub theme: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_user_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_user_email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal_starting_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal_font_size: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal_line_height: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pinned_apps: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minimize_to_tray: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub create_desktop_shortcuts: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overlay_enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overlay_collapsed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overlay_x: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overlay_y: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overlay_rel_x: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overlay_rel_y: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overlay_work_rect: Option<[i32; 4]>,
}

fn prefs_path() -> Option<PathBuf> {
    std::env::var_os("APPDATA")
        .map(|appdata| PathBuf::from(appdata).join("laptop-setup").join("settings.json"))
}

pub fn load_prefs() -> Prefs {
    let Some(path) = prefs_path() else {
        return Prefs::default();
    };
    std::fs::read_to_string(path)
        .ok()
        .and_then(|txt| serde_json::from_str::<Prefs>(&txt).ok())
        .unwrap_or_default()
}

pub fn save_prefs(prefs: &Prefs) {
    let Some(path) = prefs_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(prefs) {
        let _ = std::fs::write(path, json);
    }
}

pub fn normalize_lang(value: &str) -> Option<&'static str> {
    match value.trim().to_ascii_lowercase().as_str() {
        "en" => Some("en"),
        "vi" => Some("vi"),
        _ => None,
    }
}

pub fn normalize_theme(value: &str) -> Option<&'static str> {
    match value.trim().to_ascii_lowercase().as_str() {
        "light" => Some("light"),
        "dark" => Some("dark"),
        _ => None,
    }
}

/// Saved language if valid, otherwise defaults to English (`en`) unless changed in app Settings.
pub fn resolve_lang(prefs: &Prefs) -> &'static str {
    prefs
        .lang
        .as_deref()
        .and_then(normalize_lang)
        .unwrap_or("en")
}

pub fn resolve_minimize_to_tray(prefs: &Prefs) -> bool {
    prefs.minimize_to_tray.unwrap_or(true)
}

pub fn resolve_create_desktop_shortcuts(prefs: &Prefs) -> bool {
    prefs.create_desktop_shortcuts.unwrap_or(false)
}

pub fn resolve_overlay_enabled(prefs: &Prefs) -> bool {
    prefs.overlay_enabled.unwrap_or(true)
}

pub fn resolve_overlay_collapsed(prefs: &Prefs) -> bool {
    prefs.overlay_collapsed.unwrap_or(false)
}

/// Resolves the effective base install folder:
/// 1. Explicit user-chosen folder in Settings (`prefs.base_dir`)
/// 2. Directory where `laptop-setup.exe` was launched/downloaded (`prefs.launch_dir` or current exe dir)
/// 3. Fallback `DEFAULT_BASE_DIR` (`C:\Installers`)
pub fn resolve_base_dir(prefs: &Prefs, current_exe_dir: Option<&str>) -> Option<String> {
    for candidate in [
        prefs.base_dir.as_deref(),
        prefs.launch_dir.as_deref(),
        current_exe_dir,
    ] {
        if let Some(clean) = candidate
            .map(|s| s.trim().trim_matches('"').trim_end_matches(['\\', '/']))
            .filter(|s| !s.is_empty())
        {
            return Some(clean.to_string());
        }
    }
    None
}

/// Human-readable label for a detection method key (`registry` / `msix` / `directory` / `path`).
pub fn method_label(key: &str) -> String {
    match key {
        "registry" => tr!("Windows Registry", "Windows Registry"),
        "msix" => tr!("Gói ứng dụng MSIX", "MSIX package"),
        "directory" => tr!("Thư mục cài đặt", "Install folder"),
        "path" => tr!("Biến môi trường PATH", "PATH variable"),
        other => other.to_string(),
    }
}

/// Version text for logs; `unknown` means the version could not be read from the binary.
pub fn version_label(version: &str) -> String {
    if version == "unknown" {
        tr!("đã cài", "installed")
    } else {
        version.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_tr_macro_follows_language_flag() {
        set_english(false);
        assert_eq!(tr!("xin chào {}", "hello {}", 5), "xin chào 5");
        set_english(true);
        assert_eq!(tr!("xin chào {}", "hello {}", 5), "hello 5");
        set_english(false);
    }

    #[test]
    fn test_normalize_prefs_values() {
        assert_eq!(normalize_lang(" EN "), Some("en"));
        assert_eq!(normalize_lang("fr"), None);
        assert_eq!(normalize_theme("Light"), Some("light"));
        assert_eq!(normalize_theme("blue"), None);
    }

    #[test]
    fn test_prefs_git_identity_roundtrip_and_backward_compat() {
        let legacy: Prefs = serde_json::from_str(r#"{"lang":"vi","theme":"dark"}"#).unwrap();
        assert_eq!(legacy.git_user_name, None);
        assert_eq!(legacy.git_user_email, None);

        let populated = Prefs {
            lang: Some("vi".into()),
            theme: Some("dark".into()),
            base_dir: Some(r"C:\Installers".into()),
            git_user_name: Some("Trần Tiến".into()),
            git_user_email: Some("tien@example.com".into()),
            terminal_starting_dir: Some(r"%USERPROFILE%\dev".into()),
            terminal_font_size: Some(11),
            terminal_line_height: Some("1.35".into()),
            pinned_apps: vec!["vscode".into(), "terminal".into()],
            minimize_to_tray: Some(false),
            create_desktop_shortcuts: Some(true),
            launch_dir: Some(r"D:\Downloads".into()),
            overlay_enabled: Some(true),
            overlay_collapsed: Some(true),
            overlay_x: Some(120),
            overlay_y: Some(40),
            overlay_rel_x: Some(0.1),
            overlay_rel_y: Some(0.05),
            overlay_work_rect: Some([0, 0, 1920, 1032]),
        };
        let json = serde_json::to_string(&populated).unwrap();
        let back: Prefs = serde_json::from_str(&json).unwrap();
        assert_eq!(back.git_user_name.as_deref(), Some("Trần Tiến"));
        assert_eq!(back.git_user_email.as_deref(), Some("tien@example.com"));
        assert_eq!(back.pinned_apps, vec!["vscode", "terminal"]);
        assert_eq!(back.launch_dir.as_deref(), Some(r"D:\Downloads"));
    }

    #[test]
    fn test_resolve_base_dir_priority() {
        let mut p = Prefs::default();
        assert_eq!(resolve_base_dir(&p, None), None);
        assert_eq!(
            resolve_base_dir(&p, Some(r"D:\Apps\")),
            Some(r"D:\Apps".to_string())
        );

        p.launch_dir = Some(r"E:\Downloads".to_string());
        assert_eq!(
            resolve_base_dir(&p, Some(r"D:\Apps")),
            Some(r"E:\Downloads".to_string())
        );

        p.base_dir = Some(r"C:\Custom".to_string());
        assert_eq!(
            resolve_base_dir(&p, Some(r"D:\Apps")),
            Some(r"C:\Custom".to_string())
        );
    }

    #[test]
    fn test_prefs_overlay_defaults_and_roundtrip() {
        let legacy: Prefs = serde_json::from_str(r#"{"lang":"vi"}"#).unwrap();
        assert_eq!(legacy.overlay_enabled, None);
        assert_eq!(legacy.overlay_collapsed, None);
        assert_eq!(legacy.overlay_x, None);
        assert_eq!(legacy.overlay_y, None);
        assert_eq!(legacy.overlay_rel_x, None);
        assert_eq!(legacy.overlay_rel_y, None);
        assert_eq!(legacy.overlay_work_rect, None);
        assert!(resolve_overlay_enabled(&legacy));
        assert!(!resolve_overlay_collapsed(&legacy));

        let p = Prefs {
            overlay_enabled: Some(false),
            overlay_collapsed: Some(true),
            overlay_x: Some(1440),
            overlay_y: Some(24),
            overlay_rel_x: Some(0.88),
            overlay_rel_y: Some(0.03),
            overlay_work_rect: Some([0, 0, 1920, 1032]),
            ..Default::default()
        };
        assert!(!resolve_overlay_enabled(&p));
        assert!(resolve_overlay_collapsed(&p));
        let json = serde_json::to_string(&p).unwrap();
        let back: Prefs = serde_json::from_str(&json).unwrap();
        assert_eq!(back.overlay_enabled, Some(false));
        assert_eq!(back.overlay_collapsed, Some(true));
        assert_eq!(back.overlay_x, Some(1440));
        assert_eq!(back.overlay_y, Some(24));
        assert_eq!(back.overlay_rel_x, Some(0.88));
        assert_eq!(back.overlay_rel_y, Some(0.03));
        assert_eq!(back.overlay_work_rect, Some([0, 0, 1920, 1032]));
    }

    #[test]
    fn test_prefs_create_desktop_shortcuts_default_false_and_roundtrip() {
        let legacy: Prefs = serde_json::from_str(r#"{"lang":"vi"}"#).unwrap();
        assert_eq!(legacy.create_desktop_shortcuts, None);
        assert!(!resolve_create_desktop_shortcuts(&legacy));

        let enabled = Prefs {
            create_desktop_shortcuts: Some(true),
            ..Default::default()
        };
        assert!(resolve_create_desktop_shortcuts(&enabled));
        let json = serde_json::to_string(&enabled).unwrap();
        let back: Prefs = serde_json::from_str(&json).unwrap();
        assert_eq!(back.create_desktop_shortcuts, Some(true));
        assert!(resolve_create_desktop_shortcuts(&back));

        let disabled = Prefs {
            create_desktop_shortcuts: Some(false),
            ..Default::default()
        };
        assert!(!resolve_create_desktop_shortcuts(&disabled));
    }
}
