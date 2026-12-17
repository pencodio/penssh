//! `%APPDATA%\penssh\profiles.toml`: reading, saving and watching the profile store.
//!
//! The file holds no secrets. It is written to a `.tmp` file first and then renamed over the old
//! one. A file that cannot be read is never overwritten.
//!
//! Migration (docs/spec.md, Milestone 10, "Migration of profiles.toml"): each time the file is
//! read, profiles with `login = "agent"` (written by an older PenSSH) become key profiles with a
//! key file chosen by [`choose_key_file`]. Before the first rewrite, the file as it was is copied
//! to `profiles.toml.before-keys` (once, never overwritten); then the migrated profiles are saved
//! at once.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use super::Profile;
use super::ssh_config::{ConfigHost, SshConfig};
use super::watch::ProfilesToWatch;
use crate::file_write::write_replacing;

/// The default key files ssh tries, in the order of the migration's step 4.
const DEFAULT_KEY_FILES: [&str; 3] = ["id_ed25519", "id_ecdsa", "id_rsa"];

/// The end of the backup file's name: `profiles.toml.before-keys`.
const BACKUP_SUFFIX: &str = ".before-keys";

/// Where the migration of `login = "agent"` profiles looks for their key file.
#[derive(Debug, Clone, Default)]
pub struct KeySources {
    /// The user folder, for `~` and the default key files in `~/.ssh`.
    pub home: Option<PathBuf>,
    /// `~/.ssh/config`.
    pub ssh_config: Option<PathBuf>,
    /// `~/.ssh`, where relative `Include` paths start.
    pub ssh_dir: Option<PathBuf>,
    /// The old key list, `%APPDATA%\penssh\keys.toml`.
    pub old_keys: Option<PathBuf>,
}

impl KeySources {
    /// The user's real files.
    ///
    /// @return the sources.
    pub fn from_environment() -> KeySources {
        KeySources {
            home: crate::paths::home_dir(),
            ssh_config: crate::paths::ssh_config_file(),
            ssh_dir: crate::paths::ssh_dir(),
            old_keys: crate::paths::keys_file(),
        }
    }

    /// Reads what the migration needs: the config hosts and the old key list.
    ///
    /// @return the hosts of `~/.ssh/config` and the paths of `keys.toml`.
    fn read(&self) -> (Vec<ConfigHost>, Vec<String>) {
        let hosts = match (self.ssh_config.as_deref(), self.ssh_dir.as_deref()) {
            (Some(config), Some(ssh_dir)) => {
                SshConfig::load(config, ssh_dir, self.home.as_deref()).hosts
            }
            _ => Vec::new(),
        };
        let old_keys = self
            .old_keys
            .as_deref()
            .and_then(crate::agent::list::read_old)
            .map(|old| old.paths)
            .unwrap_or_default();
        (hosts, old_keys)
    }
}

/// Chooses the key file of a profile that had `login = "agent"`; the first match wins:
/// 1. its own `key_file`, when not empty;
/// 2. the first IdentityFile of the one `~/.ssh/config` host whose name or HostName is the
///    profile's host (skipped when several hosts match);
/// 3. the only key of the old `keys.toml`;
/// 4. the only one of `~/.ssh/id_ed25519`, `id_ecdsa` and `id_rsa` that exists;
/// 5. otherwise none: the profile shows "No key".
///
/// @param profile the profile.
/// @param hosts the hosts of `~/.ssh/config`.
/// @param old_keys the key paths of the old `keys.toml`.
/// @param home the user folder, or None when it is unknown.
/// @return the key file as stored (`~` form where it applies), or "" for none.
pub fn choose_key_file(
    profile: &Profile,
    hosts: &[ConfigHost],
    old_keys: &[String],
    home: Option<&Path>,
) -> String {
    if !profile.key_file.trim().is_empty() {
        return profile.key_file.clone();
    }
    let wanted = profile.host.trim();
    let matches: Vec<&ConfigHost> = hosts
        .iter()
        .filter(|host| {
            host.name.eq_ignore_ascii_case(wanted)
                || host
                    .host_name
                    .as_deref()
                    .is_some_and(|name| name.eq_ignore_ascii_case(wanted))
        })
        .collect();
    if let [only] = matches.as_slice()
        && let Some(file) = only
            .identity_files
            .iter()
            .find(|file| !file.trim().is_empty())
    {
        return file.clone();
    }
    if let [only] = old_keys
        && !only.trim().is_empty()
    {
        return only.clone();
    }
    if let Some(home) = home {
        let found: Vec<&str> = DEFAULT_KEY_FILES
            .into_iter()
            .filter(|name| home.join(".ssh").join(name).is_file())
            .collect();
        if let [only] = found.as_slice() {
            return format!("~/.ssh/{only}");
        }
    }
    String::new()
}

