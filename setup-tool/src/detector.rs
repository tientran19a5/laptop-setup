use crate::catalog::{AppSpec, InstallerKind};
use crate::win32::{
    enumerate_appx_packages, enumerate_uninstall_entries, expand_env_vars, read_exe_file_version,
    reg_read_string, AppxPackageEntry, UninstallEntry, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE,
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
    QueuedUninstall,
    Uninstalling {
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
                | DetectionStatus::QueuedUninstall
                | DetectionStatus::Uninstalling { .. }
        )
    }
}

/// Extracts a top-level JSON string field like `"version": "1.96.2"` using `serde_json`.
pub fn extract_json_string_field(json: &str, key: &str) -> Option<String> {
    serde_json::from_str::<serde_json::Value>(json)
        .ok()?
        .as_object()?
        .get(key)?
        .as_str()
        .map(str::to_string)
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

pub fn read_dist_info_version(dir: &Path, subdirs: &[&str], pkg: &str) -> Option<String> {
    let prefix = format!("{}-", pkg.to_ascii_lowercase());
    const SUFFIX: &str = ".dist-info";

    for &sub in subdirs {
        let Ok(entries) = fs::read_dir(dir.join(sub)) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name_str) = name.to_str() else {
                continue;
            };
            let lower = name_str.to_ascii_lowercase();
            if lower.starts_with(&prefix) && lower.ends_with(SUFFIX) {
                let ver_start = prefix.len();
                let ver_end = name_str.len() - SUFFIX.len();
                if ver_end > ver_start {
                    let ver = name_str[ver_start..ver_end].trim();
                    if ver.chars().next().map(|c| c.is_ascii_digit()).unwrap_or(false) {
                        return Some(ver.to_string());
                    }
                }
            }
        }
    }
    None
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
    if let Some((subdirs, pkg)) = spec.dist_info_pkg {
        if let Some(ver) = read_dist_info_version(dir, subdirs, pkg) {
            return Some(ver);
        }
    }
    None
}

