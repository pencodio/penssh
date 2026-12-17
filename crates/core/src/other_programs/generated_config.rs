//! The generated ssh config, `%LOCALAPPDATA%\penssh\ssh_config` (docs/spec.md, Milestone 11,
//! "The generated ssh config"): one Host block per profile, named by its alias, so the ssh of
//! Windows reaches every profile once `~/.ssh/config` includes the file.
//!
//! The file is written by a thread of its own, at start and after every change of the profiles,
//! only when its text changes, through a `.tmp` file that gets an ACL for the current user,
//! SYSTEM and Administrators before it is renamed (OpenSSH for Windows refuses config files that
//! others can write). It holds no secret: only names, addresses, public key files and the agent
//! pipe's name.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};

use super::alias;
use super::system_ssh::{self, SshVersion};
use crate::agent::Notify;
use crate::profiles::{Login, Profile};

/// The first lines of the file.
pub const HEADER: &str = "# Managed by PenSSH. Do not edit: PenSSH writes this file again when profiles change.\n# Run \"penssh --help\" to learn more.\n";

/// The banner's first line when the file could not be written.
pub const WRITE_FAILED_TITLE: &str = "Could not write the ssh config for other programs.";

/// What every Host block shares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigSettings {
    /// The agent pipe for other programs: `\\.\pipe\penssh-agent-<user>`.
    pub agent_pipe: String,
    /// `~/.ssh/known_hosts`, full path.
    pub known_hosts: PathBuf,
    /// The user folder, for the `~/…` form of paths.
    pub home: Option<PathBuf>,
    /// The `penssh` command for `KnownHostsCommand`, by its full path; None leaves the line out
    /// (until step 3 of Milestone 11, and with an ssh older than 8.5).
    pub known_hosts_command: Option<PathBuf>,
}

/// One profile and the file its `IdentityFile` names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigProfile {
    pub profile: Profile,
    /// For a key profile: the key's public file, or the private file when its public part is
    /// unknown or it cannot be read. None for a key profile without a key, and for passwords.
    pub identity_file: Option<PathBuf>,
}

/// A path as the config writes it: `/` for `\`, the `~/…` form under the user folder, `%`
/// doubled (ssh expands `%` tokens in these options), in double quotes.
///
/// @param path the full path.
/// @param home the user folder, or None.
/// @return the quoted value: `"~/AppData/Local/penssh/public/a.pub"`.
pub fn quoted_path(path: &Path, home: Option<&Path>) -> String {
    let text = crate::paths::contract_tilde(path, home);
    format!("\"{}\"", text.replace('\\', "/").replace('%', "%%"))
}

/// A full path as the config writes it, never in the `~` form (`KnownHostsCommand`).
///
/// @param path the full path.
/// @return the quoted value with `/` and `%` doubled.
pub fn quoted_full_path(path: &Path) -> String {
    quoted_path(path, None)
}

/// Text from a profile that goes into a comment: control characters become spaces, so a name
/// cannot start a line of its own.
///
/// @param text the text.
/// @return the text on one line.
fn one_line(text: &str) -> String {
    text.chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .collect()
}

/// The end of the comment that stands for a profile whose fields ssh would not read safely.
pub const UNSAFE_PROFILE: &str = "cannot be used by other programs: its host, user, ProxyJump or key file has characters ssh does not accept.";

/// Tells whether a profile's values can go into the config: the profile dialog's checks, which
/// a hand-edited `profiles.toml` may not have passed, and a key file path without quotes or
/// control characters. Without them a value could end its line and add options of its own.
///
/// @param entry the profile and its identity file.
/// @return true when every value is safe.
fn profile_is_safe(entry: &ConfigProfile) -> bool {
    let profile = &entry.profile;
    let identity_ok = entry.identity_file.as_ref().is_none_or(|path| {
        let text = path.display().to_string();
        !text.contains('"') && !text.chars().any(char::is_control)
    });
    !profile.host.is_empty()
        && crate::profiles::host_is_safe(&profile.host)
        && (profile.user.is_empty() || crate::profiles::user_is_safe(&profile.user))
        && (profile.proxy_jump.is_empty()
            || crate::profiles::proxy_jump_is_safe(&profile.proxy_jump))
        && identity_ok
}

