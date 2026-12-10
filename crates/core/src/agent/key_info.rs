//! A profile's key file as the profile dialog shows it (docs/spec.md, Milestone 10, "Profile
//! dialog"): the check when a file is picked with Import key… or Change…, and the key's type,
//! warnings and saved passphrase. Run off the UI thread: reading a key and its ACL, and asking
//! Credential Manager, can take a moment.
//!
//! Only the public part is read here; the file is never copied or changed.

use std::path::Path;

use super::keys::{self, KeyFileInfo, LOOSE_ACL_WARNING, NO_PASSPHRASE_WARNING, NOT_PRIVATE_KEY};
use crate::secrets;

/// What the profile dialog shows about a key file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyInfo {
    /// The file name: `servers_ed25519`.
    pub name: String,
    /// The type chip: "ED25519", "RSA 4096 · PPK v3"; None when the public part is unknown (an
    /// encrypted PEM key without a `.pub` next to it).
    pub type_label: Option<String>,
    /// The SHA256 fingerprint (`SHA256:…`) that names the key in the agent and in Credential
    /// Manager; None when the public part is unknown.
    pub fingerprint: Option<String>,
    /// True when the file needs a passphrase.
    pub encrypted: bool,
    /// The warnings under the key box, in order: no passphrase, other accounts can read it.
    pub warnings: Vec<String>,
    /// True when its passphrase is saved in Credential Manager (`penssh/key/<fingerprint>`).
    pub passphrase_saved: bool,
}

/// Checks a file picked as a profile's key.
///
/// @param path the picked file.
/// @return what can be read without a passphrase, or the red line under the key box:
///   "<name> is a public key. …", "<name> is not a private key file PenSSH can read." or
///   "<name> could not be read: <reason>."
pub fn check_key_file(path: &Path) -> Result<KeyFileInfo, String> {
    let name = file_name(path);
    let not_a_key = || format!("{name} is not a private key file PenSSH can read.");
    let bytes = match keys::read_key_bytes(path) {
        Ok(Some(bytes)) => bytes,
        // Larger than any key: not read into memory.
        Ok(None) => return Err(not_a_key()),
        Err(error) => {
            let reason = crate::errors::io_text(&error);
            return Err(format!(
                "{name} could not be read: {}.",
                reason.trim_end_matches('.')
            ));
        }
    };
    let Ok(text) = std::str::from_utf8(&bytes) else {
        return Err(not_a_key());
    };
    match keys::inspect(path, text) {
        Ok(info) => Ok(info),
        Err(message) if message == NOT_PRIVATE_KEY && looks_public(&name, text) => Err(format!(
            "{name} is a public key. Choose the private key file next to it (the one without .pub)."
        )),
        Err(_) => Err(not_a_key()),
    }
}

/// Reads what the profile dialog shows about a key file, asking Credential Manager whether its
/// passphrase is saved.
///
/// @param path the key file.
/// @return the key's details, or the message of `check_key_file`.
pub fn key_info(path: &Path) -> Result<KeyInfo, String> {
    key_info_with(path, &|fingerprint| {
        secrets::exists(&secrets::key_target(fingerprint))
    })
}

/// Reads what the profile dialog shows about a key file.
///
/// @param path the key file.
/// @param passphrase_saved tells whether a passphrase is saved for a fingerprint (Credential
///   Manager outside tests).
/// @return the key's details, or the message of `check_key_file`.
pub fn key_info_with(
    path: &Path,
    passphrase_saved: &dyn Fn(&str) -> bool,
) -> Result<KeyInfo, String> {
    let info = check_key_file(path)?;
    let mut warnings = Vec::new();
    if !info.encrypted {
        warnings.push(NO_PASSPHRASE_WARNING.to_owned());
    }
    if keys::readable_by_others(path) {
        warnings.push(LOOSE_ACL_WARNING.to_owned());
    }
    let fingerprint = info.fingerprint();
    let saved = info.encrypted && fingerprint.as_deref().is_some_and(passphrase_saved);
    Ok(KeyInfo {
        name: file_name(path),
        type_label: info.type_label(),
        fingerprint,
        encrypted: info.encrypted,
        warnings,
        passphrase_saved: saved,
    })
}

