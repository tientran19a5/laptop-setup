use crate::detector::CREATE_NO_WINDOW;
use crate::installer::{EventBus, WorkerEvent};
use crate::win32::{
    broadcast_font_change, expand_env_vars, reg_read_string, register_user_font, HKEY_CURRENT_USER,
};
use serde_json::{json, Map, Value};
use std::fs;
use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

pub const PWSH_PROFILE_GUID: &str = "{574e775e-4f2a-5b96-ac1e-a2962a402336}";
pub const TARGET_COLOR_SCHEME: &str = "VSCode Dark Modern";
pub const TARGET_FONT_FACE: &str = "GoogleSansCode Nerd Font";
pub const DEFAULT_DEV_DIR: &str = r"%USERPROFILE%\dev";
pub const DEFAULT_FONT_SIZE: u16 = 12;
pub const DEFAULT_LINE_HEIGHT: &str = "1.25";

const FNM_PROFILE_MARKER: &str = "# fnm - Node.js version manager";
const FNM_PROFILE_COMMAND: &str =
    "fnm env --use-on-cd --shell powershell | Out-String | Invoke-Expression";

const GOOGLE_SANS_CODE_NERD_FONT_URLS: &[&str] = &[
    "https://github.com/ryanoasis/nerd-fonts/releases/download/v3.5.1/GoogleSansCode.zip",
    "https://github.com/ryanoasis/nerd-fonts/releases/latest/download/GoogleSansCode.zip",
];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TerminalSetupStatus {
    pub font_installed: bool,
    pub starship_profile_configured: bool,
    pub wt_profile_configured: bool,
    pub dev_dir_exists: bool,
    pub starting_dir: String,
    pub font_size: u16,
    pub line_height: String,
}

/// Strips `//` line comments, `/* ... */` block comments, UTF-8 BOM, and trailing commas from JSONC.
pub fn strip_jsonc(raw: &str) -> String {
    let input = raw.strip_prefix('\u{FEFF}').unwrap_or(raw);
    let chars: Vec<char> = input.chars().collect();
    let mut no_comments = String::with_capacity(input.len());
    let mut i = 0;
    let mut in_string = false;
    let mut escaped = false;

    while i < chars.len() {
        let ch = chars[i];
        if in_string {
            no_comments.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            i += 1;
            continue;
        }

        if ch == '"' {
            in_string = true;
            no_comments.push(ch);
            i += 1;
        } else if ch == '/' && i + 1 < chars.len() && chars[i + 1] == '/' {
            i += 2;
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
        } else if ch == '/' && i + 1 < chars.len() && chars[i + 1] == '*' {
            i += 2;
            while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                i += 1;
            }
            i = (i + 2).min(chars.len());
        } else {
            no_comments.push(ch);
            i += 1;
        }
    }

    // Remove trailing commas before `}` or `]` outside strings.
    let nc: Vec<char> = no_comments.chars().collect();
    let mut out = String::with_capacity(nc.len());
    in_string = false;
    escaped = false;
    let mut j = 0;
    while j < nc.len() {
        let ch = nc[j];
        if in_string {
            out.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            j += 1;
            continue;
        }
        if ch == '"' {
            in_string = true;
            out.push(ch);
            j += 1;
            continue;
        }
        if ch == ',' {
            let mut k = j + 1;
            while k < nc.len() && nc[k].is_whitespace() {
                k += 1;
            }
            if k < nc.len() && (nc[k] == '}' || nc[k] == ']') {
                j += 1;
                continue;
            }
        }
        out.push(ch);
        j += 1;
    }
    out
}

pub fn resolve_documents_dir() -> PathBuf {
    if let Some(personal) = reg_read_string(
        HKEY_CURRENT_USER,
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\User Shell Folders",
        "Personal",
    ) {
        let trimmed = personal.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    let home = std::env::var("USERPROFILE").unwrap_or_else(|_| r"C:\Users\Default".to_string());
    PathBuf::from(home).join("Documents")
}

pub fn resolve_pwsh_profile_path() -> PathBuf {
    resolve_documents_dir()
        .join("PowerShell")
        .join("Microsoft.PowerShell_profile.ps1")
}

pub fn resolve_wt_settings_path() -> PathBuf {
    let local_app = std::env::var("LOCALAPPDATA")
        .unwrap_or_else(|_| expand_env_vars(r"%LOCALAPPDATA%"));
    let base = PathBuf::from(&local_app);

    let pkg_root = base
        .join("Packages")
        .join("Microsoft.WindowsTerminal_8wekyb3d8bbwe");
    let store_settings = pkg_root.join("LocalState").join("settings.json");
    if store_settings.is_file() || pkg_root.is_dir() {
        return store_settings;
    }

    let unpackaged = base.join("Microsoft").join("Windows Terminal").join("settings.json");
    if unpackaged.is_file() {
        return unpackaged;
    }

    store_settings
}

fn user_fonts_dir() -> PathBuf {
    let local_app = std::env::var("LOCALAPPDATA")
        .unwrap_or_else(|_| expand_env_vars(r"%LOCALAPPDATA%"));
    PathBuf::from(local_app)
        .join("Microsoft")
        .join("Windows")
        .join("Fonts")
}

pub fn has_google_sans_code_nerd_font() -> bool {
    let dirs = [user_fonts_dir(), PathBuf::from(r"C:\Windows\Fonts")];
    for dir in dirs {
        if let Ok(entries) = fs::read_dir(dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
                if name.starts_with("googlesanscodenerdfont-")
                    && (name.ends_with(".ttf") || name.ends_with(".otf"))
                {
                    return true;
                }
            }
        }
    }
    false
}