pub fn parse_cli_version_line(stdout: &str) -> Option<String> {
    let first_line = stdout.lines().find(|l| !l.trim().is_empty())?.trim();
    for token in first_line.split_whitespace() {
        let ver = token.trim_start_matches('v');
        if ver.chars().next().map(|c| c.is_ascii_digit()).unwrap_or(false) && ver.contains('.') {
            return Some(ver.to_string());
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
    parse_cli_version_line(&stdout)
}

fn parse_numeric_version_key(raw: &str) -> Vec<u64> {
    raw.trim()
        .split('.')
        .map(|seg| seg.parse::<u64>().unwrap_or(0))
        .collect()
}

fn is_squirrel_app_dir_name(name: &str) -> bool {
    name.len() > 4 && name[..4].eq_ignore_ascii_case("app-")
}

fn resolve_discord_version(exe_path: &Path, app_dir: Option<&Path>) -> String {
    read_exe_file_version(exe_path)
        .or_else(|| {
            app_dir
                .and_then(|d| d.file_name())
                .and_then(|n| n.to_str())
                .filter(|n| is_squirrel_app_dir_name(n))
                .map(|n| n[4..].trim())
                .filter(|v| v.chars().next().map(|c| c.is_ascii_digit()).unwrap_or(false))
                .map(str::to_string)
        })
        .unwrap_or_else(|| "unknown".to_string())
}

fn verify_squirrel_discord_dir(dir: &Path) -> Option<(String, String, String)> {
    if dir.is_file() {
        let is_discord_exe = dir
            .file_name()
            .and_then(|n| n.to_str())
            .map(|n| n.eq_ignore_ascii_case("Discord.exe"))
            .unwrap_or(false);
        if !is_discord_exe {
            return None;
        }
        let exe_dir = dir.parent()?;
        let is_in_app_dir = exe_dir
            .file_name()
            .and_then(|n| n.to_str())
            .map(is_squirrel_app_dir_name)
            .unwrap_or(false);
        let root_dir = if is_in_app_dir {
            exe_dir.parent().unwrap_or(exe_dir)
        } else {
            exe_dir
        };
        if root_dir.join(".dead").exists() {
            return None;
        }
        let ver = resolve_discord_version(dir, is_in_app_dir.then_some(exe_dir));
        return Some((
            ver,
            root_dir.to_string_lossy().to_string(),
            dir.to_string_lossy().to_string(),
        ));
    }

    if !dir.is_dir() {
        return None;
    }

    let dir_is_app = dir
        .file_name()
        .and_then(|n| n.to_str())
        .map(is_squirrel_app_dir_name)
        .unwrap_or(false);
    if dir_is_app {
        let direct_exe = dir.join("Discord.exe");
        if !direct_exe.is_file() {
            return None;
        }
        let parent = dir.parent();
        if parent.is_some_and(|p| p.join(".dead").exists()) {
            return None;
        }
        let install_dir = match parent {
            Some(p) if p.join("Update.exe").is_file() => p,
            _ => dir,
        };
        let ver = resolve_discord_version(&direct_exe, Some(dir));
        return Some((
            ver,
            install_dir.to_string_lossy().to_string(),
            direct_exe.to_string_lossy().to_string(),
        ));
    }

    if dir.join(".dead").exists() {
        return None;
    }

    let mut candidates: Vec<(Vec<u64>, String, PathBuf, PathBuf)> = Vec::new();
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let sub = entry.path();
            if !sub.is_dir() {
                continue;
            }
            let Some(name) = sub.file_name().and_then(|n| n.to_str()).map(str::to_string) else {
                continue;
            };
            if !is_squirrel_app_dir_name(&name) {
                continue;
            }
            let exe = sub.join("Discord.exe");
            if exe.is_file() {
                let key = parse_numeric_version_key(&name[4..]);
                candidates.push((key, name, sub, exe));
            }
        }
    }

    candidates.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    if let Some((_, _, app_dir, exe)) = candidates.into_iter().next() {
        let ver = resolve_discord_version(&exe, Some(&app_dir));
        return Some((
            ver,
            dir.to_string_lossy().to_string(),
            exe.to_string_lossy().to_string(),
        ));
    }

    let direct_exe = dir.join("Discord.exe");
    if direct_exe.is_file() {
        let ver = resolve_discord_version(&direct_exe, None);
        return Some((
            ver,
            dir.to_string_lossy().to_string(),
            direct_exe.to_string_lossy().to_string(),
        ));
    }

    None
}

