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
//! ```
//!
//! A missing file or key, or a value PenSSH does not know, means the default; a wrong `parallel`
//! gives a warning for the window's Log. PenSSH writes the file when the Settings dialog saves,
//! and once at start to take `lock_after` over from the old `keys.toml`: the other values stay,
//! comments do not. A file that cannot be read is never overwritten.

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

/// Every change of `settings.toml` in this process goes through this lock: the Settings
/// dialog's writer thread and the Other programs rows' thread both change the file, and each
/// must read it again and write it without the other in between.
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
mod tests {
    use super::{
        DEFAULT_PARALLEL, LockAfter, SettingsChange, SettingsWriter, parse, read, read_at_start,
        save,
    };
    use crate::terminal::TerminalKind;
    use std::path::PathBuf;

    /// A fresh folder under the system temp folder, removed when dropped.
    struct Folder(PathBuf);

    impl Folder {
        fn new() -> Folder {
            let path = std::env::temp_dir().join(format!(
                "penssh-settings-test-{}",
                crate::profiles::new_id(&[])
            ));
            std::fs::create_dir_all(&path).unwrap();
            Folder(path)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn the_dialog_and_the_path_record_write_at_once_without_losing_a_value() {
        let folder = Folder::new();
        let path = folder.0.join("settings.toml");
        let rounds = 40;
        let dialog_path = path.clone();
        let dialog = std::thread::spawn(move || {
            for round in 0..rounds {
                let lock_after = if round % 2 == 0 {
                    LockAfter::Hours4
                } else {
                    LockAfter::Minutes15
                };
                super::save_change(
                    &dialog_path,
                    &SettingsChange {
                        lock_after: Some(lock_after),
                        default_terminal: Some(Some(TerminalKind::Pwsh)),
                    },
                )
                .unwrap();
            }
        });
        let rows_path = path.clone();
        let rows = std::thread::spawn(move || {
            for round in 0..rounds {
                let folders = vec![PathBuf::from(format!(r"D:\PenSSH-{round}\cli"))];
                super::save_path_folders(&rows_path, &folders).unwrap();
            }
        });
        dialog.join().unwrap();
        rows.join().unwrap();
        // Each writer's last value is there: neither wrote over the other's.
        let settings = read(Some(&path));
        assert_eq!(settings.lock_after, Some(LockAfter::Minutes15));
        assert_eq!(settings.default_terminal, Some(TerminalKind::Pwsh));
        assert_eq!(
            super::read_path_folders(&path),
            [PathBuf::from(format!(r"D:\PenSSH-{}\cli", rounds - 1))]
        );
        // No temporary file is left.
        let names: Vec<String> = std::fs::read_dir(&folder.0)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["settings.toml"]);
    }

    #[test]
    fn a_missing_file_or_key_means_four() {
        let folder = Folder::new();
        let missing = read(Some(&folder.0.join("settings.toml")));
        assert_eq!(missing.transfers.parallel, DEFAULT_PARALLEL);
        assert_eq!(missing.warning, None);
        assert_eq!(missing.lock_after, None);
        assert_eq!(missing.default_terminal, None);
        assert_eq!(read(None).transfers.parallel, DEFAULT_PARALLEL);

        let empty = parse("", "settings.toml");
        assert_eq!(empty.transfers.parallel, DEFAULT_PARALLEL);
        assert_eq!(empty.warning, None);
        let other = parse("[transfers]\nother = 1\n", "settings.toml");
        assert_eq!(other.transfers.parallel, DEFAULT_PARALLEL);
        assert_eq!(other.warning, None);
    }

    #[test]
    fn a_value_from_one_to_eight_is_used() {
        for parallel in 1..=8 {
            let read = parse(
                &format!("[transfers]\nparallel = {parallel}  # 1 to 8\n"),
                "settings.toml",
            );
            assert_eq!(read.transfers.parallel, parallel);
            assert_eq!(read.warning, None);
        }
    }

    #[test]
    fn a_value_out_of_range_means_four_with_a_warning() {
        for text in [
            "[transfers]\nparallel = 0\n",
            "[transfers]\nparallel = 9\n",
            "[transfers]\nparallel = -2\n",
            "[transfers]\nparallel = \"six\"\n",
        ] {
            let read = parse(text, "settings.toml");
            assert_eq!(read.transfers.parallel, DEFAULT_PARALLEL, "{text}");
            let warning = read.warning.unwrap_or_default();
            assert!(warning.contains("from 1 to 8"), "{warning}");
        }
        let broken = parse("[transfers\nparallel = 2\n", "settings.toml");
        assert_eq!(broken.transfers.parallel, DEFAULT_PARALLEL);
        assert!(broken.warning.is_some());
    }

