//! `%APPDATA%\penssh\settings.toml`: the app settings (docs/spec.md, Milestone 7, "Parallel
//! transfers", and Milestone 10, "Settings dialog").
//!
//! ```toml
//! [transfers]
//! parallel = 4                   # 1 to 8
//!
//! [keys]
//! lock_after = "1h"              # "15m", "1h", "4h" or "never"
//!
//! [terminal]
//! default = "windows-terminal"   # or "pwsh", "powershell"
//!
//! [updates]
//! daily_check = true             # Milestone 19
//! ```
//!
//! A missing file or key, or a value PenSSH does not know, means the default; a wrong `parallel`
//! gives a warning for the window's Log. PenSSH writes the file when the Settings dialog, the
//! Other programs rows or the Updates dialog save, and once at start to take `lock_after` over
//! from the old `keys.toml`: the other values stay, comments do not. A file that cannot be read is
//! never overwritten.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::file_write::write_replacing_shared;
use crate::terminal::TerminalKind;

/// The number of parallel transfers when the file says nothing usable.
pub const DEFAULT_PARALLEL: usize = 4;
/// The lowest number of parallel transfers.
pub const MIN_PARALLEL: usize = 1;
/// The highest number of parallel transfers.
pub const MAX_PARALLEL: usize = 8;

/// How long an unlocked key stays in memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum LockAfter {
    #[serde(rename = "15m")]
    Minutes15,
    #[default]
    #[serde(rename = "1h")]
    Hour1,
    #[serde(rename = "4h")]
    Hours4,
    /// Until PenSSH closes; stored as `never`.
    #[serde(rename = "never")]
    Never,
}

impl LockAfter {
    /// Every choice, in the order of the Settings dialog's list.
    pub const ALL: [LockAfter; 4] = [
        LockAfter::Minutes15,
        LockAfter::Hour1,
        LockAfter::Hours4,
        LockAfter::Never,
    ];

    /// The text of the list in the Settings dialog.
    ///
    /// @return "15 minutes", "1 hour", "4 hours" or "Until PenSSH closes".
    pub fn label(self) -> &'static str {
        match self {
            LockAfter::Minutes15 => "15 minutes",
            LockAfter::Hour1 => "1 hour",
            LockAfter::Hours4 => "4 hours",
            LockAfter::Never => "Until PenSSH closes",
        }
    }

    /// How long a key stays unlocked.
    ///
    /// @return the time, or None until PenSSH closes.
    pub fn duration(self) -> Option<Duration> {
        match self {
            LockAfter::Minutes15 => Some(Duration::from_secs(15 * 60)),
            LockAfter::Hour1 => Some(Duration::from_secs(60 * 60)),
            LockAfter::Hours4 => Some(Duration::from_secs(4 * 60 * 60)),
            LockAfter::Never => None,
        }
    }
}

/// The transfer settings a window uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TransferSettings {
    /// At most this many files or tar streams run at once in a window.
    pub parallel: usize,
}

impl Default for TransferSettings {
    fn default() -> Self {
        TransferSettings {
            parallel: DEFAULT_PARALLEL,
        }
    }
}

/// The settings read from the file and what was wrong with it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReadSettings {
    pub transfers: TransferSettings,
    /// `[keys] lock_after`, or None when the file has no usable value (then 1 hour applies).
    pub lock_after: Option<LockAfter>,
    /// `[terminal] default`, or None when the file has no usable value (then the first terminal
    /// found on `PATH` applies).
    pub default_terminal: Option<TerminalKind>,
    /// A warning about `parallel` for the Log, or None when the file was fine or missing.
    pub warning: Option<String>,
}

