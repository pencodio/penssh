//! Windows Credential Manager: passphrases (and, from milestone 6, passwords) that the user asked
//! PenSSH to remember.
//!
//! Secrets are generic credentials (`CRED_TYPE_GENERIC`, kept for this Windows account on this
//! machine), protected by DPAPI. They never go to files, logs, command lines or environment
//! variables. Target names: `penssh/key/<SHA256 fingerprint>` for key passphrases,
//! `penssh/<profile id>` for passwords.

use std::fmt;

use windows_sys::Win32::Foundation::{ERROR_NOT_FOUND, GetLastError};
use windows_sys::Win32::Security::Credentials::{
    CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree, CredReadW,
    CredWriteW,
};
use zeroize::{Zeroize, Zeroizing};

/// A passphrase or password in memory. It is wiped when dropped and never printed.
#[derive(Clone, Default)]
pub struct Secret(Zeroizing<String>);

impl Secret {
    /// Takes a secret out of a text field, leaving the field empty and wiped.
    ///
    /// @param text the text; it is emptied.
    /// @return the secret.
    pub fn take(text: &mut String) -> Secret {
        let secret = Secret(Zeroizing::new(text.clone()));
        text.zeroize();
        secret
    }

    /// Makes a secret of text that is already owned, without copying it.
    ///
    /// @param text the text; it is wiped when the secret is dropped.
    /// @return the secret.
    pub fn new(text: String) -> Secret {
        Secret(Zeroizing::new(text))
    }

    /// The secret text.
    ///
    /// @return the text.
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// Tells whether the secret is empty.
    ///
    /// @return true for "".
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl From<&str> for Secret {
    fn from(text: &str) -> Secret {
        Secret(Zeroizing::new(text.to_owned()))
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Secret(hidden)")
    }
}

/// Why Credential Manager refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("Windows Credential Manager error {code} for {target}")]
pub struct SecretError {
    /// The target name.
    pub target: String,
    /// The Win32 error code.
    pub code: u32,
}

/// The target name of a key passphrase.
///
/// @param fingerprint the key's SHA256 fingerprint: `SHA256:q3Vt…`.
/// @return `penssh/key/<fingerprint>`.
pub fn key_target(fingerprint: &str) -> String {
    format!("{}/key/{fingerprint}", crate::APP_NAME)
}

/// Stores a secret, replacing the one with the same target.
///
/// @param target the target name: `penssh/key/SHA256:…`.
/// @param secret the secret.
/// @return an error when Credential Manager refused.
pub fn write(target: &str, secret: &Secret) -> Result<(), SecretError> {
    let target_wide = wide(target);
    let user_wide = wide(crate::APP_NAME);
    let mut blob = Zeroizing::new(secret.expose().as_bytes().to_vec());
    let blob_size = u32::try_from(blob.len()).map_err(|_| SecretError {
        target: target.to_owned(),
        code: 0,
    })?;
    let credential = CREDENTIALW {
        Flags: 0,
        Type: CRED_TYPE_GENERIC,
        TargetName: target_wide.as_ptr().cast_mut(),
        Comment: std::ptr::null_mut(),
        LastWritten: windows_sys::Win32::Foundation::FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        },
        CredentialBlobSize: blob_size,
        CredentialBlob: blob.as_mut_ptr(),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        AttributeCount: 0,
        Attributes: std::ptr::null_mut(),
        TargetAlias: std::ptr::null_mut(),
        UserName: user_wide.as_ptr().cast_mut(),
    };
    // SAFETY: every pointer in `credential` points to a buffer that lives until the call returns.
    let written = unsafe { CredWriteW(&raw const credential, 0) };
    if written == 0 {
        return Err(last_error(target));
    }
    Ok(())
}

