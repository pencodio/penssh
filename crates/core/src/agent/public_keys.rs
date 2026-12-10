//! Public key files for `ssh.exe` (docs/spec.md, Milestone 10, "Public key files"): a terminal
//! gets `-i <public key file> -o IdentitiesOnly=yes`, so `ssh.exe` signs with that key in the
//! agent and only that key. This also works for `.ppk` and encrypted PEM keys, whose public part
//! `ssh.exe` cannot read from the private file.
//!
//! Files live in `%LOCALAPPDATA%\penssh\public\`, one per key, named after its fingerprint.
//! Only public keys are written there; nothing secret.

use std::path::{Path, PathBuf};

use russh::keys::ssh_key::{HashAlg, PublicKey};

use crate::file_write::write_replacing;

/// The file name of a key's public file: the base64 part of its SHA256 fingerprint with `+` as
/// `-`, `/` as `_` and no `=`, then `.pub`.
///
/// @param fingerprint the fingerprint: `SHA256:q3Vt+R0h/N6l…`.
/// @return the name: `q3Vt-R0h_N6l….pub`.
pub fn public_file_name(fingerprint: &str) -> String {
    let base64 = fingerprint
        .split_once(':')
        .map_or(fingerprint, |(_, hash)| hash);
    let safe: String = base64
        .chars()
        .filter(|character| *character != '=')
        .map(|character| match character {
            '+' => '-',
            '/' => '_',
            other => other,
        })
        .collect();
    format!("{safe}.pub")
}

/// The one line of a public file, in OpenSSH form: `<algorithm> <base64> <key file name>`.
///
/// @param public the public key.
/// @param key_file_name the private key file's name, as the comment.
/// @return the line with its line end, or why it could not be made.
pub fn public_line(public: &PublicKey, key_file_name: &str) -> Result<String, String> {
    let mut public = public.clone();
    public.set_comment(key_file_name);
    let line = public.to_openssh().map_err(|error| error.to_string())?;
    Ok(format!("{line}\n"))
}

/// Writes a key's public file (a `.tmp` file renamed over the old one), making the folder when
/// needed. It is written each time a terminal needs it.
///
/// @param folder the folder: `%LOCALAPPDATA%\penssh\public`.
/// @param public the public key.
/// @param key_file_name the private key file's name, as the comment.
/// @return the file's path, or the message why it could not be written.
pub fn write_public_file(
    folder: &Path,
    public: &PublicKey,
    key_file_name: &str,
) -> Result<PathBuf, String> {
    let fingerprint = public.fingerprint(HashAlg::Sha256).to_string();
    let path = folder.join(public_file_name(&fingerprint));
    let line = public_line(public, key_file_name)?;
    write_replacing(&path, &line).map_err(|error| {
        format!(
            "The public key file {} could not be written: {}",
            path.display(),
            crate::errors::io_text(&error)
        )
    })?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::{public_file_name, public_line, write_public_file};
    use crate::agent::keys::inspect;
    use crate::agent::keys::tests::{ED25519_PLAIN, RSA_PEM};
    use russh::keys::ssh_key::{HashAlg, PublicKey};
    use std::path::Path;

    fn public(private: &str) -> PublicKey {
        inspect(Path::new("x"), private).unwrap().public.unwrap()
    }

    #[test]
    fn the_name_is_the_fingerprint_made_safe_for_a_file() {
        assert_eq!(public_file_name("SHA256:ab+cd/ef=="), "ab-cd_ef.pub");
        let ed25519 = public(ED25519_PLAIN);
        let fingerprint = ed25519.fingerprint(HashAlg::Sha256).to_string();
        let name = public_file_name(&fingerprint);
        let expected = fingerprint
            .trim_start_matches("SHA256:")
            .replace('+', "-")
            .replace('/', "_")
            .replace('=', "");
        assert_eq!(name, format!("{expected}.pub"));
        assert!(!name.contains(['+', '/', '=', ':']), "{name}");
    }

    #[test]
    fn the_line_is_the_openssh_public_key_with_the_file_name() {
        let ed25519 = public(ED25519_PLAIN);
        let line = public_line(&ed25519, "servers_ed25519").unwrap();
        assert!(line.starts_with("ssh-ed25519 AAAA"), "{line}");
        assert!(line.ends_with(" servers_ed25519\n"), "{line}");
        assert_eq!(line.lines().count(), 1);
        let back = PublicKey::from_openssh(line.trim()).unwrap();
        assert_eq!(back.key_data(), ed25519.key_data());

        let rsa = public(RSA_PEM);
        let line = public_line(&rsa, "servers_rsa").unwrap();
        assert!(line.starts_with("ssh-rsa AAAA"), "{line}");
        assert!(line.ends_with(" servers_rsa\n"), "{line}");
        let back = PublicKey::from_openssh(line.trim()).unwrap();
        assert_eq!(back.key_data(), rsa.key_data());
    }

    #[test]
    fn the_file_is_written_in_its_folder_and_rewritten() {
        let folder = std::env::temp_dir()
            .join(format!(
                "penssh-test-public-{}",
                crate::profiles::new_id(&[])
            ))
            .join("public");
        let rsa = public(RSA_PEM);
        let path = write_public_file(&folder, &rsa, "servers_rsa").unwrap();
        assert_eq!(path.parent(), Some(folder.as_path()));
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(
            name,
            public_file_name(&rsa.fingerprint(HashAlg::Sha256).to_string())
        );
        std::fs::write(&path, "old").unwrap();
        let again = write_public_file(&folder, &rsa, "servers_rsa").unwrap();
        assert_eq!(again, path);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("ssh-rsa "), "{text}");
        assert!(!text.contains("PRIVATE"), "{text}");
        let _ = std::fs::remove_dir_all(folder.parent().unwrap());
    }
}
