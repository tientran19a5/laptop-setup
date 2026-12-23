use super::{EventBus, WorkerEvent};
use crate::win32::{
    get_special_folder_path, run_elevated_and_wait, ElevatedRunError,
    CSIDL_COMMON_DESKTOPDIRECTORY, CSIDL_DESKTOPDIRECTORY,
};
use std::collections::HashSet;
use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

fn normalize_path_key(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let stripped = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
    stripped.trim_end_matches(['\\', '/']).to_lowercase()
}

pub fn desktop_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let mut seen = HashSet::new();
    for csidl in [CSIDL_DESKTOPDIRECTORY, CSIDL_COMMON_DESKTOPDIRECTORY] {
        if let Some(dir) = get_special_folder_path(csidl) {
            if dir.is_dir() {
                let key = normalize_path_key(&dir);
                if !key.is_empty() && seen.insert(key) {
                    dirs.push(dir);
                }
            }
        }
    }
    dirs
}

pub fn is_desktop_shortcut_file(path: &Path) -> bool {
    if path.is_dir() {
        return false;
    }
    matches!(
        path.extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref(),
        Some("lnk" | "url")
    )
}

pub fn is_allowed_desktop_shortcut_path(path: &Path, allowed_dirs: &[PathBuf]) -> bool {
    let raw = path.to_string_lossy();
    if raw
        .split(['\\', '/'])
        .any(|seg| seg == "." || seg == "..")
    {
        return false;
    }
    if path
        .components()
        .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return false;
    }
    if !is_desktop_shortcut_file(path) {
        return false;
    }
    let Some(parent) = path.parent() else {
        return false;
    };
    let parent_key = normalize_path_key(parent);
    allowed_dirs
        .iter()
        .any(|dir| normalize_path_key(dir) == parent_key)
}

/// Properly quotes a Windows command-line argument according to `CommandLineToArgvW` rules.
pub fn quote_windows_arg(arg: &str) -> String {
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        match ch {
            '\\' => {
                backslashes += 1;
            }
            '"' => {
                for _ in 0..backslashes * 2 + 1 {
                    out.push('\\');
                }
                out.push('"');
                backslashes = 0;
            }
            _ => {
                for _ in 0..backslashes {
                    out.push('\\');
                }
                backslashes = 0;
                out.push(ch);
            }
        }
    }
    for _ in 0..backslashes * 2 {
        out.push('\\');
    }
    out.push('"');
    out
}

pub struct DesktopShortcutSnapshot {
    dirs: Vec<PathBuf>,
    before: HashSet<String>,
}

impl DesktopShortcutSnapshot {
    pub fn capture() -> Self {
        Self::capture_in_dirs(desktop_dirs())
    }

    pub fn capture_in_dirs(dirs: Vec<PathBuf>) -> Self {
        let mut before = HashSet::new();
        for dir in &dirs {
            if let Ok(entries) = fs::read_dir(dir) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if is_desktop_shortcut_file(&path) {
                        before.insert(normalize_path_key(&path));
                    }
                }
            }
        }
        Self { dirs, before }
    }

    pub fn find_new_shortcuts(&self) -> Vec<PathBuf> {
        let mut created = Vec::new();
        for dir in &self.dirs {
            if let Ok(entries) = fs::read_dir(dir) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if is_desktop_shortcut_file(&path)
                        && !self.before.contains(&normalize_path_key(&path))
                    {
                        created.push(path);
                    }
                }
            }
        }
        created.sort();
        created
    }
}

struct DirectRemoveResult {
    removed: Vec<PathBuf>,
    needs_elevation: Vec<PathBuf>,
    failed: Vec<(PathBuf, String)>,
}

fn remove_shortcuts_directly(paths: &[PathBuf]) -> DirectRemoveResult {
    let mut result = DirectRemoveResult {
        removed: Vec::new(),
        needs_elevation: Vec::new(),
        failed: Vec::new(),
    };
    for path in paths {
        match fs::remove_file(path) {
            Ok(()) => result.removed.push(path.clone()),
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) if e.kind() == ErrorKind::PermissionDenied || e.raw_os_error() == Some(5) => {
                result.needs_elevation.push(path.clone());
            }
            Err(e) => result.failed.push((path.clone(), e.to_string())),
        }
    }
    result
}