/// Why `config_alias` has no alias for a key profile that has no key file yet.
pub const NOT_IN_CONFIG_NO_KEY: &str = "Not in PenSSH's ssh config: this profile has no key yet.";

/// Why `config_alias` has no alias for a profile with values ssh would not read safely.
pub const NOT_IN_CONFIG_UNSAFE: &str = "Not in PenSSH's ssh config: its host, user, ProxyJump or key file has characters ssh does not accept.";

/// The Host name the generated config gives a profile, for `ssh <alias>`. Follows the rules of
/// `config_text`: a key profile without a key file and a profile with unsafe values get no Host
/// block.
///
/// @param profiles the profiles in `profiles.toml` order.
/// @param id the profile's id.
/// @return the alias, or the text that tells why the profile is not in the config.
pub fn config_alias(profiles: &[Profile], id: &str) -> Result<String, &'static str> {
    let (place, profile) = profiles
        .iter()
        .enumerate()
        .find(|(_, profile)| profile.id == id)
        .ok_or(NOT_IN_CONFIG_UNSAFE)?;
    if profile.login == Login::Key && profile.key_file.trim().is_empty() {
        return Err(NOT_IN_CONFIG_NO_KEY);
    }
    // The key file stands for the identity file, which is the key's public file or the key file
    // itself: either way a quote or control character in the key file path is left out.
    let entry = ConfigProfile {
        profile: profile.clone(),
        identity_file: (profile.login == Login::Key)
            .then(|| PathBuf::from(profile.key_file.trim())),
    };
    if !profile_is_safe(&entry) {
        return Err(NOT_IN_CONFIG_UNSAFE);
    }
    alias::aliases(profiles)
        .into_iter()
        .nth(place)
        .ok_or(NOT_IN_CONFIG_UNSAFE)
}

/// Builds the whole file.
///
/// @param profiles the profiles in `profiles.toml` order, with their identity files.
/// @param settings what every block shares.
/// @return the text.
pub fn config_text(profiles: &[ConfigProfile], settings: &ConfigSettings) -> String {
    let plain: Vec<Profile> = profiles.iter().map(|entry| entry.profile.clone()).collect();
    let aliases = alias::aliases(&plain);
    let home = settings.home.as_deref();
    let agent = format!(
        "\"{}\"",
        crate::agent::pipe::identity_agent_value(&settings.agent_pipe)
    );
    let known_hosts = quoted_path(&settings.known_hosts, home);
    let mut text = String::from(HEADER);
    for (entry, alias) in profiles.iter().zip(aliases) {
        let profile = &entry.profile;
        text.push('\n');
        if profile.login == Login::Key && entry.identity_file.is_none() {
            text.push_str(&format!("# {} has no key yet.\n", one_line(&profile.name)));
            continue;
        }
        if !profile_is_safe(entry) {
            text.push_str(&format!("# {} {UNSAFE_PROFILE}\n", one_line(&profile.name)));
            continue;
        }
        let mut lines: Vec<String> = vec![
            format!("Host {alias}"),
            format!("HostName {}", profile.host.replace('%', "%%")),
        ];
        if profile.port != 22 {
            lines.push(format!("Port {}", profile.port));
        }
        if !profile.user.is_empty() {
            // ssh reads `\` as an escape in config values (DOMAIN\user).
            lines.push(format!("User {}", profile.user.replace('\\', r"\\")));
        }
        match (&profile.login, &entry.identity_file) {
            (Login::Key, Some(identity)) => {
                lines.push(format!("IdentityFile {}", quoted_path(identity, home)));
                lines.push("IdentitiesOnly yes".to_owned());
                lines.push(format!("IdentityAgent {agent}"));
                lines.push("PreferredAuthentications publickey".to_owned());
            }
            _ => {
                lines.push("PreferredAuthentications password,keyboard-interactive".to_owned());
            }
        }
        lines.push(format!("UserKnownHostsFile {known_hosts}"));
        if let Some(command) = settings.known_hosts_command.as_deref() {
            lines.push(format!(
                "KnownHostsCommand {} host-key %I %H %p %t %K",
                quoted_full_path(command)
            ));
        }
        if !profile.proxy_jump.is_empty() {
            lines.push(format!("ProxyJump {}", profile.proxy_jump));
        }
        let mut lines = lines.into_iter();
        if let Some(host) = lines.next() {
            text.push_str(&host);
            text.push('\n');
        }
        for line in lines {
            text.push_str("  ");
            text.push_str(&line);
            text.push('\n');
        }
    }
    text
}

