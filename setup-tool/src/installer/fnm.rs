use super::{command_error, EventBus, WorkerEvent};
use crate::catalog::{AppSpec, APPS};
use crate::detector::{detect_app, is_corepack_pnpm_shim, DetectionStatus, CREATE_NO_WINDOW};
use std::collections::HashMap;
use std::ffi::OsStr;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

pub(super) fn finalize_fnm_post_install(spec: &AppSpec, verified: &DetectionStatus, bus: &EventBus) {
    if spec.id != "fnm" || !verified.is_installed() {
        return;
    }

    match crate::terminal_setup::ensure_pwsh_fnm_profile(
        &crate::terminal_setup::resolve_pwsh_profile_path(),
    ) {
        Ok(true) => bus.push(WorkerEvent::Log(crate::tr!(
            "✔ Đã bật fnm trong PowerShell profile; mở lại PowerShell để sử dụng.",
            "✔ Enabled fnm in the PowerShell profile; restart PowerShell to use it."
        ))),
        Ok(false) => bus.push(WorkerEvent::Log(crate::tr!(
            "ℹ PowerShell profile đã cấu hình fnm.",
            "ℹ The PowerShell profile already configures fnm."
        ))),
        Err(err) => bus.push(WorkerEvent::Log(crate::tr!(
            "⚠ Đã cài fnm nhưng chưa cấu hình được PowerShell profile: {}",
            "⚠ fnm installed, but the PowerShell profile could not be configured: {}",
            err
        ))),
    }
}

fn normalize_fnm_node_version(raw_version: Option<&str>) -> Result<String, String> {
    let version = raw_version.unwrap_or("26").trim();
    if version.is_empty()
        || version.starts_with('-')
        || !version
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '/' | '_'))
    {
        return Err(crate::tr!(
            "Phiên bản Node.js không hợp lệ. Hãy nhập ví dụ 26 hoặc v26.15.1.",
            "Invalid Node.js version. Enter a value such as 26 or v26.15.1."
        ));
    }
    Ok(version.to_string())
}

fn fnm_install_args(version: &str) -> [String; 3] {
    ["install".into(), "--use".into(), version.to_string()]
}

fn fnm_environment_from_json(
    output: &[u8],
    inherited_path: Option<&OsStr>,
) -> Result<HashMap<String, String>, String> {
    let mut env: HashMap<String, String> = serde_json::from_slice(output)
        .map_err(|error| format!("Could not read fnm environment: {}", error))?;
    let multishell_path = env
        .get("FNM_MULTISHELL_PATH")
        .filter(|path| !path.trim().is_empty())
        .ok_or_else(|| "fnm env did not return FNM_MULTISHELL_PATH".to_string())?;

    let mut path_dirs = vec![PathBuf::from(multishell_path)];
    if let Some(inherited_path) = inherited_path {
        path_dirs.extend(std::env::split_paths(inherited_path));
    }
    let path = std::env::join_paths(path_dirs)
        .map_err(|error| format!("Could not prepare fnm PATH: {}", error))?;
    env.insert("PATH".into(), path.to_string_lossy().into_owned());
    Ok(env)
}

fn fnm_child_environment(fnm_exe: &Path) -> Result<HashMap<String, String>, String> {
    let output = Command::new(fnm_exe)
        .args(["env", "--json"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|error| format!("Could not run fnm env --json: {}", error))?;
    if !output.status.success() {
        return Err(command_error("fnm env --json", output));
    }
    fnm_environment_from_json(&output.stdout, std::env::var_os("PATH").as_deref())
}

fn fnm_message_is_windows_access_denied(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("os error 5") || lower.contains("access is denied")
}

fn fnm_output_is_windows_access_denied(output: &std::process::Output) -> bool {
    let message = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    fnm_message_is_windows_access_denied(&message)
}

fn run_fnm_install_with_retry(
    fnm_exe: &Path,
    fnm_env: &HashMap<String, String>,
    version: &str,
    spec: &AppSpec,
    bus: &EventBus,
) -> Result<std::process::Output, String> {
    let mut retried_file_lock = false;
    loop {
        let output = Command::new(fnm_exe)
            .args(fnm_install_args(version))
            .envs(fnm_env.iter())
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|error| format!("Could not run fnm: {}", error))?;

        if output.status.success()
            || retried_file_lock
            || !fnm_output_is_windows_access_denied(&output)
        {
            return Ok(output);
        }

        retried_file_lock = true;
        bus.push(WorkerEvent::Log(crate::tr!(
            "⚠ Windows đang giữ tệp Node vừa tải. Chờ 5 giây rồi thử lại fnm một lần.",
            "⚠ Windows is holding a newly downloaded Node file. Waiting 5 seconds, then retrying fnm once."
        )));
        bus.push(WorkerEvent::StatusUpdated {
            app_id: spec.id.to_string(),
            status: DetectionStatus::Installing {
                step: crate::tr!(
                    "Đang chờ Windows nhả tệp Node rồi thử lại...",
                    "Waiting for Windows to release the Node file before retrying..."
                ),
                percent: Some(92),
            },
        });
        std::thread::sleep(Duration::from_secs(5));
    }
}

