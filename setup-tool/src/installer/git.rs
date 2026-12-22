use super::{EventBus, WorkerEvent};
use crate::catalog::AppSpec;
use crate::detector::{DetectionStatus, CREATE_NO_WINDOW};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GitIdentity {
    pub user_name: Option<String>,
    pub user_email: Option<String>,
}

#[derive(Debug, Clone, Copy)]
pub enum GitConfigScope<'a> {
    Global,
    #[allow(dead_code)]
    File(&'a Path),
}

pub fn validate_git_identity(
    raw_name: &str,
    raw_email: &str,
    require_any: bool,
) -> Result<(Option<String>, Option<String>), String> {
    let name = raw_name.trim();
    let email = raw_email.trim();

    if name.chars().any(|c| c.is_control()) {
        return Err(crate::tr!(
            "Tên Git (user.name) chứa ký tự điều khiển không hợp lệ.",
            "Git user.name contains invalid control characters."
        ));
    }
    if email.chars().any(|c| c.is_control()) {
        return Err(crate::tr!(
            "Email Git (user.email) chứa ký tự điều khiển không hợp lệ.",
            "Git user.email contains invalid control characters."
        ));
    }

    if !email.is_empty() {
        let valid_email = !email.contains(char::is_whitespace)
            && email.split('@').count() == 2
            && email
                .split_once('@')
                .map(|(local, domain)| {
                    !local.is_empty()
                        && !domain.is_empty()
                        && domain.contains('.')
                        && !domain.starts_with('.')
                        && !domain.ends_with('.')
                })
                .unwrap_or(false);
        if !valid_email {
            return Err(crate::tr!(
                "Email Git không đúng định dạng (ví dụ: ten@example.com).",
                "Git email is invalid (for example: name@example.com)."
            ));
        }
    }

    let name_opt = if name.is_empty() {
        None
    } else {
        Some(name.to_string())
    };
    let email_opt = if email.is_empty() {
        None
    } else {
        Some(email.to_string())
    };

    if require_any && name_opt.is_none() && email_opt.is_none() {
        return Err(crate::tr!(
            "Vui lòng nhập ít nhất user.name hoặc user.email để lưu.",
            "Please enter at least user.name or user.email to save."
        ));
    }

    Ok((name_opt, email_opt))
}

fn push_scope_args<'a>(args: &mut Vec<&'a str>, scope: GitConfigScope<'a>) {
    match scope {
        GitConfigScope::Global => args.push("--global"),
        GitConfigScope::File(p) => {
            args.push("--file");
            args.push(p.to_str().unwrap_or(""));
        }
    }
}

fn read_git_config_key(git_exe: &Path, scope: GitConfigScope<'_>, key: &str) -> Option<String> {
    let mut args = vec!["config"];
    push_scope_args(&mut args, scope);
    args.extend(["--get", "--", key]);

    let out = Command::new(git_exe)
        .args(&args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let val = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if val.is_empty() {
        None
    } else {
        Some(val)
    }
}

pub fn read_git_identity(git_exe: &Path, scope: GitConfigScope<'_>) -> GitIdentity {
    GitIdentity {
        user_name: read_git_config_key(git_exe, scope, "user.name"),
        user_email: read_git_config_key(git_exe, scope, "user.email"),
    }
}

fn write_git_config_key(
    git_exe: &Path,
    scope: GitConfigScope<'_>,
    key: &str,
    val: &str,
) -> Result<(), String> {
    let mut args = vec!["config"];
    push_scope_args(&mut args, scope);
    args.extend(["--replace-all", "--", key, val]);

    let out = Command::new(git_exe)
        .args(&args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| {
            crate::tr!(
                "Không chạy được git.exe: {}",
                "Could not execute git.exe: {}",
                e
            )
        })?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            crate::tr!(
                "git config thất bại (mã {:?})",
                "git config failed (code {:?})",
                out.status.code()
            )
        } else {
            stderr
        });
    }
    Ok(())
}

pub fn apply_git_identity(
    git_exe: &Path,
    name: Option<&str>,
    email: Option<&str>,
    scope: GitConfigScope<'_>,
) -> Result<GitIdentity, String> {
    if let Some(n) = name {
        write_git_config_key(git_exe, scope, "user.name", n)?;
    }
    if let Some(e) = email {
        write_git_config_key(git_exe, scope, "user.email", e)?;
    }
    Ok(read_git_identity(git_exe, scope))
}

pub fn query_git_identity_async(git_exe: PathBuf, bus: EventBus) {
    std::thread::spawn(move || {
        let identity = read_git_identity(&git_exe, GitConfigScope::Global);
        bus.push(WorkerEvent::GitIdentityLoaded(identity));
    });
}

