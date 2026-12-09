//! Server keys in `~/.ssh/known_hosts`, shared with ssh.exe (docs/spec.md, "Host keys"): check,
//! save and replace. Ports other than 22 use the `[host]:port` form; hashed lines are read.

use std::collections::HashSet;
use std::path::Path;

use russh::keys::ssh_key::{HashAlg, PublicKey};

/// What `known_hosts` says about a server key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostKeyStatus {
    /// The key is saved for this host and port.
    Known,
    /// No key of this type is saved for the host (keys of other types do not count).
    Unknown,
    /// Another key of the same type is saved: the server's key changed.
    Changed {
        /// The saved key.
        saved: Box<PublicKey>,
    },
}

/// Checks a server key against a `known_hosts` file.
///
/// @param path the file; a missing file knows no host.
/// @param host the host name or address as connected to.
/// @param port the port.
/// @param key the server's key.
/// @return the status, or why the file could not be read.
pub fn check(path: &Path, host: &str, port: u16, key: &PublicKey) -> Result<HostKeyStatus, String> {
    match russh::keys::check_known_hosts_path(host, port, key, path) {
        Ok(true) => Ok(HostKeyStatus::Known),
        Ok(false) => Ok(HostKeyStatus::Unknown),
        Err(russh::keys::Error::KeyChanged { .. }) => {
            let saved = russh::keys::known_hosts::known_host_keys_path(host, port, path)
                .map_err(|error| read_error(path, &error))?
                .into_iter()
                .map(|(_, saved)| saved)
                .find(|saved| saved.algorithm() == key.algorithm() && saved != key);
            match saved {
                Some(saved) => Ok(HostKeyStatus::Changed {
                    saved: Box::new(saved),
                }),
                None => Ok(HostKeyStatus::Unknown),
            }
        }
        Err(error) => Err(read_error(path, &error)),
    }
}

/// Adds a server key to a `known_hosts` file.
///
/// @param path the file; it and its folder are created when missing.
/// @param host the host name or address.
/// @param port the port.
/// @param key the server's key.
/// @return why it could not be saved.
pub fn learn(path: &Path, host: &str, port: u16, key: &PublicKey) -> Result<(), String> {
    russh::keys::known_hosts::learn_known_hosts_path(host, port, key, path)
        .map_err(|error| format!("The key could not be saved in {}: {error}.", path.display()))
}

/// Replaces the saved key(s) of a host and port with a new one: every line for that host and
/// port is removed (through a temporary file renamed over the old one), then the key is added.
///
/// @param path the file.
/// @param host the host name or address.
/// @param port the port.
/// @param key the server's new key.
/// @return why it could not be replaced.
pub fn replace(path: &Path, host: &str, port: u16, key: &PublicKey) -> Result<(), String> {
    let matches = russh::keys::known_hosts::known_host_keys_path(host, port, path)
        .map_err(|error| read_error(path, &error))?;
    if !matches.is_empty() {
        let lines: HashSet<usize> = matches.into_iter().map(|(line, _)| line).collect();
        let text = std::fs::read_to_string(path).map_err(|error| {
            format!(
                "{} could not be read: {}",
                path.display(),
                crate::errors::io_text(&error)
            )
        })?;
        let kept = without_lines(&text, &lines);
        crate::profiles::store::write_replacing(path, &kept).map_err(|error| {
            format!(
                "{} could not be written: {}",
                path.display(),
                crate::errors::io_text(&error)
            )
        })?;
    }
    learn(path, host, port, key)
}

/// Drops lines by the numbers russh gives them: comment lines (starting with `#`) are not
/// counted, every other line is, from 1.
///
/// @param text the file.
/// @param lines the numbers to drop.
/// @return the text without them.
fn without_lines(text: &str, lines: &HashSet<usize>) -> String {
    let mut kept = String::with_capacity(text.len());
    let mut number = 1;
    for line in text.split_inclusive('\n') {
        if line.starts_with('#') {
            kept.push_str(line);
            continue;
        }
        if !lines.contains(&number) {
            kept.push_str(line);
        }
        number += 1;
    }
    kept
}

/// The text for a `known_hosts` file that could not be read.
///
/// @param path the file.
/// @param error what went wrong.
/// @return the sentence.
fn read_error(path: &Path, error: &russh::keys::Error) -> String {
    format!("{} could not be read: {error}.", path.display())
}

