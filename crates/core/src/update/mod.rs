//! PenSSH updates itself (docs/spec.md, Milestone 19): asking GitHub for the newest release and
//! replacing its own files.
//!
//! `http.rs` holds every WinHTTP call, `release.rs` decides whether GitHub's answer may be used,
//! `state.rs` keeps when PenSSH last asked. `verify.rs` checks the download, `swap.rs` replaces
//! the files and puts them back, `pending.rs` holds the note about it and the work at each start,
//! `disk.rs` the single file operations. `updater.rs` is what the app uses, `restart.rs` what the
//! old PenSSH does after its window closed.

mod disk;
pub mod http;
#[cfg(feature = "update-test")]
pub mod local_test;
pub mod pending;
pub mod release;
pub mod restart;
pub mod state;
pub mod swap;
#[cfg(test)]
mod test_files;
pub mod updater;
pub mod verify;

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::named_lock::NamedLock;
use release::{CheckError, LatestRelease, Version};

/// How long to wait for the other process. Its work takes about a second, and some more when an
/// antivirus has files open.
pub(crate) const FILES_LOCK_WAIT: Duration = Duration::from_secs(if cfg!(test) { 3 } else { 30 });

/// The file name of the app.
const APP_EXE: &str = "penssh.exe";

/// The files of a release, as they are named in the zip and next to `penssh.exe`, in the order
/// they are replaced: a new `penssh.exe` means that all of them are new.
pub const FILES: [&str; 7] = [
    "penssh-cli.exe",
    "penssh-askpass.exe",
    "LICENSE",
    "LICENSES/e-sh-MIT.txt",
    "LICENSES/Noto-fonts-OFL.txt",
    "THIRD-PARTY-NOTICES.html",
    APP_EXE,
];

/// The files an update works with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdatePlaces {
    /// The running exe; the other files are next to it.
    pub exe: PathBuf,
    /// `%LOCALAPPDATA%\penssh\update\pending.json`.
    pub pending: PathBuf,
    /// `%LOCALAPPDATA%\penssh\update\check.json`.
    pub check: PathBuf,
    /// The named mutex around the file work ([`crate::pipe_names::update_mutex`]).
    pub lock: String,
}

impl UpdatePlaces {
    /// The places of the running PenSSH.
    ///
    /// @return the places; None in a debug build, which never updates itself, and when
    ///   `LOCALAPPDATA` is not set or the exe is unknown.
    pub fn from_environment() -> Option<UpdatePlaces> {
        if cfg!(debug_assertions) && !is_local_test() {
            return None;
        }
        Some(UpdatePlaces {
            exe: std::env::current_exe().ok()?,
            pending: crate::paths::update_pending_file()?,
            check: crate::paths::update_check_file()?,
            lock: crate::pipe_names::update_mutex(),
        })
    }

    /// The folder of the running exe.
    pub fn app_dir(&self) -> &Path {
        self.exe.parent().unwrap_or_else(|| Path::new(""))
    }

    /// Waits for the other PenSSH to finish its file work.
    ///
    /// @return the lock, or None when it takes too long.
    fn lock_files(&self) -> Option<NamedLock> {
        NamedLock::take(&self.lock, FILES_LOCK_WAIT)
    }

    /// The file name of the running exe.
    fn exe_name(&self) -> String {
        self.exe
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    /// Whether the running exe is the `penssh.exe` that an update replaces.
    fn runs_as_app(&self) -> bool {
        self.exe_name().eq_ignore_ascii_case(APP_EXE)
    }
}

#[cfg(feature = "update-test")]
fn is_local_test() -> bool {
    local_test::server_port().is_some()
}

#[cfg(not(feature = "update-test"))]
fn is_local_test() -> bool {
    false
}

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
