use crate::catalog::AppSpec;
use crate::win32::{
    expand_env_vars, read_exe_file_version, reg_read_string, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE,
};
use std::collections::HashSet;
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DetectionStatus {
    Checking,
    Installed {
        version: String,
        install_dir: String,
        exe_path: String,
        method: String,
    },
    NotInstalled,
    Queued,
    Installing {
        step: String,
        percent: Option<u8>,
    },
    Failed(String),
}

impl DetectionStatus {
    pub fn is_installed(&self) -> bool {
        matches!(self, DetectionStatus::Installed { .. })
    }

    pub fn is_busy(&self) -> bool {
        matches!(
            self,
            DetectionStatus::Checking
                | DetectionStatus::Queued
                | DetectionStatus::Installing { .. }
        )
    }
}

/// Extracts a JSON string field like `"version": "1.96.2"` without external dependencies.
pub fn extract_json_string_field(json: &str, key: &str) -> Option<String> {
    let needle = format!("\"{}\"", key);
    let mut search_from = 0;

    while let Some(rel_idx) = json[search_from..].find(&needle) {
        let key_end = search_from + rel_idx + needle.len();
        let rest = json[key_end..].trim_start();
        if let Some(after_colon) = rest.strip_prefix(':') {
            let val_part = after_colon.trim_start();
            if let Some(inside) = val_part.strip_prefix('"') {
                let mut out = String::new();
                let mut escaped = false;
                for ch in inside.chars() {
                    if escaped {
                        out.push(ch);
                        escaped = false;
                    } else if ch == '\\' {
                        escaped = true;
                    } else if ch == '"' {
                        return Some(out);
                    } else {
                        out.push(ch);
                    }
                }
            }
        }
        search_from = key_end;
    }
    None
}

/// Normalizes a folder picked from the Browse dialog so selecting `C:\Resources\Applications`
/// becomes `C:\Resources\Applications\Microsoft VS Code` without double-appending.
pub fn normalize_selected_install_dir(selected: &str, leaf_name: &str) -> String {
    let trimmed = selected.trim().trim_end_matches(['\\', '/']);
    if trimmed.is_empty() {
        return String::new();
    }
    let path = Path::new(trimmed);
    let already_has_leaf = path
        .file_name()
        .and_then(|n| n.to_str())
        .map(|n| n.eq_ignore_ascii_case(leaf_name))
        .unwrap_or(false);

    if already_has_leaf {
        trimmed.to_string()
    } else {
        format!(r"{}\{}", trimmed, leaf_name)
    }
}

fn read_version_from_dir(dir: &Path, spec: &AppSpec) -> Option<String> {
    if let Some(rel) = spec.package_json_rel_path {
        let pkg_path = dir.join(rel);
        if let Ok(content) = fs::read_to_string(&pkg_path) {
            if let Some(ver) = extract_json_string_field(&content, "version") {
                if !ver.trim().is_empty() {
                    return Some(ver.trim().to_string());
                }
            }
        }
    }
    None
}