fn verify_install_dir(dir: &Path, spec: &AppSpec) -> Option<(String, String, String)> {
    if spec.id == "discord" {
        return verify_squirrel_discord_dir(dir);
    }
    let expected_exe_name = Path::new(spec.exe_rel_path)
        .file_name()
        .and_then(|name| name.to_str());
    let direct_exe_path = dir.is_file()
        && dir
            .file_name()
            .and_then(|name| name.to_str())
            .zip(expected_exe_name)
            .map(|(actual, expected)| actual.eq_ignore_ascii_case(expected))
            .unwrap_or(false);
    let install_dir = if direct_exe_path {
        dir.parent()?
    } else {
        dir
    };
    let exe = if direct_exe_path {
        dir.to_path_buf()
    } else {
        install_dir.join(spec.exe_rel_path)
    };
    if exe.is_file() {
        let ver = read_version_from_dir(install_dir, spec)
            .or_else(|| read_exe_file_version(&exe))
            .or_else(|| {
                spec.cli_shim_rel_paths
                    .iter()
                    .map(|rel| install_dir.join(rel))
                    .find(|p| p.is_file())
                    .and_then(|p| run_cli_version(&p))
            })
            .unwrap_or_else(|| "unknown".to_string());

        return Some((
            ver,
            install_dir.to_string_lossy().to_string(),
            exe.to_string_lossy().to_string(),
        ));
    }

    for rel in spec.cli_shim_rel_paths {
        let shim = install_dir.join(rel);
        if shim.is_file() {
            if let Some(ver) =
                read_version_from_dir(install_dir, spec).or_else(|| run_cli_version(&shim))
            {
                return Some((
                    ver,
                    install_dir.to_string_lossy().to_string(),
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

pub fn matches_uninstall_prefix(display_name: &str, prefixes: &[&str]) -> bool {
    let trimmed = display_name.trim();
    let lower = trimmed.to_ascii_lowercase();
    prefixes.iter().any(|&prefix| {
        let p = prefix.to_ascii_lowercase();
        if !lower.starts_with(&p) {
            return false;
        }
        matches!(
            lower.as_bytes().get(p.len()),
            None | Some(&b' ') | Some(&b'-') | Some(&b'(')
        )
    })
}

pub struct ScanContext {
    path_dirs: Vec<PathBuf>,
    uninstall_entries: Vec<UninstallEntry>,
    appx_packages: Vec<AppxPackageEntry>,
}

impl ScanContext {
    pub fn capture() -> Self {
        Self {
            path_dirs: collect_fresh_path_dirs(),
            uninstall_entries: enumerate_uninstall_entries(),
            appx_packages: enumerate_appx_packages(),
        }
    }
}

fn detect_layer1a_exact_keys(spec: &AppSpec) -> Option<DetectionStatus> {
    for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        for subkey in spec.uninstall_reg_subkeys {
            let candidate_dir = reg_read_string(root, subkey, "InstallLocation")
                .map(|s| PathBuf::from(s.trim().trim_matches('"').trim_end_matches(['\\', '/'])))
                .or_else(|| {
                    reg_read_string(root, subkey, "DisplayIcon")
                        .and_then(|icon| parse_display_icon_dir(&icon))
                });

            if let Some(dir) = candidate_dir {
                if let Some((ver, install_dir, exe_path)) = verify_install_dir(&dir, spec) {
                    let final_ver = if ver == "unknown" {
                        reg_read_string(root, subkey, "DisplayVersion").unwrap_or(ver)
                    } else {
                        ver
                    };
                    return Some(DetectionStatus::Installed {
                        version: final_ver,
                        install_dir,
                        exe_path,
                        method: "registry".into(),
                    });
                }
            }
        }
    }
    None
}

fn detect_layer1b_entries(spec: &AppSpec, entries: &[UninstallEntry]) -> Option<DetectionStatus> {
    if spec.uninstall_name_prefixes.is_empty() {
        return None;
    }
    for entry in entries {
        if !matches_uninstall_prefix(&entry.display_name, spec.uninstall_name_prefixes) {
            continue;
        }
        let candidate_dir = entry
            .install_location
            .as_deref()
            .map(|s| PathBuf::from(s.trim().trim_matches('"').trim_end_matches(['\\', '/'])))
            .or_else(|| {
                entry
                    .display_icon
                    .as_deref()
                    .and_then(parse_display_icon_dir)
            });

        if let Some(dir) = candidate_dir {
            if let Some((ver, install_dir, exe_path)) = verify_install_dir(&dir, spec) {
                let final_ver = if ver == "unknown" {
                    entry.display_version.clone().unwrap_or(ver)
                } else {
                    ver
                };
                return Some(DetectionStatus::Installed {
                    version: final_ver,
                    install_dir,
                    exe_path,
                    method: "registry".into(),
                });
            }
        }
    }
    None
}

fn detect_layer1c_appx(spec: &AppSpec, appx_packages: &[AppxPackageEntry]) -> Option<DetectionStatus> {
    if spec.appx_package_prefixes.is_empty() {
        return None;
    }
    for pkg in appx_packages {
        let full_lower = pkg.full_name.to_ascii_lowercase();
        let matches = spec
            .appx_package_prefixes
            .iter()
            .any(|p| full_lower.starts_with(&p.to_ascii_lowercase()));
        if !matches {
            continue;
        }
        let dir = PathBuf::from(&pkg.root_folder);
        if let Some((ver, install_dir, exe_path)) = verify_install_dir(&dir, spec) {
            let final_ver = if !pkg.version.is_empty() {
                pkg.version.clone()
            } else {
                ver
            };
            return Some(DetectionStatus::Installed {
                version: final_ver,
                install_dir,
                exe_path,
                method: "msix".into(),
            });
        }
    }
    None
}

fn detect_layer2_dirs(spec: &AppSpec, custom_dir_hint: Option<&str>) -> Option<DetectionStatus> {
    let mut dir_candidates: Vec<PathBuf> = Vec::new();
    // MSIX packages are registered by Windows (layer 1c). Their folders under `WindowsApps` can linger
    // on disk after removal, so an auto-filled folder hint must never count as proof of installation.
    let hint_allowed = !matches!(
        spec.installer_kind,
        InstallerKind::Msix
            | InstallerKind::WingetOnly
            | InstallerKind::FnmNode
            | InstallerKind::InteractiveExe
    );
    if let Some(hint) = custom_dir_hint.filter(|_| hint_allowed) {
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
            return Some(DetectionStatus::Installed {
                version: ver,
                install_dir,
                exe_path,
                method: "directory".into(),
            });
        }
    }
    None
}

pub(crate) fn is_fnm_managed_node_path(path: &Path) -> bool {
    let normalized = path.to_string_lossy().replace('/', "\\").to_ascii_lowercase();
    normalized.contains("\\node-versions\\") || normalized.contains("\\aliases\\default\\")
}

fn fnm_root_dir() -> Option<PathBuf> {
    std::env::var_os("FNM_DIR")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("APPDATA")
                .filter(|value| !value.is_empty())
                .map(|appdata| PathBuf::from(appdata).join("fnm"))
        })
}

fn installed_fnm_node_status(spec: &AppSpec, dir: &Path) -> Option<DetectionStatus> {
    let (version, install_dir, exe_path) = verify_install_dir(dir, spec)?;
    Some(DetectionStatus::Installed {
        version,
        install_dir,
        exe_path,
        method: "fnm".into(),
    })
}

fn detect_fnm_node_with_root(spec: &AppSpec, fnm_root: Option<&Path>) -> Option<DetectionStatus> {
    let root = fnm_root?;
    if let Some(status) = installed_fnm_node_status(spec, &root.join("aliases").join("default")) {
        return Some(status);
    }

    let versions_dir = root.join("node-versions");
    let mut install_dirs: Vec<(PathBuf, Option<std::time::SystemTime>)> = fs::read_dir(versions_dir)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let version_dir = entry.path();
            if !version_dir.is_dir() {
                return None;
            }
            let install_dir = version_dir.join("installation");
            let modified = entry.metadata().ok().and_then(|meta| meta.modified().ok());
            Some((install_dir, modified))
        })
        .collect();
    install_dirs.sort_by_key(|a| std::cmp::Reverse(a.1));
    install_dirs
        .into_iter()
        .find_map(|(dir, _)| installed_fnm_node_status(spec, &dir))
}