pub fn save_git_identity_async(
    git_exe: PathBuf,
    name: Option<String>,
    email: Option<String>,
    bus: EventBus,
) {
    std::thread::spawn(move || {
        match apply_git_identity(
            &git_exe,
            name.as_deref(),
            email.as_deref(),
            GitConfigScope::Global,
        ) {
            Ok(updated) => {
                bus.push(WorkerEvent::Log(crate::tr!(
                    "✔ [Git] Đã lưu cấu hình toàn cục: user.name=\"{}\", user.email=\"{}\"",
                    "✔ [Git] Saved global identity: user.name=\"{}\", user.email=\"{}\"",
                    updated.user_name.as_deref().unwrap_or("—"),
                    updated.user_email.as_deref().unwrap_or("—")
                )));
                bus.push(WorkerEvent::GitConfigSaveFinished(Ok(updated)));
            }
            Err(err) => {
                bus.push(WorkerEvent::Log(format!("✖ [Git] {}", err)));
                bus.push(WorkerEvent::GitConfigSaveFinished(Err(err)));
            }
        }
    });
}

pub(super) fn finalize_git_post_install(
    spec: &AppSpec,
    verified: &DetectionStatus,
    git_cfg: &Option<(Option<String>, Option<String>)>,
    bus: &EventBus,
) {
    if spec.id != "git" {
        return;
    }
    let DetectionStatus::Installed { ref exe_path, .. } = verified else {
        return;
    };
    let git_exe = Path::new(exe_path);
    if let Some((name_opt, email_opt)) = git_cfg {
        if name_opt.is_some() || email_opt.is_some() {
            match apply_git_identity(
                git_exe,
                name_opt.as_deref(),
                email_opt.as_deref(),
                GitConfigScope::Global,
            ) {
                Ok(updated) => {
                    bus.push(WorkerEvent::Log(crate::tr!(
                        "✔ [Git] Đã cấu hình toàn cục: user.name=\"{}\", user.email=\"{}\"",
                        "✔ [Git] Global identity configured: user.name=\"{}\", user.email=\"{}\"",
                        updated.user_name.as_deref().unwrap_or("—"),
                        updated.user_email.as_deref().unwrap_or("—")
                    )));
                    bus.push(WorkerEvent::GitConfigSaveFinished(Ok(updated)));
                }
                Err(err) => {
                    bus.push(WorkerEvent::Log(crate::tr!(
                        "⚠ [Git] Đã cài Git nhưng chưa lưu được git config: {}",
                        "⚠ [Git] Git installed, but failed to save git config: {}",
                        err
                    )));
                    bus.push(WorkerEvent::GitIdentityLoaded(read_git_identity(
                        git_exe,
                        GitConfigScope::Global,
                    )));
                }
            }
            return;
        }
    }
    bus.push(WorkerEvent::GitIdentityLoaded(read_git_identity(
        git_exe,
        GitConfigScope::Global,
    )));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::APPS;
    use crate::detector::detect_app;
    use crate::installer::TempDirGuard;
    use std::fs;

    #[test]
    fn test_validate_git_identity() {
        assert_eq!(
            validate_git_identity("  Trần Tiên  ", " tien@example.com ", false).unwrap(),
            (
                Some("Trần Tiên".to_string()),
                Some("tien@example.com".to_string())
            )
        );
        assert_eq!(
            validate_git_identity("Tien", "12345+user@users.noreply.github.com", true).unwrap(),
            (
                Some("Tien".to_string()),
                Some("12345+user@users.noreply.github.com".to_string())
            )
        );
        assert_eq!(validate_git_identity("  ", "  ", false).unwrap(), (None, None));
        assert!(validate_git_identity("", "", true).is_err());

        for bad_email in [
            "not-an-email",
            "a b@example.com",
            "@domain.com",
            "user@",
            "a@b@c.com",
            "user@nodot",
        ] {
            assert!(
                validate_git_identity("Tien", bad_email, false).is_err(),
                "expected error for email '{}'",
                bad_email
            );
        }
        assert!(validate_git_identity("Bad\nName", "tien@example.com", false).is_err());
    }

    #[test]
    fn test_apply_and_read_git_identity_with_temp_file() {
        let Some(git_spec) = APPS.iter().find(|a| a.id == "git") else {
            return;
        };
        let DetectionStatus::Installed { exe_path, .. } = detect_app(git_spec, None) else {
            return;
        };
        let temp_dir = TempDirGuard::create("laptop-setup-gitcfg-test");
        let cfg_path = temp_dir.join("gitconfig");
        let git_exe = Path::new(&exe_path);

        let initial = apply_git_identity(
            git_exe,
            Some("Trần Văn Tiên"),
            Some("tien@example.com"),
            GitConfigScope::File(&cfg_path),
        )
        .expect("apply initial git config");
        assert_eq!(initial.user_name.as_deref(), Some("Trần Văn Tiên"));
        assert_eq!(initial.user_email.as_deref(), Some("tien@example.com"));

        let read_back = read_git_identity(git_exe, GitConfigScope::File(&cfg_path));
        assert_eq!(read_back, initial);

        let updated = apply_git_identity(
            git_exe,
            None,
            Some("new-tien@example.com"),
            GitConfigScope::File(&cfg_path),
        )
        .expect("update email");
        assert_eq!(updated.user_name.as_deref(), Some("Trần Văn Tiên"));
        assert_eq!(updated.user_email.as_deref(), Some("new-tien@example.com"));
        let _ = fs::remove_dir_all(&temp_dir);
    }
}