    #[test]
    fn a_file_on_disk_is_read() {
        let folder = Folder::new();
        let path = folder.0.join("settings.toml");
        std::fs::write(&path, "[transfers]\nparallel = 2\n").unwrap();
        let read = read(Some(&path));
        assert_eq!(read.transfers.parallel, 2);
    }

    #[test]
    fn the_lock_time_and_the_default_terminal_are_read() {
        let read = parse(
            "[keys]\nlock_after = \"never\"\n\n[terminal]\ndefault = \"pwsh\"\n",
            "settings.toml",
        );
        assert_eq!(read.lock_after, Some(LockAfter::Never));
        assert_eq!(read.default_terminal, Some(TerminalKind::Pwsh));
        assert_eq!(read.warning, None);

        // Values PenSSH does not know fall back to the defaults.
        let unknown = parse(
            "[keys]\nlock_after = \"2h\"\n\n[terminal]\ndefault = \"cmd\"\n",
            "settings.toml",
        );
        assert_eq!(unknown.lock_after, None);
        assert_eq!(unknown.default_terminal, None);
    }

    #[test]
    fn saving_writes_the_three_values_and_keeps_the_others() {
        let folder = Folder::new();
        let path = folder.0.join("sub").join("settings.toml");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            "# my notes\n[transfers]\nparallel = 6  # faster\nother = \"kept\"\n\n[later]\nx = 1\n",
        )
        .unwrap();
        save(&path, LockAfter::Minutes15, Some(TerminalKind::Powershell)).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("# my notes"), "{text}");
        let again = read(Some(&path));
        assert_eq!(again.transfers.parallel, 6);
        assert_eq!(again.lock_after, Some(LockAfter::Minutes15));
        assert_eq!(again.default_terminal, Some(TerminalKind::Powershell));
        assert!(text.contains("other = \"kept\""), "{text}");
        assert!(text.contains("[later]"), "{text}");
        assert!(text.contains("lock_after = \"15m\""), "{text}");
        assert!(text.contains("default = \"powershell\""), "{text}");