fn detect_fnm_node(spec: &AppSpec) -> Option<DetectionStatus> {
    detect_fnm_node_with_root(spec, fnm_root_dir().as_deref())
}

pub(crate) fn is_corepack_pnpm_shim(path: &Path) -> bool {
    let is_script = path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("ps1"))
        .unwrap_or(false);
    if !is_script {
        return false;
    }

    fs::read_to_string(path)
        .map(|contents| {
            let contents = contents.to_ascii_lowercase();
            contents.contains("corepack") && contents.contains("pnpm")
        })
        .unwrap_or(false)
}

fn detect_layer3_path(spec: &AppSpec, path_dirs: &[PathBuf]) -> Option<DetectionStatus> {
    for p in path_dirs {
        let root_candidate = if p
            .file_name()
            .and_then(|n| n.to_str())
            .map(|n| n.eq_ignore_ascii_case("bin") || n.eq_ignore_ascii_case("cmd"))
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
            && (spec.cli_shim_rel_paths.iter().any(|rel| p.join(rel).is_file())
                || p.join(spec.cli_cmd).is_file()
                || p.join(spec.exe_rel_path).is_file());
        let has_exe_in_path = p.join(spec.exe_rel_path).is_file();

        if has_cli || has_exe_in_path || is_matching_folder {
            if let Some((ver, install_dir, exe_path)) = verify_install_dir(&root_candidate, spec) {
                return Some(DetectionStatus::Installed {
                    version: ver,
                    install_dir,
                    exe_path,
                    method: "path".into(),
                });
            }
            if has_cli {
                let shim = if p.join(spec.cli_cmd).is_file() {
                    p.join(spec.cli_cmd)
                } else {
                    p.join(spec.exe_rel_path)
                };
                if let Some(ver) = run_cli_version(&shim) {
                    return Some(DetectionStatus::Installed {
                        version: ver,
                        install_dir: root_candidate.to_string_lossy().to_string(),
                        exe_path: shim.to_string_lossy().to_string(),
                        method: "path".into(),
                    });
                }
            }
        }
    }
    None
}

