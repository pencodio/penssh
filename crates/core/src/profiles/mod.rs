//! The app's own profiles: what one holds, the checks before saving, and making one from a host
//! of `~/.ssh/config`. See `docs/spec.md`, milestone 4.

pub mod ssh_config;
pub mod store;
pub mod watch;

use std::path::Path;

use serde::{Deserialize, Serialize};

use ssh_config::ConfigHost;

/// How a profile logs in. A missing `login` means a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Login {
    /// The profile's own key file. `agent`, written by PenSSH before milestone 10, is read as a
    /// key; the store then chooses its key file (`store.rs`, "Migration").
    #[default]
    #[serde(alias = "agent")]
    Key,
    /// A password, typed or from Credential Manager.
    Password,
}

/// One profile of `profiles.toml`. It holds no secrets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    /// Made by PenSSH and never shown; later the Credential Manager target `penssh/<id>`.
    pub id: String,
    /// The name shown in the list and used as the window title.
    pub name: String,
    /// Host name or address.
    pub host: String,
    /// SSH port.
    #[serde(default = "default_port")]
    pub port: u16,
    /// User name; empty lets ssh use the Windows user name.
    #[serde(default)]
    pub user: String,
    /// How it logs in.
    #[serde(default)]
    pub login: Login,
    /// The key file for `Login::Key`, as typed (`~` allowed).
    #[serde(default)]
    pub key_file: String,
    /// ProxyJump hops, as ssh takes them; empty for none.
    #[serde(default)]
    pub proxy_jump: String,
    /// The folder the SFTP window opens on the server; empty for the home folder.
    #[serde(default)]
    pub remote_folder: String,
}

/// The default SSH port.
///
/// @return 22.
fn default_port() -> u16 {
    22
}

impl Profile {
    /// The `user@host` text of the list, with `:port` when it is not 22.
    ///
    /// @return the address.
    pub fn address(&self) -> String {
        address_text(&self.user, &self.host, self.port)
    }
}

/// Builds the `user@host:port` text of a host list row.
///
/// @param user the user name, or empty.
/// @param host the host.
/// @param port the port; 22 is left out.
/// @return the text.
pub fn address_text(user: &str, host: &str, port: u16) -> String {
    let mut text = if user.is_empty() {
        host.to_owned()
    } else {
        format!("{user}@{host}")
    };
    if port != 22 {
        text.push(':');
        text.push_str(&port.to_string());
    }
    text
}

/// The fields of the profile dialog, as typed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProfileFields {
    pub name: String,
    pub host: String,
    pub port: String,
    pub user: String,
    pub login: Login,
    pub key_file: String,
    pub proxy_jump: String,
    pub remote_folder: String,
}

impl ProfileFields {
    /// The fields of an existing profile.
    ///
    /// @param profile the profile.
    /// @return the fields.
    pub fn from_profile(profile: &Profile) -> ProfileFields {
        ProfileFields {
            name: profile.name.clone(),
            host: profile.host.clone(),
            port: profile.port.to_string(),
            user: profile.user.clone(),
            login: profile.login,
            key_file: profile.key_file.clone(),
            proxy_jump: profile.proxy_jump.clone(),
            remote_folder: profile.remote_folder.clone(),
        }
    }

    /// The fields of a copy of a profile, for the New profile dialog: the same values with a
    /// name that is free ("web-01 copy", then "web-01 copy (2)"). Secrets are not part of the
    /// fields: a saved password stays with the original.
    ///
    /// @param profile the profile to copy.
    /// @param others the existing profiles, for the free name.
    /// @return the fields.
    pub fn duplicate_of(profile: &Profile, others: &[Profile]) -> ProfileFields {
        ProfileFields {
            name: unique_name(&format!("{} copy", profile.name), others),
            ..ProfileFields::from_profile(profile)
        }
    }

    /// The fields of a new profile: port 22, login with a key.
    ///
    /// @return the fields.
    pub fn new_profile() -> ProfileFields {
        ProfileFields {
            port: "22".to_owned(),
            login: Login::Key,
            ..ProfileFields::default()
        }
    }
}

/// The messages of the fields that failed their check; None means the field is fine.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FieldErrors {
    pub name: Option<String>,
    pub host: Option<String>,
    pub port: Option<String>,
    pub user: Option<String>,
    pub key_file: Option<String>,
    pub proxy_jump: Option<String>,
    pub remote_folder: Option<String>,
}