pub fn cleanup_new_desktop_shortcuts(
    snapshot: &DesktopShortcutSnapshot,
    app_name: &str,
    bus: &EventBus,
) {
    let new_shortcuts = snapshot.find_new_shortcuts();
    if new_shortcuts.is_empty() {
        return;
    }

    let mut res = remove_shortcuts_directly(&new_shortcuts);
    if !res.needs_elevation.is_empty() {
        bus.push(WorkerEvent::Log(crate::tr!(
            "ℹ [{}] Đang yêu cầu quyền Quản trị viên (UAC) để xóa {} icon ngoài Desktop công cộng...",
            "ℹ [{}] Requesting Administrator permission (UAC) to remove {} Public Desktop shortcut(s)...",
            app_name,
            res.needs_elevation.len()
        )));

        let elevated_err = match std::env::current_exe() {
            Ok(cur_exe) => {
                let mut params = String::from("--remove-desktop-shortcuts");
                for p in &res.needs_elevation {
                    params.push(' ');
                    params.push_str(&quote_windows_arg(&p.to_string_lossy()));
                }
                match run_elevated_and_wait(&cur_exe.to_string_lossy(), &params, None, 30_000) {
                    Ok(_) => None,
                    Err(ElevatedRunError::Cancelled) => Some(crate::tr!(
                        "Đã hủy cấp quyền Quản trị viên (UAC)",
                        "Administrator permission (UAC) was cancelled"
                    )),
                    Err(ElevatedRunError::TimedOut) => Some(crate::tr!(
                        "Quá thời gian chờ quyền Quản trị viên (UAC)",
                        "Elevated shortcut cleanup timed out"
                    )),
                    Err(ElevatedRunError::Failed(msg)) => Some(msg),
                }
            }
            Err(e) => Some(e.to_string()),
        };

        let pending = std::mem::take(&mut res.needs_elevation);
        for path in pending {
            if !path.exists() {
                res.removed.push(path);
            } else {
                let reason = elevated_err.clone().unwrap_or_else(|| {
                    crate::tr!("Tệp vẫn còn tồn tại", "File still exists")
                });
                res.failed.push((path, reason));
            }
        }
    }

    if !res.removed.is_empty() {
        let names: Vec<String> = res
            .removed
            .iter()
            .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
            .collect();
        bus.push(WorkerEvent::Log(crate::tr!(
            "ℹ [{}] Đã xóa {} icon ngoài Desktop: {}",
            "ℹ [{}] Removed {} Desktop shortcut(s): {}",
            app_name,
            res.removed.len(),
            names.join(", ")
        )));
    }

    if !res.failed.is_empty() {
        let details: Vec<String> = res
            .failed
            .iter()
            .map(|(p, reason)| {
                let name = p
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| p.to_string_lossy().to_string());
                format!("{} ({})", name, reason)
            })
            .collect();
        bus.push(WorkerEvent::Log(crate::tr!(
            "⚠ [{}] Chưa thể xóa một số icon ngoài Desktop: {}",
            "⚠ [{}] Could not remove some Desktop shortcut(s): {}",
            app_name,
            details.join(", ")
        )));
    }
}

fn remove_allowed_shortcuts_in_dirs(raw_paths: &[String], allowed_dirs: &[PathBuf]) -> i32 {
    let mut all_ok = true;
    for raw in raw_paths {
        let path = Path::new(raw);
        if !is_allowed_desktop_shortcut_path(path, allowed_dirs) {
            all_ok = false;
            continue;
        }
        if path.exists() {
            if let Err(e) = fs::remove_file(path) {
                if e.kind() != ErrorKind::NotFound {
                    all_ok = false;
                }
            }
        }
    }
    if all_ok {
        0
    } else {
        1
    }
}