/// The file a key profile's `IdentityFile` names: its public file (M10, written to the public
/// key folder), or the private file when its public part is unknown (an encrypted PEM key
/// without a `.pub`) or it cannot be read. Reads the key file, so run it off the UI thread.
///
/// @param profile the profile.
/// @param home the user folder, for `~`.
/// @param public_dir the public key folder, or None when unknown.
/// @return the file, or None for a password profile or a key profile without a key.
pub fn identity_file_for(
    profile: &Profile,
    home: Option<&Path>,
    public_dir: Option<&Path>,
) -> Option<PathBuf> {
    if profile.login != Login::Key || profile.key_file.trim().is_empty() {
        return None;
    }
    let private = crate::paths::expand_tilde(&profile.key_file, home);
    let public = crate::agent::keys::read_key_text(&private)
        .ok()
        .and_then(|text| crate::agent::keys::inspect(&private, &text).ok())
        .and_then(|info| info.public);
    let written = match (public, public_dir) {
        (Some(public), Some(public_dir)) => {
            let name = private
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            ensure_public_file(public_dir, &public, &name).ok()
        }
        _ => None,
    };
    Some(written.unwrap_or(private))
}

/// Writes a key's public file only when it is missing or holds another text, so a profile
/// change does not rewrite every public file (the agent writes them too, for terminals).
///
/// @param folder the public key folder.
/// @param public the public key.
/// @param key_file_name the private key file's name, as the comment.
/// @return the file's path, or why it could not be written.
fn ensure_public_file(
    folder: &Path,
    public: &russh::keys::ssh_key::PublicKey,
    key_file_name: &str,
) -> Result<PathBuf, String> {
    use russh::keys::ssh_key::HashAlg;

    let fingerprint = public.fingerprint(HashAlg::Sha256).to_string();
    let path = folder.join(crate::agent::public_keys::public_file_name(&fingerprint));
    let line = crate::agent::public_keys::public_line(public, key_file_name)?;
    if std::fs::read(&path).is_ok_and(|old| old == line.as_bytes()) {
        return Ok(path);
    }
    crate::file_write::write_replacing_shared(&path, &line, &|_temporary| Ok(()))
        .map_err(|error| crate::errors::io_text(&error))?;
    Ok(path)
}

/// Writes the file when its text differs from what is there, with the ACL OpenSSH wants. A file
/// that has the text already gets that ACL again, in case it was opened up since.
///
/// @param path the file.
/// @param text the whole text.
/// @return true when it was written, false when it had that text already, or the error.
pub fn write_if_changed(path: &Path, text: &str) -> std::io::Result<bool> {
    if std::fs::read(path).is_ok_and(|old| old == text.as_bytes()) {
        crate::agent::security::restrict_to_user_system_admins(path)?;
        return Ok(false);
    }
    crate::file_write::write_replacing_shared(
        path,
        text,
        &crate::agent::security::restrict_to_user_system_admins,
    )?;
    Ok(true)
}

/// Why the file could not be written, for the error banner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigWriteError {
    /// The file.
    pub path: String,
    /// What went wrong.
    pub reason: String,
}

/// Where the writer writes and what it puts in every block.
#[derive(Debug, Clone)]
pub struct ConfigTarget {
    /// The generated config: `%LOCALAPPDATA%\penssh\ssh_config`.
    pub file: PathBuf,
    /// The public key folder: `%LOCALAPPDATA%\penssh\public`.
    pub public_dir: Option<PathBuf>,
    pub settings: ConfigSettings,
    /// The ssh of Windows, whose version is checked once at start (`ssh -V`).
    pub system_ssh: Option<PathBuf>,
}

/// What the writer thread shares with the UI.
#[derive(Debug, Default)]
struct WriterState {
    /// The last write's error, while it lasts.
    error: Option<ConfigWriteError>,
    /// The reasons already shown, so each shows once.
    shown: Vec<String>,
    /// The version of the ssh of Windows, once checked.
    ssh_version: Option<SshVersion>,
    /// How many profile lists were handled (written or found unchanged), for tests.
    handled: u64,
}

