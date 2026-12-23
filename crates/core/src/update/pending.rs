//! `%LOCALAPPDATA%\penssh\update\pending.json`, the note about an update that is being installed,
//! and what PenSSH does with it at each start (docs/spec.md, Milestone 19, "At each start").

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::disk::{Disk, Target, WindowsDisk, remove_patiently, rename_patiently};
use super::release::Version;
use super::state::CheckState;
use super::swap::{AppFolder, StuckFile};
use super::{APP_EXE, FILES, UpdatePlaces};

/// What `pending.json` holds. Every later release must read it as written here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pending {
    /// The version that was replaced.
    pub from: Version,
    /// The new version.
    pub to: Version,
    /// The folder of `penssh.exe`.
    pub app_dir: PathBuf,
    /// The process that replaces the files and then watches the new version.
    pub watcher_pid: u32,
    /// Why the new version did not start; None as long as nothing went wrong.
    #[serde(default)]
    pub failed: Option<String>,
    /// The user has been told how the update ended; only files are left to clean up.
    #[serde(default)]
    pub shown: bool,
}

impl Pending {
    /// Reads the note.
    ///
    /// @param path the file.
    /// @return the note, or None when it is missing or cannot be read.
    pub fn read(path: &Path) -> Option<Pending> {
        Some(Note::read(path).ok()??.pending)
    }

    /// Writes the note so that it is on the disk when this returns, whole or not at all.
    pub(super) fn write(&self, disk: &dyn Disk, path: &Path) -> io::Result<()> {
        self.write_with_stuck(disk, path, &[])
    }

    /// Writes the note with the names of the files whose old version could not go back.
    fn write_with_stuck(
        &self,
        disk: &dyn Disk,
        path: &Path,
        stuck: &[&'static str],
    ) -> io::Result<()> {
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        let text = serde_json::to_string_pretty(&Note {
            pending: self.clone(),
            stuck: stuck.iter().map(|name| (*name).to_owned()).collect(),
        })?;
        let temporary = path.with_extension("json.tmp");
        disk.write(&temporary, &mut |file| file.write_all(text.as_bytes()))?;
        rename_patiently(disk, &temporary, path, Target::Replace)
    }

    /// Whether the note is about the same replacement, whatever has become of it.
    pub(super) fn is_same_update(&self, other: &Pending) -> bool {
        self.from == other.from
            && self.to == other.to
            && self.app_dir == other.app_dir
            && self.watcher_pid == other.watcher_pid
    }

    /// Whether the note is about the folder of the running `penssh.exe`.
    pub(super) fn is_for(&self, places: &UpdatePlaces) -> bool {
        is_same_folder(&self.app_dir, places.app_dir())
    }
}

/// The whole file: the note, and which files still have to go back. Only a PenSSH in another
/// folder needs the names, to see that the note must not be written over.
#[derive(Serialize, Deserialize)]
pub(super) struct Note {
    #[serde(flatten)]
    pub(super) pending: Pending,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    stuck: Vec<String>,
}

impl Note {
    pub(super) fn read(path: &Path) -> io::Result<Option<Note>> {
        match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|_| io::Error::other("the file is damaged")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }
}

/// The folder of another PenSSH whose update still needs a start there: writing over its note
/// would leave its files as they are.
///
/// @param places the files of the update.
/// @param note the note.
/// @return the folder; None when the note is for this folder, for one without a PenSSH, or only
///   waits for the clean-up.
pub(super) fn unfinished_elsewhere<'note>(
    places: &UpdatePlaces,
    note: &'note Note,
) -> Option<&'note Path> {
    let folder = &note.pending.app_dir;
    let unfinished = !note.pending.shown || !note.stuck.is_empty();
    let has_a_penssh =
        folder.join(APP_EXE).is_file() || folder.join(format!("{APP_EXE}.old")).is_file();
    (unfinished && has_a_penssh && !note.pending.is_for(places)).then_some(folder)
}

/// The banner about the last update.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartBanner {
    /// 1.1m: this is the new version.
    Updated { to: Version },
    /// 1.1n: the new version did not start.
    Undone {
        from: Version,
        to: Version,
        reason: String,
    },
    /// Like 1.1n: the PC went off while the files were replaced.
    Interrupted { from: Version, to: Version },
}

/// What [`at_start`] found.
#[derive(Default)]
pub struct Start {
    /// What to tell the user.
    pub banner: Option<StartBanner>,
    /// Files of the old version that could not be put back; the next start tries again.
    pub stuck: Vec<StuckFile>,
    /// The leftovers to delete once the watcher has ended.
    pub clean_up: Option<CleanUp>,
    /// Another PenSSH worked on the files for too long: nothing was read or changed, and the
    /// next start looks again.
    pub busy: bool,
}