pub fn run_elevated_remove_desktop_shortcuts(raw_paths: &[String]) -> i32 {
    let allowed = desktop_dirs();
    remove_allowed_shortcuts_in_dirs(raw_paths, &allowed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::installer::TempDirGuard;

    #[test]
    fn test_is_desktop_shortcut_file_filters_extensions() {
        let base = TempDirGuard::create("laptop-setup-shortcut-ext");
        let dir = base.join("folder.lnk");
        fs::create_dir_all(&dir).unwrap();
        assert!(!is_desktop_shortcut_file(&dir));

        for name in ["app.lnk", "App.LNK", "game.url", "Game.URL"] {
            let p = base.join(name);
            fs::write(&p, b"test").unwrap();
            assert!(is_desktop_shortcut_file(&p), "expected true for {name}");
        }
        for name in ["notes.txt", "desktop.ini", "tool.exe", "README"] {
            let p = base.join(name);
            fs::write(&p, b"test").unwrap();
            assert!(!is_desktop_shortcut_file(&p), "expected false for {name}");
        }
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_is_allowed_desktop_shortcut_path_blocks_traversal_and_other_dirs() {
        let allowed = vec![
            PathBuf::from(r"C:\Users\Tien\Desktop"),
            PathBuf::from(r"C:\Users\Public\Desktop"),
        ];
        assert!(is_allowed_desktop_shortcut_path(
            Path::new(r"C:\Users\Tien\Desktop\Visual Studio Code.lnk"),
            &allowed
        ));
        assert!(is_allowed_desktop_shortcut_path(
            Path::new(r"C:\Users\Public\Desktop\Steam.url"),
            &allowed
        ));
        assert!(!is_allowed_desktop_shortcut_path(
            Path::new(r"C:\Users\Tien\Desktop\..\Downloads\evil.lnk"),
            &allowed
        ));
        assert!(!is_allowed_desktop_shortcut_path(
            Path::new(r"C:\Users\Tien\Desktop\.\app.lnk"),
            &allowed
        ));
        assert!(!is_allowed_desktop_shortcut_path(
            Path::new(r"C:\Users\Tien\Desktop\Subdir\app.lnk"),
            &allowed
        ));
        assert!(!is_allowed_desktop_shortcut_path(
            Path::new(r"C:\Users\Tien\Documents\app.lnk"),
            &allowed
        ));
        assert!(!is_allowed_desktop_shortcut_path(
            Path::new(r"C:\Users\Tien\Desktop\notes.txt"),
            &allowed
        ));
    }

    #[test]
    fn test_quote_windows_arg_handles_spaces_quotes_and_backslashes() {
        assert_eq!(
            quote_windows_arg(r"C:\Users\Public\Desktop\My App.lnk"),
            r#""C:\Users\Public\Desktop\My App.lnk""#
        );
        assert_eq!(
            quote_windows_arg(r#"C:\Path With\"Quote\"\"#),
            r#""C:\Path With\\\"Quote\\\"\\""#
        );
    }

    #[test]
    fn test_snapshot_finds_and_removes_only_new_shortcuts_preserving_existing_and_regular_files() {
        let base = TempDirGuard::create("laptop-setup-shortcut-snap");
        let user_desktop = base.join("UserDesktop");
        let public_desktop = base.join("PublicDesktop");
        let other_dir = base.join("Other");
        fs::create_dir_all(&user_desktop).unwrap();
        fs::create_dir_all(&public_desktop).unwrap();
        fs::create_dir_all(&other_dir).unwrap();

        let existing_lnk = user_desktop.join("Existing.lnk");
        let existing_url = public_desktop.join("ExistingGame.url");
        let other_lnk = other_dir.join("KeepMe.lnk");
        fs::write(&existing_lnk, b"old-lnk").unwrap();
        fs::write(&existing_url, b"old-url").unwrap();
        fs::write(&other_lnk, b"other-lnk").unwrap();

        let snapshot =
            DesktopShortcutSnapshot::capture_in_dirs(vec![user_desktop.clone(), public_desktop.clone()]);

        let new_lnk = user_desktop.join("NewApp.lnk");
        let new_url = public_desktop.join("NewGame.URL");
        let new_txt = user_desktop.join("notes.txt");
        let new_ini = public_desktop.join("desktop.ini");
        fs::write(&new_lnk, b"new-lnk").unwrap();
        fs::write(&new_url, b"new-url").unwrap();
        fs::write(&new_txt, b"notes").unwrap();
        fs::write(&new_ini, b"ini").unwrap();

        let found = snapshot.find_new_shortcuts();
        assert_eq!(found.len(), 2);
        assert!(found.contains(&new_lnk));
        assert!(found.contains(&new_url));

        let direct = remove_shortcuts_directly(&found);
        assert_eq!(direct.removed.len(), 2);
        assert!(direct.needs_elevation.is_empty());
        assert!(direct.failed.is_empty());
        assert!(!new_lnk.exists());
        assert!(!new_url.exists());
        assert!(existing_lnk.exists());
        assert!(existing_url.exists());
        assert!(new_txt.exists());
        assert!(new_ini.exists());

        // Also test elevated helper validation & removal against allowed dirs.
        let new_elevated_lnk = public_desktop.join("Elevated.lnk");
        fs::write(&new_elevated_lnk, b"elev").unwrap();
        let allowed = vec![user_desktop, public_desktop];
        assert_eq!(
            remove_allowed_shortcuts_in_dirs(
                &[new_elevated_lnk.to_string_lossy().to_string()],
                &allowed
            ),
            0
        );
        assert!(!new_elevated_lnk.exists());

        // Disallowed path outside allowed dirs must be rejected and untouched.
        assert_eq!(
            remove_allowed_shortcuts_in_dirs(
                &[other_lnk.to_string_lossy().to_string()],
                &allowed
            ),
            1
        );
        assert!(other_lnk.exists());

        let _ = fs::remove_dir_all(&base);
    }
}
