//! Replacing the files next to `penssh.exe` and putting the old ones back (docs/spec.md, Milestone
//! 19, "Replacing the files" and "Restart and watch").
//!
//! In the app folder only the seven names of [`FILES`] are touched, with `.new` (written, not in
//! use yet), `.old` (the file that was replaced) and `.bad` (a new file that could not be
//! deleted). `penssh.exe` is replaced last and put back first, so a new `penssh.exe` means that
//! every file is new.

use std::io;
use std::path::{Path, PathBuf};

use thiserror::Error;

use super::disk::{Disk, Target, WindowsDisk, remove_patiently, rename_patiently};
use super::pending::{Note, Pending, finish, unfinished_elsewhere};
use super::release::Version;
use super::verify::VerifiedZip;
use super::{APP_EXE, FILES, UpdatePlaces};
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
    /// Holds the name of the `.old` or `.bad` file.
    #[error(
        "{0} from an earlier update is still in use. Close the terminals that use penssh and \
         try again."
    )]
    OldInUse(String),
    /// Another PenSSH held the files for too long.
    #[error("Another PenSSH is still working on these files. Try again in a minute.")]
    Busy,
    /// This process has replaced the files before.
    #[error("The files are already replaced. Quit PenSSH and start it again.")]
    AlreadyReplaced,
    /// Holds the folder of the other PenSSH.
    #[error(
        "The update of the PenSSH in {0} is not finished. Start that PenSSH once, then try again."
    )]
    UnfinishedElsewhere(String),
    /// `pending.json` is there, so an update may be unfinished, but it does not say which.
    #[error("{path} cannot be read: {reason}. Delete that file, then try again.")]
    UnreadableNote { path: String, reason: String },
    /// Old files of an earlier update still cannot go back.
    #[error("An earlier update is not undone yet.{}", stuck_text(.0))]
    NotUndone(Vec<StuckFile>),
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

/// Replaces the seven files while this PenSSH runs. When a step fails, the old files go back.
///
/// @param places the files of the update.
/// @param zip the new version.
/// @param own the running version.
/// @param own_pipe_answers asks PenSSH's control pipe for `Status` and says whether this very
///   process answered; without that nobody could watch the new version start.
/// @return the note that was written, for the undo; or why nothing was replaced.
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
    if !places.runs_as_app() {
        return Err(SwapError::WrongName(places.exe_name()));
    }
    if !own_pipe_answers() {
        return Err(SwapError::PipeSilent);
    }
    let _lock = places.lock_files().ok_or(SwapError::Busy)?;
    let note = Note::read(&places.pending).map_err(|error| SwapError::UnreadableNote {
        path: places.pending.display().to_string(),
        reason: io_reason(&error),
    })?;
    let folder = AppFolder::new(places.app_dir(), disk);
    if let Some(note) = &note {
        if let Some(other) = unfinished_elsewhere(places, note) {
            return Err(SwapError::UnfinishedElsewhere(other.display().to_string()));
        }
        folder.finish_earlier_undo(places, &note.pending, own)?;
    }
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
        let stuck = folder.put_all_back();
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

/// How an undo ended.
pub(super) struct Undone {
    /// What could not be done, one sentence each; empty when everything is back.
    pub problems: Vec<String>,
    /// `penssh.exe` is not the new version any more.
    pub old_app_is_back: bool,
}

impl Undone {
    fn stays_new(problems: Vec<String>) -> Undone {
        Undone {
            problems,
            old_app_is_back: false,
        }
    }
}

#[cfg(test)]
pub(super) fn undo(places: &UpdatePlaces, pending: &Pending, reason: &str) -> Vec<String> {
    undo_on(&WindowsDisk, places, pending, reason)
}

#[cfg(test)]
pub(super) fn undo_on(
    disk: &dyn Disk,
    places: &UpdatePlaces,
    pending: &Pending,
    reason: &str,
) -> Vec<String> {
    undo_files_on(disk, places, pending, reason).problems
}

