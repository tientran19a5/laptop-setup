use super::{spawn_os_worker, EventBus, WorkerEvent};
use crate::catalog::AppSpec;
use crate::detector::CREATE_NO_WINDOW;
use std::collections::HashMap;
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

static UPGRADE_CHECK_IN_FLIGHT: AtomicBool = AtomicBool::new(false);

struct UpgradeCheckResetGuard;

impl Drop for UpgradeCheckResetGuard {
    fn drop(&mut self) {
        UPGRADE_CHECK_IN_FLIGHT.store(false, Ordering::SeqCst);
    }
}

pub fn is_valid_available_version(v: &str) -> bool {
    let trimmed = v.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("unknown")
        || trimmed.chars().any(char::is_whitespace)
    {
        return false;
    }
    let stripped = trimmed.strip_prefix('v').or_else(|| trimmed.strip_prefix('V')).unwrap_or(trimmed);
    stripped
        .chars()
        .next()
        .map(|c| c.is_ascii_digit())
        .unwrap_or(false)
}

fn parse_numeric_segments(ver: &str) -> Option<Vec<u64>> {
    let clean = ver
        .trim()
        .trim_start_matches(['v', 'V'])
        .split(['-', '+'])
        .next()?;
    if clean.is_empty() {
        return None;
    }
    let mut segs = Vec::new();
    for part in clean.split('.') {
        let num = part.parse::<u64>().ok()?;
        segs.push(num);
    }
    Some(segs)
}

/// Returns `true` if `available_ver` is strictly newer than `installed_ver` (or differs when non-numeric).
pub fn is_upgrade_newer(installed_ver: &str, available_ver: &str) -> bool {
    let inst = installed_ver.trim().trim_start_matches(['v', 'V']);
    let avail = available_ver.trim().trim_start_matches(['v', 'V']);
    if avail.is_empty()
        || inst.is_empty()
        || inst.eq_ignore_ascii_case("unknown")
        || avail.eq_ignore_ascii_case("unknown")
        || inst.eq_ignore_ascii_case(avail)
    {
        return false;
    }

    if let (Some(mut i_segs), Some(mut a_segs)) =
        (parse_numeric_segments(inst), parse_numeric_segments(avail))
    {
        let max_len = i_segs.len().max(a_segs.len());
        i_segs.resize(max_len, 0);
        a_segs.resize(max_len, 0);
        return a_segs > i_segs;
    }

    !inst.eq_ignore_ascii_case(avail)
}

fn matches_winget_id(token: &str, winget_id: &str) -> bool {
    let tok_lower = token.to_ascii_lowercase();
    let id_lower = winget_id.to_ascii_lowercase();
    tok_lower == id_lower || tok_lower == format!("{}.exe", id_lower)
}

/// Parses `winget upgrade --source winget` stdout into a map of `app_id -> available_version`.
pub fn parse_winget_upgrades_output(stdout: &str, apps: &[AppSpec]) -> HashMap<String, String> {
    let mut result = HashMap::new();
    let mut saw_separator = false;

    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !saw_separator {
            if trimmed.len() >= 20 && trimmed.chars().all(|c| c == '-') {
                saw_separator = true;
            }
            continue;
        }

        let tokens: Vec<&str> = trimmed.split_whitespace().collect();
        if tokens.len() < 3 {
            continue;
        }

        let matched = apps.iter().find_map(|spec| {
            let wid = spec.winget_id.trim();
            if wid.is_empty() || wid.eq_ignore_ascii_case("fnm") {
                return None;
            }
            let pos = tokens.iter().position(|tok| matches_winget_id(tok, wid))?;
            Some((spec.id, pos))
        });

        let Some((app_id, id_pos)) = matched else {
            continue;
        };
        let trailing = &tokens[id_pos + 1..];
        if trailing.len() < 2 {
            continue;
        }

        let last = trailing[trailing.len() - 1];
        let available = if last.eq_ignore_ascii_case("winget")
            || last.eq_ignore_ascii_case("msstore")
        {
            if trailing.len() < 3 {
                continue;
            }
            trailing[trailing.len() - 2]
        } else {
            last
        };

        if is_valid_available_version(available) {
            let clean = available.trim().trim_start_matches(['v', 'V']);
            result.insert(app_id.to_string(), clean.to_string());
        }
    }

    result
}

