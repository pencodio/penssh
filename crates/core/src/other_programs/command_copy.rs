//! The copy of the `penssh` command in PenSSH's data (docs/spec.md, Milestone 17, "Making the
//! copy"): Add to PATH copies `penssh-cli.exe` as `penssh.exe`, and `penssh-askpass.exe` beside
//! it, from the folder of the running `penssh.exe` into `%LOCALAPPDATA%\penssh\cli`, which goes on
//! the user PATH. A note next to the copy names the app, so the copy can start it. PenSSH makes
//! the copy again at each start when it differs from the files next to the app; a copy in use is
//! renamed to `.old` first and removed at a later start.

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use super::gate::is_same_program;

/// The copy folder's name inside `%LOCALAPPDATA%\penssh`. The process walk takes a `penssh.exe`
/// in a folder of this name for the command ([`super::process::is_penssh_command`]).
pub const COPY_FOLDER: &str = "cli";

/// The command program next to the app.
pub const SOURCE_COMMAND: &str = "penssh-cli.exe";

/// The copy's name, so terminals run it as `penssh`.
pub const COPY_COMMAND: &str = "penssh.exe";

/// ssh's askpass helper, next to the app and next to the copy under the same name.
pub const ASKPASS: &str = "penssh-askpass.exe";

/// The note next to the copy that names the app's `penssh.exe`.
pub const APP_NOTE: &str = "penssh-app.txt";

/// The file name of the app, which the note must name.
const APP_EXE: &str = "penssh.exe";

/// The end of the name of a copy moved out of the way while it was in use.
const OLD_SUFFIX: &str = ".old";

/// The end of the name of a new copy before it takes the old one's place.
const NEW_SUFFIX: &str = ".new";

/// How many `.old` names [`move_away`] tries: `<name>.old`, then `<name>.1.old` up to
/// `<name>.99.old`.
const OLD_NAMES: u32 = 100;

/// The copy folder: `%LOCALAPPDATA%\penssh\cli`.
///
/// @return the folder, or None when `LOCALAPPDATA` is not set.
pub fn copy_folder() -> Option<PathBuf> {
    crate::paths::local_data_dir().map(|dir| dir.join(COPY_FOLDER))
}

/// The two files the copy is made from, next to the app's `penssh.exe`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopySources {
    /// `penssh-cli.exe`.
    pub command: PathBuf,
    /// `penssh-askpass.exe`.
    pub askpass: PathBuf,
}

impl CopySources {
    /// The files next to an app.
    ///
    /// @param app_exe the app's `penssh.exe`.
    /// @return the sources (they may be missing).
    pub fn next_to(app_exe: &Path) -> CopySources {
        let folder = app_exe.parent().unwrap_or_else(|| Path::new(""));
        CopySources {
            command: folder.join(SOURCE_COMMAND),
            askpass: folder.join(ASKPASS),
        }
    }

    /// The first source that is not there: `penssh-cli.exe` first, then `penssh-askpass.exe`.
    ///
    /// @return its file name, or None when both are there.
    pub fn missing(&self) -> Option<&'static str> {
        if !self.command.is_file() {
            Some(SOURCE_COMMAND)
        } else if !self.askpass.is_file() {
            Some(ASKPASS)
        } else {
            None
        }
    }
}

/// The reason for a source that is not there.
///
/// @param file its file name.
/// @return "<file> is missing next to penssh.exe".
pub fn missing_reason(file: &str) -> String {
    format!("{file} is missing next to penssh.exe")
}

/// What [`install`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum CopyOutcome {
    /// Both copies were current already.
    Unchanged,
    /// At least one copy was made or made again.
    Copied,
    /// A copy in use was renamed to `.old` and the new one put in its place.
    ReplacedInUse,
}