impl FieldErrors {
    /// Tells whether every field passed.
    ///
    /// @return true when there is no error.
    pub fn is_empty(&self) -> bool {
        self.name.is_none()
            && self.host.is_none()
            && self.port.is_none()
            && self.user.is_none()
            && self.key_file.is_none()
            && self.proxy_jump.is_none()
            && self.remote_folder.is_none()
    }
}

/// The longest profile name.
const MAX_NAME_LENGTH: usize = 64;

/// The message on the Key box of a key profile without a key file (screen 1.2b).
pub const NO_KEY_FILE: &str = "Import the key file this server accepts.";

/// Checks the dialog fields and builds the profile to save.
///
/// @param fields the fields as typed; surrounding spaces are ignored.
/// @param id the id of the profile being edited, or a new id.
/// @param others the other profiles, for the unique name check.
/// @param home the user folder, to expand `~` in the key file.
/// @param file_exists tells whether a key file exists (the real file system outside tests).
/// @return the profile, or the messages of the fields that failed.
pub fn validate(
    fields: &ProfileFields,
    id: &str,
    others: &[Profile],
    home: Option<&Path>,
    file_exists: &dyn Fn(&Path) -> bool,
) -> Result<Profile, Box<FieldErrors>> {
    let mut errors = FieldErrors::default();
    let name = fields.name.trim();
    let host = fields.host.trim();
    let user = fields.user.trim();
    let key_file = fields.key_file.trim();
    let proxy_jump = fields.proxy_jump.trim();
    let remote_folder = fields.remote_folder.trim();

    if name.is_empty() {
        errors.name = Some("Enter a name.".to_owned());
    } else if name.chars().count() > MAX_NAME_LENGTH {
        errors.name = Some(format!(
            "The name is longer than {MAX_NAME_LENGTH} characters."
        ));
    } else if name.chars().any(char::is_control) {
        errors.name = Some("The name has characters PenSSH does not accept.".to_owned());
    } else if others
        .iter()
        .any(|other| other.id != id && other.name.to_lowercase() == name.to_lowercase())
    {
        errors.name = Some(format!("Another profile is called {name}."));
    }

    if host.is_empty() {
        errors.host = Some("Enter a host name or address.".to_owned());
    } else if !host_is_safe(host) {
        errors.host = Some("The host has characters ssh does not accept.".to_owned());
    }

    let port = match fields.port.trim().parse::<u16>() {
        Ok(port) if port >= 1 => port,
        _ => {
            errors.port = Some("The port is a number from 1 to 65535.".to_owned());
            22
        }
    };

    if !user.is_empty() && !user_is_safe(user) {
        errors.user = Some("The user name has characters ssh does not accept.".to_owned());
    }

    if fields.login == Login::Key {
        if key_file.is_empty() {
            errors.key_file = Some(NO_KEY_FILE.to_owned());
        } else if key_file.contains('"') {
            errors.key_file = Some("The key file path has a \" in it.".to_owned());
        } else if !file_exists(&crate::paths::expand_tilde(key_file, home)) {
            errors.key_file = Some(format!("No file at {key_file}."));
        }
    }

    if !proxy_jump.is_empty() && !proxy_jump_is_safe(proxy_jump) {
        errors.proxy_jump = Some("ProxyJump has characters ssh does not accept.".to_owned());
    }

    if !remote_folder.is_empty()
        && !remote_folder.starts_with('/')
        && !remote_folder.starts_with('~')
    {
        errors.remote_folder = Some("The remote folder starts with / or ~.".to_owned());
    }

    if !errors.is_empty() {
        return Err(Box::new(errors));
    }
    Ok(Profile {
        id: id.to_owned(),
        name: name.to_owned(),
        host: host.to_owned(),
        port,
        user: user.to_owned(),
        login: fields.login,
        key_file: if fields.login == Login::Key {
            key_file.to_owned()
        } else {
            String::new()
        },
        proxy_jump: proxy_jump.to_owned(),
        remote_folder: remote_folder.to_owned(),
    })
}

/// Tells whether a host name or address is safe for an ssh command line and config: the checks
/// of the profile dialog, also run on profiles read from `profiles.toml`.
///
/// @param host the host.
/// @return true when it is safe.
pub fn host_is_safe(host: &str) -> bool {
    is_ssh_word(host, "._-:[]%")
}