/// Looks at the note of the last update and puts the old files back when it did not go through.
/// Call it after the check for a running PenSSH and before anything uses the files next to
/// `penssh.exe` (the copy of the command).
///
/// @param places the files of the update.
/// @param own the running version.
/// @return what to show and what is left to do; nothing without a note for this folder.
pub fn at_start(places: &UpdatePlaces, own: Version) -> Start {
    at_start_on(&WindowsDisk, places, own)
}

/// [`at_start`] on any disk.
pub(super) fn at_start_on(disk: &dyn Disk, places: &UpdatePlaces, own: Version) -> Start {
    if !places.runs_as_app() || !places.pending.exists() {
        return Start::default();
    }
    let Some(_lock) = places.lock_files() else {
        return Start {
            busy: true,
            ..Start::default()
        };
    };
    let Some(pending) = Pending::read(&places.pending) else {
        return Start::default();
    };
    if !pending.is_for(places) {
        return Start::default();
    }
    let folder = AppFolder::new(places.app_dir(), disk);
    if own == pending.to && folder.new_app_was_moved_away() {
        // This process waited for the lock during an undo: the note is for the old version now.
        return Start::default();
    }
    let mut stuck = Vec::new();
    let mut banner = None;
    if own == pending.to {
        banner = Some(StartBanner::Updated { to: pending.to });
    } else if own == pending.from {
        // The running penssh.exe is the old version already.
        let others = FILES.iter().copied().filter(|name| *name != APP_EXE);
        stuck = folder.put_back(others);
        banner = Some(match &pending.failed {
            Some(reason) => {
                hide_banner_of(pending.to, &places.check);
                StartBanner::Undone {
                    from: pending.from,
                    to: pending.to,
                    reason: reason.clone(),
                }
            }
            None => StartBanner::Interrupted {
                from: pending.from,
                to: pending.to,
            },
        });
    }
    Start {
        banner: banner.filter(|_| !pending.shown),
        clean_up: Some(CleanUp {
            places: places.clone(),
            keep: stuck.iter().map(|file| file.name).collect(),
            pending,
        }),
        stuck,
        busy: false,
    }
}

/// Deletes the leftovers of an update: the `.old`, `.new` and `.bad` files, then the note.
pub struct CleanUp {
    places: UpdatePlaces,
    pending: Pending,
    /// The names whose old file is still needed.
    keep: Vec<&'static str>,
}

impl CleanUp {
    /// The process to wait for before [`CleanUp::run`]: until it has ended, it may need the
    /// `.old` files.
    pub fn watcher_pid(&self) -> u32 {
        self.pending.watcher_pid
    }

    /// Deletes the leftovers. When one is still in use, or another PenSSH works on the files for
    /// too long, the note stays for the next start.
    ///
    /// @return true when nothing is left.
    pub fn run(self) -> bool {
        self.run_on(&WindowsDisk)
    }

    /// [`CleanUp::run`] on any disk.
    pub(super) fn run_on(self, disk: &dyn Disk) -> bool {
        let Some(_lock) = self.places.lock_files() else {
            return false;
        };
        // Another note means that the watcher undid the update, or that a new one has begun.
        if Pending::read(&self.places.pending).as_ref() != Some(&self.pending) {
            return false;
        }
        let folder = AppFolder::new(self.places.app_dir(), disk);
        finish(
            disk,
            &folder,
            &self.places.pending,
            &self.pending,
            &self.keep,
        )
    }
}

/// Deletes the leftovers, then the note; when a file is left, the note stays and says that the
/// user has been told.
///
/// @param disk the disk.
/// @param folder the folder of `penssh.exe`.
/// @param path the note.
/// @param pending what the note holds.
/// @param keep the names whose old file is still needed.
/// @return true when nothing is left.
pub(super) fn finish(
    disk: &dyn Disk,
    folder: &AppFolder<'_>,
    path: &Path,
    pending: &Pending,
    keep: &[&'static str],
) -> bool {
    if folder.clean(keep) {
        return remove_patiently(disk, path).is_ok();
    }
    let told = Pending {
        shown: true,
        ..pending.clone()
    };
    // When this fails the banner shows once more at the next start.
    let _ = told.write_with_stuck(disk, path, keep);
    false
}

/// Whether two paths name the same folder, whatever their spelling. Some drives (RAM disks,
/// mapped folders) cannot resolve a path, so equal paths count at once.
fn is_same_folder(first: &Path, second: &Path) -> bool {
    if first == second {
        return true;
    }
    match (first.canonicalize(), second.canonicalize()) {
        (Ok(first), Ok(second)) => first == second,
        _ => false,
    }
}

/// Stops the banner for a version that did not start; the Help menu still offers it.
fn hide_banner_of(version: Version, check_file: &Path) {
    let mut state = CheckState::read(check_file);
    if state.hidden != Some(version) {
        state.hidden = Some(version);
        // When this fails the banner offers the version again, which does no harm.
        let _ = state.write(check_file);
    }
}

#[cfg(test)]
mod tests;