/// Finds the profiles of a file's text that have `login = "agent"`.
///
/// @param text the file's text, already known to be good TOML.
/// @return their places in the `[[profile]]` list.
fn agent_profiles(text: &str) -> Vec<usize> {
    let Ok(table) = text.parse::<toml::Table>() else {
        return Vec::new();
    };
    let Some(profiles) = table.get("profile").and_then(toml::Value::as_array) else {
        return Vec::new();
    };
    profiles
        .iter()
        .enumerate()
        .filter(|(_, profile)| profile.get("login").and_then(toml::Value::as_str) == Some("agent"))
        .map(|(index, _)| index)
        .collect()
}

/// The backup of the file before the migration: `profiles.toml.before-keys` next to it.
///
/// @param path the profile file.
/// @return the backup's path.
pub fn backup_path(path: &Path) -> PathBuf {
    let mut backup = path.as_os_str().to_owned();
    backup.push(BACKUP_SUFFIX);
    PathBuf::from(backup)
}

/// Writes the file's text as it was read to the backup, unless a backup exists already. The
/// backup is created new and never replaced, so two PenSSH starting at once cannot swap a
/// backup for an already migrated file: the second one finds it and leaves it.
///
/// @param backup the backup file: `profiles.toml.before-keys`.
/// @param original the profile file's text as it was read, before the migration.
/// @return the error when the backup could not be written.
fn make_backup(backup: &Path, original: &str) -> std::io::Result<()> {
    use std::io::Write;

    let mut file = match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(backup)
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => return Ok(()),
        Err(error) => return Err(error),
    };
    let written = file
        .write_all(original.as_bytes())
        .and_then(|()| file.sync_all());
    if let Err(error) = written {
        // Half a backup must not count as one at the next start.
        drop(file);
        let _ = std::fs::remove_file(backup);
        return Err(error);
    }
    Ok(())
}

/// The first lines of the file.
const HEADER: &str =
    "# PenSSH profiles. Written by PenSSH; no passwords or passphrases are kept here.\n\n";

/// The file as TOML sees it.
#[derive(Debug, Default, Serialize, Deserialize)]
struct ProfileFile {
    #[serde(default, rename = "profile")]
    profiles: Vec<Profile>,
}

/// Why the store could not be read or saved.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StoreError {
    /// The file exists but could not be read or parsed.
    #[error("{path} could not be read: {message}")]
    Read { path: String, message: String },
    /// The file could not be written.
    #[error("{path} could not be saved: {message}")]
    Write { path: String, message: String },
    /// A save was refused because the file on disk could not be read.
    #[error(
        "{path} could not be read, so PenSSH does not overwrite it. Fix or move the file first."
    )]
    Broken { path: String },
}

/// One read of the profile file, made without touching the store, so a watcher thread can
/// read and parse it off the UI thread ([`ProfileStore::take_read`]).
#[derive(Debug, Clone)]
pub struct ProfileRead {
    /// The file read.
    path: PathBuf,
    /// The file's modified time just before it was read.
    seen: Option<SystemTime>,
    /// What was read.
    outcome: ReadOutcome,
}