/// Tells whether a user name is safe for an ssh command line and config.
///
/// @param user the user name (not empty).
/// @return true when it is safe.
pub fn user_is_safe(user: &str) -> bool {
    is_ssh_word(user, "._-\\$")
}

/// Tells whether ProxyJump hops are safe for an ssh command line and config.
///
/// @param proxy_jump the hops (not empty).
/// @return true when they are safe.
pub fn proxy_jump_is_safe(proxy_jump: &str) -> bool {
    is_ssh_word(proxy_jump, "._-:[]%@,")
}

/// Tells whether a value is safe to put on an ssh command line: ASCII letters, digits and a few
/// allowed signs, not starting with `-` (which ssh would read as an option).
///
/// @param value the trimmed value.
/// @param allowed the signs allowed besides letters and digits.
/// @return true when it is safe.
fn is_ssh_word(value: &str, allowed: &str) -> bool {
    !value.starts_with('-')
        && value
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || allowed.contains(character))
}

/// Makes a profile from a host of `~/.ssh/config` (Import). It logs in with the host's first
/// IdentityFile; a host without one gives a key profile with no key file yet.
///
/// @param host the config host.
/// @param id the new profile's id.
/// @param others the existing profiles, so the name can be made unique.
/// @return the new profile.
pub fn import(host: &ConfigHost, id: &str, others: &[Profile]) -> Profile {
    let login = Login::Key;
    let key_file = host.identity_files.first().cloned().unwrap_or_default();
    Profile {
        id: id.to_owned(),
        name: unique_name(&host.name, others),
        host: host.host_name.clone().unwrap_or_else(|| host.name.clone()),
        port: host.port.unwrap_or(22),
        user: host.user.clone().unwrap_or_default(),
        login,
        key_file,
        proxy_jump: host.proxy_jump.clone().unwrap_or_default(),
        remote_folder: String::new(),
    }
}

/// Finds a name no profile has yet: the name itself, else "name (2)", "name (3)"…
///
/// @param name the wished name.
/// @param others the existing profiles.
/// @return a free name.
pub fn unique_name(name: &str, others: &[Profile]) -> String {
    let taken = |candidate: &str| {
        others
            .iter()
            .any(|other| other.name.to_lowercase() == candidate.to_lowercase())
    };
    if !taken(name) {
        return name.to_owned();
    }
    let mut number = 2;
    loop {
        let candidate = format!("{name} ({number})");
        if !taken(&candidate) {
            return candidate;
        }
        number += 1;
    }
}

