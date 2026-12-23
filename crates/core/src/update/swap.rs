//! Replacing the files next to `penssh.exe` and putting the old ones back (docs/spec.md, Milestone
//! 19, "Replacing the files" and "Restart and watch").
//!
//! In the app folder only the seven names of [`FILES`] are touched, with `.new` (written, not in
//! use yet), `.old` (the file that was replaced) and `.bad` (a new file that could not be
//! deleted). `penssh.exe` is replaced last and put back first, so a new `penssh.exe` means that
//! every file is new.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use thiserror::Error;

use super::disk::{Disk, WindowsDisk, remove_patiently, rename_patiently};
use super::pending::{Pending, finish};
use super::release::Version;
use super::verify::VerifiedZip;
use super::{FILES, UpdatePlaces};
use crate::errors::io_reason;

/// Why the files were not replaced. The text is the one of the Updates dialog (screen 1.12e).
/// Except for a [`StuckFile`], the folder is as it was.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SwapError {
    /// Holds the file name of the running exe.
    #[error("PenSSH runs as {0}, not as penssh.exe, so it cannot replace itself.")]
    WrongName(String),
    #[error("PenSSH's control pipe does not answer. Quit PenSSH, start it again and try again.")]
    PipeSilent,
    #[error(
        "PenSSH cannot write to its own folder, {folder}: {reason}. Move the folder to a place \
         you can write to, or unpack the new version by hand."
    )]
    CannotWrite { folder: String, reason: String },
    #[error(
        "{0}.old from an earlier update is still in use. Close the terminals that use penssh and \
         try again."
    )]
    OldInUse(&'static str),
    /// `pending.json` could not be written.
    #[error("{path} could not be saved: {reason}.")]
    CannotNote { path: String, reason: String },
    #[error("Could not replace {name}: {reason}.{}", stuck_text(.stuck))]
    CannotReplace {
        name: &'static str,
        reason: String,
        stuck: Vec<StuckFile>,
    },
}

/// A file whose old version could not be put back.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("Could not put {name} back: {reason}. Rename {name}.old to {name} by hand.")]
pub struct StuckFile {
    pub name: &'static str,
    /// With a small first letter and no full stop.
    pub reason: String,
}

/// The sentences about files that could not be put back, each after a space.
fn stuck_text(stuck: &[StuckFile]) -> String {
    stuck.iter().map(|file| format!(" {file}")).collect()
}

/// One update, undo or clean-up at a time touches the files.
static FILES_LOCK: Mutex<()> = Mutex::new(());

/// Waits for the files.
pub(super) fn lock_files() -> MutexGuard<'static, ()> {
    match FILES_LOCK.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

/// Replaces the seven files while this PenSSH runs. When a step fails, the old files go back.
///
/// @param places the files of the update.
/// @param zip the new version.
/// @param own the running version.
/// @param own_pipe_answers asks PenSSH's control pipe for `Status` and says whether this very
///   process answered; without that nobody could watch the new version start.
/// @return the note that was written, for [`undo`]; or why nothing was replaced.
pub fn replace(
    places: &UpdatePlaces,
    zip: &VerifiedZip,
    own: Version,
    own_pipe_answers: &dyn Fn() -> bool,
) -> Result<Pending, SwapError> {
    replace_on(&WindowsDisk, places, zip, own, own_pipe_answers)
}

