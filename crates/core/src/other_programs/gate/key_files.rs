//! What the gate knows of the profiles' key files: the public part and the type label of each,
//! read once and read again only when the length or modified time of the file, or of the `.pub`
//! file next to it (the public part of an encrypted PEM key), changes. Every key list
//! and sign request of the pipe for other programs needs them, so reading and parsing every key
//! file each time would be wasted work.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use russh::keys::ssh_key::PublicKey;

/// What a key file tells without its passphrase.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct KeyFileFacts {
    /// The public key, or None when the file cannot be read or is an encrypted PEM key without
    /// a `.pub` next to it.
    pub public: Option<PublicKey>,
    /// The type chip: "ED25519", "RSA 4096 · PPK v3"; None when unknown.
    pub type_label: Option<String>,
}

/// The length and modified time of a file.
type Stamp = (u64, SystemTime);

/// The facts of one file, with the stamps they were read at.
struct Cached {
    /// The key file's stamp.
    key: Stamp,
    /// The `.pub` file's stamp; None when there was none.
    public: Option<Stamp>,
    facts: KeyFileFacts,
}

/// The key files read so far, by full path.
#[derive(Default)]
pub(super) struct KeyFileCache {
    files: Mutex<HashMap<PathBuf, Cached>>,
}

impl KeyFileCache {
    /// The facts of a key file: from the cache while it and its `.pub` file have the same length
    /// and modified time, else read again. Reads files: run it off the async tasks.
    ///
    /// @param file the key file's full path.
    /// @return the facts.
    pub(super) fn facts(&self, file: &Path) -> KeyFileFacts {
        self.facts_with(file, &read_facts)
    }

    /// [`KeyFileCache::facts`] with another reader (tests count the reads).
    ///
    /// @param file the key file's full path.
    /// @param read reads the facts of a file.
    /// @return the facts.
    pub(super) fn facts_with(
        &self,
        file: &Path,
        read: &dyn Fn(&Path) -> KeyFileFacts,
    ) -> KeyFileFacts {
        let Some(key) = stamp(file) else {
            // A file that is gone (or cannot be asked) is not cached.
            self.lock().remove(file);
            return read(file);
        };
        let mut public_file = file.as_os_str().to_owned();
        public_file.push(".pub");
        let public = stamp(Path::new(&public_file));
        if let Some(cached) = self.lock().get(file)
            && cached.key == key
            && cached.public == public
        {
            return cached.facts.clone();
        }
        let facts = read(file);
        self.lock().insert(
            file.to_path_buf(),
            Cached {
                key,
                public,
                facts: facts.clone(),
            },
        );
        facts
    }

    /// Locks the map.
    ///
    /// @return the guard.
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<PathBuf, Cached>> {
        match self.files.lock() {
            Ok(files) => files,
            Err(poisoned) => poisoned.into_inner(),
        }
    }
}

/// The length and modified time of a file.
///
/// @param file the file.
/// @return its stamp, or None when it is gone or cannot be asked.
fn stamp(file: &Path) -> Option<Stamp> {
    let metadata = std::fs::metadata(file).ok()?;
    Some((metadata.len(), metadata.modified().ok()?))
}

/// Reads a key file's public part and type label.
///
/// @param file the key file's full path.
/// @return the facts; nothing known when it cannot be read.
fn read_facts(file: &Path) -> KeyFileFacts {
    let read = crate::agent::keys::read_key_text(file)
        .and_then(|text| crate::agent::keys::inspect(file, &text));
    match read {
        Ok(info) => KeyFileFacts {
            type_label: info.type_label(),
            public: info.public,
        },
        Err(_) => KeyFileFacts {
            public: None,
            type_label: None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{KeyFileCache, KeyFileFacts, read_facts};
    use crate::agent::keys::tests::{ED25519_ENCRYPTED, ED25519_PLAIN};
    use std::path::Path;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, SystemTime};

    #[test]
    fn a_key_file_is_read_again_only_when_it_changes() {
        let folder = std::env::temp_dir().join(format!(
            "penssh-test-key-files-{}",
            crate::profiles::new_id(&[])
        ));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("id");
        std::fs::write(&file, ED25519_PLAIN).unwrap();
        let reads = AtomicUsize::new(0);
        let counted = |path: &Path| -> KeyFileFacts {
            reads.fetch_add(1, Ordering::SeqCst);
            read_facts(path)
        };
        let cache = KeyFileCache::default();
        let first = cache.facts_with(&file, &counted);
        assert!(first.public.is_some());
        assert_eq!(first.type_label.as_deref(), Some("ED25519"));
        assert_eq!(cache.facts_with(&file, &counted), first);
        assert_eq!(reads.load(Ordering::SeqCst), 1, "the second ask is cached");

        // Another key with a later modified time is read again.
        std::fs::write(&file, ED25519_ENCRYPTED).unwrap();
        let later = SystemTime::now() + Duration::from_secs(5);
        std::fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(later)
            .unwrap();
        let second = cache.facts_with(&file, &counted);
        assert_eq!(reads.load(Ordering::SeqCst), 2);
        assert_ne!(second.public, first.public, "the new key's public part");

        // The same length and a new modified time is read again too.
        std::fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(later + Duration::from_secs(5))
            .unwrap();
        cache.facts_with(&file, &counted);
        assert_eq!(reads.load(Ordering::SeqCst), 3);

        // A `.pub` file added next to the key (the public part of an encrypted PEM key) is
        // noticed though the key file is the same; so is a change of it.
        let public_file = folder.join("id.pub");
        std::fs::write(&public_file, "ssh-ed25519 AAAA test").unwrap();
        cache.facts_with(&file, &counted);
        assert_eq!(reads.load(Ordering::SeqCst), 4);
        cache.facts_with(&file, &counted);
        assert_eq!(reads.load(Ordering::SeqCst), 4, "cached again");
        std::fs::write(&public_file, "ssh-ed25519 AAAAC3 test").unwrap();
        cache.facts_with(&file, &counted);
        assert_eq!(reads.load(Ordering::SeqCst), 5);
        std::fs::remove_file(&public_file).unwrap();
        cache.facts_with(&file, &counted);
        assert_eq!(
            reads.load(Ordering::SeqCst),
            6,
            "a removed .pub file counts too"
        );

        // A file that is gone is read (and fails) each time.
        std::fs::remove_file(&file).unwrap();
        assert_eq!(cache.facts_with(&file, &counted).public, None);
        assert_eq!(reads.load(Ordering::SeqCst), 7);
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
