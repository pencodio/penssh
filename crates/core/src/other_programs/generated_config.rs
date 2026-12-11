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
mod tests {
    use super::{
        ConfigProfile, ConfigSettings, ConfigTarget, ConfigWriter, HEADER, config_text,
        identity_file_for, quoted_path, write_if_changed,
    };
    use crate::profiles::{Login, Profile};
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    const HOME: &str = r"C:\Users\dev";

    fn profile(name: &str, host: &str, login: Login) -> Profile {
        Profile {
            id: format!("id-{name}"),
            name: name.to_owned(),
            host: host.to_owned(),
            port: 22,
            user: String::new(),
            login,
            key_file: String::new(),
            proxy_jump: String::new(),
            terminal: None,
            remote_folder: String::new(),
        }
    }

    fn settings(known_hosts_command: Option<&str>) -> ConfigSettings {
        ConfigSettings {
            agent_pipe: r"\\.\pipe\penssh-agent-dev".to_owned(),
            known_hosts: PathBuf::from(r"C:\Users\dev\.ssh\known_hosts"),
            home: Some(PathBuf::from(HOME)),
            known_hosts_command: known_hosts_command.map(PathBuf::from),
        }
    }

    /// A temporary folder, deleted at the end of the test.
    struct Folder(PathBuf);