/// [`replace`] on any disk.
pub(super) fn replace_on(
    disk: &dyn Disk,
    places: &UpdatePlaces,
    zip: &VerifiedZip,
    own: Version,
    own_pipe_answers: &dyn Fn() -> bool,
) -> Result<Pending, SwapError> {
    let _guard = lock_files();
    if !places.runs_as_app() {
        return Err(SwapError::WrongName(places.exe_name()));
    }
    if !own_pipe_answers() {
        return Err(SwapError::PipeSilent);
    }
    let folder = AppFolder::new(places.app_dir(), disk);
    folder.check_all_there()?;
    let pending = Pending {
        from: own,
        to: zip.version(),
        app_dir: places.app_dir().to_path_buf(),
        watcher_pid: std::process::id(),
        failed: None,
        shown: false,
    };
    let prepared = folder
        .write_new_files(zip)
        .and_then(|()| folder.remove_old_files())
        .and_then(|()| {
            pending
                .write(disk, &places.pending)
                .map_err(|error| SwapError::CannotNote {
                    path: places.pending.display().to_string(),
                    reason: io_reason(&error),
                })
        });
    if let Err(error) = prepared {
        folder.remove_new_files();
        return Err(error);
    }
    if let Err((name, error)) = folder.move_new_files_in() {
        let stuck = folder.put_back(FILES.iter().rev().copied());
        let keep: Vec<&str> = stuck.iter().map(|file| file.name).collect();
        finish(disk, &folder, &places.pending, &pending, &keep);
        return Err(SwapError::CannotReplace {
            name,
            reason: io_reason(&error),
            stuck,
        });
    }
    Ok(pending)
}

/// Puts the old files back after the new version did not start. An error does not stop it: the
/// other files still go back, and the start of the old version tries the rest again. The process
/// of the new version should have ended.
///
/// @param places the files of the update.
/// @param pending the note that [`replace`] returned.
/// @param reason why the new version did not start, as the banner says it.
/// @return what could not be done, one sentence each; empty when everything is back.
pub fn undo(places: &UpdatePlaces, pending: &Pending, reason: &str) -> Vec<String> {
    undo_on(&WindowsDisk, places, pending, reason)
}

/// [`undo`] on any disk.
pub(super) fn undo_on(
    disk: &dyn Disk,
    places: &UpdatePlaces,
    pending: &Pending,
    reason: &str,
) -> Vec<String> {
    let _guard = lock_files();
    let failed = Pending {
        failed: Some(reason.to_owned()),
        ..pending.clone()
    };
    let mut problems = Vec::new();
    if let Err(error) = failed.write(disk, &places.pending) {
        let path = places.pending.display();
        problems.push(format!("{path} could not be saved: {}.", io_reason(&error)));
    }
    let folder = AppFolder::new(places.app_dir(), disk);
    let stuck = folder.put_back(FILES.iter().rev().copied());
    problems.extend(stuck.iter().map(StuckFile::to_string));
    problems
}

/// The folder of `penssh.exe`.
pub(super) struct AppFolder<'a> {
    path: &'a Path,
    disk: &'a dyn Disk,
}

