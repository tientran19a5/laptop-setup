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

/// Saved language if valid, otherwise the Windows display language (Vietnamese -> `vi`, anything else -> `en`).
pub fn resolve_lang(prefs: &Prefs) -> &'static str {
    if let Some(saved) = prefs.lang.as_deref().and_then(normalize_lang) {
        return saved;
    }
    if crate::win32::system_locale_is_vietnamese() {
        "vi"
    } else {
        "en"
    }
}

/// Human-readable label for a detection method key (`registry` / `directory` / `path`).
pub fn method_label(key: &str) -> String {
    match key {
        "registry" => tr!("Windows Registry", "Windows Registry"),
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
}