    impl Folder {
        fn new() -> Folder {
            let path = std::env::temp_dir().join(format!(
                "penssh-test-config-{}",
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

    #[test]
    fn the_text_of_the_spec_example() {
        let mut web = profile("web-01", "web-01.example.com", Login::Key);
        web.user = "deploy".to_owned();
        let mut shop = profile("Shop staging", "staging.shop.example.com", Login::Key);
        shop.port = 2222;
        shop.proxy_jump = "bastion".to_owned();
        let mut backup = profile("DB (backup)", "10.0.4.17", Login::Password);
        backup.user = "backup".to_owned();
        let no_key = profile("New server", "new.example.com", Login::Key);
        let public = PathBuf::from(r"C:\Users\dev\AppData\Local\penssh\public\q3Vt-R0hN6l1y.pub");
        let entries = [
            ConfigProfile {
                profile: web,
                identity_file: Some(public.clone()),
            },
            ConfigProfile {
                profile: shop,
                identity_file: Some(public),
            },
            ConfigProfile {
                profile: backup,
                identity_file: None,
            },
            ConfigProfile {
                profile: no_key,
                identity_file: None,
            },
        ];
        let expected = format!(
            "{HEADER}
Host web-01
  HostName web-01.example.com
  User deploy
  IdentityFile \"~/AppData/Local/penssh/public/q3Vt-R0hN6l1y.pub\"
  IdentitiesOnly yes
  IdentityAgent \"\\\\\\\\.\\\\pipe\\\\penssh-agent-dev\"
  PreferredAuthentications publickey
  UserKnownHostsFile \"~/.ssh/known_hosts\"

Host shop-staging
  HostName staging.shop.example.com
  Port 2222
  IdentityFile \"~/AppData/Local/penssh/public/q3Vt-R0hN6l1y.pub\"
  IdentitiesOnly yes
  IdentityAgent \"\\\\\\\\.\\\\pipe\\\\penssh-agent-dev\"
  PreferredAuthentications publickey
  UserKnownHostsFile \"~/.ssh/known_hosts\"
  ProxyJump bastion

Host db-backup
  HostName 10.0.4.17
  User backup
  PreferredAuthentications password,keyboard-interactive
  UserKnownHostsFile \"~/.ssh/known_hosts\"

# New server has no key yet.
"
        );
        assert_eq!(config_text(&entries, &settings(None)), expected);
        // The IdentityAgent value is the pipe with each backslash doubled.
        assert!(expected.contains(r#"IdentityAgent "\\\\.\\pipe\\penssh-agent-dev""#));
        assert!(!expected.contains("KnownHostsCommand"));
    }

    #[test]
    fn known_hosts_command_names_the_full_path() {
        let mut web = profile("web-01", "web-01.example.com", Login::Key);
        web.key_file = "~/.ssh/a".to_owned();
        let backup = profile("backup", "10.0.4.17", Login::Password);
        let entries = [
            ConfigProfile {
                profile: web,
                identity_file: Some(PathBuf::from(r"C:\Users\dev\.ssh\a")),
            },
            ConfigProfile {
                profile: backup,
                identity_file: None,
            },
        ];
        let text = config_text(
            &entries,
            &settings(Some(r"C:\Users\dev\Apps\PenSSH\cli\penssh.exe")),
        );
        let line = "  KnownHostsCommand \"C:/Users/dev/Apps/PenSSH/cli/penssh.exe\" host-key %I %H %p %t %K\n";
        // Every block has it, never in the ~ form.
        assert_eq!(text.matches(line).count(), 2, "{text}");
    }

    #[test]
    fn paths_keep_spaces_and_double_percent() {
        let home = Some(Path::new(HOME));
        assert_eq!(
            quoted_path(Path::new(r"C:\Users\dev\My Keys\100%\a.pub"), home),
            "\"~/My Keys/100%%/a.pub\""
        );
        assert_eq!(
            quoted_path(Path::new(r"D:\keys\a b.ppk"), home),
            "\"D:/keys/a b.ppk\""
        );
        let mut web = profile("web", "h", Login::Key);
        web.key_file = r"D:\keys\a b.ppk".to_owned();
        let text = config_text(
            &[ConfigProfile {
                profile: web,
                identity_file: Some(PathBuf::from(r"D:\keys\50% off\a b.ppk")),
            }],
            &settings(Some(r"D:\Apps\Pen SSH%\cli\penssh.exe")),
        );
        assert!(
            text.contains("  IdentityFile \"D:/keys/50%% off/a b.ppk\"\n"),
            "{text}"
        );
        assert!(
            text.contains("  KnownHostsCommand \"D:/Apps/Pen SSH%%/cli/penssh.exe\" host-key"),
            "{text}"
        );
    }

    #[test]
    fn values_ssh_would_misread_leave_only_a_comment() {
        // profiles.toml edited by hand never went through the profile dialog's checks.
        let entry = |change: &dyn Fn(&mut Profile)| {
            let mut profile = profile("web", "web.example.com", Login::Password);
            change(&mut profile);
            ConfigProfile {
                profile,
                identity_file: None,
            }
        };
        let unsafe_entries = [
            entry(&|profile| profile.user = "John Doe".to_owned()),
            entry(&|profile| profile.host = "h\n  ProxyCommand calc.exe".to_owned()),
            entry(&|profile| profile.host = String::new()),
            entry(&|profile| profile.host = "-oProxyCommand=x".to_owned()),
            entry(&|profile| profile.proxy_jump = "a b".to_owned()),
            entry(&|profile| profile.user = "u\"ser".to_owned()),
        ];
        for unsafe_entry in unsafe_entries {
            let text = config_text(std::slice::from_ref(&unsafe_entry), &settings(None));
            assert_eq!(
                text,
                format!("{HEADER}\n# web {}\n", super::UNSAFE_PROFILE),
                "{:?}",
                unsafe_entry.profile
            );
        }
        let mut keyed = profile("key", "h", Login::Key);
        keyed.key_file = "x".to_owned();
        let text = config_text(
            &[ConfigProfile {
                profile: keyed,
                identity_file: Some(PathBuf::from("C:\\keys\\a\"\nProxyCommand x")),
            }],
            &settings(None),
        );
        assert!(!text.contains("ProxyCommand"), "{text}");

        // Safe values that ssh would expand or unescape are written so it reads them back.
        let text = config_text(
            &[entry(&|profile| {
                profile.host = "fe80::1%eth0".to_owned();
                profile.user = r"DOMAIN\backup".to_owned();
            })],
            &settings(None),
        );
        assert!(text.contains("  HostName fe80::1%%eth0\n"), "{text}");
        assert!(text.contains(r"  User DOMAIN\\backup"), "{text}");
    }

    #[test]
    fn a_name_cannot_break_out_of_its_comment() {
        let text = config_text(
            &[ConfigProfile {
                profile: profile("evil\nHost *", "h", Login::Key),
                identity_file: None,
            }],
            &settings(None),
        );
        assert!(
            text.ends_with("\n# evil Host * has no key yet.\n"),
            "{text}"
        );
        assert!(!text.contains("\nHost *"), "{text}");
    }

    #[test]
    fn the_identity_file_is_the_public_file_or_else_the_private_file() {
        let folder = Folder::new();
        let public_dir = folder.0.join("public");
        let plain = folder.0.join("plain_key");
        std::fs::write(&plain, crate::agent::keys::tests::ED25519_PLAIN).unwrap();
        let pem = folder.0.join("pem_key");
        std::fs::write(&pem, crate::agent::keys::tests::RSA_PEM_ENCRYPTED).unwrap();

        let mut keyed = profile("k", "h", Login::Key);
        keyed.key_file = plain.display().to_string();
        let identity = identity_file_for(&keyed, None, Some(&public_dir)).unwrap();
        assert_eq!(identity.parent(), Some(public_dir.as_path()));
        let line = std::fs::read_to_string(&identity).unwrap();
        assert!(line.starts_with("ssh-ed25519 "), "{line}");
        assert!(line.trim_end().ends_with(" plain_key"), "{line}");

        // An encrypted PEM key without a .pub: its public part is unknown.
        keyed.key_file = pem.display().to_string();
        assert_eq!(
            identity_file_for(&keyed, None, Some(&public_dir)),
            Some(pem)
        );
        // A missing file: the private path, so ssh names it in its error.
        let missing = folder.0.join("gone");
        keyed.key_file = missing.display().to_string();
        assert_eq!(
            identity_file_for(&keyed, None, Some(&public_dir)),
            Some(missing)
        );
        // No public folder: the private file.
        keyed.key_file = plain.display().to_string();
        assert_eq!(identity_file_for(&keyed, None, None), Some(plain));
        keyed.key_file = "  ".to_owned();
        assert_eq!(identity_file_for(&keyed, None, Some(&public_dir)), None);
        let password = profile("p", "h", Login::Password);
        assert_eq!(identity_file_for(&password, None, Some(&public_dir)), None);
    }

    #[test]
    fn the_file_is_written_only_when_its_text_changes_and_only_for_this_account() {
        let folder = Folder::new();
        // Everyone may write in the folder, so a file made there would inherit that.
        crate::agent::security::open_folder_to_everyone(&folder.0).unwrap();
        let loose = folder.0.join("loose");
        std::fs::write(&loose, "x").unwrap();
        assert!(crate::agent::security::file_readable_by_others(&loose).unwrap());

        let path = folder.0.join("penssh").join("ssh_config");
        assert!(write_if_changed(&path, "one\n").unwrap());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "one\n");
        assert!(!crate::agent::security::file_readable_by_others(&path).unwrap());
        assert!(!write_if_changed(&path, "one\n").unwrap());
        assert!(write_if_changed(&path, "two\n").unwrap());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "two\n");
        assert!(!crate::agent::security::file_readable_by_others(&path).unwrap());
        // No temporary file is left next to it.
        let names: Vec<String> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["ssh_config"]);

        // A file with the right text but opened up to everyone gets its ACL back.
        crate::agent::security::open_file_to_everyone(&path).unwrap();
        assert!(crate::agent::security::file_readable_by_others(&path).unwrap());
        assert!(!write_if_changed(&path, "two\n").unwrap());
        assert!(!crate::agent::security::file_readable_by_others(&path).unwrap());
    }

    #[test]
    fn a_config_that_ssh_holds_open_is_replaced_once_it_lets_go() {
        use std::os::windows::fs::OpenOptionsExt;

        // FILE_SHARE_READ only, as a reader that does not let the file be replaced.
        const FILE_SHARE_READ: u32 = 1;
        let folder = Folder::new();
        let path = folder.0.join("ssh_config");
        assert!(write_if_changed(&path, "one\n").unwrap());
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&path)
            .unwrap();
        let reader = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(150));
            drop(held);
        });
        assert!(write_if_changed(&path, "two\n").unwrap());
        reader.join().unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "two\n");
    }

    /// Waits until the writer handled a number of lists.
    fn wait_handled(writer: &ConfigWriter, count: u64) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while writer.handled() < count {
            assert!(Instant::now() < deadline, "the writer did not write");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn known_hosts_command_is_written_only_for_an_ssh_that_knows_it() {
        let command = r"C:\Apps\PenSSH\cli\penssh.exe";
        for system_ssh in [None, crate::other_programs::system_ssh::find()] {
            let folder = Folder::new();
            let file = folder.0.join("ssh_config");
            let knows = system_ssh
                .as_deref()
                .and_then(crate::other_programs::system_ssh::version_of)
                .is_some_and(|version| version.has_known_hosts_command());
            let target = ConfigTarget {
                file: file.clone(),
                public_dir: None,
                settings: settings(Some(command)),
                system_ssh,
            };
            let writer = ConfigWriter::start(target, Arc::new(|| {})).unwrap();
            writer.write(vec![profile(
                "web-01",
                "web-01.example.com",
                Login::Password,
            )]);
            wait_handled(&writer, 1);
            let text = std::fs::read_to_string(&file).unwrap();
            assert_eq!(
                text.contains(
                    "KnownHostsCommand \"C:/Apps/PenSSH/cli/penssh.exe\" host-key %I %H %p %t %K"
                ),
                knows,
                "{text}"
            );
        }
    }
    #[test]
    fn the_writer_thread_writes_each_change_and_reports_a_failure_once() {
        let folder = Folder::new();
        let file = folder.0.join("ssh_config");
        let target = ConfigTarget {
            file: file.clone(),
            public_dir: Some(folder.0.join("public")),
            settings: settings(None),
            system_ssh: None,
        };
        let writer = ConfigWriter::start(target, Arc::new(|| {})).unwrap();
        writer.write(vec![profile(
            "web-01",
            "web-01.example.com",
            Login::Password,
        )]);
        wait_handled(&writer, 1);
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("Host web-01\n"), "{text}");
        writer.write(vec![profile(
            "Renamed",
            "web-01.example.com",
            Login::Password,
        )]);
        wait_handled(&writer, 2);
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("Host renamed\n"), "{text}");
        assert!(!text.contains("Host web-01\n"), "{text}");
        assert_eq!(writer.take_new_error(), None);

        // A folder where the file should be: the write fails, and says so once.
        let blocked_folder = Folder::new();
        let blocked = blocked_folder.0.join("ssh_config");
        std::fs::create_dir_all(blocked.join("inside")).unwrap();
        let target = ConfigTarget {
            file: blocked.clone(),
            public_dir: None,
            settings: settings(None),
            system_ssh: None,
        };
        let writer = ConfigWriter::start(target, Arc::new(|| {})).unwrap();
        writer.write(Vec::new());
        wait_handled(&writer, 1);
        let error = writer.take_new_error().unwrap();
        assert_eq!(error.path, blocked.display().to_string());
        assert!(!error.reason.is_empty());
        assert_eq!(writer.take_new_error(), None);
        writer.write(Vec::new());
        wait_handled(&writer, 2);
        assert_eq!(writer.take_new_error(), None);
    }
}