/// Validates and normalizes a starting directory into `(display_dir, real_path, wt_forward_slash_dir)`.
pub fn validate_starting_dir(raw: &str) -> Result<(String, PathBuf, String), String> {
    let trimmed = raw
        .trim()
        .trim_matches('"')
        .trim()
        .trim_end_matches(['\\', '/']);
    let candidate_owned: String = if trimmed.is_empty() {
        DEFAULT_DEV_DIR.to_string()
    } else if trimmed == "~" {
        "%USERPROFILE%".to_string()
    } else if let Some(rest) = trimmed.strip_prefix("~/").or_else(|| trimmed.strip_prefix(r"~\")) {
        format!(r"%USERPROFILE%\{}", rest)
    } else {
        trimmed.to_string()
    };
    let candidate = candidate_owned.as_str();

    if candidate
        .chars()
        .any(|c| c.is_control() || matches!(c, '"' | '<' | '>' | '|' | '?' | '*'))
    {
        return Err(crate::tr!(
            "Đường dẫn thư mục mặc định chứa ký tự không hợp lệ.",
            "The default folder path contains invalid characters."
        ));
    }

    let expanded = expand_env_vars(candidate).replace('/', "\\");
    let expanded_trimmed = expanded.trim().trim_end_matches('\\');
    if expanded_trimmed.is_empty() || expanded_trimmed.contains('%') {
        return Err(crate::tr!(
            "Không thể mở rộng biến môi trường trong đường dẫn thư mục.",
            "Could not expand environment variables in the folder path."
        ));
    }

    let path = Path::new(expanded_trimmed);
    let mut has_prefix = false;
    let mut has_root = false;
    let mut has_normal = false;
    for comp in path.components() {
        match comp {
            Component::Prefix(_) => has_prefix = true,
            Component::RootDir => has_root = true,
            Component::Normal(seg) => {
                if seg.to_string_lossy().contains(':') {
                    return Err(crate::tr!(
                        "Đường dẫn thư mục chứa ký tự ':' không hợp lệ.",
                        "The folder path contains an invalid ':' character."
                    ));
                }
                has_normal = true;
            }
            Component::ParentDir | Component::CurDir => {
                return Err(crate::tr!(
                    "Đường dẫn thư mục phải là đường dẫn tuyệt đối chuẩn.",
                    "The folder path must be a normalized absolute path."
                ));
            }
        }
    }

    if !has_prefix || !has_root || !has_normal {
        return Err(crate::tr!(
            "Đường dẫn thư mục phải hợp lệ (ví dụ %USERPROFILE%\\dev hoặc D:\\dev).",
            "The folder path must be valid (for example %USERPROFILE%\\dev or D:\\dev)."
        ));
    }

    let real_path = PathBuf::from(expanded_trimmed);
    if let Ok(user_profile) = std::env::var("USERPROFILE") {
        let up_clean = user_profile.trim().trim_end_matches(['\\', '/']);
        let exp_lower = expanded_trimmed.to_ascii_lowercase();
        let up_lower = up_clean.to_ascii_lowercase();
        if exp_lower == up_lower {
            return Ok((
                "%USERPROFILE%".to_string(),
                real_path,
                "%USERPROFILE%".to_string(),
            ));
        }
        let prefix = format!("{}\\", up_lower);
        if exp_lower.starts_with(&prefix) {
            let rel = &expanded_trimmed[up_clean.len() + 1..];
            let display = format!(r"%USERPROFILE%\{}", rel);
            let wt = format!("%USERPROFILE%/{}", rel.replace('\\', "/"));
            return Ok((display, real_path, wt));
        }
    }

    let normalized_abs = expanded_trimmed.replace('/', "\\");
    let wt = normalized_abs.replace('\\', "/");
    Ok((normalized_abs, real_path, wt))
}

pub fn validate_terminal_typography(
    size_raw: &str,
    line_height_raw: &str,
) -> Result<(u16, String), String> {
    let size_trimmed = size_raw.trim();
    let font_size = if size_trimmed.is_empty() {
        DEFAULT_FONT_SIZE
    } else {
        let parsed: u16 = size_trimmed.parse().map_err(|_| {
            crate::tr!(
                "Cỡ chữ (Font size) phải là số nguyên từ 6 đến 48.",
                "Font size must be an integer between 6 and 48."
            )
        })?;
        if !(6..=48).contains(&parsed) {
            return Err(crate::tr!(
                "Cỡ chữ (Font size) phải nằm trong khoảng 6 đến 48.",
                "Font size must be between 6 and 48."
            ));
        }
        parsed
    };

    let lh_trimmed = line_height_raw.trim().replace(',', ".");
    let line_height = if lh_trimmed.is_empty() {
        DEFAULT_LINE_HEIGHT.to_string()
    } else {
        let parsed: f64 = lh_trimmed.parse().map_err(|_| {
            crate::tr!(
                "Chiều cao dòng (Line height) phải là số từ 0.8 đến 3.0 (ví dụ 1.25).",
                "Line height must be a number between 0.8 and 3.0 (for example 1.25)."
            )
        })?;
        if !parsed.is_finite() || !(0.8..=3.0).contains(&parsed) {
            return Err(crate::tr!(
                "Chiều cao dòng (Line height) phải nằm trong khoảng 0.8 đến 3.0.",
                "Line height must be between 0.8 and 3.0."
            ));
        }
        let rounded = format!("{:.2}", parsed);
        let clean = rounded.trim_end_matches('0').trim_end_matches('.');
        clean.to_string()
    };

    Ok((font_size, line_height))
}

fn check_pwsh_profile_has_starship(profile_path: &Path) -> bool {
    let Ok(content) = fs::read_to_string(profile_path) else {
        return false;
    };
    content.lines().any(|line| {
        let trimmed = line.trim();
        !trimmed.starts_with('#')
            && trimmed
                .to_ascii_lowercase()
                .contains("starship init powershell")
    })
}

fn inspect_wt_settings(settings_path: &Path) -> (bool, Option<String>, Option<u16>, Option<String>) {
    let Ok(raw) = fs::read_to_string(settings_path) else {
        return (false, None, None, None);
    };
    let clean = strip_jsonc(&raw);
    let Ok(root) = serde_json::from_str::<Value>(&clean) else {
        return (false, None, None, None);
    };

    let default_ok = root
        .get("defaultProfile")
        .and_then(Value::as_str)
        .map(|s| s.eq_ignore_ascii_case(PWSH_PROFILE_GUID))
        .unwrap_or(false);

    let defaults = root.get("profiles").and_then(|p| p.get("defaults"));
    let scheme_ok = defaults
        .and_then(|d| d.get("colorScheme"))
        .and_then(Value::as_str)
        .map(|s| s.eq_ignore_ascii_case(TARGET_COLOR_SCHEME))
        .unwrap_or(false);
    let def_font = defaults.and_then(|d| d.get("font"));
    let font_ok = def_font
        .and_then(|f| f.get("face"))
        .and_then(Value::as_str)
        .map(|s| s.eq_ignore_ascii_case(TARGET_FONT_FACE))
        .unwrap_or(false);

    let pwsh_profile = root
        .get("profiles")
        .and_then(|p| p.get("list"))
        .and_then(Value::as_array)
        .and_then(|list| {
            list.iter().find(|item| {
                item.get("guid")
                    .and_then(Value::as_str)
                    .map(|g| g.eq_ignore_ascii_case(PWSH_PROFILE_GUID))
                    .unwrap_or(false)
            })
        });

    let pwsh_start = pwsh_profile
        .and_then(|item| item.get("startingDirectory"))
        .and_then(Value::as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let pwsh_font = pwsh_profile.and_then(|item| item.get("font"));
    let read_size = |f: Option<&Value>| -> Option<u16> {
        f.and_then(|obj| obj.get("size"))
            .and_then(Value::as_u64)
            .and_then(|n| u16::try_from(n).ok())
            .filter(|n| (6..=48).contains(n))
    };
    let read_lh = |f: Option<&Value>| -> Option<String> {
        let v = f.and_then(|obj| obj.get("cellHeight"))?;
        if let Some(s) = v.as_str() {
            let t = s.trim();
            if !t.is_empty() {
                return Some(t.to_string());
            }
        } else if let Some(n) = v.as_f64() {
            return Some(format!("{:.2}", n).trim_end_matches('0').trim_end_matches('.').to_string());
        }
        None
    };

    let live_size = read_size(pwsh_font).or_else(|| read_size(def_font));
    let live_lh = read_lh(pwsh_font).or_else(|| read_lh(def_font));

    let wt_ok = default_ok && scheme_ok && font_ok && pwsh_start.is_some();
    (wt_ok, pwsh_start, live_size, live_lh)
}

pub fn detect_terminal_setup(fallback_dir: Option<&str>) -> TerminalSetupStatus {
    let font_installed = has_google_sans_code_nerd_font();
    let starship_profile_configured = check_pwsh_profile_has_starship(&resolve_pwsh_profile_path());
    let (wt_profile_configured, wt_start, live_size, live_lh) =
        inspect_wt_settings(&resolve_wt_settings_path());

    let chosen_raw = fallback_dir
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or(wt_start.as_deref())
        .unwrap_or(DEFAULT_DEV_DIR);

    let (starting_dir, dev_dir_exists) = match validate_starting_dir(chosen_raw) {
        Ok((display, real_path, _)) => (display, real_path.is_dir()),
        Err(_) => (
            DEFAULT_DEV_DIR.to_string(),
            PathBuf::from(expand_env_vars(DEFAULT_DEV_DIR)).is_dir(),
        ),
    };

    TerminalSetupStatus {
        font_installed,
        starship_profile_configured,
        wt_profile_configured,
        dev_dir_exists,
        starting_dir,
        font_size: live_size.unwrap_or(DEFAULT_FONT_SIZE),
        line_height: live_lh.unwrap_or_else(|| DEFAULT_LINE_HEIGHT.to_string()),
    }
}

fn vscode_dark_modern_scheme_json() -> Value {
    json!({
        "name": "VSCode Dark Modern",
        "foreground": "#CCCCCC",
        "background": "#1F1F1F",
        "cursorColor": "#FFFFFF",
        "selectionBackground": "#264F78",
        "black": "#000000",
        "red": "#CD3131",
        "green": "#0DBC79",
        "yellow": "#E5E510",
        "blue": "#2472C8",
        "purple": "#BC3FBC",
        "cyan": "#11A8CD",
        "white": "#E5E5E5",
        "brightBlack": "#666666",
        "brightRed": "#F14C4C",
        "brightGreen": "#23D18B",
        "brightYellow": "#F5F543",
        "brightBlue": "#3B8EEA",
        "brightPurple": "#D670D6",
        "brightCyan": "#29B8DB",
        "brightWhite": "#E5E5E5"
    })
}

pub fn merge_wt_settings_json(
    existing_raw: Option<&str>,
    wt_starting_dir: &str,
    font_size: u16,
    line_height: &str,
) -> Result<String, String> {
    let mut root: Value = match existing_raw {
        Some(raw) if !raw.trim().is_empty() => {
            let clean = strip_jsonc(raw);
            serde_json::from_str(&clean).map_err(|e| {
                crate::tr!(
                    "Không phân tích được Windows Terminal settings.json: {}",
                    "Failed to parse Windows Terminal settings.json: {}",
                    e
                )
            })?
        }
        _ => json!({}),
    };

    let obj = root.as_object_mut().ok_or_else(|| {
        crate::tr!(
            "settings.json của Windows Terminal không phải JSON object hợp lệ.",
            "Windows Terminal settings.json is not a valid JSON object."
        )
    })?;

    if !obj.contains_key("$help") {
        obj.insert("$help".into(), json!("https://aka.ms/terminal-documentation"));
    }
    if !obj.contains_key("$schema") {
        obj.insert("$schema".into(), json!("https://aka.ms/terminal-profiles-schema"));
    }
    obj.insert("defaultProfile".into(), json!(PWSH_PROFILE_GUID));
    obj.insert("centerOnLaunch".into(), json!(true));
    obj.insert("copyFormatting".into(), json!("none"));
    obj.insert("initialCols".into(), json!(110));
    obj.insert("initialRows".into(), json!(28));

    let profiles_val = obj
        .entry("profiles")
        .or_insert_with(|| Value::Object(Map::new()));
    if !profiles_val.is_object() {
        *profiles_val = Value::Object(Map::new());
    }
    let profiles_obj = profiles_val.as_object_mut().unwrap();

    let defaults_val = profiles_obj
        .entry("defaults")
        .or_insert_with(|| Value::Object(Map::new()));
    if !defaults_val.is_object() {
        *defaults_val = Value::Object(Map::new());
    }
    let defaults_obj = defaults_val.as_object_mut().unwrap();
    defaults_obj.insert("colorScheme".into(), json!(TARGET_COLOR_SCHEME));
    defaults_obj.insert("cursorShape".into(), json!("bar"));

    let def_font_val = defaults_obj
        .entry("font")
        .or_insert_with(|| Value::Object(Map::new()));
    if !def_font_val.is_object() {
        *def_font_val = Value::Object(Map::new());
    }
    let def_font_obj = def_font_val.as_object_mut().unwrap();
    def_font_obj.insert("face".into(), json!(TARGET_FONT_FACE));
    def_font_obj.insert("size".into(), json!(font_size));
    def_font_obj.insert("cellHeight".into(), json!(line_height));

    let list_val = profiles_obj
        .entry("list")
        .or_insert_with(|| Value::Array(Vec::new()));
    if !list_val.is_array() {
        *list_val = Value::Array(Vec::new());
    }
    let list_arr = list_val.as_array_mut().unwrap();

    if let Some(existing) = list_arr.iter_mut().find(|item| {
        item.get("guid")
            .and_then(Value::as_str)
            .map(|g| g.eq_ignore_ascii_case(PWSH_PROFILE_GUID))
            .unwrap_or(false)
            || item
                .get("source")
                .and_then(Value::as_str)
                .map(|s| s == "Windows.Terminal.PowershellCore")
                .unwrap_or(false)
    }) {
        if let Some(pobj) = existing.as_object_mut() {
            pobj.insert("guid".into(), json!(PWSH_PROFILE_GUID));
            pobj.entry("name").or_insert_with(|| json!("PowerShell"));
            pobj.entry("source")
                .or_insert_with(|| json!("Windows.Terminal.PowershellCore"));
            pobj.insert("hidden".into(), json!(false));
            pobj.insert("startingDirectory".into(), json!(wt_starting_dir));
            let fval = pobj.entry("font").or_insert_with(|| Value::Object(Map::new()));
            if !fval.is_object() {
                *fval = Value::Object(Map::new());
            }
            let fobj = fval.as_object_mut().unwrap();
            fobj.insert("face".into(), json!(TARGET_FONT_FACE));
            fobj.insert("size".into(), json!(font_size));
            fobj.insert("cellHeight".into(), json!(line_height));
        }
    } else {
        list_arr.push(json!({
            "guid": PWSH_PROFILE_GUID,
            "hidden": false,
            "name": "PowerShell",
            "source": "Windows.Terminal.PowershellCore",
            "startingDirectory": wt_starting_dir,
            "font": {
                "face": TARGET_FONT_FACE,
                "size": font_size,
                "cellHeight": line_height
            }
        }));
    }

    let schemes_val = obj
        .entry("schemes")
        .or_insert_with(|| Value::Array(Vec::new()));
    if !schemes_val.is_array() {
        *schemes_val = Value::Array(Vec::new());
    }
    let schemes_arr = schemes_val.as_array_mut().unwrap();
    let has_scheme = schemes_arr.iter().any(|s| {
        s.get("name")
            .and_then(Value::as_str)
            .map(|n| n.eq_ignore_ascii_case(TARGET_COLOR_SCHEME))
            .unwrap_or(false)
    });
    if !has_scheme {
        schemes_arr.push(vscode_dark_modern_scheme_json());
    }

    serde_json::to_string_pretty(&root).map_err(|e| e.to_string())
}

pub fn ensure_pwsh_starship_profile(profile_path: &Path) -> Result<bool, String> {
    if check_pwsh_profile_has_starship(profile_path) {
        return Ok(false);
    }
    if let Some(parent) = profile_path.parent() {
        fs::create_dir_all(parent).map_err(|e| {
            crate::tr!(
                "Không thể tạo thư mục PowerShell profile: {}",
                "Could not create PowerShell profile folder: {}",
                e
            )
        })?;
    }

    let existing = fs::read_to_string(profile_path).unwrap_or_default();
    let mut updated = existing;
    if !updated.is_empty() && !updated.ends_with('\n') {
        updated.push('\n');
    }
    if !updated.trim().is_empty() {
        updated.push('\n');
    }
    updated.push_str("# Starship - Shell Prompt\r\nInvoke-Expression (&starship init powershell)\r\n");

    fs::write(profile_path, updated).map_err(|e| {
        crate::tr!(
            "Không thể ghi PowerShell profile: {}",
            "Could not write PowerShell profile: {}",
            e
        )
    })?;
    Ok(true)
}

pub fn ensure_pwsh_fnm_profile(profile_path: &Path) -> Result<bool, String> {
    let existing = fs::read_to_string(profile_path).unwrap_or_default();
    if existing.lines().any(|line| {
        let trimmed = line.trim();
        let lower = trimmed.to_ascii_lowercase();
        !trimmed.starts_with('#')
            && lower.contains("fnm env")
            && lower.contains("--shell powershell")
    }) {
        return Ok(false);
    }

    if let Some(parent) = profile_path.parent() {
        fs::create_dir_all(parent).map_err(|e| {
            crate::tr!(
                "Không thể tạo thư mục PowerShell profile: {}",
                "Could not create PowerShell profile folder: {}",
                e
            )
        })?;
    }

    let mut updated = existing;
    if !updated.is_empty() && !updated.ends_with('\n') {
        updated.push_str("\r\n");
    }
    if !updated.trim().is_empty() {
        updated.push_str("\r\n");
    }
    updated.push_str(FNM_PROFILE_MARKER);
    updated.push_str("\r\n");
    updated.push_str(FNM_PROFILE_COMMAND);
    updated.push_str("\r\n");

    fs::write(profile_path, updated).map_err(|e| {
        crate::tr!(
            "Không thể ghi PowerShell profile: {}",
            "Could not write PowerShell profile: {}",
            e
        )
    })?;
    Ok(true)
}

pub fn remove_pwsh_fnm_profile(profile_path: &Path) -> Result<bool, String> {
    let Ok(existing) = fs::read_to_string(profile_path) else {
        return Ok(false);
    };
    let mut updated = existing.clone();
    for line_ending in ["\r\n", "\n"] {
        let block = format!(
            "{}{}{}{}",
            FNM_PROFILE_MARKER, line_ending, FNM_PROFILE_COMMAND, line_ending
        );
        updated = updated.replace(&block, "");
        let block_without_final_newline = format!(
            "{}{}{}",
            FNM_PROFILE_MARKER, line_ending, FNM_PROFILE_COMMAND
        );
        updated = updated.replace(&block_without_final_newline, "");
    }
    if updated == existing {
        return Ok(false);
    }

    fs::write(profile_path, updated).map_err(|e| {
        crate::tr!(
            "Không thể cập nhật PowerShell profile: {}",
            "Could not update PowerShell profile: {}",
            e
        )
    })?;
    Ok(true)
}

fn is_valid_zip_header(len: u64, head: &[u8]) -> bool {
    len >= 1_000_000 && head.starts_with(b"PK\x03\x04")
}

fn is_valid_zip_file(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    let Ok(mut f) = fs::File::open(path) else {
        return false;
    };
    let mut head = [0u8; 4];
    f.read_exact(&mut head).is_ok() && is_valid_zip_header(meta.len(), &head)
}

fn format_font_registry_title(file_stem: &str, ext: &str) -> String {
    let style = file_stem
        .strip_prefix("GoogleSansCodeNerdFont-")
        .unwrap_or(file_stem);
    let style = style
        .strip_suffix("Italic")
        .filter(|base| !base.is_empty())
        .map(|base| format!("{} Italic", base))
        .unwrap_or_else(|| style.to_string());
    let kind = if ext.eq_ignore_ascii_case("otf") {
        "OpenType"
    } else {
        "TrueType"
    };
    format!("GoogleSansCode Nerd Font {} ({})", style, kind)
}

pub fn ensure_google_sans_code_nerd_font_installed(bus: &EventBus) -> Result<bool, String> {
    if has_google_sans_code_nerd_font() {
        return Ok(false);
    }

    bus.push(WorkerEvent::Log(crate::tr!(
        "▶ Đang tải font GoogleSansCode Nerd Font...",
        "▶ Downloading GoogleSansCode Nerd Font..."
    )));

    let stage = std::env::temp_dir().join(format!("laptop-setup-font-{}", std::process::id()));
    let _ = fs::remove_dir_all(&stage);
    fs::create_dir_all(&stage).map_err(|e| e.to_string())?;
    let zip_path = stage.join("GoogleSansCode.zip");
    let extract_dir = stage.join("extracted");
    fs::create_dir_all(&extract_dir).map_err(|e| e.to_string())?;

    let mut downloaded = false;
    let zip_str = zip_path.to_string_lossy().to_string();
    for url in GOOGLE_SANS_CODE_NERD_FONT_URLS {
        let _ = fs::remove_file(&zip_path);
        let ok = Command::new("curl.exe")
            .args([
                "-sL",
                "--fail",
                "--proto",
                "=https",
                "--tlsv1.2",
                "--connect-timeout",
                "15",
                "--max-time",
                "180",
                "-H",
                "User-Agent: laptop-setup",
                "-o",
                &zip_str,
                url,
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        if ok && is_valid_zip_file(&zip_path) {
            downloaded = true;
            break;
        }
    }

    if !downloaded {
        let _ = fs::remove_dir_all(&stage);
        return Err(crate::tr!(
            "Không tải được font GoogleSansCode Nerd Font (kiểm tra kết nối mạng).",
            "Could not download GoogleSansCode Nerd Font (check network connection)."
        ));
    }

    let extract_ok = Command::new("tar.exe")
        .args([
            "-xf",
            &zip_str,
            "-C",
            &extract_dir.to_string_lossy(),
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);

    if !extract_ok {
        let _ = fs::remove_dir_all(&stage);
        return Err(crate::tr!(
            "Không giải nén được tệp GoogleSansCode.zip.",
            "Failed to extract GoogleSansCode.zip."
        ));
    }

    let dest_dir = user_fonts_dir();
    fs::create_dir_all(&dest_dir).map_err(|e| e.to_string())?;

    let mut installed_count = 0usize;
    let mut dirs = vec![extract_dir.clone()];
    while let Some(dir) = dirs.pop() {
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                dirs.push(path);
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            let lower = name.to_ascii_lowercase();
            if !lower.starts_with("googlesanscodenerdfont-")
                || !(lower.ends_with(".ttf") || lower.ends_with(".otf"))
            {
                continue;
            }
            let target_file = dest_dir.join(&name);
            if fs::copy(&path, &target_file).is_ok() {
                let stem = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or(&name);
                let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("ttf");
                let title = format_font_registry_title(stem, ext);
                register_user_font(&title, &target_file.to_string_lossy());
                installed_count += 1;
            }
        }
    }

    let _ = fs::remove_dir_all(&stage);
    if installed_count == 0 {
        return Err(crate::tr!(
            "Không tìm thấy tệp GoogleSansCode Nerd Font hợp lệ trong gói GoogleSansCode.zip.",
            "No valid GoogleSansCode Nerd Font files found inside GoogleSansCode.zip."
        ));
    }

    broadcast_font_change();
    bus.push(WorkerEvent::Log(crate::tr!(
        "✔ Đã cài đặt {} tệp font GoogleSansCode Nerd Font.",
        "✔ Installed {} GoogleSansCode Nerd Font files.",
        installed_count
    )));
    Ok(true)
}

pub fn apply_terminal_dev_setup(
    starting_dir_raw: &str,
    font_size_raw: &str,
    line_height_raw: &str,
    bus: &EventBus,
) -> Result<TerminalSetupStatus, String> {
    let (display_dir, real_dir, wt_dir) = validate_starting_dir(starting_dir_raw)?;
    let (font_size, line_height) = validate_terminal_typography(font_size_raw, line_height_raw)?;
    fs::create_dir_all(&real_dir).map_err(|e| {
        crate::tr!(
            "Không thể tạo thư mục {}: {}",
            "Could not create folder {}: {}",
            real_dir.display(),
            e
        )
    })?;

    let font_err = ensure_google_sans_code_nerd_font_installed(bus).err();

    let profile_path = resolve_pwsh_profile_path();
    let profile_changed = ensure_pwsh_starship_profile(&profile_path)?;
    if profile_changed {
        bus.push(WorkerEvent::Log(crate::tr!(
            "✔ Đã thêm khởi tạo Starship vào PowerShell profile: {}",
            "✔ Added Starship initialization to PowerShell profile: {}",
            profile_path.display()
        )));
    }

    let wt_path = resolve_wt_settings_path();
    if let Some(parent) = wt_path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let existing_wt = fs::read_to_string(&wt_path).ok();
    let merged_wt = merge_wt_settings_json(
        existing_wt.as_deref(),
        &wt_dir,
        font_size,
        &line_height,
    )?;
    let tmp_wt = wt_path.with_extension("json.tmp");
    fs::write(&tmp_wt, &merged_wt).map_err(|e| e.to_string())?;
    fs::rename(&tmp_wt, &wt_path).or_else(|_| {
        let res = fs::write(&wt_path, &merged_wt);
        let _ = fs::remove_file(&tmp_wt);
        res
    }).map_err(|e| {
        crate::tr!(
            "Không thể ghi Windows Terminal settings.json: {}",
            "Could not write Windows Terminal settings.json: {}",
            e
        )
    })?;

    bus.push(WorkerEvent::Log(crate::tr!(
        "✔ Đã cấu hình Windows Terminal (PowerShell 7, VSCode Dark Modern, GoogleSansCode Nerd Font {}pt / {}, thư mục {}).",
        "✔ Configured Windows Terminal (PowerShell 7, VSCode Dark Modern, GoogleSansCode Nerd Font {}pt / {}, folder {}).",
        font_size,
        line_height,
        display_dir
    )));

    if let Some(err) = font_err {
        return Err(err);
    }

    Ok(detect_terminal_setup(Some(&display_dir)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_strip_jsonc_preserves_urls_and_strips_comments_and_trailing_commas() {
        let raw = "\u{FEFF}{\n  // line comment\n  \"$schema\": \"https://aka.ms/terminal-profiles-schema\",\n  /* block\n     comment */\n  \"list\": [1, 2,],\n}";
        let clean = strip_jsonc(raw);
        let parsed: Value = serde_json::from_str(&clean).expect("valid json after strip");
        assert_eq!(
            parsed["$schema"].as_str(),
            Some("https://aka.ms/terminal-profiles-schema")
        );
        assert_eq!(parsed["list"], json!([1, 2]));
    }

    #[test]
    fn test_merge_wt_settings_json_preserves_existing_profiles_and_sets_dev_defaults() {
        let existing = r##"{
            // comment should not crash
            "defaultProfile": "{61c54bbd-c2c6-5271-96e7-009a87ff44bf}",
            "profiles": {
                "list": [
                    { "guid": "{61c54bbd-c2c6-5271-96e7-009a87ff44bf}", "name": "Windows PowerShell" },
                    { "guid": "{574e775e-4f2a-5b96-ac1e-a2962a402336}", "name": "PowerShell", "source": "Windows.Terminal.PowershellCore", }
                ]
            },
            "schemes": [
                { "name": "Custom Scheme", "background": "#101010", "foreground": "#FFFFFF" }
            ]
        }"##;

        let merged = merge_wt_settings_json(Some(existing), "%USERPROFILE%/dev", 11, "1.35").unwrap();
        let val: Value = serde_json::from_str(&merged).unwrap();
        assert_eq!(val["defaultProfile"], PWSH_PROFILE_GUID);
        assert_eq!(val["profiles"]["defaults"]["colorScheme"], TARGET_COLOR_SCHEME);
        assert_eq!(val["profiles"]["defaults"]["font"]["face"], TARGET_FONT_FACE);
        assert_eq!(val["profiles"]["defaults"]["font"]["size"], 11);
        assert_eq!(val["profiles"]["defaults"]["font"]["cellHeight"], "1.35");
        assert_eq!(val["profiles"]["defaults"]["cursorShape"], "bar");

        let list = val["profiles"]["list"].as_array().unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0]["name"], "Windows PowerShell");
        assert_eq!(list[1]["startingDirectory"], "%USERPROFILE%/dev");
        assert_eq!(list[1]["font"]["size"], 11);
        assert_eq!(list[1]["font"]["cellHeight"], "1.35");

        let schemes = val["schemes"].as_array().unwrap();
        assert_eq!(schemes.len(), 2);
        assert_eq!(schemes[0]["name"], "Custom Scheme");
        assert_eq!(schemes[1]["name"], TARGET_COLOR_SCHEME);
    }

    #[test]
    fn test_ensure_pwsh_starship_profile_is_idempotent() {
        let dir = std::env::temp_dir().join(format!("laptop-setup-pwsh-prof-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let profile = dir.join("PowerShell").join("Microsoft.PowerShell_profile.ps1");

        assert!(ensure_pwsh_starship_profile(&profile).unwrap());
        let first = fs::read_to_string(&profile).unwrap();
        assert!(first.contains("Invoke-Expression (&starship init powershell)"));

        // Second call must be a no-op and avoid duplicating the line
        assert!(!ensure_pwsh_starship_profile(&profile).unwrap());
        let second = fs::read_to_string(&profile).unwrap();
        assert_eq!(first, second);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_validate_starting_dir_normalizes_userprofile_subpath() {
        let (disp_empty, _, wt_empty) = validate_starting_dir("").unwrap();
        assert_eq!(disp_empty, r"%USERPROFILE%\dev");
        assert_eq!(wt_empty, "%USERPROFILE%/dev");

        let (disp_slash, _, wt_slash) = validate_starting_dir("%USERPROFILE%/dev").unwrap();
        assert_eq!(disp_slash, r"%USERPROFILE%\dev");
        assert_eq!(wt_slash, "%USERPROFILE%/dev");

        let (disp_tilde, _, wt_tilde) = validate_starting_dir(r"~\dev").unwrap();
        assert_eq!(disp_tilde, r"%USERPROFILE%\dev");
        assert_eq!(wt_tilde, "%USERPROFILE%/dev");

        if let Ok(up) = std::env::var("USERPROFILE") {
            let expanded_input = format!(r"{}\dev\projects", up.trim_end_matches(['\\', '/']));
            let (disp, _, wt) = validate_starting_dir(&expanded_input).unwrap();
            assert_eq!(disp, r"%USERPROFILE%\dev\projects");
            assert_eq!(wt, "%USERPROFILE%/dev/projects");
        }

        let (disp_d, real_d, wt_d) = validate_starting_dir(r#" "D:\Work\dev\" "#).unwrap();
        assert_eq!(disp_d, r"D:\Work\dev");
        assert_eq!(real_d, PathBuf::from(r"D:\Work\dev"));
        assert_eq!(wt_d, "D:/Work/dev");

        assert!(validate_starting_dir(r"relative\dev").is_err());
    }

    #[test]
    fn test_validate_terminal_typography() {
        assert_eq!(
            validate_terminal_typography("", "").unwrap(),
            (DEFAULT_FONT_SIZE, DEFAULT_LINE_HEIGHT.to_string())
        );
        assert_eq!(
            validate_terminal_typography(" 10 ", " 1,50 ").unwrap(),
            (10, "1.5".to_string())
        );
        assert!(validate_terminal_typography("4", "1.25").is_err());
        assert!(validate_terminal_typography("60", "1.25").is_err());
        assert!(validate_terminal_typography("12", "0.5").is_err());
        assert!(validate_terminal_typography("12", "4.0").is_err());
    }

    #[test]
    fn test_google_sans_code_nerd_font_registry_title_and_zip_header() {
        assert_eq!(
            format_font_registry_title("GoogleSansCodeNerdFont-Regular", "ttf"),
            "GoogleSansCode Nerd Font Regular (TrueType)"
        );
        assert_eq!(
            format_font_registry_title("GoogleSansCodeNerdFont-Italic", "ttf"),
            "GoogleSansCode Nerd Font Italic (TrueType)"
        );
        assert_eq!(
            format_font_registry_title("GoogleSansCodeNerdFont-SemiBoldItalic", "ttf"),
            "GoogleSansCode Nerd Font SemiBold Italic (TrueType)"
        );
        assert!(is_valid_zip_header(2_000_000, b"PK\x03\x04"));
        assert!(!is_valid_zip_header(500_000, b"PK\x03\x04"));
        assert!(!is_valid_zip_header(2_000_000, b"<!DO"));
    }
}
