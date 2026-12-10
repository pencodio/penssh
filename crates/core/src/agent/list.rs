//! The old `%APPDATA%\penssh\keys.toml` of the Keys page (Milestone 5). PenSSH no longer writes
//! it: at the start of a newer PenSSH its `lock_after` is copied to `settings.toml`, and its key
//! paths are used once by the migration of `profiles.toml` (docs/spec.md, Milestone 10). The file
//! is left as it is, so an older PenSSH still reads it.

use std::path::Path;

use serde::Deserialize;

pub use crate::settings::LockAfter;

/// One `[[key]]` table.
#[derive(Debug, Clone, Deserialize)]
struct KeyRecord {
    path: String,
}

/// The file as TOML sees it.
#[derive(Debug, Default, Deserialize)]
struct KeyFile {
    #[serde(default)]
    lock_after: Option<LockAfter>,
    #[serde(default, rename = "key")]
    keys: Vec<KeyRecord>,
}

/// What the old file holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OldKeyList {
    /// The key file paths as they were stored: `~/.ssh/id_ed25519`, `D:\keys\a.ppk`.
    pub paths: Vec<String>,
    /// The lock time, when the file names one.
    pub lock_after: Option<LockAfter>,
}

/// Reads the old key list.
///
/// @param path the file: `%APPDATA%\penssh\keys.toml`.
/// @return what it holds, or None when it is missing or cannot be read.
pub fn read_old(path: &Path) -> Option<OldKeyList> {
    let text = std::fs::read_to_string(path).ok()?;
    let file = toml::from_str::<KeyFile>(&text).ok()?;
    Some(OldKeyList {
        paths: file.keys.into_iter().map(|key| key.path).collect(),
        lock_after: file.lock_after,
    })
}

#[cfg(test)]
mod tests {
    use super::{LockAfter, read_old};

    #[test]
    fn reads_the_old_list() {
        let folder =
            std::env::temp_dir().join(format!("penssh-test-keys-{}", crate::profiles::new_id(&[])));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("keys.toml");
        assert_eq!(read_old(&path), None);

        std::fs::write(
            &path,
            "# PenSSH keys.\n\nlock_after = \"15m\"\n\n[[key]]\npath = \"~/.ssh/servers_ed25519\"\n\n\
             [[key]]\npath = 'D:\\keys\\storage.ppk'\n",
        )
        .unwrap();
        let old = read_old(&path).unwrap();
        assert_eq!(
            old.paths,
            ["~/.ssh/servers_ed25519", r"D:\keys\storage.ppk"]
        );
        assert_eq!(old.lock_after, Some(LockAfter::Minutes15));

        std::fs::write(&path, "[[key]]\npath = \"~/.ssh/a\"\n").unwrap();
        assert_eq!(read_old(&path).unwrap().lock_after, None);

        std::fs::write(&path, "lock_after = [").unwrap();
        assert_eq!(read_old(&path), None);
        let _ = std::fs::remove_dir_all(folder);
    }
}