/// Forget in the profile dialog: deletes a key's saved passphrase from Credential Manager. Every
/// profile with this key loses it, as they share it.
///
/// @param fingerprint the key's SHA256 fingerprint: `SHA256:…`.
/// @return the message when Credential Manager refused.
pub fn forget_passphrase(fingerprint: &str) -> Result<(), String> {
    secrets::delete(&secrets::key_target(fingerprint))
        .map_err(|error| format!("The saved passphrase could not be deleted: {error}"))
}

/// Tells whether a file that is not a private key looks like a public key.
///
/// @param name the file name.
/// @param text the file's text.
/// @return true for a `.pub` name or a text that starts like an OpenSSH public key line.
fn looks_public(name: &str, text: &str) -> bool {
    let start = text.trim_start();
    name.to_lowercase().ends_with(".pub")
        || start.starts_with("ssh-")
        || start.starts_with("ecdsa-")
        || start.starts_with("sk-")
}

/// The file name of a path, for the messages.
///
/// @param path the file.
/// @return the name, or the whole path when it has none.
fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

#[cfg(test)]
mod tests {
    use super::{check_key_file, key_info_with};
    use crate::agent::keys::tests::{ED25519_ENCRYPTED, ED25519_PLAIN, RSA_PEM};
    use crate::agent::keys::{NO_PASSPHRASE_WARNING, inspect};
    use std::path::{Path, PathBuf};

    /// A fresh folder under the system temp folder, removed when dropped.
    struct Folder(PathBuf);

    impl Folder {
        fn new() -> Folder {
            let path = std::env::temp_dir().join(format!(
                "penssh-test-key-info-{}",
                crate::profiles::new_id(&[])
            ));
            std::fs::create_dir_all(&path).unwrap();
            Folder(path)
        }