/// Reads `settings.toml`. A missing file is not an error.
///
/// @param path the file, or None when `APPDATA` is not set.
/// @return the settings and a warning when the file or a value was wrong.
pub fn read(path: Option<&Path>) -> ReadSettings {
    let Some(path) = path else {
        return ReadSettings::default();
    };
    match std::fs::read_to_string(path) {
        Ok(text) => parse(&text, &path.display().to_string()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => ReadSettings::default(),
        Err(error) => ReadSettings {
            warning: Some(format!(
                "{} could not be read: {} Using {DEFAULT_PARALLEL} parallel transfers.",
                path.display(),
                crate::errors::io_text(&error)
            )),
            ..ReadSettings::default()
        },
    }
}

/// Reads the text of `settings.toml`.
///
/// @param text the file's text.
/// @param name the file name for the warning.
/// @return the settings and a warning when `parallel` was wrong.
pub fn parse(text: &str, name: &str) -> ReadSettings {
    let mut result = ReadSettings::default();
    let table: toml::Table = match text.parse() {
        Ok(table) => table,
        Err(error) => {
            result.warning = Some(format!(
                "{name} could not be read: {} Using {DEFAULT_PARALLEL} parallel transfers.",
                crate::errors::sentence(error.message())
            ));
            return result;
        }
    };
    result.lock_after = value_in(&table, "keys", "lock_after")
        .and_then(|value| value.clone().try_into::<LockAfter>().ok());
    result.default_terminal = value_in(&table, "terminal", "default")
        .and_then(|value| value.clone().try_into::<TerminalKind>().ok());
    let Some(value) = value_in(&table, "transfers", "parallel") else {
        return result;
    };
    let parallel = value
        .as_integer()
        .and_then(|number| usize::try_from(number).ok())
        .filter(|number| (MIN_PARALLEL..=MAX_PARALLEL).contains(number));
    match parallel {
        Some(parallel) => result.transfers.parallel = parallel,
        None => {
            result.warning = Some(format!(
                "{name}: parallel = {value} is not a number from {MIN_PARALLEL} to {MAX_PARALLEL}. \
                 Using {DEFAULT_PARALLEL} parallel transfers."
            ));
        }
    }
    result
}

/// Finds `[section] key` in the file's table.
///
/// @param table the whole file.
/// @param section the section name: "keys".
/// @param key the key name: "lock_after".
/// @return the value, or None when the section or key is missing.
fn value_in<'table>(
    table: &'table toml::Table,
    section: &str,
    key: &str,
) -> Option<&'table toml::Value> {
    table
        .get(section)
        .and_then(toml::Value::as_table)
        .and_then(|values| values.get(key))
}

/// Saves the two values of the Settings dialog. The other values of the file stay; comments do
/// not.
///
/// @param path the file: `%APPDATA%\penssh\settings.toml`.
/// @param lock_after the lock time.
/// @param default_terminal the default terminal; None takes `[terminal] default` out.
/// @return the message for the dialog when the file could not be read or written.
pub fn save(
    path: &Path,
    lock_after: LockAfter,
    default_terminal: Option<TerminalKind>,
) -> Result<(), String> {
    save_change(
        path,
        &SettingsChange {
            lock_after: Some(lock_after),
            default_terminal: Some(default_terminal),
        },
    )
}

/// What to change in `settings.toml`; None leaves a value as it is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SettingsChange {
    /// The new lock time.
    pub lock_after: Option<LockAfter>,
    /// The new default terminal; `Some(None)` takes the saved one out.
    pub default_terminal: Option<Option<TerminalKind>>,
}

/// Changes some values of `settings.toml`, keeping the others (comments are not kept).
///
/// @param path the file.
/// @param change what to change.
/// @return the message when the file could not be read or written.
pub fn save_change(path: &Path, change: &SettingsChange) -> Result<(), String> {
    change_file(path, &|table| {
        if let Some(lock_after) = change.lock_after {
            set_value(table, "keys", "lock_after", Some(lock_after))?;
        }
        if let Some(default_terminal) = change.default_terminal {
            set_value(table, "terminal", "default", default_terminal)?;
        }
        Ok(())
    })
}

/// Saves settings on a thread of its own, one change after the other in the order they were
/// sent, so the UI never waits for the disk. Dropping it waits for the changes already sent, so
/// one made just before PenSSH quits is not lost.
pub struct SettingsWriter {
    /// None once the writer is being dropped.
    changes: Option<std::sync::mpsc::Sender<SettingsChange>>,
    results: std::sync::mpsc::Receiver<Result<(), String>>,
    /// The writer thread; None once joined.
    thread: Option<std::thread::JoinHandle<()>>,
}