        // "Until PenSSH closes" is stored as `never`; no default terminal takes the key out.
        save(&path, LockAfter::Never, None).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("lock_after = \"never\""), "{text}");
        assert_eq!(read(Some(&path)).default_terminal, None);

        // A missing file is made, folder and all.
        let fresh = folder.0.join("new").join("settings.toml");
        save(
            &fresh,
            LockAfter::Hours4,
            Some(TerminalKind::WindowsTerminal),
        )
        .unwrap();
        let read_fresh = read(Some(&fresh));
        assert_eq!(read_fresh.lock_after, Some(LockAfter::Hours4));
        assert_eq!(
            read_fresh.default_terminal,
            Some(TerminalKind::WindowsTerminal)
        );
        assert_eq!(read_fresh.transfers.parallel, DEFAULT_PARALLEL);
    }

    #[test]
    fn a_broken_file_is_never_overwritten() {
        let folder = Folder::new();
        let path = folder.0.join("settings.toml");
        std::fs::write(&path, "[keys\nlock_after = ").unwrap();
        let error = save(&path, LockAfter::Hour1, None).unwrap_err();
        assert!(error.contains("does not overwrite it"), "{error}");
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "[keys\nlock_after = "
        );
    }

    #[test]
    fn the_lock_time_is_taken_from_keys_toml_once() {
        let folder = Folder::new();
        let path = folder.0.join("settings.toml");
        let keys = folder.0.join("keys.toml");
        let keys_text = "lock_after = \"4h\"\n\n[[key]]\npath = \"~/.ssh/a\"\n";
        std::fs::write(&keys, keys_text).unwrap();
        std::fs::write(&path, "[transfers]\nparallel = 3\n").unwrap();

        let first = read_at_start(Some(&path), Some(&keys));
        assert_eq!(first.lock_after, Some(LockAfter::Hours4));
        assert_eq!(first.transfers.parallel, 3);
        let written = read(Some(&path));
        assert_eq!(written.lock_after, Some(LockAfter::Hours4));
        assert_eq!(written.transfers.parallel, 3);
        // keys.toml is left as it is.
        assert_eq!(std::fs::read_to_string(&keys).unwrap(), keys_text);

        // Once settings.toml has a value, keys.toml no longer counts.
        save(&path, LockAfter::Minutes15, None).unwrap();
        let later = read_at_start(Some(&path), Some(&keys));
        assert_eq!(later.lock_after, Some(LockAfter::Minutes15));
        assert_eq!(read(Some(&path)).lock_after, Some(LockAfter::Minutes15));
    }

    #[test]
    fn nothing_is_copied_without_a_lock_time_in_keys_toml() {
        let folder = Folder::new();
        let path = folder.0.join("settings.toml");
        let keys = folder.0.join("keys.toml");

        // No keys.toml: no settings.toml is made.
        let none = read_at_start(Some(&path), Some(&keys));
        assert_eq!(none.lock_after, None);
        assert!(!path.exists());

        // keys.toml without lock_after: nothing to copy.
        std::fs::write(&keys, "[[key]]\npath = \"~/.ssh/a\"\n").unwrap();
        assert_eq!(read_at_start(Some(&path), Some(&keys)).lock_after, None);
        assert!(!path.exists());

        // A broken settings.toml is not overwritten by the copy.
        std::fs::write(&keys, "lock_after = \"15m\"\n").unwrap();
        std::fs::write(&path, "[keys").unwrap();
        let broken = read_at_start(Some(&path), Some(&keys));
        assert_eq!(broken.lock_after, None);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "[keys");
    }

    #[test]
    fn the_writer_saves_changes_in_order_off_the_calling_thread() {
        let folder = Folder::new();
        let path = folder.0.join("settings.toml");
        std::fs::write(&path, "[terminal]\ndefault = \"pwsh\"\n").unwrap();
        let (done, saves) = std::sync::mpsc::channel();
        let notify = std::sync::Arc::new(move || {
            let _ = done.send(());
        });
        let writer = SettingsWriter::start(path.clone(), notify);
        writer.save(SettingsChange {
            lock_after: Some(LockAfter::Minutes15),
            default_terminal: None,
        });
        writer.save(SettingsChange {
            lock_after: Some(LockAfter::Hours4),
            default_terminal: None,
        });
        for _ in 0..2 {
            saves
                .recv_timeout(std::time::Duration::from_secs(10))
                .unwrap();
        }
        assert_eq!(writer.take_error(), None);
        let saved = read(Some(&path));
        assert_eq!(saved.lock_after, Some(LockAfter::Hours4));
        // A change without a terminal keeps the saved one.
        assert_eq!(saved.default_terminal, Some(TerminalKind::Pwsh));

        // A failed save is reported once.
        std::fs::write(&path, "[keys").unwrap();
        writer.save(SettingsChange {
            lock_after: Some(LockAfter::Hour1),
            default_terminal: Some(None),
        });
        saves
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        let error = writer.take_error().unwrap();
        assert!(error.contains("does not overwrite it"), "{error}");
        assert_eq!(writer.take_error(), None);
    }

    #[test]
    fn dropping_the_writer_saves_the_changes_already_sent() {
        let folder = Folder::new();
        let path = folder.0.join("settings.toml");
        // Each save takes a while, as on a slow disk.
        let notify = std::sync::Arc::new(|| {
            std::thread::sleep(std::time::Duration::from_millis(200));
        });
        let writer = SettingsWriter::start(path.clone(), notify);
        writer.save(SettingsChange {
            lock_after: Some(LockAfter::Minutes15),
            default_terminal: None,
        });
        writer.save(SettingsChange {
            lock_after: Some(LockAfter::Hours4),
            default_terminal: None,
        });
        // PenSSH quits right away.
        drop(writer);
        assert_eq!(read(Some(&path)).lock_after, Some(LockAfter::Hours4));
    }

    #[test]
    fn lock_times_have_labels_and_durations() {
        assert_eq!(LockAfter::Hour1.label(), "1 hour");
        assert_eq!(LockAfter::Never.label(), "Until PenSSH closes");
        assert_eq!(LockAfter::default(), LockAfter::Hour1);
        assert_eq!(LockAfter::Never.duration(), None);
        assert_eq!(
            LockAfter::Minutes15.duration(),
            Some(std::time::Duration::from_secs(900))
        );
    }
}