pub(super) fn install_node_with_fnm(spec: &'static AppSpec, raw_version: Option<&str>, bus: &EventBus) {
    let version = match normalize_fnm_node_version(raw_version) {
        Ok(version) => version,
        Err(error) => {
            bus.push(WorkerEvent::Log(format!("✖ [{}] {}", spec.name, error)));
            bus.push(WorkerEvent::InstallFinished {
                app_id: spec.id.to_string(),
                status: DetectionStatus::Failed(error),
            });
            return;
        }
    };
    let Some(fnm_exe) = fnm_executable_path() else {
        let error = crate::tr!(
            "Cần cài fnm trước khi cài Node.js. Hãy cài fnm trong danh sách rồi thử lại.",
            "fnm is required to install Node.js. Install fnm from the app list, then try again."
        );
        bus.push(WorkerEvent::Log(format!("✖ [{}] {}", spec.name, error)));
        bus.push(WorkerEvent::InstallFinished {
            app_id: spec.id.to_string(),
            status: DetectionStatus::Failed(error),
        });
        return;
    };
    let fnm_env = match fnm_child_environment(&fnm_exe) {
        Ok(env) => env,
        Err(error) => {
            let error = crate::tr!(
                "Không khởi tạo được môi trường fnm: {}",
                "Could not initialize fnm environment: {}",
                error
            );
            bus.push(WorkerEvent::Log(format!("✖ [{}] {}", spec.name, error)));
            bus.push(WorkerEvent::InstallFinished {
                app_id: spec.id.to_string(),
                status: DetectionStatus::Failed(error),
            });
            return;
        }
    };

    bus.push(WorkerEvent::StatusUpdated {
        app_id: spec.id.to_string(),
        status: DetectionStatus::Installing {
            step: crate::tr!(
                "Đang cài Node.js {} bằng fnm...",
                "Installing Node.js {} through fnm...",
                version
            ),
            percent: Some(2),
        },
    });
    bus.push(WorkerEvent::Log(crate::tr!(
        "▶ Đang chạy fnm install --use {}...",
        "▶ Running fnm install --use {}...",
        version
    )));

    let output = match run_fnm_install_with_retry(&fnm_exe, &fnm_env, &version, spec, bus) {
        Ok(output) => output,
        Err(error) => {
            let error = crate::tr!(
                "Không chạy được fnm: {}",
                "Could not run fnm: {}",
                error
            );
            bus.push(WorkerEvent::Log(format!("✖ [{}] {}", spec.name, error)));
            bus.push(WorkerEvent::InstallFinished {
                app_id: spec.id.to_string(),
                status: DetectionStatus::Failed(error),
            });
            return;
        }
    };

    if !output.status.success() {
        let is_access_denied = fnm_output_is_windows_access_denied(&output);
        let error = command_error("fnm install", output);
        let error = if is_access_denied {
            crate::tr!(
                "Windows đã từ chối chuyển tệp Node vào thư mục fnm. Trình quét bảo mật có thể đang giữ tệp; hãy chờ rồi thử lại. Chi tiết: {}",
                "Windows denied moving the Node files into fnm's folder. A security scanner may be holding a file; wait and retry. Details: {}",
                error
            )
        } else {
            error
        };
        bus.push(WorkerEvent::Log(format!("✖ [{}] {}", spec.name, error)));
        bus.push(WorkerEvent::InstallFinished {
            app_id: spec.id.to_string(),
            status: DetectionStatus::Failed(error),
        });
        return;
    }

    let verified = detect_app(spec, None);
    if verified.is_installed() {
        let version = match &verified {
            DetectionStatus::Installed { version, .. } => version.as_str(),
            _ => "unknown",
        };
        bus.push(WorkerEvent::Log(crate::tr!(
            "✔ Node.js v{} đã được cài và đăng ký trong fnm.",
            "✔ Node.js v{} was installed and registered with fnm.",
            version
        )));
        bus.push(WorkerEvent::InstallFinished {
            app_id: spec.id.to_string(),
            status: verified,
        });
    } else {
        let error = crate::tr!(
            "fnm cài xong nhưng chưa tìm thấy phiên bản Node.js trong thư mục quản lý của fnm.",
            "fnm finished, but no Node.js version was found in fnm's managed versions."
        );
        bus.push(WorkerEvent::Log(format!("✖ [{}] {}", spec.name, error)));
        bus.push(WorkerEvent::InstallFinished {
            app_id: spec.id.to_string(),
            status: DetectionStatus::Failed(error),
        });
    }
}