/// What reading the profile file gave.
#[derive(Debug, Clone)]
enum ReadOutcome {
    /// The file does not exist: no profiles.
    Missing,
    /// The file could not be read or parsed.
    Failed(String),
    /// The profiles, with the file's text when `login = "agent"` profiles were migrated in
    /// memory (the backup is made from it before the next write).
    Read {
        profiles: Vec<Profile>,
        migrated_from: Option<String>,
    },
}

impl ProfileRead {
    /// Reads and parses the profile file. Writes nothing.
    ///
    /// @param path the file.
    /// @param sources where profiles with `login = "agent"` find their key file.
    /// @return the read.
    pub fn read(path: &Path, sources: &KeySources) -> ProfileRead {
        let seen = modified_time(path);
        let outcome = match std::fs::read_to_string(path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => ReadOutcome::Missing,
            Err(error) => ReadOutcome::Failed(error.to_string()),
            Ok(text) => match parse_profiles(&text, sources) {
                Ok((profiles, migrated)) => ReadOutcome::Read {
                    profiles,
                    migrated_from: migrated.then_some(text),
                },
                Err(message) => ReadOutcome::Failed(message),
            },
        };
        ProfileRead {
            path: path.to_path_buf(),
            seen,
            outcome,
        }
    }

    /// The file's modified time just before it was read.
    ///
    /// @return the time, or None for a missing file.
    pub fn seen(&self) -> Option<SystemTime> {
        self.seen
    }
}

/// The profiles and where they live.
#[derive(Debug, Clone)]
pub struct ProfileStore {
    /// The file, or None for a store that only lives in memory (fixtures, tests).
    path: Option<PathBuf>,
    profiles: Vec<Profile>,
    /// The error of the last read, while the file cannot be read.
    load_error: Option<StoreError>,
    /// The file's modified time at the last read or write, to notice changes made by hand.
    seen: Option<SystemTime>,
    /// Where migrated profiles find their key file.
    sources: KeySources,
    /// The file's text as read, while it still has `login = "agent"` profiles that were
    /// migrated in memory only: the next write makes the backup from it first.
    unsaved_original: Option<String>,
    /// The backup of the file before the migration, or None for a store in memory.
    backup: Option<PathBuf>,
}

impl ProfileStore {
    /// Opens the store file and reads it. A missing file is an empty store.
    ///
    /// @param path the file: `%APPDATA%\penssh\profiles.toml`.
    /// @param sources where profiles with `login = "agent"` find their key file.
    /// @return the store; check `load_error` for a file that could not be read.
    pub fn open(path: PathBuf, sources: KeySources) -> ProfileStore {
        let backup = backup_path(&path);
        ProfileStore::open_with_backup(path, sources, backup)
    }

    /// Opens the store file with the backup at a given place (tests use one that cannot be
    /// written).
    ///
    /// @param path the profile file.
    /// @param sources where profiles with `login = "agent"` find their key file.
    /// @param backup the backup of the file before the migration.
    /// @return the store.
    fn open_with_backup(path: PathBuf, sources: KeySources, backup: PathBuf) -> ProfileStore {
        let mut store = ProfileStore {
            path: Some(path),
            profiles: Vec::new(),
            load_error: None,
            seen: None,
            sources,
            unsaved_original: None,
            backup: Some(backup),
        };
        store.read();
        store
    }

    /// A store kept in memory only: saving changes the list and writes nothing.
    ///
    /// @param profiles the profiles.
    /// @return the store.
    pub fn in_memory(profiles: Vec<Profile>) -> ProfileStore {
        ProfileStore {
            path: None,
            profiles,
            load_error: None,
            seen: None,
            sources: KeySources::default(),
            unsaved_original: None,
            backup: None,
        }
    }

    /// The profiles in their saved order.
    ///
    /// @return the profiles.
    pub fn profiles(&self) -> &[Profile] {
        &self.profiles
    }

    /// The error of the last read, while the file cannot be read.
    ///
    /// @return the error, or None when the file was read (or does not exist).
    pub fn load_error(&self) -> Option<&StoreError> {
        self.load_error.as_ref()
    }