/// Reads a stored secret.
///
/// @param target the target name.
/// @return the secret, None when there is none, or an error when Credential Manager refused.
pub fn read(target: &str) -> Result<Option<Secret>, SecretError> {
    let target_wide = wide(target);
    let mut credential: *mut CREDENTIALW = std::ptr::null_mut();
    // SAFETY: the target is a NUL-terminated wide string; `credential` receives a buffer that
    // Credential Manager allocates and `CredFree` releases below.
    let found = unsafe {
        CredReadW(
            target_wide.as_ptr(),
            CRED_TYPE_GENERIC,
            0,
            &raw mut credential,
        )
    };
    if found == 0 {
        let error = last_error(target);
        if error.code == ERROR_NOT_FOUND {
            return Ok(None);
        }
        return Err(error);
    }
    if credential.is_null() {
        return Ok(None);
    }
    // SAFETY: CredReadW succeeded, so `credential` points to a valid CREDENTIALW.
    let record = unsafe { &*credential };
    let size = usize::try_from(record.CredentialBlobSize).unwrap_or(0);
    let bytes = if record.CredentialBlob.is_null() || size == 0 {
        Zeroizing::new(Vec::new())
    } else {
        // SAFETY: the blob holds `CredentialBlobSize` bytes owned by the credential buffer.
        let blob = unsafe { std::slice::from_raw_parts_mut(record.CredentialBlob, size) };
        let copy = Zeroizing::new(blob.to_vec());
        blob.zeroize();
        copy
    };
    // SAFETY: `credential` came from CredReadW and is freed once.
    unsafe { CredFree(credential.cast()) };
    let text = String::from_utf8(bytes.to_vec()).map_err(|error| {
        let mut bytes = error.into_bytes();
        bytes.zeroize();
        SecretError {
            target: target.to_owned(),
            code: 0,
        }
    })?;
    Ok(Some(Secret(Zeroizing::new(text))))
}

/// Tells whether a secret is stored without copying it: the buffer Credential Manager hands back
/// is wiped and freed at once.
///
/// @param target the target name.
/// @return true when one is stored; false also when Credential Manager refused.
pub fn exists(target: &str) -> bool {
    let target_wide = wide(target);
    let mut credential: *mut CREDENTIALW = std::ptr::null_mut();
    // SAFETY: the target is a NUL-terminated wide string; `credential` receives a buffer that
    // Credential Manager allocates and `CredFree` releases below.
    let found = unsafe {
        CredReadW(
            target_wide.as_ptr(),
            CRED_TYPE_GENERIC,
            0,
            &raw mut credential,
        )
    };
    if found == 0 || credential.is_null() {
        return false;
    }
    // SAFETY: CredReadW succeeded, so `credential` points to a valid CREDENTIALW.
    let record = unsafe { &*credential };
    let size = usize::try_from(record.CredentialBlobSize).unwrap_or(0);
    if !record.CredentialBlob.is_null() && size > 0 {
        // SAFETY: the blob holds `CredentialBlobSize` bytes owned by the credential buffer.
        let blob = unsafe { std::slice::from_raw_parts_mut(record.CredentialBlob, size) };
        blob.zeroize();
    }
    // SAFETY: `credential` came from CredReadW and is freed once.
    unsafe { CredFree(credential.cast()) };
    true
}

/// Asks [`exists`] on a thread of its own, for the UI, which must not wait for Credential
/// Manager.
///
/// @param target the target name.
/// @return where the answer comes; it disconnects without one when the thread cannot start.
pub fn exists_in_background(target: String) -> std::sync::mpsc::Receiver<bool> {
    let (sender, receiver) = std::sync::mpsc::channel();
    let _ = std::thread::Builder::new()
        .name(format!("{}-secret-check", crate::APP_NAME))
        .spawn(move || {
            // Nobody may wait for the answer any more (the dialog closed).
            let _ = sender.send(exists(&target));
        });
    receiver
}

/// Deletes a stored secret. A secret that is not there is not an error.
///
/// @param target the target name.
/// @return an error when Credential Manager refused.
pub fn delete(target: &str) -> Result<(), SecretError> {
    let target_wide = wide(target);
    // SAFETY: the target is a NUL-terminated wide string that lives until the call returns.
    let deleted = unsafe { CredDeleteW(target_wide.as_ptr(), CRED_TYPE_GENERIC, 0) };
    if deleted == 0 {
        let error = last_error(target);
        if error.code != ERROR_NOT_FOUND {
            return Err(error);
        }
    }
    Ok(())
}

/// Where secrets are kept: Windows Credential Manager, or memory in tests and fixtures.
pub trait SecretStore: Send + Sync + fmt::Debug {
    /// Reads a stored secret.
    ///
    /// @param target the target name.
    /// @return the secret, None when there is none, or an error when the store refused.
    fn read(&self, target: &str) -> Result<Option<Secret>, SecretError>;

    /// Stores a secret, replacing the one with the same target.
    ///
    /// @param target the target name.
    /// @param secret the secret.
    /// @return an error when the store refused.
    fn write(&self, target: &str, secret: &Secret) -> Result<(), SecretError>;

