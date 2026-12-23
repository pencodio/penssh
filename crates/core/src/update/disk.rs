//! The file operations of an update, each of them one step after which the PC may go off. Tests
//! put their own [`Disk`] in to stop or fail at any of them.

use std::fs::File;
use std::io::{self, Write};
use std::path::Path;

use windows_sys::Win32::Storage::FileSystem::{
    MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
};

use crate::file_write::{RENAME_ATTEMPTS, RENAME_WAIT};
use crate::local::wide_path;

/// Writes the content of a new file.
pub(super) type Content<'a> = dyn FnMut(&mut dyn Write) -> io::Result<()> + 'a;

/// What a rename does with a file that has the new name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Target {
    /// The renamed file takes its place in one step.
    Replace,
    /// The rename fails, so no copy is ever lost by accident.
    MustBeFree,
}

/// One attempt at each file operation.
pub(super) trait Disk {
    /// Makes a file new, in place of one that is there, and flushes it to the disk.
    fn write(&self, path: &Path, content: &mut Content<'_>) -> io::Result<()>;

    /// Renames a file and waits until that is on the disk.
    fn rename(&self, from: &Path, to: &Path, target: Target) -> io::Result<()>;

    /// Deletes a file.
    fn remove(&self, path: &Path) -> io::Result<()>;

    /// Waits before the next attempt.
    fn wait(&self);
}

/// The real disk.
pub(super) struct WindowsDisk;

impl Disk for WindowsDisk {
    fn write(&self, path: &Path, content: &mut Content<'_>) -> io::Result<()> {
        // A new file never writes through a link that has its name.
        match std::fs::remove_file(path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        let mut file = File::create_new(path)?;
        content(&mut file)?;
        file.sync_all()
    }

    fn rename(&self, from: &Path, to: &Path, target: Target) -> io::Result<()> {
        let from = wide_path(from);
        let to = wide_path(to);
        let flags = match target {
            Target::Replace => MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            Target::MustBeFree => MOVEFILE_WRITE_THROUGH,
        };
        // SAFETY: both strings end with a zero and live for the whole call.
        let renamed = unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), flags) };
        if renamed == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn remove(&self, path: &Path) -> io::Result<()> {
        std::fs::remove_file(path)
    }

    fn wait(&self) {
        std::thread::sleep(RENAME_WAIT);
    }
}

/// Renames a file, trying again while another program (an antivirus) has it open.
///
/// @param disk the disk.
/// @param from the file.
/// @param to its new path.
/// @param target what to do with a file that has the new path.
/// @return the last error.
pub(super) fn rename_patiently(
    disk: &dyn Disk,
    from: &Path,
    to: &Path,
    target: Target,
) -> io::Result<()> {
    patiently(disk, &mut || disk.rename(from, to, target))
}

/// Deletes a file when it is there, trying again while another program has it open.
///
/// @param disk the disk.
/// @param path the file.
/// @return the last error.
pub(super) fn remove_patiently(disk: &dyn Disk, path: &Path) -> io::Result<()> {
    if path.symlink_metadata().is_err() {
        return Ok(());
    }
    patiently(disk, &mut || disk.remove(path))
}

/// Tries an operation again while the file is open in another program.
fn patiently(disk: &dyn Disk, attempt: &mut dyn FnMut() -> io::Result<()>) -> io::Result<()> {
    let mut result = attempt();
    for _again in 1..RENAME_ATTEMPTS {
        // ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION: the file is open.
        let busy = result
            .as_ref()
            .is_err_and(|error| matches!(error.raw_os_error(), Some(5 | 32 | 33)));
        if !busy {
            break;
        }
        disk.wait();
        result = attempt();
    }
    result
}