fn fnm_executable_path() -> Option<PathBuf> {
    APPS
        .iter()
        .find(|spec| spec.id == "fnm")
        .and_then(|spec| match detect_app(spec, None) {
            DetectionStatus::Installed { exe_path, .. } if Path::new(&exe_path).is_file() => {
                Some(PathBuf::from(exe_path))
            }
            _ => None,
        })
}

pub(super) fn uninstall_fnm_node_version(version: &str) -> Result<(), String> {
    let fnm_exe = fnm_executable_path().unwrap_or_else(|| PathBuf::from("fnm.exe"));
    let output = Command::new(fnm_exe)
        .args(["uninstall", version])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|err| format!("Could not run fnm: {}", err))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(command_error("fnm uninstall", output))
    }
}

fn corepack_pnpm_dirs(exe_path: &Path) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(dir) = exe_path.parent() {
        candidates.push(dir.to_path_buf());
        if let Ok(node_path) = std::fs::canonicalize(dir.join("node.exe")) {
            if let Some(node_dir) = node_path.parent() {
                candidates.push(node_dir.to_path_buf());
            }
        }
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        let alias_dir = PathBuf::from(appdata).join("fnm").join("aliases").join("default");
        candidates.push(alias_dir.clone());
        if let Ok(node_path) = std::fs::canonicalize(alias_dir.join("node.exe")) {
            if let Some(node_dir) = node_path.parent() {
                candidates.push(node_dir.to_path_buf());
            }
        }
    }

    let mut unique = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for dir in candidates {
        let key = dir.to_string_lossy().to_ascii_lowercase();
        if seen.insert(key)
            && (is_corepack_pnpm_shim(&dir.join("pnpm.cmd"))
                || is_corepack_pnpm_shim(&dir.join("pnpm.ps1")))
            && dir.join("corepack.cmd").is_file()
        {
            unique.push(dir);
        }
    }
    unique
}

pub(super) fn uninstall_corepack_pnpm(exe_path: &Path) -> Result<(), String> {
    let dirs = corepack_pnpm_dirs(exe_path);
    if dirs.is_empty() {
        return Err("Could not find a Corepack install directory for the pnpm shim".into());
    }
    for dir in dirs {
        let corepack_cmd = dir.join("corepack.cmd");
        let output = Command::new("cmd.exe")
            .arg("/C")
            .arg(&corepack_cmd)
            .arg("disable")
            .arg("--install-directory")
            .arg(&dir)
            .arg("pnpm")
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|err| format!("Could not run Corepack: {}", err))?;
        if !output.status.success() {
            return Err(command_error("corepack disable pnpm", output));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_fnm_windows_access_denied_retry_matcher() {
        assert!(fnm_message_is_windows_access_denied(
            "Can't download the requested binary: Access is denied. (os error 5)"
        ));
        assert!(fnm_message_is_windows_access_denied(
            "拒绝访问 (os error 5)"
        ));
        assert!(!fnm_message_is_windows_access_denied(
            "error sending request for url"
        ));
    }

    #[test]
    fn test_fnm_environment_json_sets_multishell_path_before_inherited_path() {
        let fnm_env = fnm_environment_from_json(
            br#"{"FNM_DIR":"C:\\Users\\test\\AppData\\Roaming\\fnm","FNM_MULTISHELL_PATH":"C:\\Users\\test\\AppData\\Local\\fnm_multishells\\123"}"#,
            Some(OsStr::new(r"C:\Windows;C:\Tools")),
        )
        .unwrap();

        assert_eq!(
            fnm_env.get("FNM_DIR").map(String::as_str),
            Some(r"C:\Users\test\AppData\Roaming\fnm")
        );
        let paths: Vec<PathBuf> = std::env::split_paths(OsStr::new(fnm_env.get("PATH").unwrap()))
            .collect();
        assert_eq!(
            paths,
            [
                PathBuf::from(r"C:\Users\test\AppData\Local\fnm_multishells\123"),
                PathBuf::from(r"C:\Windows"),
                PathBuf::from(r"C:\Tools"),
            ]
        );
        assert!(fnm_environment_from_json(br#"{"FNM_DIR":"C:\\fnm"}"#, None).is_err());
    }

    #[test]
    fn test_fnm_node_version_and_install_args() {
        assert_eq!(normalize_fnm_node_version(None).unwrap(), "26");
        assert_eq!(
            normalize_fnm_node_version(Some(" v26.15.1 ")).unwrap(),
            "v26.15.1"
        );
        assert_eq!(normalize_fnm_node_version(Some("lts/iron")).unwrap(), "lts/iron");
        assert!(normalize_fnm_node_version(Some("--help")).is_err());
        assert!(normalize_fnm_node_version(Some("26; whoami")).is_err());
        assert_eq!(
            fnm_install_args("26"),
            ["install".to_string(), "--use".to_string(), "26".to_string()]
        );
    }
}