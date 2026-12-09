//! `%APPDATA%\penssh\keys.toml`: the key files on the Keys page and the lock time. Nothing secret.
//!
//! Written like `profiles.toml`: a `.tmp` file renamed over the old one, never over a file that
//! could not be read.

use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::profiles::store::write_replacing;

/// The first lines of the file.
const HEADER: &str =
    "# PenSSH keys. Written by PenSSH; only paths are kept here, no keys or passphrases.\n\n";

/// How long a key stays unlocked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum LockAfter {
    #[serde(rename = "15m")]
    Minutes15,
    #[default]
    #[serde(rename = "1h")]
    Hour1,
    #[serde(rename = "4h")]
    Hours4,
    #[serde(rename = "never")]
    Never,
}

impl LockAfter {
    /// Every choice, in the order of the list on the Keys page.
    pub const ALL: [LockAfter; 4] = [
        LockAfter::Minutes15,
        LockAfter::Hour1,
        LockAfter::Hours4,
        LockAfter::Never,
    ];

    /// The text of the list on the Keys page.
    ///
    /// @return "15 minutes", "1 hour", "4 hours" or "Never".
    pub fn label(self) -> &'static str {
        match self {
            LockAfter::Minutes15 => "15 minutes",
            LockAfter::Hour1 => "1 hour",
            LockAfter::Hours4 => "4 hours",
            LockAfter::Never => "Never",
        }
    }

    /// How long a key stays unlocked.
    ///
    /// @return the time, or None for Never.
    pub fn duration(self) -> Option<Duration> {
        match self {
            LockAfter::Minutes15 => Some(Duration::from_secs(15 * 60)),
            LockAfter::Hour1 => Some(Duration::from_secs(60 * 60)),
            LockAfter::Hours4 => Some(Duration::from_secs(4 * 60 * 60)),
            LockAfter::Never => None,
        }
    }
}

/// One `[[key]]` table.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct KeyRecord {
    path: String,
}

/// The file as TOML sees it.
#[derive(Debug, Default, Serialize, Deserialize)]
struct KeyFile {
    #[serde(default)]
    lock_after: LockAfter,
    #[serde(default, rename = "key")]
    keys: Vec<KeyRecord>,
}

/// The key list and where it lives.
#[derive(Debug)]
pub struct KeyList {
    /// The file, or None for a list that only lives in memory (tests).
    path: Option<PathBuf>,
    /// The key file paths as the user sees them: `~/.ssh/id_ed25519`, `D:\keys\a.ppk`.
    pub paths: Vec<String>,
    pub lock_after: LockAfter,
    /// Why the file could not be read; saving is refused while this is set.
    pub load_error: Option<String>,
}

impl KeyList {
    /// Reads the list. A missing file is an empty list with a lock time of 1 hour.
    ///
    /// @param path the file: `%APPDATA%\penssh\keys.toml`.
    /// @return the list; check `load_error` for a file that could not be read.
    pub fn open(path: PathBuf) -> KeyList {
        let mut list = KeyList::in_memory();
        match std::fs::read_to_string(&path) {
            Ok(text) => match toml::from_str::<KeyFile>(&text) {
                Ok(file) => {
                    list.paths = file.keys.into_iter().map(|key| key.path).collect();
                    list.lock_after = file.lock_after;
                }
                Err(error) => {
                    list.load_error = Some(format!(
                        "{} could not be read: {}",
                        path.display(),
                        error.message().trim()
                    ));
                }
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                list.load_error = Some(format!("{} could not be read: {error}", path.display()));
            }
        }
        list.path = Some(path);
        list
    }

    /// An empty list kept in memory only: saving writes nothing.
    ///
    /// @return the list.
    pub fn in_memory() -> KeyList {
        KeyList {
            path: None,
            paths: Vec::new(),
            lock_after: LockAfter::default(),
            load_error: None,
        }
    }

    /// Writes the list to its file.
    ///
    /// @return the message for the Keys page when it could not be saved.
    pub fn save(&self) -> Result<(), String> {
        let Some(path) = self.path.as_ref() else {
            return Ok(());
        };
        if self.load_error.is_some() {
            return Err(format!(
                "{} could not be read, so PenSSH does not overwrite it. Fix or move the file first.",
                path.display()
            ));
        }
        let file = KeyFile {
            lock_after: self.lock_after,
            keys: self
                .paths
                .iter()
                .map(|path| KeyRecord { path: path.clone() })
                .collect(),
        };
        let body = toml::to_string(&file).map_err(|error| error.to_string())?;
        write_replacing(path, &format!("{HEADER}{body}"))
            .map_err(|error| format!("{} could not be saved: {error}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::{KeyList, LockAfter};

    #[test]
    fn saves_and_reads_the_list() {
        let folder =
            std::env::temp_dir().join(format!("penssh-test-keys-{}", crate::profiles::new_id(&[])));
        let path = folder.join("keys.toml");
        let mut list = KeyList::open(path.clone());
        assert!(list.paths.is_empty());
        assert_eq!(list.lock_after, LockAfter::Hour1);

        list.paths.push("~/.ssh/servers_ed25519".to_owned());
        list.paths.push(r"D:\keys\storage.ppk".to_owned());
        list.lock_after = LockAfter::Minutes15;
        list.save().unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("# PenSSH keys."));
        assert!(text.contains("lock_after = \"15m\""));
        assert!(text.contains("[[key]]"));

        let again = KeyList::open(path.clone());
        assert_eq!(again.paths, list.paths);
        assert_eq!(again.lock_after, LockAfter::Minutes15);

        // A broken file is never overwritten.
        std::fs::write(&path, "lock_after = [").unwrap();
        let broken = KeyList::open(path.clone());
        assert!(broken.load_error.is_some());
        assert!(broken.save().is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "lock_after = [");
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn lock_times_have_labels_and_durations() {
        assert_eq!(LockAfter::Hour1.label(), "1 hour");
        assert_eq!(LockAfter::Never.duration(), None);
        assert_eq!(
            LockAfter::Minutes15.duration(),
            Some(std::time::Duration::from_secs(900))
        );
    }
}