/// Makes the copies and the note, or makes them again where they differ from the sources. When
/// nothing changed it reads four file entries and the note, and no exe.
///
/// @param sources the files next to the app.
/// @param folder the copy folder.
/// @param app_exe the app's `penssh.exe`, named in the note.
/// @return what was done, or the reason (lower case) of the first failure.
pub fn install(
    sources: &CopySources,
    folder: &Path,
    app_exe: &Path,
) -> Result<CopyOutcome, String> {
    if let Some(file) = sources.missing() {
        return Err(missing_reason(file));
    }
    std::fs::create_dir_all(folder).map_err(|error| crate::errors::io_reason(&error))?;
    remove_leftovers(folder);
    let askpass = place(&sources.askpass, &folder.join(ASKPASS))?;
    let command = place(&sources.command, &folder.join(COPY_COMMAND))?;
    write_note(folder, app_exe)?;
    Ok(askpass.max(command))
}

/// Takes the copies, the note and the leftovers away, then the folder when it is empty. A copy
/// in use is renamed to `.old` instead, so terminals no longer find it; it goes at a later start.
///
/// @param folder the copy folder.
/// @return the reason (lower case) when a copy could be neither removed nor renamed.
pub fn remove(folder: &Path) -> Result<(), String> {
    if !folder.is_dir() {
        return Ok(());
    }
    let askpass = move_away(&folder.join(ASKPASS));
    let command = move_away(&folder.join(COPY_COMMAND));
    // Best effort: what stays is removed by a later start or remove.
    let _ = std::fs::remove_file(folder.join(APP_NOTE));
    remove_leftovers(folder);
    let _ = std::fs::remove_dir(folder);
    askpass.and(command).map(|_| ())
}

/// Removes the `.old` and `.new` files left in the copy folder (by a copy that ran during a
/// Remove from PATH), then the folder when it is empty. Creates nothing; a file still in use
/// stays.
///
/// @param folder the copy folder.
pub fn clean_leftovers(folder: &Path) {
    if !folder.is_dir() {
        return;
    }
    remove_leftovers(folder);
    // Only an empty folder goes.
    let _ = std::fs::remove_dir(folder);
}

/// What the note next to a command says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppNote {
    /// The app is there.
    Found(PathBuf),
    /// The note names an app that is not there (any more).
    Gone(PathBuf),
    /// No usable note: missing, unreadable, empty, a relative path, another file name, or the
    /// command itself.
    NoNote,
}

/// Reads the note next to a command (the copy): its first line must be an absolute path whose
/// file name is `penssh.exe` (any case) and that is not the command itself.
///
/// @param command_exe the command's own exe.
/// @return the app, the app that is gone, or no note.
pub fn read_app_note(command_exe: &Path) -> AppNote {
    let Some(folder) = command_exe.parent() else {
        return AppNote::NoNote;
    };
    let Ok(text) = std::fs::read_to_string(folder.join(APP_NOTE)) else {
        return AppNote::NoNote;
    };
    let line = text
        .trim_start_matches('\u{feff}')
        .lines()
        .next()
        .unwrap_or("")
        .trim();
    let app = PathBuf::from(line);
    let named_app = app
        .file_name()
        .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case(APP_EXE));
    if line.is_empty()
        || !app.is_absolute()
        || !named_app
        || is_same_program(Some(line), Some(command_exe))
    {
        return AppNote::NoNote;
    }
    if app.is_file() {
        AppNote::Found(app)
    } else {
        AppNote::Gone(app)
    }
}

/// Puts one copy in place unless it is current: copies the source to `<name>.new`, moves the old
/// copy out of the way and renames the new one.
///
/// @param source the source file.
/// @param target the copy.
/// @return what was done, or the reason.
fn place(source: &Path, target: &Path) -> Result<CopyOutcome, String> {
    if is_current(source, target) {
        return Ok(CopyOutcome::Unchanged);
    }
    let new = with_suffix(target, NEW_SUFFIX);
    // `std::fs::copy` keeps the source's modified time, so the next start compares times only.
    std::fs::copy(source, &new).map_err(|error| crate::errors::io_reason(&error))?;
    let moved = match move_away(target) {
        Ok(moved) => moved,
        Err(reason) => {
            let _ = std::fs::remove_file(&new);
            return Err(reason);
        }
    };
    if let Err(error) = std::fs::rename(&new, target) {
        if let Some(old) = &moved {
            // Best effort: puts the old copy back.
            let _ = std::fs::rename(old, target);
        }
        let _ = std::fs::remove_file(&new);
        return Err(crate::errors::io_reason(&error));
    }
    Ok(if moved.is_some() {
        CopyOutcome::ReplacedInUse
    } else {
        CopyOutcome::Copied
    })
}