impl<'a> AppFolder<'a> {
    pub(super) fn new(path: &'a Path, disk: &'a dyn Disk) -> AppFolder<'a> {
        AppFolder { path, disk }
    }

    fn current(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }

    fn new_file(&self, name: &str) -> PathBuf {
        self.path.join(format!("{name}.new"))
    }

    fn old_file(&self, name: &str) -> PathBuf {
        self.path.join(format!("{name}.old"))
    }

    fn bad_file(&self, name: &str) -> PathBuf {
        self.path.join(format!("{name}.bad"))
    }

    /// Refuses a folder where a file is missing: its `.old` file could be the only copy, and
    /// after an undo the folder must be as it was.
    fn check_all_there(&self) -> Result<(), SwapError> {
        match FILES.iter().find(|name| !self.current(name).is_file()) {
            Some(name) => Err(SwapError::CannotReplace {
                name,
                reason: io_reason(&io::ErrorKind::NotFound.into()),
                stuck: Vec::new(),
            }),
            None => Ok(()),
        }
    }

    /// Writes each new file next to the old one. The first one shows whether PenSSH may write to
    /// the folder at all.
    fn write_new_files(&self, zip: &VerifiedZip) -> Result<(), SwapError> {
        for name in FILES {
            self.disk
                .write(&self.new_file(name), &mut |file| zip.unpack(name, file))
                .map_err(|error| SwapError::CannotWrite {
                    folder: self.path.display().to_string(),
                    reason: io_reason(&error),
                })?;
        }
        Ok(())
    }

    /// Deletes the `.old` files of an earlier update.
    fn remove_old_files(&self) -> Result<(), SwapError> {
        for name in FILES {
            remove_patiently(self.disk, &self.old_file(name))
                .map_err(|_| SwapError::OldInUse(name))?;
        }
        Ok(())
    }

    /// Deletes the `.new` files; one that stays is written over by the next update.
    fn remove_new_files(&self) {
        for name in FILES {
            let _ = remove_patiently(self.disk, &self.new_file(name));
        }
    }

    /// Puts each new file in place of the old one, `penssh.exe` last.
    ///
    /// @return the file that failed, and why.
    fn move_new_files_in(&self) -> Result<(), (&'static str, io::Error)> {
        for name in FILES {
            let current = self.current(name);
            rename_patiently(self.disk, &current, &self.old_file(name))
                .and_then(|()| rename_patiently(self.disk, &self.new_file(name), &current))
                .map_err(|error| (name, error))?;
        }
        Ok(())
    }

    /// Puts the `.old` files that are there back, going on after an error.
    ///
    /// @param names the files, in order.
    /// @return the files that could not be put back.
    pub(super) fn put_back(&self, names: impl Iterator<Item = &'static str>) -> Vec<StuckFile> {
        names
            .filter_map(|name| {
                let error = self.put_one_back(name).err()?;
                Some(StuckFile {
                    name,
                    reason: io_reason(&error),
                })
            })
            .collect()
    }

    /// Puts one `.old` file back. One rename over the new file does it, unless the new file runs:
    /// then that is renamed to `.bad` first. When the `.old` file can only be read (an antivirus
    /// has it open), a copy of it takes its place.
    fn put_one_back(&self, name: &str) -> io::Result<()> {
        let (current, old, bad) = (self.current(name), self.old_file(name), self.bad_file(name));
        if !old.is_file() {
            return Ok(());
        }
        let Err(refused) = rename_patiently(self.disk, &old, &current) else {
            return Ok(());
        };
        let replaces_a_file = current.is_file();
        if replaces_a_file && rename_patiently(self.disk, &current, &bad).is_err() {
            return Err(refused);
        }
        let back =
            rename_patiently(self.disk, &old, &current).or_else(|_| self.copy_old_file_in(name));
        if back.is_ok() {
            return Ok(());
        }
        if replaces_a_file {
            // The new file is better than none.
            let _ = rename_patiently(self.disk, &bad, &current);
        }
        Err(refused)
    }

    /// Puts a copy of an `.old` file in place, through the `.new` name, so that half a copy never
    /// has the file's own name.
    fn copy_old_file_in(&self, name: &str) -> io::Result<()> {
        let (old, copy) = (self.old_file(name), self.new_file(name));
        self.disk.write(&copy, &mut |file| {
            io::copy(&mut std::fs::File::open(&old)?, file).map(|_| ())
        })?;
        rename_patiently(self.disk, &copy, &self.current(name))
    }

    /// Deletes the leftovers. A file that is missing keeps them: one of them is its last copy.
    ///
    /// @param keep the names whose old file is still needed.
    /// @return true when nothing is left.
    pub(super) fn clean(&self, keep: &[&'static str]) -> bool {
        let mut all_gone = true;
        for name in FILES {
            let leftovers = [
                self.new_file(name),
                self.bad_file(name),
                self.old_file(name),
            ];
            let needed = keep.contains(&name) || !self.current(name).is_file();
            for leftover in leftovers {
                let gone = if needed {
                    leftover.symlink_metadata().is_err()
                } else {
                    remove_patiently(self.disk, &leftover).is_ok()
                };
                all_gone &= gone;
            }
        }
        all_gone
    }
}

#[cfg(test)]
mod tests;