/// Locks the writer state, also after a panic elsewhere.
///
/// @param state the state.
/// @return the guard.
fn lock(state: &Mutex<WriterState>) -> std::sync::MutexGuard<'_, WriterState> {
    match state.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

/// The thread that writes the generated config.
pub struct ConfigWriter {
    sender: Sender<Vec<Profile>>,
    state: Arc<Mutex<WriterState>>,
}

impl ConfigWriter {
    /// Starts the thread. It checks `ssh -V` first, then waits for profile lists.
    ///
    /// @param target where to write and what to put in every block.
    /// @param notify called after a write failed, so the UI shows the banner.
    /// @return the writer, or None when the thread could not start.
    pub fn start(target: ConfigTarget, notify: Notify) -> Option<ConfigWriter> {
        let (sender, receiver) = mpsc::channel();
        let state = Arc::new(Mutex::new(WriterState::default()));
        let shared = state.clone();
        std::thread::Builder::new()
            .name(format!("{}-ssh-config", crate::APP_NAME))
            .spawn(move || run(&target, &receiver, &shared, &notify))
            .ok()?;
        Some(ConfigWriter { sender, state })
    }

    /// Asks for the file to be written for these profiles.
    ///
    /// @param profiles the profiles in their saved order.
    pub fn write(&self, profiles: Vec<Profile>) {
        // The thread only ends when this writer is dropped.
        let _ = self.sender.send(profiles);
    }

    /// The last write's error, the first time its reason is seen.
    ///
    /// @return the error to show, or None.
    pub fn take_new_error(&self) -> Option<ConfigWriteError> {
        let mut state = lock(&self.state);
        let error = state.error.clone()?;
        if state.shown.contains(&error.reason) {
            return None;
        }
        state.shown.push(error.reason.clone());
        Some(error)
    }

    /// The version of the ssh of Windows.
    ///
    /// @return the version, or None until checked or when it could not be read.
    pub fn ssh_version(&self) -> Option<SshVersion> {
        lock(&self.state).ssh_version
    }

    /// The version of the ssh of Windows, as a source the control pipe can ask from any thread.
    ///
    /// @return the source.
    pub fn version_source(&self) -> super::control::SshVersionSource {
        let state = self.state.clone();
        Arc::new(move || lock(&state).ssh_version)
    }

    /// How many profile lists the thread has handled.
    ///
    /// @return the count.
    pub fn handled(&self) -> u64 {
        lock(&self.state).handled
    }
}

/// The writer thread: writes the newest profile list each time lists arrive.
///
/// @param target where to write.
/// @param receiver the profile lists.
/// @param state what is shared with the UI.
/// @param notify wakes the UI after a failed write.
fn run(
    target: &ConfigTarget,
    receiver: &Receiver<Vec<Profile>>,
    state: &Mutex<WriterState>,
    notify: &Notify,
) {
    let version = target
        .system_ssh
        .as_deref()
        .and_then(system_ssh::version_of);
    lock(state).ssh_version = version;
    // OpenSSH added KnownHostsCommand in 8.5: an older (or missing) ssh would refuse the whole
    // file for an option it does not know.
    let mut settings = target.settings.clone();
    if !version.is_some_and(SshVersion::has_known_hosts_command) {
        settings.known_hosts_command = None;
    }
    while let Ok(mut profiles) = receiver.recv() {
        // Only the newest list matters.
        let mut skipped: u64 = 0;
        while let Ok(newer) = receiver.try_recv() {
            profiles = newer;
            skipped += 1;
        }
        let home = target.settings.home.as_deref();
        let entries: Vec<ConfigProfile> = profiles
            .into_iter()
            .map(|profile| {
                let identity_file = identity_file_for(&profile, home, target.public_dir.as_deref());
                ConfigProfile {
                    profile,
                    identity_file,
                }
            })
            .collect();
        let text = config_text(&entries, &settings);
        let result = write_if_changed(&target.file, &text);
        let failed = result.is_err();
        {
            let mut shared = lock(state);
            shared.error = result.err().map(|error| ConfigWriteError {
                path: target.file.display().to_string(),
                reason: crate::errors::io_text(&error),
            });
            shared.handled += 1 + skipped;
        }
        if failed {
            notify();
        }
    }
}

#[cfg(test)]
mod tests;