    /// Adds a profile, or replaces the profile with the same id, and saves the file.
    ///
    /// @param profile the profile.
    /// @return an error when the file could not be written; the list is then unchanged.
    pub fn save_profile(&mut self, profile: Profile) -> Result<(), StoreError> {
        let mut profiles = self.profiles.clone();
        match profiles.iter_mut().find(|old| old.id == profile.id) {
            Some(old) => *old = profile,
            None => profiles.push(profile),
        }
        self.write(profiles)
    }

    /// Removes a profile and saves the file.
    ///
    /// @param id the profile id.
    /// @return an error when the file could not be written; the list is then unchanged.
    pub fn delete_profile(&mut self, id: &str) -> Result<(), StoreError> {
        let profiles = self
            .profiles
            .iter()
            .filter(|profile| profile.id != id)
            .cloned()
            .collect();
        self.write(profiles)
    }

    /// Moves a profile some places up (negative) or down (positive) in the saved order and saves
    /// the file. The move stops at the first and the last place.
    ///
    /// @param id the profile id.
    /// @param offset places to move: -1 one up, 1 one down.
    /// @return Ok(true) when the order changed, Ok(false) when nothing moved (unknown id, or
    ///   already at the end); an error when the file could not be written, the order is then
    ///   unchanged.
    pub fn move_profile(&mut self, id: &str, offset: isize) -> Result<bool, StoreError> {
        let Some(from) = self.profiles.iter().position(|profile| profile.id == id) else {
            return Ok(false);
        };
        let last = self.profiles.len() - 1;
        let to = from.saturating_add_signed(offset).min(last);
        if to == from {
            return Ok(false);
        }
        let mut profiles = self.profiles.clone();
        let moved = profiles.remove(from);
        profiles.insert(to, moved);
        self.write(profiles).map(|()| true)
    }

    /// Reads the file again when its modified time changed since the last read or write.
    ///
    /// @return true when the file was read again.
    pub fn reload_if_changed(&mut self) -> bool {
        let Some(path) = self.path.as_ref() else {
            return false;
        };
        if modified_time(path) == self.seen {
            return false;
        }
        self.read();
        true
    }

    /// What the file watcher needs to notice changes to the file and read it on its thread.
    ///
    /// @return the file, its modified time at the last read or write, and the key sources; None
    ///   for a store in memory.
    pub fn watch_target(&self) -> Option<ProfilesToWatch> {
        Some(ProfilesToWatch {
            path: self.path.clone()?,
            seen: self.seen,
            sources: self.sources.clone(),
        })
    }

    /// Takes a read of the file made on another thread, unless the store already holds that
    /// version of the file (it wrote it itself, or read it since), or the file changed again
    /// since the read (a save in between must not be undone by an older read; the watcher
    /// brings the newer version).
    ///
    /// @param read the read.
    /// @return true when the list was replaced (or the read failed), as for
    ///   [`Self::reload_if_changed`].
    pub fn take_read(&mut self, read: ProfileRead) -> bool {
        if self.path.as_deref() != Some(read.path.as_path()) || read.seen == self.seen {
            return false;
        }
        if modified_time(&read.path) != read.seen {
            return false;
        }
        self.apply_read(read);
        true
    }

    /// Reads the file into the list, migrating `login = "agent"` profiles and saving them at once.
    fn read(&mut self) {
        let Some(path) = self.path.clone() else {
            return;
        };
        let read = ProfileRead::read(&path, &self.sources);
        self.apply_read(read);
    }

    /// Puts a read of the file into the list; migrated profiles are saved at once.
    ///
    /// @param read the read.
    fn apply_read(&mut self, read: ProfileRead) {
        self.unsaved_original = None;
        self.seen = read.seen;
        match read.outcome {
            ReadOutcome::Missing => {
                self.profiles.clear();
                self.load_error = None;
            }
            ReadOutcome::Failed(message) => self.fail_read(&read.path, &message),
            ReadOutcome::Read {
                profiles,
                migrated_from,
            } => {
                self.unsaved_original = migrated_from;
                self.profiles = profiles;
                self.load_error = None;
                if self.unsaved_original.is_some() {
                    // A failed save keeps the migration in memory; the next save tries again.
                    let _ = self.write(self.profiles.clone());
                }
            }
        }
    }