/// Puts the old files back after the new version did not start. When the new `penssh.exe` cannot
/// be moved away, or the old one is gone, every file stays new. After an error with another file
/// the rest still goes back, and the start of the old version tries again. The process of the new
/// version must have ended.
///
/// @param pending the note that [`replace`] returned.
/// @param reason why the new version did not start, as the banner says it.
pub(super) fn undo_files_on(
    disk: &dyn Disk,
    places: &UpdatePlaces,
    pending: &Pending,
    reason: &str,
) -> Undone {
    let Some(_lock) = places.lock_files() else {
        return Undone::stays_new(vec![
            "The old files were not put back: another PenSSH is still working on them.".to_owned(),
        ]);
    };
    let folder = AppFolder::new(places.app_dir(), disk);
    let old_app_is_there = folder.old_file(APP_EXE).is_file();
    let dealt_with = match Note::read(&places.pending) {
        Ok(Some(note)) => !note.pending.is_same_update(pending),
        Ok(None) => !old_app_is_there,
        Err(_) => false,
    };
    if dealt_with {
        return Undone {
            problems: Vec::new(),
            old_app_is_back: true,
        };
    }
    let failed = Pending {
        failed: Some(reason.to_owned()),
        ..pending.clone()
    };
    let mut problems = Vec::new();
    if let Err(error) = failed.write(disk, &places.pending) {
        let path = places.pending.display();
        problems.push(format!("{path} could not be saved: {}.", io_reason(&error)));
    }
    if !old_app_is_there && folder.current(APP_EXE).is_file() {
        problems.push(
            "penssh.exe.old is missing, so the old files were not put back. Unpack a release by \
             hand."
                .to_owned(),
        );
        return Undone::stays_new(problems);
    }
    let stuck = folder.put_all_back();
    problems.extend(stuck.iter().map(StuckFile::to_string));
    Undone {
        problems,
        old_app_is_back: stuck.iter().all(|file| file.name != APP_EXE),
    }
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

    /// Whether an undo took the new `penssh.exe` away from under the process that runs it. Windows
    /// never lets the file of a running process be replaced or deleted, so its `.bad` file stays
    /// as long as that process.
    pub(super) fn new_app_was_moved_away(&self) -> bool {
        self.bad_file(APP_EXE).is_file()
    }

    /// Puts the files back that an earlier update left behind when it could not be undone: their
    /// `.old` files are the only old copies, and this update would delete them.
    fn finish_earlier_undo(
        &self,
        places: &UpdatePlaces,
        note: &Pending,
        own: Version,
    ) -> Result<(), SwapError> {
        if own != note.from || !note.is_for(places) {
            return Ok(());
        }
        if note.watcher_pid == std::process::id() && !note.shown {
            return Err(SwapError::AlreadyReplaced);
        }
        // A penssh.exe that is there is the old one: this version was started from it.
        let app_is_there = self.current(APP_EXE).is_file();
        let names = FILES
            .iter()
            .rev()
            .copied()
            .filter(|name| *name != APP_EXE || !app_is_there);
        let stuck = self.put_back(names);
        if stuck.is_empty() {
            Ok(())
        } else {
            Err(SwapError::NotUndone(stuck))
        }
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

    /// Deletes the `.old` and `.bad` files of an earlier update, so that both names are free.
    fn remove_old_files(&self) -> Result<(), SwapError> {
        for name in FILES {
            remove_patiently(self.disk, &self.old_file(name))
                .map_err(|_| SwapError::OldInUse(format!("{name}.old")))?;
            remove_patiently(self.disk, &self.bad_file(name))
                .map_err(|_| SwapError::OldInUse(format!("{name}.bad")))?;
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
            self.rename_to_free(&current, &self.old_file(name))
                .and_then(|()| self.rename_to_free(&self.new_file(name), &current))
                .map_err(|error| (name, error))?;
        }
        Ok(())
    }

    fn rename_to_free(&self, from: &Path, to: &Path) -> io::Result<()> {
        rename_patiently(self.disk, from, to, Target::MustBeFree)
    }

    /// Puts all seven files back, `penssh.exe` first. When the new `penssh.exe` stays in place,
    /// the others stay new too: the two versions are never mixed.
    ///
    /// @return the files that could not be put back.
    fn put_all_back(&self) -> Vec<StuckFile> {
        let mut stuck = self.put_back(std::iter::once(APP_EXE));
        if !stuck.is_empty() && self.current(APP_EXE).is_file() {
            return stuck;
        }
        let others = FILES.iter().rev().copied().filter(|name| *name != APP_EXE);
        stuck.extend(self.put_back(others));
        stuck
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
        let Err(refused) = rename_patiently(self.disk, &old, &current, Target::Replace) else {
            return Ok(());
        };
        let is_back = || !old.is_file() && current.is_file();
        if is_back() {
            return Ok(());
        }
        let replaces_a_file = current.is_file();
        if replaces_a_file && self.rename_to_free(&current, &bad).is_err() {
            return Err(refused);
        }
        let back = self
            .rename_to_free(&old, &current)
            .or_else(|_| self.copy_old_file_in(name));
        if back.is_ok() || is_back() {
            return Ok(());
        }
        if replaces_a_file {
            // The new file is better than none.
            let _ = self.rename_to_free(&bad, &current);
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
        self.rename_to_free(&copy, &self.current(name))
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