    /// Tells whether a secret is stored, without keeping it.
    ///
    /// @param target the target name.
    /// @return true when one is stored; false also when the store refused.
    fn exists(&self, target: &str) -> bool {
        matches!(self.read(target), Ok(Some(_)))
    }
}

/// Windows Credential Manager, through [`read`] and [`write`].
#[derive(Debug)]
pub struct CredentialManager;

impl SecretStore for CredentialManager {
    fn read(&self, target: &str) -> Result<Option<Secret>, SecretError> {
        read(target)
    }

    fn write(&self, target: &str, secret: &Secret) -> Result<(), SecretError> {
        write(target, secret)
    }

    fn exists(&self, target: &str) -> bool {
        exists(target)
    }
}

/// Secrets in memory, for tests and fixtures: nothing reaches Credential Manager.
#[derive(Debug, Default)]
pub struct MemorySecrets {
    secrets: std::sync::Mutex<std::collections::HashMap<String, Secret>>,
}

impl MemorySecrets {
    /// Locks the map.
    ///
    /// @return the guard.
    fn map(&self) -> std::sync::MutexGuard<'_, std::collections::HashMap<String, Secret>> {
        match self.secrets.lock() {
            Ok(map) => map,
            Err(poisoned) => poisoned.into_inner(),
        }
    }
}

impl SecretStore for MemorySecrets {
    fn read(&self, target: &str) -> Result<Option<Secret>, SecretError> {
        Ok(self.map().get(target).cloned())
    }

    fn write(&self, target: &str, secret: &Secret) -> Result<(), SecretError> {
        self.map().insert(target.to_owned(), secret.clone());
        Ok(())
    }

    fn exists(&self, target: &str) -> bool {
        self.map().contains_key(target)
    }
}

/// The error of the last failed Win32 call.
///
/// @param target the target name, for the message.
/// @return the error.
fn last_error(target: &str) -> SecretError {
    // SAFETY: GetLastError only reads the calling thread's last error value.
    let code = unsafe { GetLastError() };
    SecretError {
        target: target.to_owned(),
        code,
    }
}

/// Turns text into a NUL-terminated UTF-16 string for Win32.
///
/// @param text the text.
/// @return the wide string.
pub(crate) fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::{
        CredentialManager, MemorySecrets, Secret, SecretStore, delete, exists, read, write,
    };

    #[test]
    fn the_memory_store_keeps_what_it_is_given() {
        let store = MemorySecrets::default();
        assert!(!store.exists("penssh/id-db"));
        store
            .write("penssh/id-db", &Secret::new("first".to_owned()))
            .unwrap();
        store
            .write("penssh/id-db", &Secret::from("second"))
            .unwrap();
        assert!(store.exists("penssh/id-db"));
        assert_eq!(
            store.read("penssh/id-db").unwrap().unwrap().expose(),
            "second"
        );
        assert!(!Secret::from("x").is_empty());
        assert!(Secret::default().is_empty());
    }

    #[test]
    fn a_secret_never_prints() {
        let secret = Secret::from("hunter2");
        assert_eq!(format!("{secret:?}"), "Secret(hidden)");
        let mut field = "typed".to_owned();
        let taken = Secret::take(&mut field);
        assert!(field.is_empty());
        assert_eq!(taken.expose(), "typed");
    }

    #[test]
    fn credential_manager_round_trip() {
        let target = format!("penssh/test/{}", crate::profiles::new_id(&[]));
        assert!(read(&target).unwrap().is_none());
        assert!(!exists(&target));
        assert!(!CredentialManager.exists(&target));
        write(&target, &Secret::from("first passphrase")).unwrap();
        write(&target, &Secret::from("second passphrase")).unwrap();
        let stored = read(&target).unwrap().unwrap();
        assert_eq!(stored.expose(), "second passphrase");
        // Asking whether it is there wipes only the copy Credential Manager handed back.
        assert!(exists(&target));
        assert!(CredentialManager.exists(&target));
        let answer = super::exists_in_background(target.clone());
        assert_eq!(
            answer.recv_timeout(std::time::Duration::from_secs(10)),
            Ok(true)
        );
        assert_eq!(
            read(&target).unwrap().unwrap().expose(),
            "second passphrase"
        );
        delete(&target).unwrap();
        assert!(read(&target).unwrap().is_none());
        assert!(!exists(&target));
        // Deleting again is fine.
        delete(&target).unwrap();
    }
}