/// Runs a read-only `winget upgrade` check in the background to flag installed apps with newer versions.
pub fn check_winget_upgrades_async(bus: EventBus) {
    if cfg!(test) {
        return;
    }
    if UPGRADE_CHECK_IN_FLIGHT
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return;
    }

    spawn_os_worker(move || {
        let _reset = UpgradeCheckResetGuard;
        let out = Command::new("winget")
            .args([
                "upgrade",
                "--source",
                "winget",
                "--accept-source-agreements",
                "--disable-interactivity",
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .output();

        let Ok(output) = out else {
            return;
        };
        let stdout = String::from_utf8_lossy(&output.stdout);
        let upgrades = parse_winget_upgrades_output(&stdout, crate::catalog::APPS);
        bus.push(WorkerEvent::UpgradesChecked(upgrades));
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::APPS;

    #[test]
    fn test_parse_winget_upgrades_output_real_and_source_column() {
        let sample = r#"
Name                                                         Id                                Version              Available
----------------------------------------------------------------------------------------------------------------------------------------
Google Chrome                                                Google.Chrome.EXE                 159.0.8154.110       159.0.8154.113
Microsoft Teams                                              Microsoft.Teams                   26213.1006.5014.9784 26334.1703.5459.7547
starship                                                     Starship.Starship                 1.28.0               1.28.1
Git                                                          Git.Git                           < 2.50.0             2.56.1.2       winget
Visual Studio Code                                           Microsoft.VisualStudioCode        Unknown              1.99.0         winget
WinRAR                                                       RARLab.WinRAR                     7.20.0               Unknown        winget
8 upgrades available.
"#;
        let map = parse_winget_upgrades_output(sample, APPS);
        assert_eq!(map.get("chrome").map(String::as_str), Some("159.0.8154.113"));
        assert_eq!(map.get("starship").map(String::as_str), Some("1.28.1"));
        assert_eq!(map.get("git").map(String::as_str), Some("2.56.1.2"));
        assert_eq!(map.get("vscode").map(String::as_str), Some("1.99.0"));
        assert!(!map.contains_key("winrar"), "Unknown available version must be ignored");
        assert!(!map.contains_key("nodejs"));
    }

    #[test]
    fn test_parse_winget_upgrades_output_handles_empty_or_localized() {
        assert!(parse_winget_upgrades_output("No installed package found matching input criteria.", APPS).is_empty());
        let localized = "\
Tên              ID                         Phiên bản   Có sẵn      Nguồn
--------------------------------------------------------------------------
Telegram Desktop Telegram.TelegramDesktop   7.5.0       7.5.3       winget
1 nâng cấp có sẵn.
";
        let map = parse_winget_upgrades_output(localized, APPS);
        assert_eq!(map.get("telegram").map(String::as_str), Some("7.5.3"));
    }

    #[test]
    fn test_is_upgrade_newer() {
        assert!(is_upgrade_newer("1.28.0", "1.28.1"));
        assert!(is_upgrade_newer("159.0.8154.110", "159.0.8154.113"));
        assert!(is_upgrade_newer("v1.2.3", "1.2.4"));
        assert!(!is_upgrade_newer("1.28.0", "1.28.0.0"));
        assert!(!is_upgrade_newer("1.28.1", "1.28.0"));
        assert!(!is_upgrade_newer("unknown", "1.28.1"));
        assert!(!is_upgrade_newer("1.28.1", "unknown"));
        assert!(!is_upgrade_newer("1.28.1", ""));
    }
}