fn run_cli_version(cli_path: &Path) -> Option<String> {
    let output = Command::new("cmd.exe")
        .args(["/C", &cli_path.to_string_lossy(), "--version"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;

    if !output.status.success() {
        return None;
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let first_line = stdout.lines().next().unwrap_or("").trim();
    if first_line.is_empty() {
        return None;
    }
    let looks_like_version = first_line
        .chars()
        .next()
        .map(|c| c.is_ascii_digit())
        .unwrap_or(false)
        && first_line.contains('.');
    if looks_like_version {
        Some(first_line.to_string())
    } else {
        None
    }
}

fn verify_install_dir(dir: &Path, spec: &AppSpec) -> Option<(String, String, String)> {
    let exe = dir.join(spec.exe_rel_path);
    if exe.is_file() {
        let ver = read_version_from_dir(dir, spec)
            .or_else(|| read_exe_file_version(&exe))
            .or_else(|| {
                spec.cli_shim_rel_paths
                    .iter()
                    .map(|rel| dir.join(rel))
                    .find(|p| p.is_file())
                    .and_then(|p| run_cli_version(&p))
            })
            .unwrap_or_else(|| "Đã cài".to_string());

        return Some((
            ver,
            dir.to_string_lossy().to_string(),
            exe.to_string_lossy().to_string(),
        ));
    }

    for rel in spec.cli_shim_rel_paths {
        let shim = dir.join(rel);
        if shim.is_file() {
            if let Some(ver) = read_version_from_dir(dir, spec).or_else(|| run_cli_version(&shim)) {
                return Some((
                    ver,
                    dir.to_string_lossy().to_string(),
                    shim.to_string_lossy().to_string(),
                ));
            }
        }
    }

    None
}

fn parse_display_icon_dir(raw: &str) -> Option<PathBuf> {
    let cleaned = raw.trim().trim_matches('"');
    let without_idx = cleaned
        .rsplit_once(',')
        .map(|(left, right)| {
            if right.trim().chars().all(|c| c.is_ascii_digit() || c == '-') {
                left
            } else {
                cleaned
            }
        })
        .unwrap_or(cleaned)
        .trim()
        .trim_matches('"');

    let p = PathBuf::from(without_idx);
    p.parent().map(|parent| parent.to_path_buf())
}

fn collect_fresh_path_dirs() -> Vec<PathBuf> {
    let mut raw_entries: Vec<String> = Vec::new();

    if let Some(hkcu_path) = reg_read_string(HKEY_CURRENT_USER, r"Environment", "Path") {
        raw_entries.push(hkcu_path);
    }
    if let Some(hklm_path) = reg_read_string(
        HKEY_LOCAL_MACHINE,
        r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment",
        "Path",
    ) {
        raw_entries.push(hklm_path);
    }
    if let Ok(proc_path) = std::env::var("PATH") {
        raw_entries.push(proc_path);
    }

    let mut seen = HashSet::new();
    let mut dirs = Vec::new();
    for block in raw_entries {
        for part in block.split(';') {
            let expanded = expand_env_vars(part.trim().trim_matches('"'));
            let cleaned = expanded.trim().trim_end_matches(['\\', '/']).to_string();
            if cleaned.is_empty() {
                continue;
            }
            let key = cleaned.to_lowercase();
            if seen.insert(key) {
                dirs.push(PathBuf::from(cleaned));
            }
        }
    }
    dirs
}

pub fn detect_app(spec: &AppSpec, custom_dir_hint: Option<&str>) -> DetectionStatus {
    // Layer 1: Registry Uninstall Keys (HKCU & HKLM)
    for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        for subkey in spec.uninstall_reg_subkeys {
            let candidate_dir = reg_read_string(root, subkey, "InstallLocation")
                .map(|s| PathBuf::from(s.trim().trim_matches('"')))
                .or_else(|| {
                    reg_read_string(root, subkey, "DisplayIcon")
                        .and_then(|icon| parse_display_icon_dir(&icon))
                });

            if let Some(dir) = candidate_dir {
                if let Some((ver, install_dir, exe_path)) = verify_install_dir(&dir, spec) {
                    let final_ver = if ver == "Đã cài" {
                        reg_read_string(root, subkey, "DisplayVersion").unwrap_or(ver)
                    } else {
                        ver
                    };
                    return DetectionStatus::Installed {
                        version: final_ver,
                        install_dir,
                        exe_path,
                        method: "Windows Registry".into(),
                    };
                }
            }
        }
    }

    // Layer 2: Custom Hint & Known Standard Directories
    let mut dir_candidates: Vec<PathBuf> = Vec::new();
    if let Some(hint) = custom_dir_hint {
        let trimmed = hint.trim().trim_matches('"');
        if !trimmed.is_empty() {
            dir_candidates.push(PathBuf::from(expand_env_vars(trimmed)));
        }
    }
    for std_dir in spec.standard_dirs {
        let expanded = expand_env_vars(std_dir);
        if !expanded.trim().is_empty() {
            dir_candidates.push(PathBuf::from(expanded));
        }
    }

    let mut checked = HashSet::new();
    for dir in dir_candidates {
        let key = dir.to_string_lossy().to_lowercase();
        if !checked.insert(key) {
            continue;
        }
        if let Some((ver, install_dir, exe_path)) = verify_install_dir(&dir, spec) {
            return DetectionStatus::Installed {
                version: ver,
                install_dir,
                exe_path,
                method: "Thư mục cài đặt".into(),
            };
        }
    }

    // Layer 3: Fresh PATH Scan (Registry HKCU/HKLM + Process PATH)
    for p in collect_fresh_path_dirs() {
        let root_candidate = if p
            .file_name()
            .and_then(|n| n.to_str())
            .map(|n| n.eq_ignore_ascii_case("bin"))
            .unwrap_or(false)
        {
            p.parent().map(|parent| parent.to_path_buf()).unwrap_or_else(|| p.clone())
        } else {
            p.clone()
        };

        let is_matching_folder = root_candidate
            .file_name()
            .and_then(|n| n.to_str())
            .map(|n| n.eq_ignore_ascii_case(spec.folder_leaf_name))
            .unwrap_or(false);

        let has_cli = !spec.cli_shim_rel_paths.is_empty()
            && (p.join(spec.cli_cmd).is_file() || p.join(spec.exe_rel_path).is_file());
        let has_exe_in_path = p.join(spec.exe_rel_path).is_file();

        if has_cli || has_exe_in_path || is_matching_folder {
            if let Some((ver, install_dir, exe_path)) = verify_install_dir(&root_candidate, spec) {
                return DetectionStatus::Installed {
                    version: ver,
                    install_dir,
                    exe_path,
                    method: "Biến môi trường PATH".into(),
                };
            }
            if has_cli {
                let shim = if p.join(spec.cli_cmd).is_file() {
                    p.join(spec.cli_cmd)
                } else {
                    p.join(spec.exe_rel_path)
                };
                if let Some(ver) = run_cli_version(&shim) {
                    return DetectionStatus::Installed {
                        version: ver,
                        install_dir: root_candidate.to_string_lossy().to_string(),
                        exe_path: shim.to_string_lossy().to_string(),
                        method: "Biến môi trường PATH".into(),
                    };
                }
            }
        }
    }

    DetectionStatus::NotInstalled
}

pub fn check_winget_version() -> Option<String> {
    let output = Command::new("winget")
        .arg("--version")
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;

    if !output.status.success() {
        return None;
    }

    let ver = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if ver.is_empty() {
        None
    } else {
        Some(ver)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_json_string_field() {
        let sample = r#"{
            "name": "code-oss",
            "version": "1.96.2",
            "main": "./out/main.js"
        }"#;
        assert_eq!(
            extract_json_string_field(sample, "version"),
            Some("1.96.2".to_string())
        );
        assert_eq!(extract_json_string_field(sample, "missing"), None);
    }

    #[test]
    fn test_expand_env_vars() {
        std::env::set_var("LAPTOP_SETUP_TEST_VAR", r"C:\TestBase");
        let expanded = expand_env_vars(r"%LAPTOP_SETUP_TEST_VAR%\Programs\Microsoft VS Code");
        assert_eq!(expanded, r"C:\TestBase\Programs\Microsoft VS Code");
    }

    #[test]
    fn test_normalize_selected_install_dir() {
        assert_eq!(
            normalize_selected_install_dir(r"C:\Resources\Applications", "Microsoft VS Code"),
            r"C:\Resources\Applications\Microsoft VS Code"
        );
        assert_eq!(
            normalize_selected_install_dir(
                r"C:\Resources\Applications\Microsoft VS Code\",
                "Microsoft VS Code"
            ),
            r"C:\Resources\Applications\Microsoft VS Code"
        );
        assert_eq!(
            normalize_selected_install_dir("   ", "Microsoft VS Code"),
            ""
        );
    }
}