/// The SHA256 fingerprint of a key: `SHA256:q3Vt…`.
///
/// @param key the key.
/// @return the fingerprint.
pub fn fingerprint(key: &PublicKey) -> String {
    key.fingerprint(HashAlg::Sha256).to_string()
}

/// The host and port as the host key dialogs show them: `web-01.example.com:22`.
///
/// @param host the host.
/// @param port the port.
/// @return the text.
pub fn host_text(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

#[cfg(test)]
mod tests {
    use super::{HostKeyStatus, check, learn, replace};
    use russh::keys::ssh_key::PublicKey;
    use std::path::PathBuf;

    const KEY_A: &str =
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJdD7y3aLq454yWBdwLWbieU1ebz9/cu7/QEXn9OIeZJ";
    const KEY_B: &str =
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIA6rWI3G1sz07DnfFlrouTcysQlj2P+jpNSOEWD9OJ3X";
    /// `|1|…` is "example.com" hashed with this salt (from russh's own tests).
    const HASHED: &str = "|1|O33ESRMWPVkMYIwJ1Uw+n877jTo=|nuuC5vEqXlEZ/8BXQR7m619W6Ak=";
    const KEY_HASHED: &str =
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAILIG2T/B0l0gaqj3puu510tu9N1OkQ4znY3LYuEm5zCF";

    struct Folder(PathBuf);

    impl Folder {
        fn new() -> Folder {
            let path = std::env::temp_dir().join(format!(
                "penssh-test-hosts-{}",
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

    fn key(text: &str) -> PublicKey {
        PublicKey::from_openssh(text).unwrap()
    }

    #[test]
    fn checks_plain_hashed_and_port_lines() {
        let folder = Folder::new();
        let file = folder.0.join("known_hosts");
        // A missing file knows nothing.
        assert_eq!(
            check(&file, "web", 22, &key(KEY_A)).unwrap(),
            HostKeyStatus::Unknown
        );
        std::fs::write(
            &file,
            format!("# comment\nweb,10.0.0.5 {KEY_A}\n[web]:2200 {KEY_B}\n{HASHED} {KEY_HASHED}\n"),
        )
        .unwrap();
        assert_eq!(
            check(&file, "web", 22, &key(KEY_A)).unwrap(),
            HostKeyStatus::Known
        );
        assert_eq!(
            check(&file, "10.0.0.5", 22, &key(KEY_A)).unwrap(),
            HostKeyStatus::Known
        );
        assert_eq!(
            check(&file, "web", 2200, &key(KEY_B)).unwrap(),
            HostKeyStatus::Known
        );
        assert_eq!(
            check(&file, "example.com", 22, &key(KEY_HASHED)).unwrap(),
            HostKeyStatus::Known
        );
        assert_eq!(
            check(&file, "other", 22, &key(KEY_A)).unwrap(),
            HostKeyStatus::Unknown
        );
        match check(&file, "web", 22, &key(KEY_B)).unwrap() {
            HostKeyStatus::Changed { saved } => assert_eq!(*saved, key(KEY_A)),
            other => panic!("expected a changed key, got {other:?}"),
        }
    }

    #[test]
    fn saves_and_replaces_keys() {
        let folder = Folder::new();
        let file = folder.0.join("ssh").join("known_hosts");
        learn(&file, "web", 2200, &key(KEY_A)).unwrap();
        assert_eq!(
            check(&file, "web", 2200, &key(KEY_A)).unwrap(),
            HostKeyStatus::Known
        );
        std::fs::write(
            &file,
            format!(
                "# keep this comment\n[web]:2200 {KEY_A}\nother {KEY_A}\n{HASHED} {KEY_HASHED}\n"
            ),
        )
        .unwrap();
        replace(&file, "web", 2200, &key(KEY_B)).unwrap();
        assert_eq!(
            check(&file, "web", 2200, &key(KEY_B)).unwrap(),
            HostKeyStatus::Known
        );
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.starts_with("# keep this comment\n"));
        assert!(text.contains(&format!("other {KEY_A}")));
        assert!(!text.contains(&format!("[web]:2200 {KEY_A}")));
        // A hashed line is replaced too.
        replace(&file, "example.com", 22, &key(KEY_B)).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(!text.contains(HASHED));
        assert_eq!(
            check(&file, "example.com", 22, &key(KEY_B)).unwrap(),
            HostKeyStatus::Known
        );
    }
}