impl SettingsWriter {
    /// Starts the writer. Its thread ends when the writer is dropped, after the last change.
    ///
    /// @param path the file: `%APPDATA%\penssh\settings.toml`.
    /// @param notify called after each save, so the UI looks at the result.
    /// @return the writer.
    pub fn start(path: PathBuf, notify: Arc<dyn Fn() + Send + Sync>) -> SettingsWriter {
        let (changes, change_receiver) = std::sync::mpsc::channel::<SettingsChange>();
        let (result_sender, results) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            while let Ok(change) = change_receiver.recv() {
                if result_sender.send(save_change(&path, &change)).is_err() {
                    return;
                }
                notify();
            }
        });
        SettingsWriter {
            changes: Some(changes),
            results,
            thread: Some(thread),
        }
    }

    /// Sends a change to be saved.
    ///
    /// @param change what to change.
    pub fn save(&self, change: SettingsChange) {
        // The thread only stops when the writer is dropped, so a failed send changes nothing.
        if let Some(changes) = &self.changes {
            let _ = changes.send(change);
        }
    }

    /// Takes the results of the saves done since the last call.
    ///
    /// @return the message of the last failed save, or None when all of them worked.
    pub fn take_error(&self) -> Option<String> {
        let mut error = None;
        while let Ok(result) = self.results.try_recv() {
            if let Err(message) = result {
                error = Some(message);
            }
        }
        error
    }
}

impl Drop for SettingsWriter {
    /// Lets the thread save the changes already sent, then waits for it to end.
    fn drop(&mut self) {
        // No sender left: the thread's loop ends after the last change.
        self.changes = None;
        if let Some(thread) = self.thread.take() {
            // A panic in the writer has nothing left to report to.
            let _ = thread.join();
        }
    }
}

/// Reads the settings at the start of PenSSH. When the file has no `[keys] lock_after` and the
/// old `keys.toml` names one, that value is copied to `settings.toml` (once: after that the
/// file has it). `keys.toml` itself is never written or deleted.
///
/// @param path the file: `%APPDATA%\penssh\settings.toml`, or None when `APPDATA` is not set.
/// @param old_keys the old key list: `%APPDATA%\penssh\keys.toml`, or None.
/// @return the settings, with the copied lock time when there was one.
pub fn read_at_start(path: Option<&Path>, old_keys: Option<&Path>) -> ReadSettings {
    let mut settings = read(path);
    let Some(path) = path else {
        return settings;
    };
    let Ok(table) = read_for_writing(path) else {
        return settings;
    };
    if value_in(&table, "keys", "lock_after").is_some() {
        return settings;
    }
    let Some(old_lock_after) = old_keys
        .and_then(crate::agent::list::read_old)
        .and_then(|old| old.lock_after)
    else {
        return settings;
    };
    settings.lock_after = Some(old_lock_after);
    // A failed copy keeps the old time for this run and is tried again at the next start.
    let _ = change_file(path, &|table| {
        if value_in(table, "keys", "lock_after").is_some() {
            return Ok(());
        }
        set_value(table, "keys", "lock_after", Some(old_lock_after))
    });
    settings
}

/// Reads `[other_programs] path_folders`: the `cli` folders PenSSH added to the user's PATH
/// itself (docs/spec.md, Milestone 11, "Core API for Settings (step 5)"). Plain paths, no secret.
///
/// @param path the file: `%APPDATA%\penssh\settings.toml`.
/// @return the folders; empty when the file, the key or a usable value is missing.
pub fn read_path_folders(path: &Path) -> Vec<PathBuf> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(table) = text.parse::<toml::Table>() else {
        return Vec::new();
    };
    value_in(&table, "other_programs", "path_folders")
        .and_then(toml::Value::as_array)
        .map(|values| {
            values
                .iter()
                .filter_map(toml::Value::as_str)
                .filter(|text| !text.is_empty())
                .map(PathBuf::from)
                .collect()
        })
        .unwrap_or_default()
}

/// Writes `[other_programs] path_folders`, keeping the file's other values; an empty list takes
/// the key out.
///
/// @param path the file.
/// @param folders the folders.
/// @return the message when the file could not be read or written.
pub fn save_path_folders(path: &Path, folders: &[PathBuf]) -> Result<(), String> {
    let texts: Vec<String> = folders
        .iter()
        .map(|folder| folder.display().to_string())
        .collect();
    change_file(path, &|table| {
        let value = if texts.is_empty() {
            None
        } else {
            Some(texts.clone())
        };
        set_value(table, "other_programs", "path_folders", value)
    })
}

