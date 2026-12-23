//! `%LOCALAPPDATA%\penssh\update\check.json`: when PenSSH last asked GitHub, what it found and
//! which banner the user closed (docs/spec.md, Milestone 19, "The check").

use std::path::Path;

use serde::{Deserialize, Serialize};

use super::release::Version;
use crate::file_write::write_replacing;

/// Seconds after a good check until the next one is due.
const CHECK_EVERY: i64 = 24 * 60 * 60;

/// Seconds after any try, good or not, until the next one.
const TRY_AGAIN_AFTER: i64 = 60 * 60;

/// What `check.json` holds. Times are seconds since 1970-01-01 UTC.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CheckState {
    /// The last check with a usable answer.
    pub last_ok: Option<i64>,
    /// The last check that was started.
    pub last_try: Option<i64>,
    /// The newer version the last good check found.
    pub newest: Option<Version>,
    /// The version whose banner the user closed.
    pub hidden: Option<Version>,
}

impl CheckState {
    /// Reads the file. One that is missing or cannot be read means "never checked".
    ///
    /// @param path the file.
    /// @return the state.
    pub fn read(path: &Path) -> CheckState {
        std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    /// Writes the file, folder and all.
    ///
    /// @param path the file.
    /// @return the error of the step that failed.
    pub fn write(&self, path: &Path) -> std::io::Result<()> {
        write_replacing(path, &serde_json::to_string_pretty(self)?)
    }

    /// Whether the daily check should ask GitHub now.
    ///
    /// @param daily_check the switch of the Updates dialog.
    /// @param now seconds since 1970-01-01 UTC.
    /// @return true when a check is due.
    pub fn is_due(&self, daily_check: bool, now: i64) -> bool {
        daily_check
            && is_past(self.last_ok, CHECK_EVERY, now)
            && is_past(self.last_try, TRY_AGAIN_AFTER, now)
    }

    /// The version the banner offers: newer than the running one, and not closed by the user.
    ///
    /// @param own the running version.
    /// @return the version, or None without a banner.
    pub fn banner_version(&self, own: Version) -> Option<Version> {
        self.newest
            .filter(|newest| *newest > own && self.hidden != Some(*newest))
    }
}

/// Whether enough time has passed since a saved time.
///
/// @param last the saved time; None, or one in the future, counts as "never".
/// @param wait the seconds to wait.
/// @param now seconds since 1970-01-01 UTC.
/// @return true when the wait is over.
fn is_past(last: Option<i64>, wait: i64, now: i64) -> bool {
    match last {
        Some(last) if last <= now => now.saturating_sub(last) >= wait,
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::CheckState;
    use crate::update::release::Version;

    const NOW: i64 = 1_800_000_000;
    const HOUR: i64 = 3600;

    fn state(last_ok: Option<i64>, last_try: Option<i64>) -> CheckState {
        CheckState {
            last_ok,
            last_try,
            ..CheckState::default()
        }
    }

    #[test]
    fn a_check_is_due_a_day_after_the_last_good_one() {
        assert!(CheckState::default().is_due(true, NOW));
        let checked = |age: i64| state(Some(NOW - age), Some(NOW - age));
        assert!(!checked(0).is_due(true, NOW));
        assert!(!checked(23 * HOUR).is_due(true, NOW));
        assert!(!checked(24 * HOUR - 1).is_due(true, NOW));
        assert!(checked(24 * HOUR).is_due(true, NOW));
    }

    #[test]
    fn a_failed_check_is_tried_again_after_an_hour() {
        for last_ok in [None, Some(NOW - 30 * HOUR)] {
            assert!(!state(last_ok, Some(NOW - HOUR + 1)).is_due(true, NOW));
            assert!(state(last_ok, Some(NOW - HOUR)).is_due(true, NOW));
        }
    }

    #[test]
    fn a_time_in_the_future_counts_as_never() {
        assert!(state(Some(NOW + 1), Some(NOW + 1)).is_due(true, NOW));
        assert!(state(Some(i64::MAX), Some(i64::MAX)).is_due(true, NOW));
        assert!(state(Some(i64::MIN), Some(i64::MIN)).is_due(true, NOW));
        assert!(!state(Some(NOW + 1), Some(NOW - 1)).is_due(true, NOW));
    }

    #[test]
    fn nothing_is_due_when_the_daily_check_is_off() {
        assert!(!CheckState::default().is_due(false, NOW));
    }

    #[test]
    fn the_banner_offers_only_a_newer_version_the_user_did_not_close() {
        let own = Version::parse("0.7.0").unwrap();
        let newest = Version::parse("0.8.0").unwrap();
        let mut state = CheckState {
            newest: Some(newest),
            ..CheckState::default()
        };
        assert_eq!(state.banner_version(own), Some(newest));
        assert_eq!(state.banner_version(newest), None);
        state.hidden = Some(own);
        assert_eq!(state.banner_version(own), Some(newest));
        state.hidden = Some(newest);
        assert_eq!(state.banner_version(own), None);
    }

    #[test]
    fn the_file_is_read_back_and_a_broken_one_means_never_checked() {
        let folder = std::env::temp_dir().join(format!(
            "penssh-update-state-test-{}",
            crate::profiles::new_id(&[])
        ));
        let path = folder.join("update").join("check.json");
        assert_eq!(CheckState::read(&path), CheckState::default());

        let saved = CheckState {
            last_ok: Some(NOW),
            last_try: Some(NOW + 5),
            newest: Version::parse("0.10.0"),
            hidden: Version::parse("0.9.0"),
        };
        saved.write(&path).unwrap();
        assert_eq!(CheckState::read(&path), saved);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"newest\": \"0.10.0\""), "{text}");

        for broken in [
            &b"{"[..],
            b"",
            b"\xff\xfe",
            b"{\"last_ok\":\"yesterday\"}",
            b"{\"last_ok\":1,\"newest\":\"0.10.0-beta\"}",
        ] {
            std::fs::write(&path, broken).unwrap();
            assert_eq!(CheckState::read(&path), CheckState::default());
        }
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