    /// Records a read error and empties the list.
    ///
    /// @param path the file.
    /// @param message what went wrong.
    fn fail_read(&mut self, path: &Path, message: &str) {
        self.profiles.clear();
        self.load_error = Some(StoreError::Read {
            path: path.display().to_string(),
            message: message.trim().to_owned(),
        });
    }

    /// Writes a new list to the file and keeps it when that worked.
    ///
    /// @param profiles the new list.
    /// @return an error when the file could not be written.
    fn write(&mut self, profiles: Vec<Profile>) -> Result<(), StoreError> {
        let Some(path) = self.path.clone() else {
            self.profiles = profiles;
            return Ok(());
        };
        if self.load_error.is_some() {
            return Err(StoreError::Broken {
                path: path.display().to_string(),
            });
        }
        let write_error = |message: String| StoreError::Write {
            path: path.display().to_string(),
            message,
        };
        let file = ProfileFile { profiles };
        let body = toml::to_string(&file).map_err(|error| write_error(error.to_string()))?;
        if let Some(original) = self.unsaved_original.as_deref() {
            let backup = self.backup.clone().unwrap_or_else(|| backup_path(&path));
            make_backup(&backup, original).map_err(|error| {
                write_error(format!(
                    "the copy {} could not be made first: {error}",
                    backup.display()
                ))
            })?;
        }
        write_replacing(&path, &format!("{HEADER}{body}"))
            .map_err(|error| write_error(error.to_string()))?;
        self.profiles = file.profiles;
        self.seen = modified_time(&path);
        self.unsaved_original = None;
        Ok(())
    }
}

/// Reads the profiles of the file the way PenSSH does, migrating `login = "agent"` profiles in
/// memory only: nothing is written. For the `penssh` command, which must never change the file
/// while PenSSH may be writing it.
///
/// @param path the profile file: `%APPDATA%\penssh\profiles.toml`.
/// @param sources where profiles with `login = "agent"` find their key file.
/// @return the profiles in their saved order (none for a missing file), or why the file could
///   not be read.
pub fn read_profiles(path: &Path, sources: &KeySources) -> Result<Vec<Profile>, StoreError> {
    let read_error = |message: &str| StoreError::Read {
        path: path.display().to_string(),
        message: message.trim().to_owned(),
    };
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(read_error(&error.to_string())),
    };
    parse_profiles(&text, sources)
        .map(|(profiles, _migrated)| profiles)
        .map_err(|message| read_error(&message))
}

/// Parses the file's text and gives `login = "agent"` profiles their key file.
///
/// @param text the file's text.
/// @param sources where profiles with `login = "agent"` find their key file.
/// @return the profiles and whether any was migrated, or the parse error with its line number.
fn parse_profiles(text: &str, sources: &KeySources) -> Result<(Vec<Profile>, bool), String> {
    let mut file = match toml::from_str::<ProfileFile>(text) {
        Ok(file) => file,
        Err(error) => {
            return Err(match error.span() {
                Some(span) => {
                    let line = text
                        .get(..span.start)
                        .map_or(0, |before| before.matches('\n').count())
                        + 1;
                    format!("line {line}: {}", error.message())
                }
                None => error.message().to_owned(),
            });
        }
    };
    let old = agent_profiles(text);
    if !old.is_empty() {
        let (hosts, old_keys) = sources.read();
        let home = sources.home.clone();
        for index in &old {
            if let Some(profile) = file.profiles.get_mut(*index) {
                profile.key_file = choose_key_file(profile, &hosts, &old_keys, home.as_deref());
            }
        }
    }
    Ok((file.profiles, !old.is_empty()))
}

/// The modified time of a file.
///
/// @param path the file.
/// @return the time, or None when the file does not exist or cannot be checked.
pub(crate) fn modified_time(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .ok()
}

#[cfg(test)]
mod tests;
