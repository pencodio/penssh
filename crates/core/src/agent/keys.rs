//! Key files: the public part (type and fingerprint, read without a passphrase), unlocking with a
//! passphrase, and the warnings of the Keys page.
//!
//! PenSSH never copies, converts or writes key files. OpenSSH keys, PEM keys (PKCS#1, PKCS#8) and
//! PuTTY keys (PPK v2 and v3) are read where they are.

use std::path::Path;

use russh::keys::ssh_key::{Algorithm, EcdsaCurve, HashAlg, PrivateKey, PublicKey};
use zeroize::Zeroizing;

use crate::secrets::Secret;

/// The warning for a key file without a passphrase.
pub const NO_PASSPHRASE_WARNING: &str = "No passphrase: anyone who copies this file can log in";

/// The largest key file PenSSH reads: real keys are a few KiB at most.
pub const MAX_KEY_FILE: u64 = 1024 * 1024;

/// The message for a file larger than [`MAX_KEY_FILE`].
pub const TOO_BIG: &str = "This file is too big to be a key";

/// What `inspect` says about a file that holds no private key (a public key, a text file).
pub const NOT_PRIVATE_KEY: &str = "Not a private key file";

/// The warning for a key file other Windows accounts can read.
pub const LOOSE_ACL_WARNING: &str = "Other Windows accounts can read this file";

/// What can be read from a key file without its passphrase.
#[derive(Debug, Clone)]
pub struct KeyFileInfo {
    /// The public key, or None for an encrypted PEM key without a `.pub` file next to it.
    pub public: Option<PublicKey>,
    /// True when the file needs a passphrase.
    pub encrypted: bool,
    /// 2 or 3 for a PuTTY key file, else None.
    pub ppk_version: Option<u8>,
}

impl KeyFileInfo {
    /// The type chip of the Keys page: "ED25519", "RSA 3072", "RSA 4096 · PPK v3", "ECDSA P-256".
    ///
    /// @return the label, or None when the public part is unknown.
    pub fn type_label(&self) -> Option<String> {
        let public = self.public.as_ref()?;
        let mut label = algorithm_label(public);
        if let Some(version) = self.ppk_version {
            label.push_str(&format!(" · PPK v{version}"));
        }
        Some(label)
    }

    /// The SHA256 fingerprint in the form OpenSSH prints it.
    ///
    /// @return `SHA256:…`, or None when the public part is unknown.
    pub fn fingerprint(&self) -> Option<String> {
        self.public
            .as_ref()
            .map(|public| public.fingerprint(HashAlg::Sha256).to_string())
    }
}

/// Why a key could not be unlocked.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum UnlockError {
    /// The key is encrypted and no passphrase was given.
    #[error("This key needs its passphrase.")]
    NeedsPassphrase,
    /// The passphrase did not decrypt the key.
    #[error("Wrong passphrase.")]
    WrongPassphrase,
    /// The file could not be read or is not a key PenSSH can use.
    #[error("{0}")]
    Unreadable(String),
}

/// Reads a key file. The text holds the private key, so it is wiped after use.
///
/// @param path the key file.
/// @return the text, or the message for the Keys page ("File not found" or the read error).
pub fn read_key_text(path: &Path) -> Result<Zeroizing<String>, String> {
    match read_key_bytes(path) {
        Ok(Some(bytes)) => match std::str::from_utf8(&bytes) {
            Ok(text) => Ok(Zeroizing::new(text.to_owned())),
            Err(_) => Err("Not a key file PenSSH can read".to_owned()),
        },
        Ok(None) => Err(TOO_BIG.to_owned()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Err("File not found".to_owned())
        }
        Err(error) => Err(format!("Cannot read the file: {error}")),
    }
}

/// Reads at most [`MAX_KEY_FILE`] bytes of a key file, so a huge file picked by mistake is not
/// read into memory. The bytes hold the private key, so they are wiped after use.
///
/// @param path the key file.
/// @return the bytes, None for a file larger than any key, or the read error.
pub fn read_key_bytes(path: &Path) -> std::io::Result<Option<Zeroizing<Vec<u8>>>> {
    use std::io::Read;

    let file = std::fs::File::open(path)?;
    let mut bytes = Zeroizing::new(Vec::new());
    file.take(MAX_KEY_FILE + 1).read_to_end(&mut bytes)?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_KEY_FILE {
        return Ok(None);
    }
    Ok(Some(bytes))
}