/// Makes a new profile id: 16 hex digits, different from the ids in use.
///
/// @param others the existing profiles.
/// @return the id.
pub fn new_id(others: &[Profile]) -> String {
    use std::hash::{BuildHasher, Hasher};

    let mut counter: u64 = 0;
    loop {
        // RandomState is seeded randomly per process; the time and a counter vary each call.
        let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or_default();
        hasher.write_u128(nanos);
        hasher.write_u64(counter);
        let id = format!("{:016x}", hasher.finish());
        if !others.iter().any(|other| other.id == id) {
            return id;
        }
        counter += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::{Login, Profile, ProfileFields, import, new_id, unique_name, validate};
    use crate::profiles::ssh_config::ConfigHost;
    use std::path::Path;

    fn existing() -> Vec<Profile> {
        vec![Profile {
            id: "a".to_owned(),
            name: "web-01".to_owned(),
            host: "web-01.example.com".to_owned(),
            port: 22,
            user: "deploy".to_owned(),
            login: Login::Key,
            key_file: String::new(),
            proxy_jump: String::new(),
            remote_folder: String::new(),
        }]
    }

    #[test]
    fn a_copy_has_the_same_values_and_a_free_name() {
        let mut others = existing();
        let original = others[0].clone();
        let copy = ProfileFields::duplicate_of(&original, &others);
        assert_eq!(copy.name, "web-01 copy");
        assert_eq!(copy.host, original.host);
        assert_eq!(copy.user, original.user);
        assert_eq!(copy.port, "22");
        let mut taken = original.clone();
        taken.id = "b".to_owned();
        taken.name = "Web-01 Copy".to_owned();
        others.push(taken);
        let second = ProfileFields::duplicate_of(&original, &others);
        assert_eq!(second.name, "web-01 copy (2)");
    }

    fn fields() -> ProfileFields {
        ProfileFields {
            name: " web-02 ".to_owned(),
            host: "web-02.example.com".to_owned(),
            port: "2222".to_owned(),
            user: "deploy".to_owned(),
            login: Login::Key,
            key_file: "~/.ssh/id_ed25519".to_owned(),
            proxy_jump: "ops@bastion:22,jump2".to_owned(),
            remote_folder: "/var/www".to_owned(),
        }
    }

    #[test]
    fn good_fields_make_a_profile() {
        let profile = validate(&fields(), "b", &existing(), None, &|_| true).unwrap();
        assert_eq!(profile.name, "web-02");
        assert_eq!(profile.port, 2222);
    }

    #[test]
    fn bad_fields_are_all_reported() {
        let mut bad = fields();
        bad.name = "WEB-01".to_owned();
        bad.host = String::new();
        bad.port = "22x".to_owned();
        bad.user = "a b".to_owned();
        bad.proxy_jump = "-oProxyCommand=calc".to_owned();
        bad.remote_folder = "var".to_owned();
        let errors = validate(&bad, "b", &existing(), None, &|_| false).unwrap_err();
        assert_eq!(
            errors.name.as_deref(),
            Some("Another profile is called WEB-01.")
        );
        assert_eq!(
            errors.host.as_deref(),
            Some("Enter a host name or address.")
        );
        assert_eq!(
            errors.port.as_deref(),
            Some("The port is a number from 1 to 65535.")
        );
        assert!(errors.user.is_some());
        assert_eq!(
            errors.key_file.as_deref(),
            Some("No file at ~/.ssh/id_ed25519.")
        );
        assert!(errors.proxy_jump.is_some());
        assert!(errors.remote_folder.is_some());
    }

    #[test]
    fn a_profile_keeps_its_own_name_and_drops_the_key_without_key_login() {
        let mut same = fields();
        same.name = "web-01".to_owned();
        same.login = Login::Password;
        let profile =
            validate(&same, "a", &existing(), Some(Path::new("C:\\")), &|_| false).unwrap();
        assert_eq!(profile.key_file, "");
        let bad_host = ProfileFields {
            host: "evil;calc".to_owned(),
            ..same
        };
        assert!(validate(&bad_host, "a", &existing(), None, &|_| true).is_err());
    }

    #[test]
    fn import_takes_the_config_values_and_a_free_name() {
        let host = ConfigHost {
            name: "web-01".to_owned(),
            host_name: Some("10.0.0.5".to_owned()),
            user: Some("ops".to_owned()),
            port: Some(2200),
            identity_files: vec!["~/.ssh/ops_rsa".to_owned()],
            ..ConfigHost::default()
        };
        let profile = import(&host, "n", &existing());
        assert_eq!(profile.name, "web-01 (2)");
        assert_eq!(profile.host, "10.0.0.5");
        assert_eq!(profile.port, 2200);
        assert_eq!(profile.login, Login::Key);
        assert_eq!(profile.key_file, "~/.ssh/ops_rsa");
        assert_eq!(unique_name("other", &existing()), "other");
    }

    #[test]
    fn a_key_profile_needs_a_key_file() {
        let mut no_key = fields();
        no_key.key_file = "  ".to_owned();
        let errors = validate(&no_key, "b", &existing(), None, &|_| true).unwrap_err();
        assert_eq!(
            errors.key_file.as_deref(),
            Some("Import the key file this server accepts.")
        );
        // A password profile needs none.
        no_key.login = Login::Password;
        assert!(validate(&no_key, "b", &existing(), None, &|_| true).is_ok());
    }

    #[test]
    fn a_config_host_without_an_identity_file_imports_as_a_key_with_no_file() {
        let host = ConfigHost {
            name: "pi".to_owned(),
            ..ConfigHost::default()
        };
        let profile = import(&host, "n", &existing());
        assert_eq!(profile.login, Login::Key);
        assert_eq!(profile.key_file, "");
        assert_eq!(Login::default(), Login::Key);
    }

    #[test]
    fn ids_are_hex_and_new() {
        let id = new_id(&existing());
        assert_eq!(id.len(), 16);
        assert!(id.chars().all(|character| character.is_ascii_hexdigit()));
    }
}
