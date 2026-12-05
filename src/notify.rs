//! System notification when a background backup fails, so a broken schedule does not go unnoticed.
//! Only the launchd agent notifies (see `is_background`); runs started by hand already show
//! their error. To avoid a notification every hour for the same problem, the last failure is
//! kept next to the log and the same error is announced again only after a day.

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

/// Set in the agent's environment by `schedule::plist`.
pub const BACKGROUND_ENV: &str = "ARCHIVIST_BACKGROUND";

/// Same error announced again after this many seconds.
const REPEAT_AFTER: u64 = 24 * 3600;

/// Is this process the background agent (not a run started by hand)?
pub fn is_background() -> bool {
    std::env::var(BACKGROUND_ENV).map(|v| v == "1").unwrap_or(false)
        // agents installed before this flag existed: launchd sets the job label here
        || std::env::var("XPC_SERVICE_NAME").ok().is_some_and(|v| v == crate::schedule::label())
}

fn state_path() -> Option<PathBuf> {
    crate::schedule::log_dir().map(|d| d.join("last-failure"))
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Last recorded failure: (unix time it was last announced, message).
pub fn parse_state(txt: &str) -> Option<(u64, String)> {
    let (t, m) = txt.split_once('\t')?;
    Some((t.trim().parse().ok()?, m.trim_end().to_string()))
}

/// Should a failure with `msg` be announced, given the previous one?
pub fn should_announce(prev: Option<&(u64, String)>, msg: &str, now: u64) -> bool {
    match prev {
        None => true,
        Some((t, m)) => m != msg || now.saturating_sub(*t) >= REPEAT_AFTER,
    }
}

/// Message of the current unresolved background failure, if any (for the app and `schedule status`).
pub fn current_failure() -> Option<String> {
    let txt = std::fs::read_to_string(state_path()?).ok()?;
    parse_state(&txt).map(|(_, m)| m)
}

/// A background backup failed with `msg`.
pub fn backup_failed(msg: &str) {
    let Some(p) = state_path() else { return };
    let prev = std::fs::read_to_string(&p).ok().and_then(|t| parse_state(&t));
    let t = now();
    if !should_announce(prev.as_ref(), msg, t) {
        return;
    }
    let one_line = msg.split_whitespace().collect::<Vec<_>>().join(" ");
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(&p, format!("{t}\t{one_line}\n"));
    show(&tr!("notify.failed_title"), &tr!("notify.failed_body", m = truncate(&one_line, 180)));
}

/// A background backup succeeded: clear the failure and say so if one had been announced.
pub fn backup_succeeded() {
    let Some(p) = state_path() else { return };
    if std::fs::remove_file(&p).is_ok() {
        show(&tr!("notify.recovered_title"), &tr!("notify.recovered_body"));
    }
}

pub fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut t: String = s.chars().take(max.saturating_sub(1)).collect();
    t.push('…');
    t
}

/// Show a notification. Best effort: a failure to notify must never hide the backup error.
pub fn show(title: &str, body: &str) {
    #[cfg(target_os = "macos")]
    {
        use crate::picker::applescript_quote as q;
        let script = format!("display notification \"{}\" with title \"{}\"", q(body), q(title));
        let _ = std::process::Command::new("osascript").args(["-e", &script]).output();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = std::process::Command::new("notify-send").args(["--app-name=Archivist", title, body]).output();
    }
    #[cfg(windows)]
    {
        let _ = (title, body);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_error_is_announced_once_a_day() {
        let prev = (1_000, "disk full".to_string());
        assert!(should_announce(None, "disk full", 1_000));
        assert!(!should_announce(Some(&prev), "disk full", 1_000 + 3600));
        assert!(should_announce(Some(&prev), "disk full", 1_000 + REPEAT_AFTER));
        assert!(should_announce(Some(&prev), "vault not found", 1_000 + 60), "a different error is news");
    }

    #[test]
    fn state_roundtrip_and_garbage() {
        assert_eq!(parse_state("1700000000\tdisk full\n"), Some((1_700_000_000, "disk full".into())));
        assert_eq!(parse_state("x\tdisk full"), None);
        assert_eq!(parse_state(""), None);
    }

    #[test]
    fn truncate_counts_characters() {
        assert_eq!(truncate("abc", 5), "abc");
        assert_eq!(truncate("àèìòù€", 4), "àèì…");
    }
}
