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

    /// Reads the file into the list, migrating `login = "agent"` profiles and saving them at once.
    fn read(&mut self) {
        let Some(path) = self.path.clone() else {
            return;
        };
        self.unsaved_original = None;
        self.seen = modified_time(&path);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                self.profiles.clear();
                self.load_error = None;
                return;
            }
            Err(error) => {
                self.fail_read(&path, &error.to_string());
                return;
            }
        };
        match parse_profiles(&text, &self.sources) {
            Ok((profiles, migrated)) => {
                if migrated {
                    self.unsaved_original = Some(text.clone());
                }
                self.profiles = profiles;
                self.load_error = None;
                if self.unsaved_original.is_some() {
                    // A failed save keeps the migration in memory; the next save tries again.
                    let _ = self.write(self.profiles.clone());
                }
            }
            Err(message) => self.fail_read(&path, &message),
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
mod tests {
    use super::{KeySources, ProfileStore, StoreError, backup_path, make_backup};
    use crate::profiles::{Login, Profile};
    use crate::terminal::TerminalKind;
    use std::path::PathBuf;

    /// A fresh folder under the system temp folder, removed when dropped.
    struct TempFolder(std::path::PathBuf);

    impl TempFolder {
        fn new(name: &str) -> TempFolder {
            let path = std::env::temp_dir().join(format!(
                "penssh-test-{name}-{}",
                crate::profiles::new_id(&[])
            ));
            std::fs::create_dir_all(&path).unwrap();
            TempFolder(path)
        }
    }

    impl Drop for TempFolder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn profile(id: &str, name: &str) -> Profile {
        Profile {
            id: id.to_owned(),
            name: name.to_owned(),
            host: format!("{name}.example.com"),
            port: 22,
            user: "deploy".to_owned(),
            login: Login::Key,
            key_file: "~/.ssh/id_ed25519".to_owned(),
            proxy_jump: String::new(),
            terminal: Some(TerminalKind::WindowsTerminal),
            remote_folder: "/srv".to_owned(),
        }
    }

    #[test]
    fn saves_reads_and_deletes() {
        let folder = TempFolder::new("store");
        let path = folder.0.join("sub").join("profiles.toml");
        let mut store = ProfileStore::open(path.clone(), KeySources::default());
        assert!(store.profiles().is_empty());
        assert!(store.load_error().is_none());

        store.save_profile(profile("a", "web-01")).unwrap();
        store.save_profile(profile("b", "web-02")).unwrap();
        let mut renamed = profile("a", "web-01b");
        renamed.port = 2222;
        store.save_profile(renamed).unwrap();

        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("# PenSSH profiles."));
        assert!(text.contains("[[profile]]"));
        assert!(text.contains("terminal = \"windows-terminal\""));

        let again = ProfileStore::open(path.clone(), KeySources::default());
        let names: Vec<&str> = again.profiles().iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["web-01b", "web-02"]);
        assert_eq!(again.profiles()[0].port, 2222);

        store.delete_profile("a").unwrap();
        assert_eq!(
            ProfileStore::open(path, KeySources::default())
                .profiles()
                .len(),
            1
        );
    }

    #[test]
    fn missing_fields_take_defaults() {
        let folder = TempFolder::new("defaults");
        let path = folder.0.join("profiles.toml");
        std::fs::write(
            &path,
            "[[profile]]\nid = \"x\"\nname = \"pi\"\nhost = \"10.0.0.2\"\nextra = 1\n",
        )
        .unwrap();
        let store = ProfileStore::open(path.clone(), KeySources::default());
        let pi = &store.profiles()[0];
        assert_eq!(pi.port, 22);
        assert_eq!(pi.login, Login::Key);
        assert_eq!(pi.key_file, "");
        assert_eq!(pi.terminal, None);
        // A missing login is not a migration: nothing is written.
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .contains("extra = 1")
        );
        assert!(!backup_path(&path).exists());
    }

    /// A user folder with `.ssh/config`, the old `keys.toml` and the profile file.
    struct MigrationFiles {
        _folder: TempFolder,
        home: PathBuf,
        profiles: PathBuf,
        keys: PathBuf,
    }

    impl MigrationFiles {
        fn new(name: &str, config: &str, keys: &str, default_keys: &[&str]) -> MigrationFiles {
            let folder = TempFolder::new(name);
            let home = folder.0.join("home");
            let ssh = home.join(".ssh");
            std::fs::create_dir_all(&ssh).unwrap();
            std::fs::write(ssh.join("config"), config).unwrap();
            for key in default_keys {
                std::fs::write(ssh.join(key), "a key").unwrap();
            }
            let app = folder.0.join("penssh");
            std::fs::create_dir_all(&app).unwrap();
            let keys_path = app.join("keys.toml");
            std::fs::write(&keys_path, keys).unwrap();
            MigrationFiles {
                profiles: app.join("profiles.toml"),
                keys: keys_path,
                home,
                _folder: folder,
            }
        }

        fn sources(&self) -> KeySources {
            KeySources {
                home: Some(self.home.clone()),
                ssh_config: Some(self.home.join(".ssh").join("config")),
                ssh_dir: Some(self.home.join(".ssh")),
                old_keys: Some(self.keys.clone()),
            }
        }

        fn open(&self, text: &str) -> ProfileStore {
            std::fs::write(&self.profiles, text).unwrap();
            ProfileStore::open(self.profiles.clone(), self.sources())
        }
    }

    /// One `[[profile]]` table.
    fn table(id: &str, host: &str, login: Option<&str>, key_file: Option<&str>) -> String {
        let mut text = format!("[[profile]]\nid = \"{id}\"\nname = \"{id}\"\nhost = \"{host}\"\n");
        if let Some(login) = login {
            text.push_str(&format!("login = \"{login}\"\n"));
        }
        if let Some(key_file) = key_file {
            text.push_str(&format!("key_file = \"{key_file}\"\n"));
        }
        text.push('\n');
        text
    }

    /// The key file of each profile, by id.
    fn key_files(store: &ProfileStore) -> Vec<(String, Login, String)> {
        store
            .profiles()
            .iter()
            .map(|profile| (profile.id.clone(), profile.login, profile.key_file.clone()))
            .collect()
    }

    const CONFIG: &str = "Host web\n  HostName web.example.com\n  IdentityFile ~/.ssh/web_key\n\n\
                          Host db\n  IdentityFile ~/.ssh/db_key\n  IdentityFile ~/.ssh/second\n\n\
                          Host shared-a\n  HostName shared.example.com\n  IdentityFile ~/.ssh/a\n\n\
                          Host shared-b\n  HostName shared.example.com\n  IdentityFile ~/.ssh/b\n\n\
                          Host bare\n  User pi\n";

    #[test]
    fn read_profiles_migrates_in_memory_and_writes_nothing() {
        let files = MigrationFiles::new("read-only", CONFIG, "", &["id_ed25519"]);
        let text = [
            table("old", "web.example.com", Some("agent"), Some("")),
            table("pw", "db.example.com", Some("password"), None),
        ]
        .concat();
        std::fs::write(&files.profiles, &text).unwrap();
        let profiles = super::read_profiles(&files.profiles, &files.sources()).unwrap();
        let found: Vec<(String, Login, String)> = profiles
            .iter()
            .map(|profile| (profile.id.clone(), profile.login, profile.key_file.clone()))
            .collect();
        assert_eq!(
            found,
            vec![
                ("old".to_owned(), Login::Key, "~/.ssh/web_key".to_owned()),
                ("pw".to_owned(), Login::Password, String::new()),
            ]
        );
        // Neither the file nor a backup was written.
        assert_eq!(std::fs::read_to_string(&files.profiles).unwrap(), text);
        assert!(!backup_path(&files.profiles).exists());

        // A missing file is no profiles; a broken one names its line.
        let missing = files.profiles.with_file_name("missing.toml");
        assert_eq!(
            super::read_profiles(&missing, &files.sources()).unwrap(),
            Vec::new()
        );
        std::fs::write(&files.profiles, "[[profile]]\nid = \"a\"\nname = \n").unwrap();
        let error = super::read_profiles(&files.profiles, &files.sources()).unwrap_err();
        let StoreError::Read { path, message } = error else {
            panic!("not a read error");
        };
        assert_eq!(path, files.profiles.display().to_string());
        assert!(message.starts_with("line 3: "), "{message}");
    }

    #[test]
    fn agent_profiles_get_their_key_file_in_order() {
        let files = MigrationFiles::new(
            "migrate",
            CONFIG,
            "lock_after = \"4h\"\n\n[[key]]\npath = \"~/.ssh/listed\"\n",
            &["id_ed25519"],
        );
        let text = [
            // 1. its own key file.
            table("own", "web.example.com", Some("agent"), Some("~/.ssh/own")),
            // 2. the config host by HostName, and by name (its first IdentityFile).
            table("by-host-name", "web.example.com", Some("agent"), Some("")),
            table("by-name", "DB", Some("agent"), None),
            // 2 skipped: two hosts match; 3. the only key of keys.toml.
            table("several", "shared.example.com", Some("agent"), None),
            // 2 skipped: the host has no IdentityFile; 3. keys.toml.
            table("bare", "bare", Some("agent"), None),
            // Password and key profiles do not change; a missing login is a key.
            table("password", "p.example.com", Some("password"), None),
            table("key", "k.example.com", Some("key"), Some("~/.ssh/k")),
            table("no-login", "n.example.com", None, Some("~/.ssh/n")),
        ]
        .concat();
        let store = files.open(&text);
        assert!(store.load_error().is_none());
        let key = Login::Key;
        let expected = [
            ("own", key, "~/.ssh/own"),
            ("by-host-name", key, "~/.ssh/web_key"),
            ("by-name", key, "~/.ssh/db_key"),
            ("several", key, "~/.ssh/listed"),
            ("bare", key, "~/.ssh/listed"),
            ("password", Login::Password, ""),
            ("key", key, "~/.ssh/k"),
            ("no-login", key, "~/.ssh/n"),
        ]
        .map(|(id, login, file)| (id.to_owned(), login, file.to_owned()));
        assert_eq!(key_files(&store), expected);

        // Saved at once, after a copy of the file as it was.
        assert_eq!(
            std::fs::read_to_string(backup_path(&files.profiles)).unwrap(),
            text
        );
        let saved = std::fs::read_to_string(&files.profiles).unwrap();
        assert!(!saved.contains("agent"), "{saved}");
        let again = ProfileStore::open(files.profiles.clone(), KeySources::default());
        assert_eq!(key_files(&again), expected);
        // The old key list is left as it is.
        assert!(
            std::fs::read_to_string(&files.keys)
                .unwrap()
                .contains("~/.ssh/listed")
        );
    }

    #[test]
    fn the_default_keys_count_only_when_one_exists() {
        // keys.toml lists two keys, so step 3 is skipped; only ~/.ssh/id_ecdsa exists.
        let two_keys = "[[key]]\npath = \"~/.ssh/one\"\n\n[[key]]\npath = \"~/.ssh/two\"\n";
        let files = MigrationFiles::new("defaults-one", "", two_keys, &["id_ecdsa"]);
        let first = table("first", "x.example.com", Some("agent"), None);
        let store = files.open(&first);
        assert_eq!(store.profiles()[0].key_file, "~/.ssh/id_ecdsa");
        assert_eq!(store.profiles()[0].login, Login::Key);

        // With two default keys there is no choice: no key file ("No key").
        std::fs::write(files.home.join(".ssh").join("id_rsa"), "a key").unwrap();
        let second = table("second", "y.example.com", Some("agent"), None);
        let store = files.open(&second);
        assert_eq!(store.profiles()[0].key_file, "");
        assert_eq!(store.profiles()[0].login, Login::Key);

        // The backup is made once and never overwritten.
        assert_eq!(
            std::fs::read_to_string(backup_path(&files.profiles)).unwrap(),
            first
        );
        let saved = std::fs::read_to_string(&files.profiles).unwrap();
        assert!(saved.contains("login = \"key\""), "{saved}");
        assert!(!saved.contains("agent"), "{saved}");
    }

    #[test]
    fn a_broken_file_is_not_migrated() {
        let files = MigrationFiles::new("migrate-broken", CONFIG, "", &["id_ed25519"]);
        let broken = "[[profile]]\nid = \"a\"\nlogin = \"agent\"\nname = ";
        let store = files.open(broken);
        assert!(store.load_error().is_some());
        assert_eq!(std::fs::read_to_string(&files.profiles).unwrap(), broken);
        assert!(!backup_path(&files.profiles).exists());

        // A file without agent profiles is not written or copied either.
        let plain = table("key", "k.example.com", Some("key"), Some("~/.ssh/k"));
        let store = files.open(&plain);
        assert!(store.load_error().is_none());
        assert_eq!(std::fs::read_to_string(&files.profiles).unwrap(), plain);
        assert!(!backup_path(&files.profiles).exists());
    }

    #[test]
    fn a_failed_backup_keeps_the_file_as_it_was() {
        let files = MigrationFiles::new("migrate-no-backup", "", "", &["id_rsa"]);
        // A backup that cannot be made: its folder does not exist.
        let backup = files
            .profiles
            .with_file_name("missing")
            .join("profiles.toml.before-keys");
        let text = table("old", "x.example.com", Some("agent"), None);
        std::fs::write(&files.profiles, &text).unwrap();
        let mut store =
            ProfileStore::open_with_backup(files.profiles.clone(), files.sources(), backup);
        assert_eq!(store.profiles()[0].key_file, "~/.ssh/id_rsa");
        assert_eq!(std::fs::read_to_string(&files.profiles).unwrap(), text);

        // Saving refuses too, so the old file is never lost.
        let error = store.save_profile(profile("new", "web-03")).unwrap_err();
        assert!(error.to_string().contains("before-keys"), "{error}");
        assert_eq!(std::fs::read_to_string(&files.profiles).unwrap(), text);
    }

    #[test]
    fn the_backup_holds_the_text_as_read_and_is_never_replaced() {
        let folder = TempFolder::new("backup");
        let backup = folder.0.join("profiles.toml.before-keys");
        make_backup(&backup, "original").unwrap();
        // A second PenSSH that started at the same time finds the backup and leaves it.
        make_backup(&backup, "already migrated").unwrap();
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), "original");

        // Two stores that read the same old file: the backup is the old text, not what the
        // first one saved in the meantime.
        let files = MigrationFiles::new("migrate-race", "", "", &["id_rsa"]);
        let text = table("old", "x.example.com", Some("agent"), None);
        std::fs::write(&files.profiles, &text).unwrap();
        // The late store could not save yet: its backup folder does not exist.
        let mut late = ProfileStore::open_with_backup(
            files.profiles.clone(),
            files.sources(),
            folder.0.join("missing").join("backup"),
        );
        assert_eq!(late.unsaved_original.as_deref(), Some(text.as_str()));
        let first = ProfileStore::open(files.profiles.clone(), files.sources());
        assert_eq!(
            std::fs::read_to_string(backup_path(&files.profiles)).unwrap(),
            text
        );
        late.unsaved_original = Some(text.clone());
        late.backup = Some(backup_path(&files.profiles));
        late.save_profile(profile("new", "web-03")).unwrap();
        assert_eq!(
            std::fs::read_to_string(backup_path(&files.profiles)).unwrap(),
            text
        );
        assert_eq!(first.profiles().len(), 1);
    }

    #[test]
    fn a_broken_file_is_never_overwritten() {
        let folder = TempFolder::new("broken");
        let path = folder.0.join("profiles.toml");
        std::fs::write(&path, "[[profile]\nname = ").unwrap();
        let mut store = ProfileStore::open(path.clone(), KeySources::default());
        assert!(matches!(store.load_error(), Some(StoreError::Read { .. })));
        assert!(matches!(
            store.save_profile(profile("a", "web-01")),
            Err(StoreError::Broken { .. })
        ));
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "[[profile]\nname = "
        );

        // Fixed by hand: the next check reads it again.
        std::fs::write(&path, "").unwrap();
        // Make sure the modified time differs even on coarse clocks.
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(later)
            .unwrap();
        assert!(store.reload_if_changed());
        assert!(store.load_error().is_none());
        store.save_profile(profile("a", "web-01")).unwrap();
    }
}