/// Tells whether the copy is current: same size and modified time as the source, or, when only
/// the times differ, the same bytes (then the copy gets the source's time, best effort).
///
/// @param source the source file.
/// @param copy the copy.
/// @return true when it is current.
fn is_current(source: &Path, copy: &Path) -> bool {
    let (Ok(source_facts), Ok(copy_facts)) = (std::fs::metadata(source), std::fs::metadata(copy))
    else {
        return false;
    };
    if source_facts.len() != copy_facts.len() {
        return false;
    }
    let (Ok(source_time), Ok(copy_time)) = (source_facts.modified(), copy_facts.modified()) else {
        return false;
    };
    if source_time == copy_time {
        return true;
    }
    if !same_bytes(source, copy) {
        return false;
    }
    // A copy in use cannot be opened for writing; it is compared by its bytes again next time.
    if let Ok(file) = File::options().write(true).open(copy) {
        let _ = file.set_modified(source_time);
    }
    true
}

/// Compares two files of the same size byte for byte.
///
/// @param first one file.
/// @param second the other file.
/// @return true when the bytes are the same.
fn same_bytes(first: &Path, second: &Path) -> bool {
    let (Ok(mut first), Ok(mut second)) = (File::open(first), File::open(second)) else {
        return false;
    };
    let mut first_chunk = vec![0_u8; 64 * 1024];
    let mut second_chunk = vec![0_u8; 64 * 1024];
    loop {
        let Ok(read) = first.read(&mut first_chunk) else {
            return false;
        };
        if read == 0 {
            // The sizes match, so the second file has ended too.
            return true;
        }
        let (Some(first_part), Some(second_part)) =
            (first_chunk.get(..read), second_chunk.get_mut(..read))
        else {
            return false;
        };
        if second.read_exact(second_part).is_err() || first_part != &*second_part {
            return false;
        }
    }
}

/// Gets a file out of the way: removes it, or, when that fails (a running exe), renames it to a
/// free `.old` name (Windows lets a running exe be renamed).
///
/// @param file the file.
/// @return the `.old` file when it was renamed, None when it was removed or not there, or the
///   reason when neither worked.
fn move_away(file: &Path) -> Result<Option<PathBuf>, String> {
    let removal = match std::fs::remove_file(file) {
        Ok(()) => return Ok(None),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => error,
    };
    let name = file
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut last_error = removal;
    for number in 0..OLD_NAMES {
        let old_name = if number == 0 {
            format!("{name}{OLD_SUFFIX}")
        } else {
            format!("{name}.{number}{OLD_SUFFIX}")
        };
        let old = file.with_file_name(old_name);
        // An older `.old` that no longer runs makes room.
        let _ = std::fs::remove_file(&old);
        if old.exists() {
            continue;
        }
        match std::fs::rename(file, &old) {
            Ok(()) => return Ok(Some(old)),
            Err(error) => last_error = error,
        }
    }
    Err(crate::errors::io_reason(&last_error))
}

/// Removes the `.old` and `.new` files in the folder. One still in use stays.
///
/// @param folder the copy folder.
fn remove_leftovers(folder: &Path) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_lowercase();
        if name.ends_with(OLD_SUFFIX) || name.ends_with(NEW_SUFFIX) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Writes the note that names the app, unless it says so already.
///
/// @param folder the copy folder.
/// @param app_exe the app's `penssh.exe`.
/// @return the reason when it could not be written.
fn write_note(folder: &Path, app_exe: &Path) -> Result<(), String> {
    let note = folder.join(APP_NOTE);
    let text = format!("{}\r\n", app_exe.display());
    if std::fs::read_to_string(&note).is_ok_and(|current| current == text) {
        return Ok(());
    }
    crate::file_write::write_replacing(&note, &text)
        .map_err(|error| crate::errors::io_reason(&error))
}

/// A file's path with something added to its name.
///
/// @param file the file.
/// @param suffix what is added, such as `.new`.
/// @return the new path.
fn with_suffix(file: &Path, suffix: &str) -> PathBuf {
    let mut name = file.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

#[cfg(test)]
mod tests;