/// Reads the public part of a key file without its passphrase.
///
/// @param path the key file, for the `.pub` file of an encrypted PEM key.
/// @param text the file's text.
/// @return what is known about the key, or the message for the Keys page.
pub fn inspect(path: &Path, text: &str) -> Result<KeyFileInfo, String> {
    let trimmed = text.trim_start();
    if trimmed.starts_with("PuTTY-User-Key-File-") {
        return inspect_ppk(trimmed);
    }
    if trimmed.starts_with("-----BEGIN OPENSSH PRIVATE KEY-----") {
        let key = PrivateKey::from_openssh(trimmed)
            .map_err(|error| format!("Not a key file PenSSH can read: {error}"))?;
        return Ok(KeyFileInfo {
            public: Some(key.public_key().clone()),
            encrypted: key.is_encrypted(),
            ppk_version: None,
        });
    }
    if trimmed.starts_with("-----BEGIN ") && trimmed.contains("PRIVATE KEY-----") {
        let encrypted = trimmed.contains("ENCRYPTED");
        if encrypted {
            // The public part of an encrypted PEM key is inside the encrypted data.
            let mut public_file = path.as_os_str().to_owned();
            public_file.push(".pub");
            let public = std::fs::read_to_string(public_file)
                .ok()
                .and_then(|line| PublicKey::from_openssh(line.trim()).ok());
            return Ok(KeyFileInfo {
                public,
                encrypted: true,
                ppk_version: None,
            });
        }
        let key = russh::keys::decode_secret_key(trimmed, None)
            .map_err(|error| format!("Not a key file PenSSH can read: {error}"))?;
        return Ok(KeyFileInfo {
            public: Some(key.public_key().clone()),
            encrypted: false,
            ppk_version: None,
        });
    }
    Err(NOT_PRIVATE_KEY.to_owned())
}

/// Reads the public part of a PuTTY key file: its header and its `Public-Lines`.
///
/// @param text the file's text.
/// @return what is known about the key, or the message for the Keys page.
fn inspect_ppk(text: &str) -> Result<KeyFileInfo, String> {
    let unreadable = || "Not a PuTTY key file PenSSH can read".to_owned();
    let mut lines = text.lines();
    let header = lines.next().ok_or_else(unreadable)?;
    let (version, algorithm) = header
        .strip_prefix("PuTTY-User-Key-File-")
        .and_then(|rest| rest.split_once(':'))
        .ok_or_else(unreadable)?;
    let version: u8 = version.trim().parse().map_err(|_| unreadable())?;
    let algorithm = algorithm.trim();
    let mut encrypted = false;
    let mut base64 = String::new();
    while let Some(line) = lines.next() {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match name.trim() {
            "Encryption" => encrypted = value != "none",
            "Public-Lines" => {
                let count: usize = value.parse().map_err(|_| unreadable())?;
                for _ in 0..count {
                    base64.push_str(lines.next().ok_or_else(unreadable)?.trim());
                }
            }
            _ => {}
        }
    }
    let public =
        PublicKey::from_openssh(&format!("{algorithm} {base64}")).map_err(|_| unreadable())?;
    Ok(KeyFileInfo {
        public: Some(public),
        encrypted,
        ppk_version: Some(version),
    })
}

/// Decrypts a key file.
///
/// @param text the file's text.
/// @param encrypted true when the file needs a passphrase (from `inspect`).
/// @param passphrase the passphrase, or None to try without one.
/// @return the private key, or why it could not be unlocked.
pub fn unlock(
    text: &str,
    encrypted: bool,
    passphrase: Option<&Secret>,
) -> Result<PrivateKey, UnlockError> {
    if encrypted && passphrase.is_none() {
        return Err(UnlockError::NeedsPassphrase);
    }
    let passphrase = if encrypted {
        passphrase.map(Secret::expose)
    } else {
        None
    };
    match russh::keys::decode_secret_key(text.trim_start(), passphrase) {
        Ok(key) if key.is_encrypted() => Err(UnlockError::WrongPassphrase),
        Ok(key) => Ok(key),
        Err(_) if encrypted => Err(UnlockError::WrongPassphrase),
        Err(error) => Err(UnlockError::Unreadable(format!(
            "Not a key file PenSSH can read: {error}"
        ))),
    }
}

/// The algorithm part of a type label: "ED25519", "RSA 3072", "ECDSA P-256".
///
/// @param public the public key.
/// @return the label.
pub fn algorithm_label(public: &PublicKey) -> String {
    match public.algorithm() {
        Algorithm::Ed25519 => "ED25519".to_owned(),
        Algorithm::Rsa { .. } => match public.key_data().rsa() {
            Some(rsa) => format!("RSA {}", rsa.key_size()),
            None => "RSA".to_owned(),
        },
        Algorithm::Ecdsa { curve } => match curve {
            EcdsaCurve::NistP256 => "ECDSA P-256".to_owned(),
            EcdsaCurve::NistP384 => "ECDSA P-384".to_owned(),
            EcdsaCurve::NistP521 => "ECDSA P-521".to_owned(),
        },
        other => other.as_str().to_uppercase(),
    }
}

