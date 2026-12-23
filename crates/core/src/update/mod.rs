//! PenSSH updates itself (docs/spec.md, Milestone 19): asking GitHub for the newest release.
//!
//! `http.rs` holds every WinHTTP call, `release.rs` decides whether GitHub's answer may be used,
//! `state.rs` keeps when PenSSH last asked.

pub mod http;
pub mod release;
pub mod state;

use release::{CheckError, LatestRelease, Version};

/// Asks GitHub for the latest release and judges the answer.
///
/// @param client the HTTP client.
/// @param own the running version.
/// @param watch called between reads; it can cancel the check.
/// @return the newer release or that there is none, or why the answer cannot be used.
pub fn check(
    client: &http::Client,
    own: Version,
    watch: &mut http::Watch<'_>,
) -> Result<LatestRelease, CheckError> {
    let answer = client.latest_release(watch)?;
    release::judge(&answer, own)
}