        fn file(&self, name: &str, text: &str) -> PathBuf {
            let path = self.0.join(name);
            std::fs::write(&path, text).unwrap();
            path
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The OpenSSH public key line of a test key.
    fn public_line(private: &str) -> String {
        inspect(Path::new("x"), private)
            .unwrap()
            .public
            .unwrap()
            .to_openssh()
            .unwrap()
    }

    #[test]
    fn a_public_key_is_refused_with_its_message() {
        let folder = Folder::new();
        let line = public_line(ED25519_PLAIN);
        let expected = |name: &str| {
            format!(
                "{name} is a public key. Choose the private key file next to it (the one without \
                 .pub)."
            )
        };
        // By its name, and by its text under any name.
        let named = folder.file("id_ed25519.pub", "not even a key line");
        assert_eq!(
            check_key_file(&named).unwrap_err(),
            expected("id_ed25519.pub")
        );
        let by_text = folder.file("servers", &format!("\n  {line}\n"));
        assert_eq!(check_key_file(&by_text).unwrap_err(), expected("servers"));
        let ecdsa = folder.file("e", "ecdsa-sha2-nistp256 AAAA comment\n");
        assert_eq!(check_key_file(&ecdsa).unwrap_err(), expected("e"));
        let security_key = folder.file("s", "sk-ssh-ed25519@openssh.com AAAA comment\n");
        assert_eq!(check_key_file(&security_key).unwrap_err(), expected("s"));
    }

    #[test]
    fn a_text_file_is_not_a_private_key() {
        let folder = Folder::new();
        let notes = folder.file("notes.txt", "hello\n");
        assert_eq!(
            check_key_file(&notes).unwrap_err(),
            "notes.txt is not a private key file PenSSH can read."
        );
        let binary = folder.0.join("photo.jpg");
        std::fs::write(&binary, [0xff_u8, 0xd8, 0xff, 0xe0, 0x00]).unwrap();
        assert_eq!(
            check_key_file(&binary).unwrap_err(),
            "photo.jpg is not a private key file PenSSH can read."
        );
        // A file larger than any key is not read in.
        let huge = folder.file("backup.zip", &"a".repeat(1024 * 1024 + 1));
        assert_eq!(
            check_key_file(&huge).unwrap_err(),
            "backup.zip is not a private key file PenSSH can read."
        );
        assert_eq!(
            crate::agent::keys::read_key_text(&huge).unwrap_err(),
            crate::agent::keys::TOO_BIG
        );
        // Exactly the limit is still read (and refused as text).
        let at_limit = folder.file("limit", &"a".repeat(1024 * 1024));
        assert_eq!(
            crate::agent::keys::read_key_bytes(&at_limit)
                .unwrap()
                .unwrap()
                .len(),
            1024 * 1024
        );
        let broken = folder.file(
            "broken",
            "-----BEGIN OPENSSH PRIVATE KEY-----\nAAAA\n-----END OPENSSH PRIVATE KEY-----\n",
        );
        assert_eq!(
            check_key_file(&broken).unwrap_err(),
            "broken is not a private key file PenSSH can read."
        );
    }

    #[test]
    fn an_unreadable_file_says_why() {
        let folder = Folder::new();
        assert_eq!(
            check_key_file(&folder.0.join("gone")).unwrap_err(),
            "gone could not be read: No such file or folder."
        );
        // A folder cannot be read as a file.
        std::fs::create_dir_all(folder.0.join("keys")).unwrap();
        let message = check_key_file(&folder.0.join("keys")).unwrap_err();
        assert!(message.starts_with("keys could not be read: "), "{message}");
        assert!(
            message.ends_with('.') && !message.ends_with(".."),
            "{message}"
        );
    }

    #[test]
    fn key_info_has_the_type_warnings_and_saved_passphrase() {
        let folder = Folder::new();
        let never_saved = |_: &str| false;

        let plain = folder.file("plain", ED25519_PLAIN);
        let info = key_info_with(&plain, &never_saved).unwrap();
        assert_eq!(info.name, "plain");
        assert_eq!(info.type_label.as_deref(), Some("ED25519"));
        assert!(!info.encrypted);
        assert_eq!(info.warnings, [NO_PASSPHRASE_WARNING]);
        assert!(!info.passphrase_saved);
        assert!(info.fingerprint.as_deref().unwrap().starts_with("SHA256:"));

        let rsa = folder.file("servers_rsa", RSA_PEM);
        let info = key_info_with(&rsa, &never_saved).unwrap();
        assert_eq!(info.type_label.as_deref(), Some("RSA 2048"));
        assert_eq!(info.warnings, [NO_PASSPHRASE_WARNING]);

        // An encrypted key: no warning; the saved passphrase is looked up by its fingerprint.
        let locked = folder.file("locked", ED25519_ENCRYPTED);
        let fingerprint = inspect(Path::new("x"), ED25519_ENCRYPTED)
            .unwrap()
            .fingerprint()
            .unwrap();
        let saved_for_locked = |asked: &str| asked == fingerprint;
        let info = key_info_with(&locked, &saved_for_locked).unwrap();
        assert!(info.encrypted);
        assert!(info.warnings.is_empty(), "{:?}", info.warnings);
        assert!(info.passphrase_saved);
        assert_eq!(info.fingerprint.as_deref(), Some(fingerprint.as_str()));
        assert!(
            !key_info_with(&locked, &never_saved)
                .unwrap()
                .passphrase_saved
        );

        // A refused file gives the check's message.
        let public = folder.file("plain.pub", &public_line(ED25519_PLAIN));
        assert!(
            key_info_with(&public, &never_saved)
                .unwrap_err()
                .contains("is a public key")
        );
    }
}