/// Shortens a fingerprint in the middle, as the Keys page shows it.
///
/// @param fingerprint `SHA256:q3VtR0hN6l1yAbCdEfGhIjKlMnOpQrStUvPz8X9w`.
/// @return `SHA256:q3VtR0hN6l1y…Pz8X9w`; short ones come back as they are.
pub fn short_fingerprint(fingerprint: &str) -> String {
    let (prefix, hash) = fingerprint
        .split_once(':')
        .map_or(("", fingerprint), |(prefix, hash)| (prefix, hash));
    let characters: Vec<char> = hash.chars().collect();
    if characters.len() <= 20 {
        return fingerprint.to_owned();
    }
    let head: String = characters.iter().take(12).collect();
    let tail: String = characters
        .iter()
        .skip(characters.len() - 6)
        .collect::<String>();
    if prefix.is_empty() {
        format!("{head}…{tail}")
    } else {
        format!("{prefix}:{head}…{tail}")
    }
}

/// Checks whether a file's permissions let other Windows accounts read it: anyone other than
/// the file's owner, the current user, SYSTEM and Administrators.
///
/// @param path the file.
/// @return true when someone else can read it; false also when the check itself fails.
pub fn readable_by_others(path: &Path) -> bool {
    crate::agent::security::file_readable_by_others(path).unwrap_or(false)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::{UnlockError, inspect, short_fingerprint, unlock};
    use crate::secrets::Secret;
    use std::path::Path;

    /// A test-only ED25519 key without a passphrase.
    pub const ED25519_PLAIN: &str = include_str!("test_keys/ed25519_plain");
    /// A test-only RSA 2048 key without a passphrase, PEM (PKCS#1) like `servers_rsa`.
    pub const RSA_PEM: &str = include_str!("test_keys/rsa_pem");
    /// A test-only ED25519 key with the passphrase "correct horse".
    pub const ED25519_ENCRYPTED: &str = include_str!("test_keys/ed25519_encrypted");
    /// A test-only RSA 2048 key in the old encrypted PEM form, passphrase "correct horse", with
    /// no `.pub` next to it: its public part is unknown until it is unlocked.
    pub const RSA_PEM_ENCRYPTED: &str = include_str!("test_keys/rsa_pem_encrypted");

    #[test]
    fn reads_the_public_part_without_a_passphrase() {
        let plain = inspect(Path::new("x"), ED25519_PLAIN).unwrap();
        assert!(!plain.encrypted);
        assert_eq!(plain.type_label().unwrap(), "ED25519");
        assert!(plain.fingerprint().unwrap().starts_with("SHA256:"));

        let rsa = inspect(Path::new("x"), RSA_PEM).unwrap();
        assert!(!rsa.encrypted);
        assert_eq!(rsa.type_label().unwrap(), "RSA 2048");

        let encrypted = inspect(Path::new("x"), ED25519_ENCRYPTED).unwrap();
        assert!(encrypted.encrypted);
        assert_eq!(encrypted.type_label().unwrap(), "ED25519");

        assert!(inspect(Path::new("x"), "hello").is_err());
    }

    #[test]
    fn unlocks_with_the_right_passphrase_only() {
        assert_eq!(
            unlock(ED25519_ENCRYPTED, true, None).unwrap_err(),
            UnlockError::NeedsPassphrase
        );
        assert_eq!(
            unlock(ED25519_ENCRYPTED, true, Some(&Secret::from("wrong"))).unwrap_err(),
            UnlockError::WrongPassphrase
        );
        let key = unlock(
            ED25519_ENCRYPTED,
            true,
            Some(&Secret::from("correct horse")),
        )
        .unwrap();
        assert!(!key.is_encrypted());
        assert!(unlock(ED25519_PLAIN, false, None).is_ok());
        assert!(unlock(RSA_PEM, false, None).is_ok());
    }

    #[test]
    fn fingerprints_are_shortened_in_the_middle() {
        assert_eq!(
            short_fingerprint("SHA256:q3VtR0hN6l1yAbCdEfGhIjKlMnOpQrStUvPz8X9w"),
            "SHA256:q3VtR0hN6l1y…Pz8X9w"
        );
        assert_eq!(short_fingerprint("SHA256:short"), "SHA256:short");
    }
}