pub fn detect_app_with_ctx(
    spec: &AppSpec,
    custom_dir_hint: Option<&str>,
    ctx: &ScanContext,
) -> DetectionStatus {
    if matches!(spec.installer_kind, InstallerKind::FnmNode) {
        return detect_fnm_node(spec).unwrap_or(DetectionStatus::NotInstalled);
    }
    detect_layer1a_exact_keys(spec)
        .or_else(|| detect_layer1b_entries(spec, &ctx.uninstall_entries))
        .or_else(|| detect_layer1c_appx(spec, &ctx.appx_packages))
        .or_else(|| detect_layer2_dirs(spec, custom_dir_hint))
        .or_else(|| detect_layer3_path(spec, &ctx.path_dirs))
        .unwrap_or(DetectionStatus::NotInstalled)
}

pub fn detect_app(spec: &AppSpec, custom_dir_hint: Option<&str>) -> DetectionStatus {
    if matches!(spec.installer_kind, InstallerKind::FnmNode) {
        return detect_fnm_node(spec).unwrap_or(DetectionStatus::NotInstalled);
    }
    detect_layer1a_exact_keys(spec)
        .or_else(|| detect_layer2_dirs(spec, custom_dir_hint))
        .or_else(|| {
            let entries = enumerate_uninstall_entries();
            detect_layer1b_entries(spec, &entries)
        })
        .or_else(|| {
            let appx = enumerate_appx_packages();
            detect_layer1c_appx(spec, &appx)
        })
        .or_else(|| {
            let path_dirs = collect_fresh_path_dirs();
            detect_layer3_path(spec, &path_dirs)
        })
        .unwrap_or(DetectionStatus::NotInstalled)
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

    #[test]
    fn test_extract_json_string_field_ignores_nested_shadowing() {
        let sample = r#"{
            "dependencies": { "version": "0.0.1" },
            "version": "1.96.2"
        }"#;
        assert_eq!(
            extract_json_string_field(sample, "version"),
            Some("1.96.2".to_string())
        );
    }

    #[test]
    fn test_read_dist_info_version_matches_exact_package() {
        let tmp = std::env::temp_dir().join(format!("laptop-setup-distinfo-{}", std::process::id()));
        let app_dir = tmp.join("app");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(app_dir.join("anki_audio-0.2.4.dist-info")).unwrap();
        fs::create_dir_all(app_dir.join("anki-26.11.dist-info")).unwrap();

        let ver = read_dist_info_version(&tmp, &["app", "app_packages"], "anki");
        let _ = fs::remove_dir_all(&tmp);
        assert_eq!(ver, Some("26.11".to_string()));
    }

    #[test]
    fn test_matches_uninstall_display_name_word_boundary() {
        assert!(matches_uninstall_prefix("Anki", &["Anki"]));
        assert!(matches_uninstall_prefix("Anki 26.11", &["Anki"]));
        assert!(matches_uninstall_prefix("Anki (x64)", &["Anki"]));
        assert!(!matches_uninstall_prefix("AnkiDroid", &["Anki"]));
        assert!(!matches_uninstall_prefix("AnkiConnect", &["Anki"]));
    }

    #[test]
    fn test_msix_spec_ignores_leftover_dir_hint() {
        static MSIX_SPEC: AppSpec = AppSpec {
            id: "test_msix",
            name: "Test Msix",
            icon_svg: "",
            publisher: "Test",
            category: "Test",
            category_en: "Test",
            description: "Test",
            description_en: "Test",
            winget_id: "Test.Msix",
            default_custom_dir: r"C:\Installers\TestMsix",
            folder_leaf_name: "TestMsix",
            uninstall_reg_subkeys: &[],
            uninstall_name_prefixes: &[],
            appx_package_prefixes: &["Test.Msix_"],
            standard_dirs: &[],
            exe_rel_path: "msixapp.exe",
            cli_shim_rel_paths: &[],
            cli_cmd: "",
            package_json_rel_path: None,
            dist_info_pkg: None,
            github_latest_asset: None,
            direct_download_urls: &[],
            installer_filename: "t.msixbundle",
            installer_kind: InstallerKind::Msix,
        };

        let tmp = std::env::temp_dir().join(format!("laptop-setup-msix-left-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        fs::write(tmp.join("msixapp.exe"), b"MZ").unwrap();

        let hint = tmp.to_string_lossy().to_string();
        let res = detect_layer2_dirs(&MSIX_SPEC, Some(&hint));
        let _ = fs::remove_dir_all(&tmp);
        assert!(res.is_none(), "leftover MSIX folder must not count as installed");
    }

    #[test]
    fn test_antigravity_detects_its_actual_executable_name() {
        let spec = crate::catalog::APPS
            .iter()
            .find(|spec| spec.id == "antigravity")
            .expect("Antigravity App must exist in the catalog");
        assert!(spec
            .standard_dirs
            .iter()
            .any(|dir| dir.eq_ignore_ascii_case(r"%LOCALAPPDATA%\Programs\antigravity")));
        assert!(spec
            .uninstall_reg_subkeys
            .contains(&r"Software\Microsoft\Windows\CurrentVersion\Uninstall\121a0be4-63bd-531e-acf8-fc3924c7e984"));

        let tmp = std::env::temp_dir().join(format!(
            "laptop-setup-antigravity-detect-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        fs::write(tmp.join("Antigravity.exe"), b"MZ").unwrap();

        let display_icon = format!("{},0", tmp.join("Antigravity.exe").display());
        let registry_entry = crate::win32::UninstallEntry {
            subkey_name: "121a0be4-63bd-531e-acf8-fc3924c7e984".to_string(),
            is_hklm: false,
            display_name: "Antigravity 2.42.0".to_string(),
            publisher: Some("Google".to_string()),
            display_version: Some("2.42.0".to_string()),
            install_location: None,
            display_icon: Some(display_icon),
            uninstall_string: None,
            quiet_uninstall_string: None,
            windows_installer: false,
        };
        let registry_detected = detect_layer1b_entries(spec, &[registry_entry]);
        assert!(matches!(
            registry_detected,
            Some(DetectionStatus::Installed { version, method, .. })
                if version == "2.42.0" && method == "registry"
        ));

        let hint = tmp.to_string_lossy().to_string();
        let detected = detect_layer2_dirs(spec, Some(&hint));
        let _ = fs::remove_dir_all(&tmp);

        assert!(
            detected.is_some(),
            "Antigravity.exe in an install directory should count as installed"
        );
    }

    #[test]
    fn test_obsidian_detects_registry_and_install_dir() {
        let spec = crate::catalog::APPS
            .iter()
            .find(|spec| spec.id == "obsidian")
            .expect("Obsidian must exist in the catalog");
        assert!(spec
            .standard_dirs
            .iter()
            .any(|dir| dir.eq_ignore_ascii_case(r"%LOCALAPPDATA%\Programs\obsidian")));
        assert!(spec
            .uninstall_reg_subkeys
            .contains(&r"Software\Microsoft\Windows\CurrentVersion\Uninstall\bd400747-f0c1-5638-a859-982036102edf"));

        let tmp = std::env::temp_dir().join(format!(
            "laptop-setup-obsidian-detect-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        fs::write(tmp.join("Obsidian.exe"), b"MZ").unwrap();

        let display_icon = format!("{},0", tmp.join("Obsidian.exe").display());
        let registry_entry = crate::win32::UninstallEntry {
            subkey_name: "bd400747-f0c1-5638-a859-982036102edf".to_string(),
            is_hklm: false,
            display_name: "Obsidian 1.15.1".to_string(),
            publisher: Some("Obsidian".to_string()),
            display_version: Some("1.15.1".to_string()),
            install_location: None,
            display_icon: Some(display_icon),
            uninstall_string: None,
            quiet_uninstall_string: None,
            windows_installer: false,
        };
        let registry_detected = detect_layer1b_entries(spec, &[registry_entry]);
        assert!(matches!(
            registry_detected,
            Some(DetectionStatus::Installed { version, method, .. })
                if version == "1.15.1" && method == "registry"
        ));

        let hint = tmp.to_string_lossy().to_string();
        let detected = detect_layer2_dirs(spec, Some(&hint));
        let _ = fs::remove_dir_all(&tmp);

        assert!(
            detected.is_some(),
            "Obsidian.exe in an install directory should count as installed"
        );
    }

    #[test]
    fn test_parse_cli_version_line() {
        assert_eq!(parse_cli_version_line("1.151.0\r\n"), Some("1.151.0".to_string()));
        assert_eq!(
            parse_cli_version_line("git version 2.56.1.windows.2\n"),
            Some("2.56.1.windows.2".to_string())
        );
        assert_eq!(parse_cli_version_line("no version here"), None);
    }

    #[test]
    fn test_fnm_multishell_path_to_system_node_is_not_detected_as_installed() {
        let tmp = std::env::temp_dir()
            .join(format!("laptop-setup-fnm-node-{}", std::process::id()))
            .join("fnm_multishells")
            .join("test-session");
        let _ = fs::remove_dir_all(tmp.parent().unwrap().parent().unwrap());
        fs::create_dir_all(&tmp).unwrap();
        fs::write(tmp.join("node.exe"), b"MZ").unwrap();

        let spec = crate::catalog::APPS
            .iter()
            .find(|spec| spec.id == "nodejs")
            .expect("Node.js App must exist in the catalog");
        let detected = detect_fnm_node_with_root(spec, None);
        assert!(!is_fnm_managed_node_path(&tmp));
        assert!(is_fnm_managed_node_path(Path::new(
            r"C:\Users\test\AppData\Roaming\fnm\aliases\default\node.exe"
        )));
        assert!(detected.is_none());
        let _ = fs::remove_dir_all(tmp.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn test_fnm_node_detection_ignores_unmanaged_multishell_and_finds_installed_version() {
        let tmp = std::env::temp_dir().join(format!(
            "laptop-setup-fnm-root-detect-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        let multishell_dir = tmp.join("fnm_multishells").join("test-session");
        let fnm_root = tmp.join("fnm");
        let fnm_install = fnm_root
            .join("node-versions")
            .join("v26.15.1")
            .join("installation");
        fs::create_dir_all(&multishell_dir).unwrap();
        fs::create_dir_all(&fnm_install).unwrap();
        fs::write(multishell_dir.join("node.exe"), b"MZ").unwrap();
        fs::write(fnm_install.join("node.exe"), b"MZ").unwrap();

        let spec = crate::catalog::APPS
            .iter()
            .find(|spec| spec.id == "nodejs")
            .expect("Node.js App must exist in the catalog");
        assert!(!is_fnm_managed_node_path(&multishell_dir));
        assert!(detect_fnm_node_with_root(spec, Some(&tmp)).is_none());
        assert!(matches!(
            detect_fnm_node_with_root(spec, Some(&fnm_root)),
            Some(DetectionStatus::Installed { install_dir, method, .. })
                if install_dir.ends_with(r"v26.15.1\installation") && method == "fnm"
        ));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_detects_pnpm_cmd_shim_from_path() {
        let tmp = std::env::temp_dir().join(format!(
            "laptop-setup-corepack-pnpm-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let shim = tmp.join("pnpm.cmd");
        fs::write(&shim, "@echo off\r\necho 12.26.0\r\n").unwrap();

        let spec = crate::catalog::APPS
            .iter()
            .find(|spec| spec.id == "pnpm")
            .expect("pnpm App must exist in the catalog");
        let detected = detect_layer3_path(spec, std::slice::from_ref(&tmp));
        assert!(matches!(
            detected,
            Some(DetectionStatus::Installed { version, exe_path, .. })
                if version == "12.26.0" && exe_path.ends_with("pnpm.cmd")
        ));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_identifies_corepack_pnpm_shims() {
        let tmp = std::env::temp_dir().join(format!(
            "laptop-setup-corepack-shim-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let cmd = tmp.join("pnpm.cmd");
        let ps1 = tmp.join("pnpm.ps1");
        let standalone = tmp.join("pnpm-standalone.cmd");
        fs::write(&cmd, "@node %~dp0\\node_modules\\corepack\\dist\\pnpm.js %*\r\n").unwrap();
        fs::write(&ps1, "node $PSScriptRoot/node_modules/corepack/dist/pnpm.js @args\n").unwrap();
        fs::write(&standalone, "@node .\\pnpm.cjs %*\r\n").unwrap();

        assert!(is_corepack_pnpm_shim(&cmd));
        assert!(is_corepack_pnpm_shim(&ps1));
        assert!(!is_corepack_pnpm_shim(&standalone));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_discord_ignores_dead_tombstone_with_leftover_update_exe() {
        let spec = crate::catalog::APPS
            .iter()
            .find(|s| s.id == "discord")
            .expect("discord in catalog");
        let tmp = std::env::temp_dir().join(format!("laptop-setup-discord-dead-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        fs::write(tmp.join(".dead"), b"").unwrap();
        fs::write(tmp.join("SquirrelSetup.log"), b"log").unwrap();
        fs::write(tmp.join("Update.exe"), b"MZ").unwrap();

        let mut isolated_spec = *spec;
        isolated_spec.standard_dirs = &[];
        let hint = tmp.to_string_lossy().to_string();
        assert!(verify_install_dir(&tmp, &isolated_spec).is_none());
        assert!(detect_layer2_dirs(&isolated_spec, Some(&hint)).is_none());
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_discord_ignores_orphan_update_exe_without_app_dir() {
        let spec = crate::catalog::APPS
            .iter()
            .find(|s| s.id == "discord")
            .expect("discord in catalog");
        let tmp = std::env::temp_dir().join(format!("laptop-setup-discord-orphan-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        fs::write(tmp.join("Update.exe"), b"MZ").unwrap();

        assert!(verify_install_dir(&tmp, spec).is_none());
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_discord_detects_latest_app_subdir_and_version() {
        let spec = crate::catalog::APPS
            .iter()
            .find(|s| s.id == "discord")
            .expect("discord in catalog");
        let tmp = std::env::temp_dir().join(format!("laptop-setup-discord-latest-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let old_dir = tmp.join("app-1.0.9174");
        let new_dir = tmp.join("app-1.0.10000");
        fs::create_dir_all(&old_dir).unwrap();
        fs::create_dir_all(&new_dir).unwrap();
        fs::write(tmp.join("Update.exe"), b"MZ").unwrap();
        fs::write(old_dir.join("Discord.exe"), b"MZ").unwrap();
        fs::write(new_dir.join("Discord.exe"), b"MZ").unwrap();

        let detected = verify_install_dir(&tmp, spec).expect("should detect Discord");
        assert_eq!(detected.0, "1.0.10000");
        assert_eq!(detected.1, tmp.to_string_lossy().to_string());
        assert_eq!(
            detected.2,
            new_dir.join("Discord.exe").to_string_lossy().to_string()
        );
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_discord_dead_marker_overrides_leftover_locked_app_dir() {
        let spec = crate::catalog::APPS
            .iter()
            .find(|s| s.id == "discord")
            .expect("discord in catalog");
        let tmp = std::env::temp_dir().join(format!("laptop-setup-discord-dead-app-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let app_dir = tmp.join("app-1.0.9175");
        fs::create_dir_all(&app_dir).unwrap();
        fs::write(tmp.join(".dead"), b"").unwrap();
        fs::write(app_dir.join("Discord.exe"), b"MZ").unwrap();

        assert!(verify_install_dir(&tmp, spec).is_none());
        assert!(verify_install_dir(&app_dir, spec).is_none());
        assert!(verify_install_dir(&app_dir.join("Discord.exe"), spec).is_none());
        let _ = fs::remove_dir_all(&tmp);
    }
}