/// Reads `[updates] daily_check`: whether PenSSH looks for a new release once a day
/// (docs/spec.md, Milestone 19).
///
/// @param path the file: `%APPDATA%\penssh\settings.toml`.
/// @return the switch; true when the file, the key or a usable value is missing, false when the
///   file is there but cannot be read: the user may have switched the check off in it.
pub fn read_daily_check(path: &Path) -> bool {
    match read_for_writing(path) {
        Ok(table) => value_in(&table, "updates", "daily_check")
            .and_then(toml::Value::as_bool)
            .unwrap_or(true),
        Err(_) => false,
    }
}

/// Writes `[updates] daily_check`, keeping the file's other values.
///
/// @param path the file.
/// @param daily_check the switch.
/// @return the message when the file could not be read or written.
pub fn save_daily_check(path: &Path, daily_check: bool) -> Result<(), String> {
    change_file(path, &|table| {
        set_value(table, "updates", "daily_check", Some(daily_check))
    })
}

/// Every change of `settings.toml` in this process goes through this lock: the Settings
/// dialog's writer thread, the Other programs rows' thread and the updater change the file, and
/// each must read it again and write it without the other in between.
static FILE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Reads `settings.toml`, changes the table and writes it, all under [`FILE_LOCK`].
///
/// @param path the file.
/// @param edit changes the table.
/// @return the message when the file could not be read or written, or the edit's own.
fn change_file(
    path: &Path,
    edit: &dyn Fn(&mut toml::Table) -> Result<(), String>,
) -> Result<(), String> {
    let _guard = match FILE_LOCK.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    let mut table = read_for_writing(path)?;
    edit(&mut table)?;
    write_table(path, &table)
}

/// Reads the file as a table to change, refusing a file that exists but cannot be read.
///
/// @param path the file.
/// @return the table (empty for a missing file), or the message why it must not be written.
fn read_for_writing(path: &Path) -> Result<toml::Table, String> {
    let refused = || {
        format!(
            "{} could not be read, so PenSSH does not overwrite it. Fix or move the file first.",
            path.display()
        )
    };
    match std::fs::read_to_string(path) {
        Ok(text) => text.parse::<toml::Table>().map_err(|_| refused()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(toml::Table::new()),
        Err(_) => Err(refused()),
    }
}

/// Sets or takes out `[section] key`.
///
/// @param table the whole file.
/// @param section the section name.
/// @param key the key name.
/// @param value the new value, or None to take the key out.
/// @return the message when the value cannot be written as TOML.
fn set_value<T: Serialize>(
    table: &mut toml::Table,
    section: &str,
    key: &str,
    value: Option<T>,
) -> Result<(), String> {
    let Some(value) = value else {
        if let Some(values) = table.get_mut(section).and_then(toml::Value::as_table_mut) {
            values.remove(key);
        }
        return Ok(());
    };
    let value = toml::Value::try_from(value).map_err(|error| error.to_string())?;
    let entry = table
        .entry(section.to_owned())
        .or_insert_with(|| toml::Value::Table(toml::Table::new()));
    if !entry.is_table() {
        *entry = toml::Value::Table(toml::Table::new());
    }
    if let Some(values) = entry.as_table_mut() {
        values.insert(key.to_owned(), value);
    }
    Ok(())
}

/// Writes the table: a `.tmp` file of its own name renamed over the old one, tried again while
/// another process holds the file open.
///
/// @param path the file.
/// @param table the whole file.
/// @return the message when it could not be written.
fn write_table(path: &Path, table: &toml::Table) -> Result<(), String> {
    let text = toml::to_string(table).map_err(|error| error.to_string())?;
    write_replacing_shared(path, &text, &|_temporary| Ok(())).map_err(|error| {
        format!(
            "{} could not be saved: {}",
            path.display(),
            crate::errors::io_text(&error)
        )
    })
}

#[cfg(test)]
mod tests;
