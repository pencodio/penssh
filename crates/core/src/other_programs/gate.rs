//! The gate of access control (docs/spec.md, Milestone 11, "Access control", "Keys on the pipe for
//! other programs", "Host keys of other programs"): what the agent pipe for other programs and
//! the control pipe ask before a profile is used or a host key trusted. It finds who asks and
//! for which profile, checks grants, unlocks keys without a dialog when it can, puts cards on the
//! Access requests dialog and waits for the user's answer.
//!
//! The rules live in [`AccessState`] (plain state, tested with the time passed in); this file
//! is the async side, run on the engine thread. The UI reads [`Gate::view`] and sends
//! [`AccessCommand`]s through [`Gate::command`].

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

use russh::keys::ssh_key::{HashAlg, PublicKey};
use tokio::sync::oneshot;

use super::access::{
    AccessCommand, AccessResult, AccessState, AccessTimes, AccessView, CardKind, CardRequest,
    GrantCheck, HostKeyDecision, KeyRef, LogLine, MAX_WAITING, PasswordAsk, ProfileRef, SshOutcome,
    outcome_of, profile_names,
};
use super::alias;
use super::control::{FrontRequests, HostNeed, PasswordRefusal};
use super::process::{Requester, SystemProcesses};
use super::signer::{Signer, SignerCache};
use super::toast::ToastSink;
use crate::agent::{AgentKeys, AgentView, Notify, ProgramUnlock};
use crate::profiles::{Login, Profile};
use crate::secrets::{Secret, SecretStore};
use crate::ssh::host_keys::{self, HostKeyStatus};

/// How often the timer looks at grants, cards and keys unlocked elsewhere.
const TICK: Duration = Duration::from_millis(250);

/// How often a waiting control request looks again.
const POLL: Duration = Duration::from_millis(50);

/// The askpass helper of `penssh ssh`, the only program that gets passwords.
const ASKPASS_EXE: &str = "penssh-askpass.exe";

/// What the gate needs to know about processes; tests use a fake table.
pub trait Processes: Send + Sync {
    /// Walks from a pipe client up to the program.
    ///
    /// @param client the pipe client's process id.
    /// @param own this PenSSH's process id.
    /// @return who asks.
    fn requester(&self, client: u32, own: u32) -> Requester;

    /// The parent of a process.
    ///
    /// @param pid the process id.
    /// @return its parent's id, or None when it does not run.
    fn parent_of(&self, pid: u32) -> Option<u32>;

    /// Tells whether a process still runs.
    ///
    /// @param pid the process id.
    /// @return true while it runs.
    fn is_running(&self, pid: u32) -> bool;

    /// The full image path of a running process.
    ///
    /// @param pid the process id.
    /// @return the path, or None when it cannot be read.
    fn image_path(&self, pid: u32) -> Option<String>;

    /// When a running process started; with its id it names one process exactly.
    ///
    /// @param pid the process id.
    /// @return the start time, or None when it cannot be read.
    fn started(&self, pid: u32) -> Option<u64>;
}

/// The processes of Windows.
pub struct WindowsProcesses;

impl Processes for WindowsProcesses {
    fn requester(&self, client: u32, own: u32) -> Requester {
        match SystemProcesses::snapshot() {
            Ok(snapshot) => super::process::walk(&snapshot, client, Some(own)),
            Err(_) => super::process::walk(&super::process::NoProcesses, client, Some(own)),
        }
    }

    fn parent_of(&self, pid: u32) -> Option<u32> {
        use super::process::ProcessSource;

        SystemProcesses::snapshot()
            .ok()?
            .entry(pid)
            .map(|entry| entry.parent)
    }

    fn is_running(&self, pid: u32) -> bool {
        super::process::is_running(pid)
    }

    fn image_path(&self, pid: u32) -> Option<String> {
        super::process::image_path_of(pid)
    }

    fn started(&self, pid: u32) -> Option<u64> {
        super::process::started_of(pid)
    }
}

/// How a program's signer is checked; tests pass their own.
pub type SignerCheck = Arc<dyn Fn(&Path) -> Signer + Send + Sync>;

/// What the gate is built from.
pub struct GateSetup {
    /// The profiles as PenSSH has them.
    pub profiles: Arc<Mutex<Vec<Profile>>>,
    /// The agent's snapshot: which key files are unlocked.
    pub agent: AgentView,
    /// The unlocked keys, and unlocking for other programs.
    pub keys: AgentKeys,
    /// The user folder, for `~` in key paths.
    pub home: Option<PathBuf>,
    /// `~/.ssh/known_hosts`.
    pub known_hosts: Option<PathBuf>,
    /// This PenSSH's process id: a chain that reaches it is PenSSH's own and never asks.
    pub own_pid: u32,
    /// The waits.
    pub times: AccessTimes,
    /// The processes.
    pub processes: Arc<dyn Processes>,
    /// How signers are checked.
    pub signer: SignerCheck,
    /// Where toasts go.
    pub toasts: Arc<dyn ToastSink>,
    /// Asks the main window to come to the front.
    pub front: FrontRequests,
    /// Wakes the UI after a change.
    pub notify: Notify,
    /// Where saved passwords and passphrases are: Credential Manager, or memory in tests.
    pub secrets: Arc<dyn SecretStore>,
    /// The programs that are PenSSH's own by their full paths, for `penssh ssh` and passwords.
    pub trusted: TrustedPrograms,
}

/// PenSSH's programs by their full paths: what a process must be, not only be named, before
/// PenSSH believes it is the `penssh` command, its askpass helper or the ssh of Windows. A copy
/// of another program under the same name elsewhere is none of them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrustedPrograms {
    /// The `penssh` command next to the app (`cli\penssh.exe`, or `penssh-cli.exe` in a build
    /// from source).
    pub command: Option<PathBuf>,
    /// `penssh-askpass.exe` next to that command.
    pub askpass: Option<PathBuf>,
    /// The ssh of Windows, `<System32>\OpenSSH\ssh.exe`.
    pub ssh: Option<PathBuf>,
}

impl TrustedPrograms {
    /// The programs from the `penssh` command's path and the ssh of Windows.
    ///
    /// @param command the `penssh` command, or None.
    /// @param ssh the ssh of Windows, or None.
    /// @return them; the helper is next to the command.
    pub fn new(command: Option<PathBuf>, ssh: Option<PathBuf>) -> TrustedPrograms {
        let askpass = command
            .as_deref()
            .and_then(Path::parent)
            .map(|folder| folder.join(ASKPASS_EXE));
        TrustedPrograms {
            command,
            askpass,
            ssh,
        }
    }
}

/// Tells whether a process's image path is a trusted program's file. Both are made canonical
/// when they exist (long names, no `\\?\` difference), then compared ignoring case.
///
/// @param image the process's image path, as Windows tells it.
/// @param trusted the program's path, or None when PenSSH does not know it.
/// @return true for the same file.
pub fn is_same_program(image: Option<&str>, trusted: Option<&Path>) -> bool {
    let (Some(image), Some(trusted)) = (image, trusted) else {
        return false;
    };
    comparable_path(Path::new(image)) == comparable_path(trusted)
}

/// A path in the form [`is_same_program`] compares: canonical when the file exists, without the
/// `\\?\` prefix, with backslashes, in lower case.
///
/// @param path the path.
/// @return the text to compare.
fn comparable_path(path: &Path) -> String {
    let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let text = canonical.to_string_lossy().replace('/', "\\");
    let plain = text
        .strip_prefix(r"\\?\UNC\")
        .map(|rest| format!(r"\\{rest}"))
        .or_else(|| text.strip_prefix(r"\\?\").map(str::to_owned))
        .unwrap_or(text);
    plain.to_lowercase()
}

/// A key that a profile uses, with its public part.
#[derive(Debug, Clone)]
struct CatalogKey {
    blob: Vec<u8>,
    key: KeyRef,
}

/// The keys of the profiles, each once, and which profile uses which.
#[derive(Debug, Clone, Default)]
struct Catalog {
    keys: Vec<CatalogKey>,
    /// (profile id, fingerprint) for every key profile whose key is known.
    uses: Vec<(String, String)>,
}

impl Catalog {
    /// The key with a public blob.
    ///
    /// @param blob the blob ssh sent.
    /// @return the key, if a profile uses it.
    fn by_blob(&self, blob: &[u8]) -> Option<&CatalogKey> {
        self.keys.iter().find(|key| key.blob == blob)
    }

    /// The fingerprint of a profile's key.
    ///
    /// @param profile_id the profile.
    /// @return the fingerprint, if known.
    fn fingerprint_of(&self, profile_id: &str) -> Option<&str> {
        self.uses
            .iter()
            .find(|(id, _)| id == profile_id)
            .map(|(_, fingerprint)| fingerprint.as_str())
    }

    /// The key with a fingerprint.
    ///
    /// @param fingerprint `SHA256:…`.
    /// @return the key.
    fn by_fingerprint(&self, fingerprint: &str) -> Option<&CatalogKey> {
        self.keys
            .iter()
            .find(|key| key.key.fingerprint == fingerprint)
    }
}

/// How a `penssh request` (or a connection) ended, as the control pipe tells it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessReport {
    pub result: AccessResult,
    /// The program's exe name.
    pub program: String,
    /// The profile's name.
    pub profile: String,
    /// The key's name, when the profile has one.
    pub key: Option<String>,
}

/// What a `penssh request` gets first: the end, or a ticket while a prompt is open.
#[derive(Debug)]
pub enum AccessStart {
    /// Ended without a prompt (or the prompt was answered at once).
    Done(AccessReport),
    /// A prompt is open; ask again with the ticket.
    Waiting { ticket: u64, report: AccessReport },
}

/// What a request asks access control for (see [`Gate::access`]).
struct AccessAsk<'a> {
    /// Who asks.
    requester: &'a Requester,
    /// The profiles it is for; each must be covered.
    profiles: Vec<ProfileRef>,
    /// The key, or None for the profile's password.
    key: Option<KeyRef>,
    /// The remote command `penssh ssh` told.
    command: Option<String>,
    /// `penssh request`: an Allow once covers the next connection, and checking leaves it.
    from_request: bool,
    /// Told when a prompt opens (`penssh request`).
    opened: Option<oneshot::Sender<()>>,
    /// For a password: one is kept for this program or saved, so none has to be typed.
    password_ready: bool,
    /// For a password: the server refused the one this ssh got; the password prompt opens again.
    password_rejected: bool,
}

/// What `penssh-askpass` gets.
#[derive(Debug)]
pub enum PasswordReply {
    /// The password for ssh.
    Password(Secret),
    /// No password, and why.
    Refused {
        reason: PasswordRefusal,
        /// The profile's name (its id when it is not known).
        profile: String,
    },
}

/// What a program needs before it can use a profile (`penssh status <host>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostStatus {
    /// The program's exe name.
    pub program: String,
    /// What the user must do first; empty when it can connect now.
    pub needs: Vec<HostNeed>,
    /// The key's name, for a key profile.
    pub key: Option<String>,
}

/// Why `penssh-askpass` gets no password, for how a request ended.
///
/// @param result how it ended (not Allowed).
/// @return the reason.
fn refusal_of(result: AccessResult) -> PasswordRefusal {
    match result {
        AccessResult::Denied => PasswordRefusal::Denied,
        AccessResult::NoAnswer => PasswordRefusal::NoAnswer,
        AccessResult::Busy => PasswordRefusal::Busy,
        AccessResult::Allowed | AccessResult::Locked | AccessResult::NoPassword => {
            PasswordRefusal::NoPassword
        }
    }
}

/// What `penssh ssh` learns about its `ssh.exe` while it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SshWatch {
    /// A prompt opened for one of its requests: print "Waiting for approval in PenSSH...".
    Waiting,
    /// The `ssh.exe` ended without a prompt.
    Ended,
    /// The `ssh.exe` is not a child of the caller: nothing is noted.
    NotYours,
}

/// The gate, shared by the agent pipe, the control pipe and the UI.
#[derive(Clone)]
pub struct Gate {
    inner: Arc<Inner>,
}

struct Inner {
    setup: GateSetup,
    state: Mutex<AccessState>,
    signers: SignerCache,
    runtime: tokio::runtime::Handle,
}

/// What the host key check of `penssh ssh` found (see [`Gate::check_profile_host_key`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProfileHostKey {
    /// In `~/.ssh/known_hosts`.
    Known,
    /// The user's answer in the host key dialog.
    Decided(HostKeyDecision),
    /// Not checked: the profile is gone, has a ProxyJump, its host could not be reached or is
    /// not a plain host name or address.
    NotChecked,
    /// Not asked: too many requests are waiting.
    Busy,
}

/// A known_hosts line for a host key: `host key` for port 22, `[host]:port key` otherwise.
///
/// @param host the host.
/// @param port the port.
/// @param key the key.
/// @return the line, without its line end.
pub fn known_hosts_line(host: &str, port: u16, key: &PublicKey) -> String {
    let name = if port == 22 {
        host.to_owned()
    } else {
        format!("[{host}]:{port}")
    };
    let openssh = key.to_openssh().unwrap_or_default();
    // The comment is not part of the line ssh compares.
    let mut words = openssh.split_whitespace();
    let algorithm = words.next().unwrap_or_default();
    let data = words.next().unwrap_or_default();
    format!("{name} {algorithm} {data}")
}

/// The host name of `penssh host-key` as `known_hosts` keeps it. ssh passes `%H` as
/// `[host]:port` for ports other than 22, so the brackets and port are taken off (the port
/// comes on its own). Names that could match other hosts or break the file (patterns such as
/// `*`, lists with `,`, markers such as `@`, spaces and line ends) are refused.
///
/// @param ssh_host the host as ssh passed it.
/// @param port the port as ssh passed it.
/// @return the plain host, or None when it is not a host name or address.
pub fn known_hosts_host(ssh_host: &str, port: u16) -> Option<String> {
    let host = match ssh_host.strip_prefix('[') {
        Some(rest) => {
            let (inside, after) = rest.rsplit_once("]:")?;
            if after.parse::<u16>().ok()? != port {
                return None;
            }
            inside
        }
        None => ssh_host,
    };
    let plain = !host.is_empty()
        && !host.starts_with('-')
        && host.chars().all(|letter| {
            letter.is_alphanumeric() || matches!(letter, '.' | '-' | '_' | ':' | '%')
        });
    plain.then(|| host.to_owned())
}

/// A profile as a card shows it.
///
/// @param profile the profile.
/// @return the reference.
fn profile_ref(profile: &Profile) -> ProfileRef {
    ProfileRef {
        id: profile.id.clone(),
        name: profile.name.clone(),
        user: profile.user.clone(),
        address: profile.address(),
    }
}

impl Gate {
    /// Makes the gate and starts its timer on the engine thread.
    ///
    /// @param setup what it is built from.
    /// @param runtime the engine's runtime.
    /// @return the gate.
    pub fn start(setup: GateSetup, runtime: tokio::runtime::Handle) -> Gate {
        let times = setup.times;
        let gate = Gate {
            inner: Arc::new(Inner {
                setup,
                state: Mutex::new(AccessState::new(times)),
                signers: SignerCache::default(),
                runtime: runtime.clone(),
            }),
        };
        let weak = Arc::downgrade(&gate.inner);
        runtime.spawn(tick_loop(weak));
        gate
    }

    /// The state, locked.
    ///
    /// @return the guard.
    fn state(&self) -> MutexGuard<'_, AccessState> {
        match self.inner.state.lock() {
            Ok(state) => state,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    /// Tells the toast and the UI about a change.
    fn changed(&self) {
        let toast = self.state().toast_change();
        if let Some(action) = toast {
            self.inner.setup.toasts.act(action);
        }
        (self.inner.setup.notify)();
    }

    /// What the UI shows.
    ///
    /// @return the view.
    pub fn view(&self) -> AccessView {
        self.state().view()
    }

    /// The Program access log, newest first.
    ///
    /// @return the lines.
    pub fn log_lines(&self) -> Vec<LogLine> {
        self.state().log_lines()
    }

    /// Logs once per run why Windows shows no toast.
    ///
    /// @param reason the reason.
    pub fn toast_problem(&self, reason: &str) {
        self.state().log_toast_problem(reason);
        (self.inner.setup.notify)();
    }

    /// The profiles now.
    ///
    /// @return a copy.
    fn profiles(&self) -> Vec<Profile> {
        match self.inner.setup.profiles.lock() {
            Ok(profiles) => profiles.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        }
    }

    /// Reads the keys of every key profile. Reads key files: run it off the async tasks.
    ///
    /// @return the catalog.
    fn catalog(&self) -> Catalog {
        let setup = &self.inner.setup;
        let snapshot = setup.agent.snapshot();
        let unlocked = setup.keys.unlocked();
        let mut catalog = Catalog::default();
        for profile in self.profiles() {
            if profile.login != Login::Key || profile.key_file.trim().is_empty() {
                continue;
            }
            let file = crate::paths::expand_tilde(profile.key_file.trim(), setup.home.as_deref());
            let read = crate::agent::keys::read_key_text(&file)
                .and_then(|text| crate::agent::keys::inspect(&file, &text));
            let (public, type_label) = match read {
                Ok(info) => (info.public.clone(), info.type_label()),
                Err(_) => (None, None),
            };
            // An encrypted PEM key without a `.pub` shows its public part once unlocked.
            let public = public.or_else(|| {
                let fingerprint = snapshot
                    .keys
                    .iter()
                    .find(|key| key.file == file)
                    .and_then(|key| key.sha256.clone())?;
                unlocked
                    .iter()
                    .map(|served| served.key.public_key().clone())
                    .find(|public| public.fingerprint(HashAlg::Sha256).to_string() == fingerprint)
            });
            let Some(public) = public else {
                continue;
            };
            let Ok(blob) = public.to_bytes() else {
                continue;
            };
            let fingerprint = public.fingerprint(HashAlg::Sha256).to_string();
            catalog.uses.push((profile.id, fingerprint.clone()));
            if catalog.by_fingerprint(&fingerprint).is_none() {
                let name = file.file_name().map_or_else(
                    || file.display().to_string(),
                    |name| name.to_string_lossy().into_owned(),
                );
                catalog.keys.push(CatalogKey {
                    blob,
                    key: KeyRef {
                        name,
                        file,
                        fingerprint,
                        type_label: type_label
                            .or_else(|| Some(crate::agent::keys::algorithm_label(&public))),
                    },
                });
            }
        }
        catalog
    }

    /// [`Gate::catalog`] off the async tasks.
    ///
    /// @return the catalog.
    async fn catalog_async(&self) -> Catalog {
        let gate = self.clone();
        tokio::task::spawn_blocking(move || gate.catalog())
            .await
            .unwrap_or_default()
    }

    /// Who asks, off the async tasks.
    ///
    /// @param client the pipe client's process id.
    /// @return who asks.
    async fn requester(&self, client: u32) -> Requester {
        let processes = self.inner.setup.processes.clone();
        let own = self.inner.setup.own_pid;
        match tokio::task::spawn_blocking(move || processes.requester(client, own)).await {
            Ok(requester) => requester,
            Err(_) => super::process::walk(&super::process::NoProcesses, client, Some(own)),
        }
    }

    /// The key list of the pipe for other programs: every profile's key, locked or not, each
    /// once.
    ///
    /// @return the public blobs and their comments (the key file names).
    pub async fn identities(&self) -> Vec<(Vec<u8>, String)> {
        self.catalog_async()
            .await
            .keys
            .into_iter()
            .map(|key| (key.blob, key.key.name))
            .collect()
    }

    /// Decides whether another program may sign with a key now: asks the user when needed and
    /// waits for the answer (docs/spec.md, "Keys on the pipe for other programs").
    ///
    /// @param client the pipe client's process id.
    /// @param blob the public key blob of the sign request.
    /// @return true when the key may sign (and is unlocked).
    pub async fn allow_signature(&self, client: u32, blob: &[u8]) -> bool {
        let catalog = self.catalog_async().await;
        let Some(key) = catalog.by_blob(blob).cloned() else {
            return false;
        };
        let requester = self.requester(client).await;
        if requester.own {
            // PenSSH's own: never asked; a key without a passphrase or with a saved one opens.
            return self.unlock_quietly(&key.key).await == ProgramUnlock::Unlocked;
        }
        let (profiles, command) = self.profiles_for(&requester, &key, &catalog).await;
        if profiles.is_empty() {
            return false;
        }
        let report = self
            .access(AccessAsk {
                requester: &requester,
                profiles,
                key: Some(key.key),
                command,
                from_request: false,
                opened: None,
                password_ready: false,
                password_rejected: false,
            })
            .await;
        report.result == AccessResult::Allowed
    }

    /// The profiles a sign request is for (docs/spec.md, "Which profile").
    ///
    /// @param requester who asks.
    /// @param key the key.
    /// @param catalog the keys of the profiles.
    /// @return the profiles, and the remote command `penssh ssh` told.
    async fn profiles_for(
        &self,
        requester: &Requester,
        key: &CatalogKey,
        catalog: &Catalog,
    ) -> (Vec<ProfileRef>, Option<String>) {
        let profiles = self.profiles();
        let uses_key = |profile: &Profile| {
            catalog.fingerprint_of(&profile.id) == Some(key.key.fingerprint.as_str())
        };
        // 1. The profile `penssh ssh` named for this ssh.
        if let Some(ssh_pid) = requester.ssh_pid {
            let processes = self.inner.setup.processes.clone();
            let started = tokio::task::spawn_blocking(move || processes.started(ssh_pid))
                .await
                .ok()
                .flatten();
            let deadline = Instant::now() + self.inner.setup.times.profile_wait;
            loop {
                let note = self.state().ssh_note_of(ssh_pid, started);
                if let Some(note) = note {
                    let named = profiles
                        .iter()
                        .find(|profile| profile.id == note.profile_id && uses_key(profile));
                    if let Some(profile) = named {
                        return (vec![profile_ref(profile)], note.command);
                    }
                    break;
                }
                if !requester.started_by_penssh || Instant::now() >= deadline {
                    break;
                }
                tokio::time::sleep(POLL).await;
            }
        }
        // 2. The host of the ssh command line.
        let host = requester
            .ssh_command_line
            .as_deref()
            .and_then(super::process::ssh_host_of);
        if let Some(index) = host.and_then(|host| alias::find_profile(&profiles, &host))
            && let Some(profile) = profiles.get(index)
            && uses_key(profile)
        {
            return (vec![profile_ref(profile)], None);
        }
        // 3. Every profile with this key.
        let all = profiles
            .iter()
            .filter(|profile| uses_key(profile))
            .map(profile_ref)
            .collect();
        (all, None)
    }

    /// Unlocks a key without asking: one without a passphrase, or one whose saved passphrase
    /// works. An unlocked key answers at once.
    ///
    /// @param key the key.
    /// @return how it went.
    async fn unlock_quietly(&self, key: &KeyRef) -> ProgramUnlock {
        if self.inner.setup.keys.has_fingerprint(&key.fingerprint) {
            return ProgramUnlock::Unlocked;
        }
        self.inner
            .setup
            .keys
            .unlock_for_program(key.file.clone(), None, false)
            .await
    }

    /// The heart of access control: grants, denials, quiet unlocks, the card and the wait.
    ///
    /// @param ask who asks, for which profiles, and for a key or the password.
    /// @return how it ended.
    async fn access(&self, ask: AccessAsk<'_>) -> AccessReport {
        let AccessAsk {
            requester,
            profiles,
            key,
            command,
            from_request,
            opened,
            password_ready,
            password_rejected,
        } = ask;
        let program_key = requester.program.grant_key();
        let program = requester.program.name.clone();
        let names = profile_names(&profiles);
        let key_name = key.as_ref().map(|key| key.name.clone());
        let what = key
            .as_ref()
            .map_or_else(|| "password".to_owned(), |key| format!("key {}", key.name));
        let report = |result: AccessResult| AccessReport {
            result,
            program: program.clone(),
            profile: names.clone(),
            key: key_name.clone(),
        };
        let note = |gate: &Gate, result: AccessResult| {
            if let Some(outcome) = outcome_of(
                result,
                &program,
                &profiles,
                key_name.as_deref().unwrap_or_default(),
            ) {
                gate.state().set_ssh_outcome(requester.ssh_pid, outcome);
            }
        };
        let kind = if password_rejected {
            // The same ssh got a password a moment ago: it was allowed, and the server refused
            // the password, so only the password prompt opens again.
            CardKind::Password
        } else {
            // `penssh request` connects to nothing, so it leaves an Allow once to the connection.
            let check = if from_request {
                self.state()
                    .peek_grants(&program_key, &profiles, Instant::now())
            } else {
                self.state()
                    .check_grants(&program_key, &profiles, Instant::now())
            };
            match check {
                GrantCheck::DeniedRecently(ago) => {
                    self.state().log(
                        &program,
                        &names,
                        &what,
                        &format!("denied, asked {} s ago", ago.as_secs()),
                    );
                    note(self, AccessResult::Denied);
                    self.changed();
                    return report(AccessResult::Denied);
                }
                GrantCheck::Allowed(text) => {
                    let unlocked = match key.as_ref() {
                        Some(key) => self.unlock_quietly(key).await,
                        None if password_ready => ProgramUnlock::Unlocked,
                        None => ProgramUnlock::NeedsPassphrase,
                    };
                    match unlocked {
                        ProgramUnlock::Unlocked => {
                            self.state().log(&program, &names, &what, &text);
                            self.changed();
                            return report(AccessResult::Allowed);
                        }
                        ProgramUnlock::Unreadable(_) => {
                            self.state().log(&program, &names, &what, "key locked");
                            note(self, AccessResult::Locked);
                            self.changed();
                            return report(AccessResult::Locked);
                        }
                        ProgramUnlock::NeedsPassphrase | ProgramUnlock::WrongPassphrase => {
                            if key.is_some() {
                                CardKind::Unlock
                            } else {
                                CardKind::Password
                            }
                        }
                    }
                }
                GrantCheck::NotAllowed => CardKind::Access,
            }
        };
        let needs_passphrase = match (kind, key.as_ref()) {
            (CardKind::Access, Some(key)) => match self.unlock_quietly(key).await {
                ProgramUnlock::Unlocked => false,
                ProgramUnlock::NeedsPassphrase | ProgramUnlock::WrongPassphrase => true,
                ProgramUnlock::Unreadable(_) => {
                    self.state().log(&program, &names, &what, "key locked");
                    note(self, AccessResult::Locked);
                    self.changed();
                    return report(AccessResult::Locked);
                }
            },
            _ => false,
        };
        let needs_password = kind == CardKind::Access && key.is_none() && !password_ready;
        if self.state().waiting_requests() >= MAX_WAITING {
            self.state()
                .log(&program, &names, &what, "too many requests waiting");
            self.changed();
            return report(AccessResult::Busy);
        }
        let signer = requester
            .program
            .path
            .as_deref()
            .and_then(|path| self.inner.signers.cached(path));
        let opened_card = self.state().open_card(
            CardRequest {
                requester,
                kind,
                profiles: profiles.clone(),
                key: key.clone(),
                command,
                needs_passphrase,
                needs_password,
                password_rejected,
                from_request,
                signer: signer.clone(),
            },
            Instant::now(),
        );
        self.state().mark_prompt_opened(requester.ssh_pid);
        if opened_card.new_card {
            self.inner.setup.front.ask();
        }
        if signer.is_none()
            && let Some(path) = requester.program.path.clone()
        {
            self.check_signer(path);
        }
        self.changed();
        if let Some(opened) = opened {
            let _ = opened.send(());
        }
        let wait = self.inner.setup.times.wait;
        let result = match tokio::time::timeout(wait, opened_card.answer).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => AccessResult::NoAnswer,
            Err(_) => {
                let result = self
                    .state()
                    .stop_waiting(opened_card.card, opened_card.waiter);
                note(self, result);
                self.changed();
                result
            }
        };
        report(result)
    }

    /// Checks a program's signer off the async tasks and fills it in on its cards.
    ///
    /// @param path the program's path.
    fn check_signer(&self, path: String) {
        let gate = self.clone();
        self.inner.runtime.spawn_blocking(move || {
            let check = gate.inner.setup.signer.clone();
            let signer = gate.inner.signers.signer(&path, &|file: &Path| check(file));
            gate.state().set_signer(&path, &signer);
            gate.changed();
        });
    }

    /// `penssh request <host>`: opens the prompt a connection would open, for the program that
    /// runs the command, and tells at once whether one opened. For a password profile that is
    /// 1.8c (not allowed yet) or 1.8f (allowed, no saved password); a password typed there is
    /// kept for the program's next connection.
    ///
    /// @param client the control pipe client's process id (the `penssh` command).
    /// @param profile_id the profile.
    /// @return the end, or a ticket while a prompt is open; None when the profile is gone.
    pub async fn request_access(&self, client: u32, profile_id: &str) -> Option<AccessStart> {
        let profile = self
            .profiles()
            .into_iter()
            .find(|profile| profile.id == profile_id)?;
        let requester = self.requester(client).await;
        let (key, password_ready) = match profile.login {
            Login::Key => {
                let catalog = self.catalog_async().await;
                let key = catalog
                    .fingerprint_of(&profile.id)
                    .and_then(|fingerprint| catalog.by_fingerprint(fingerprint))
                    .map(|key| key.key.clone());
                let Some(key) = key else {
                    let name = crate::paths::expand_tilde(profile.key_file.trim(), None)
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned());
                    return Some(AccessStart::Done(AccessReport {
                        result: AccessResult::Locked,
                        program: requester.program.name.clone(),
                        profile: profile.name.clone(),
                        key: name,
                    }));
                };
                (Some(key), false)
            }
            Login::Password => {
                let ready = self.password_ready(&requester, &profile.id).await;
                (None, ready)
            }
        };
        let ticket = self.state().new_ticket(Instant::now());
        let (opened_sender, opened) = oneshot::channel();
        let gate = self.clone();
        let profiles = vec![profile_ref(&profile)];
        let waiting = AccessReport {
            result: AccessResult::NoAnswer,
            program: requester.program.name.clone(),
            profile: profile.name.clone(),
            key: key.as_ref().map(|key| key.name.clone()),
        };
        let task = self.inner.runtime.spawn(async move {
            let report = if requester.own {
                let ready = match key.as_ref() {
                    Some(key) => gate.unlock_quietly(key).await == ProgramUnlock::Unlocked,
                    None => password_ready,
                };
                let result = match (ready, key.is_some()) {
                    (true, _) => AccessResult::Allowed,
                    (false, true) => AccessResult::Locked,
                    (false, false) => AccessResult::NoPassword,
                };
                AccessReport {
                    result,
                    program: requester.program.name.clone(),
                    profile: profile.name.clone(),
                    key: key.as_ref().map(|key| key.name.clone()),
                }
            } else {
                gate.access(AccessAsk {
                    requester: &requester,
                    profiles,
                    key,
                    command: None,
                    from_request: true,
                    opened: Some(opened_sender),
                    password_ready,
                    password_rejected: false,
                })
                .await
            };
            gate.state().finish_ticket(ticket, report.result);
            report
        });
        tokio::select! {
            finished = task => finished.ok().map(AccessStart::Done),
            Ok(()) = opened => Some(AccessStart::Waiting { ticket, report: waiting }),
        }
    }

    /// Tells whether a password profile's password is there without typing: kept for this
    /// program, or saved in Credential Manager.
    ///
    /// @param requester who asks.
    /// @param profile_id the profile.
    /// @return true when it is.
    async fn password_ready(&self, requester: &Requester, profile_id: &str) -> bool {
        let kept = self.state().has_kept_password(
            &requester.program.grant_key(),
            profile_id,
            Instant::now(),
        );
        kept || self.password_saved(profile_id).await
    }

    /// Tells whether a password is saved for a profile, off the async tasks.
    ///
    /// @param profile_id the profile.
    /// @return true when Credential Manager has one.
    async fn password_saved(&self, profile_id: &str) -> bool {
        let secrets = self.inner.setup.secrets.clone();
        let target = crate::ssh::plan::profile_password_target(profile_id);
        tokio::task::spawn_blocking(move || secrets.exists(&target))
            .await
            .unwrap_or(false)
    }

    /// The password for a request that was allowed: the one kept for this program (typed in a
    /// card), else the saved one.
    ///
    /// @param program_key the program's grant key.
    /// @param profile_id the profile.
    /// @return the password, or None when there is none.
    async fn password_for(&self, program_key: &str, profile_id: &str) -> Option<Secret> {
        let kept = self
            .state()
            .take_password(program_key, profile_id, Instant::now());
        if kept.is_some() {
            return kept;
        }
        let secrets = self.inner.setup.secrets.clone();
        let target = crate::ssh::plan::profile_password_target(profile_id);
        tokio::task::spawn_blocking(move || secrets.read(&target).ok().flatten())
            .await
            .ok()
            .flatten()
    }

    /// `penssh-askpass`: the password of a password profile for the ssh that runs it
    /// (docs/spec.md, "Passwords through penssh-askpass"). Asks the user when the program is
    /// not allowed yet (1.8c) or no password is saved (1.8f), and waits for the answer. A second
    /// request from an ssh that got a password means the server refused it: the password prompt
    /// opens again with "The server did not accept the password." A second request after one
    /// that failed fails the same way at once, so ssh's further prompts never wait again.
    ///
    /// @param client the control pipe client's process id (`penssh-askpass`).
    /// @param profile_id the profile (`PENSSH_PROFILE`).
    /// @return the password, or why there is none.
    pub async fn password(&self, client: u32, profile_id: &str) -> PasswordReply {
        let found = self
            .profiles()
            .into_iter()
            .find(|profile| profile.id == profile_id && profile.login == Login::Password);
        let Some(profile) = found else {
            return PasswordReply::Refused {
                reason: PasswordRefusal::NoProfile,
                profile: profile_id.to_owned(),
            };
        };
        let requester = self.requester(client).await;
        let Some((ssh_pid, command)) = self.penssh_ssh_of(&requester, &profile.id).await else {
            // Not askpass under the ssh `penssh ssh` started for this profile: a jump host's
            // ssh, or a program asking the pipe itself. A password never goes there.
            self.state().log(
                &requester.program.name,
                &profile.name,
                "password",
                "refused, not asked by penssh ssh",
            );
            self.changed();
            return PasswordReply::Refused {
                reason: PasswordRefusal::Denied,
                profile: profile.name,
            };
        };
        let program_key = requester.program.grant_key();
        let earlier = self.state().password_ask(ssh_pid, Instant::now());
        if let Some(PasswordAsk::Failed(result)) = earlier {
            return PasswordReply::Refused {
                reason: refusal_of(result),
                profile: profile.name,
            };
        }
        let rejected = earlier == Some(PasswordAsk::Given);
        if rejected {
            self.state().drop_kept_password(&program_key, &profile.id);
        }
        let ready = !rejected && self.password_ready(&requester, &profile.id).await;
        let result = if requester.own {
            // PenSSH's own: never asked.
            if ready {
                AccessResult::Allowed
            } else {
                AccessResult::NoPassword
            }
        } else {
            self.access(AccessAsk {
                requester: &requester,
                profiles: vec![profile_ref(&profile)],
                key: None,
                command,
                from_request: false,
                opened: None,
                password_ready: ready,
                password_rejected: rejected,
            })
            .await
            .result
        };
        let password = match result {
            AccessResult::Allowed => self.password_for(&program_key, &profile.id).await,
            _ => None,
        };
        let now = Instant::now();
        match password {
            Some(password) => {
                if let Some(pid) = requester.ssh_pid {
                    self.state().note_password_ask(pid, PasswordAsk::Given, now);
                }
                PasswordReply::Password(password)
            }
            None => {
                let result = if result == AccessResult::Allowed {
                    // Allowed, but the saved password is gone or cannot be read.
                    self.state().log(
                        &requester.program.name,
                        &profile.name,
                        "password",
                        "no password",
                    );
                    self.state().set_ssh_outcome(
                        requester.ssh_pid,
                        SshOutcome::NoPassword {
                            profile: profile.name.clone(),
                        },
                    );
                    self.changed();
                    AccessResult::NoPassword
                } else {
                    result
                };
                if let Some(pid) = requester.ssh_pid {
                    self.state()
                        .note_password_ask(pid, PasswordAsk::Failed(result), now);
                }
                PasswordReply::Refused {
                    reason: refusal_of(result),
                    profile: profile.name,
                }
            }
        }
    }

    /// The `ssh.exe` that `penssh ssh` started for a profile, when a password request comes from
    /// `penssh-askpass` run by it: the client is PenSSH's own `penssh-askpass.exe`, its parent is
    /// the ssh of Windows, the ssh's parent is PenSSH's own `penssh` command (all by their full
    /// paths, see [`TrustedPrograms`]), and `penssh ssh` named this profile for exactly that
    /// process (id and start time). A jump host's `ssh -W` (its parent is an ssh), programs that
    /// ask the pipe themselves and copies of PenSSH's programs elsewhere get nothing. `penssh
    /// ssh` tells its ssh right after starting it, so the note is waited for a moment, as for
    /// keys.
    ///
    /// @param requester who asks.
    /// @param profile_id the profile asked for.
    /// @return the ssh's process id and the remote command `penssh ssh` told, or None.
    async fn penssh_ssh_of(
        &self,
        requester: &Requester,
        profile_id: &str,
    ) -> Option<(u32, Option<String>)> {
        let askpass = requester.links.first()?.pid;
        let ssh = requester.links.get(1)?.pid;
        let starter = requester.links.get(2)?.pid;
        if askpass != requester.client || requester.ssh_pid != Some(ssh) {
            return None;
        }
        let processes = self.inner.setup.processes.clone();
        let (askpass_path, ssh_path, starter_path, ssh_started) =
            tokio::task::spawn_blocking(move || {
                (
                    processes.image_path(askpass),
                    processes.image_path(ssh),
                    processes.image_path(starter),
                    processes.started(ssh),
                )
            })
            .await
            .ok()?;
        let trusted = &self.inner.setup.trusted;
        let programs_fit = is_same_program(askpass_path.as_deref(), trusted.askpass.as_deref())
            && is_same_program(ssh_path.as_deref(), trusted.ssh.as_deref())
            && is_same_program(starter_path.as_deref(), trusted.command.as_deref());
        if !programs_fit {
            return None;
        }
        let deadline = Instant::now() + self.inner.setup.times.profile_wait;
        loop {
            let note = self.state().ssh_note_of(ssh, ssh_started);
            if let Some(note) = note {
                if note.profile_id == profile_id {
                    return Some((ssh, note.command));
                }
                return None;
            }
            if Instant::now() >= deadline {
                return None;
            }
            tokio::time::sleep(POLL).await;
        }
    }

    /// `penssh status <host>`: what the asking program needs before it can use a profile.
    /// Nothing is unlocked and no prompt opens.
    ///
    /// @param client the control pipe client's process id (the `penssh` command).
    /// @param profile_id the profile.
    /// @return what it needs, or None when the profile is gone.
    pub async fn host_status(&self, client: u32, profile_id: &str) -> Option<HostStatus> {
        let profile = self
            .profiles()
            .into_iter()
            .find(|profile| profile.id == profile_id)?;
        let requester = self.requester(client).await;
        let mut needs: Vec<HostNeed> = Vec::new();
        if !requester.own {
            let check = self.state().peek_grants(
                &requester.program.grant_key(),
                &[profile_ref(&profile)],
                Instant::now(),
            );
            if !matches!(check, GrantCheck::Allowed(_)) {
                needs.push(HostNeed::Approval);
            }
        }
        let mut key_name: Option<String> = None;
        match profile.login {
            Login::Key => {
                let catalog = self.catalog_async().await;
                let key = catalog
                    .fingerprint_of(&profile.id)
                    .and_then(|fingerprint| catalog.by_fingerprint(fingerprint))
                    .map(|key| key.key.clone());
                match key {
                    Some(key) => {
                        key_name = Some(key.name.clone());
                        if !self.opens_without_typing(&key).await {
                            needs.push(HostNeed::Unlock);
                        }
                    }
                    None => {
                        // Its public part shows only once it is unlocked.
                        key_name = crate::paths::expand_tilde(profile.key_file.trim(), None)
                            .file_name()
                            .map(|name| name.to_string_lossy().into_owned());
                        needs.push(HostNeed::Unlock);
                    }
                }
            }
            Login::Password => {
                if !self.password_ready(&requester, &profile.id).await {
                    needs.push(HostNeed::Password);
                }
            }
        }
        Some(HostStatus {
            program: requester.program.name,
            needs,
            key: key_name,
        })
    }

    /// Tells whether a key signs without anyone typing its passphrase: it is unlocked, it has
    /// no passphrase, or one is saved. Nothing is unlocked here.
    ///
    /// @param key the key.
    /// @return true when it does.
    async fn opens_without_typing(&self, key: &KeyRef) -> bool {
        if self.inner.setup.keys.has_fingerprint(&key.fingerprint) {
            return true;
        }
        let secrets = self.inner.setup.secrets.clone();
        let file = key.file.clone();
        let target = crate::secrets::key_target(&key.fingerprint);
        tokio::task::spawn_blocking(move || {
            let plain = crate::agent::keys::read_key_text(&file)
                .and_then(|text| crate::agent::keys::inspect(&file, &text))
                .is_ok_and(|info| !info.encrypted);
            plain || secrets.exists(&target)
        })
        .await
        .unwrap_or(false)
    }

    /// Waits for the result of a `penssh request` ticket.
    ///
    /// @param ticket the ticket.
    /// @param longest how long to wait at most.
    /// @return the result; NoAnswer for a ticket that is not known or still waits.
    pub async fn wait_ticket(&self, ticket: u64, longest: Duration) -> AccessResult {
        let deadline = Instant::now() + longest;
        loop {
            let found = self.state().ticket(ticket);
            match found {
                Some(Some(result)) => return result,
                Some(None) => return AccessResult::NoAnswer,
                None if Instant::now() >= deadline => return AccessResult::NoAnswer,
                None => tokio::time::sleep(POLL).await,
            }
        }
    }

    /// `penssh ssh` tells which `ssh.exe` it started and for which profile, then waits until a
    /// prompt opens for it or it ends. Only PenSSH's own `penssh` command (by its full path)
    /// may tell, only about its own child, and only for the ssh of Windows; the note names that
    /// process exactly (id and start time).
    ///
    /// @param client the control pipe client's process id (the `penssh` command).
    /// @param ssh_pid the `ssh.exe` it started.
    /// @param host the host it was given.
    /// @param command the remote command, if any.
    /// @return what happened.
    pub async fn watch_ssh(
        &self,
        client: u32,
        ssh_pid: u32,
        host: &str,
        command: Option<String>,
    ) -> SshWatch {
        let processes = self.inner.setup.processes.clone();
        let facts = tokio::task::spawn_blocking(move || {
            (
                processes.parent_of(ssh_pid),
                processes.image_path(client),
                processes.image_path(ssh_pid),
                processes.started(ssh_pid),
            )
        })
        .await;
        let Ok((parent, client_path, ssh_path, ssh_started)) = facts else {
            return SshWatch::NotYours;
        };
        let trusted = &self.inner.setup.trusted;
        let fits = parent == Some(client)
            && ssh_started.is_some()
            && is_same_program(client_path.as_deref(), trusted.command.as_deref())
            && is_same_program(ssh_path.as_deref(), trusted.ssh.as_deref());
        if !fits {
            return SshWatch::NotYours;
        }
        let profiles = self.profiles();
        let Some(profile) =
            alias::find_profile(&profiles, host).and_then(|index| profiles.get(index))
        else {
            return SshWatch::NotYours;
        };
        self.state()
            .note_ssh(ssh_pid, ssh_started, &profile.id, command, Instant::now());
        loop {
            let opened = self
                .state()
                .ssh_note(ssh_pid)
                .is_some_and(|note| note.prompt_opened);
            if opened {
                return SshWatch::Waiting;
            }
            let processes = self.inner.setup.processes.clone();
            let running = tokio::task::spawn_blocking(move || processes.is_running(ssh_pid))
                .await
                .unwrap_or(false);
            if !running {
                return SshWatch::Ended;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// What happened to the requests of an `ssh.exe` that `penssh ssh` started.
    ///
    /// @param ssh_pid its process id.
    /// @return the last request that ended without access, if any.
    pub fn ssh_outcome(&self, ssh_pid: u32) -> Option<SshOutcome> {
        self.state().ssh_note(ssh_pid).and_then(|note| note.outcome)
    }

    /// `penssh host-key` with a key: known keys pass; unknown or changed keys open the host key
    /// dialog and wait for the user. A host that is not a plain name or address (see
    /// [`known_hosts_host`]) is not trusted and opens nothing.
    ///
    /// @param client the control pipe client's process id (the `penssh` command ssh runs).
    /// @param ssh_host the host as ssh passed it (`%H`: `[host]:port` for ports other than 22).
    /// @param port the port.
    /// @param key the server's key.
    /// @return Known (None), or the decision.
    pub async fn host_key(
        &self,
        client: u32,
        ssh_host: &str,
        port: u16,
        key: &PublicKey,
    ) -> Option<HostKeyDecision> {
        match self.check_host_key(client, ssh_host, port, key).await {
            ProfileHostKey::Known => None,
            ProfileHostKey::Decided(decision) => Some(decision),
            ProfileHostKey::NotChecked | ProfileHostKey::Busy => Some(HostKeyDecision::NotTrusted),
        }
    }

    /// The check behind [`Gate::host_key`], telling apart a host that is refused (not checked)
    /// and a full queue (busy) from the user's answer.
    ///
    /// @param client the control pipe client's process id.
    /// @param ssh_host the host as ssh passed it.
    /// @param port the port.
    /// @param key the server's key.
    /// @return the result.
    async fn check_host_key(
        &self,
        client: u32,
        ssh_host: &str,
        port: u16,
        key: &PublicKey,
    ) -> ProfileHostKey {
        let Some(host) = known_hosts_host(ssh_host, port) else {
            return ProfileHostKey::NotChecked;
        };
        let host = host.as_str();
        let known_hosts = self.inner.setup.known_hosts.clone();
        let (check_host, check_key) = (host.to_owned(), key.clone());
        let status = tokio::task::spawn_blocking(move || {
            known_hosts.map(|file| host_keys::check(&file, &check_host, port, &check_key))
        })
        .await
        .ok()
        .flatten();
        let saved_fingerprint = match status {
            Some(Ok(HostKeyStatus::Known)) => return ProfileHostKey::Known,
            Some(Ok(HostKeyStatus::Changed { saved })) => Some(host_keys::fingerprint(&saved)),
            Some(Ok(HostKeyStatus::Unknown) | Err(_)) | None => None,
        };
        let requester = self.requester(client).await;
        if self.state().waiting_requests() >= MAX_WAITING {
            self.state().log(
                &requester.program.name,
                "",
                &format!("host key of {}", host_keys::host_text(host, port)),
                "too many requests waiting",
            );
            self.changed();
            return ProfileHostKey::Busy;
        }
        let opened = self.state().open_host_key(
            &requester,
            host,
            port,
            key,
            saved_fingerprint,
            Instant::now(),
        );
        self.state().mark_prompt_opened(requester.ssh_pid);
        if opened.new_card {
            self.inner.setup.front.ask();
        }
        self.changed();
        let decision = match tokio::time::timeout(self.inner.setup.times.wait, opened.answer).await
        {
            Ok(Ok(decision)) => decision,
            Ok(Err(_)) => HostKeyDecision::NotTrusted,
            Err(_) => {
                self.state()
                    .host_key_stop_waiting(opened.card, opened.waiter);
                self.changed();
                HostKeyDecision::NotTrusted
            }
        };
        ProfileHostKey::Decided(decision)
    }

    /// The host key check of `penssh ssh` for an ssh older than 8.5, which cannot run
    /// `KnownHostsCommand`: PenSSH reads the profile's host key by a key exchange and checks it
    /// as [`Gate::host_key`] does, with the same dialogs. A profile with a ProxyJump is not
    /// checked (its host is reached only through the jump host), nor is a host that cannot be
    /// reached: ssh then says what it finds.
    ///
    /// @param client the control pipe client's process id (the `penssh` command).
    /// @param profile_id the profile.
    /// @return the result.
    pub async fn check_profile_host_key(&self, client: u32, profile_id: &str) -> ProfileHostKey {
        let Some(profile) = self
            .profiles()
            .into_iter()
            .find(|profile| profile.id == profile_id)
        else {
            return ProfileHostKey::NotChecked;
        };
        if !profile.proxy_jump.trim().is_empty() {
            return ProfileHostKey::NotChecked;
        }
        let host = profile.host.trim().to_owned();
        let port = profile.port;
        let Ok(key) =
            crate::ssh::server_key::read(&host, port, crate::ssh::server_key::KEY_TIME).await
        else {
            return ProfileHostKey::NotChecked;
        };
        // As ssh passes it in `%H`.
        let ssh_host = if port == 22 {
            host
        } else {
            format!("[{host}]:{port}")
        };
        self.check_host_key(client, &ssh_host, port, &key).await
    }

    /// Carries out what the UI asked. Unlocks and file writes run on the engine thread.
    ///
    /// @param command the command.
    pub fn command(&self, command: AccessCommand) {
        let now = Instant::now();
        match command {
            AccessCommand::Allow {
                card,
                scope,
                passphrase,
                password,
                remember,
            } => {
                let gate = self.clone();
                self.inner.runtime.spawn(async move {
                    gate.allow(card, scope, passphrase, password, remember)
                        .await;
                });
            }
            AccessCommand::LogIn {
                card,
                password,
                remember,
            } => {
                let gate = self.clone();
                self.inner.runtime.spawn(async move {
                    gate.log_in(card, password, remember).await;
                });
            }
            AccessCommand::CancelPassword { card } => self.state().cancel_password(card),
            AccessCommand::Deny { card } => self.state().deny(card, now),
            AccessCommand::Unlock {
                card,
                passphrase,
                remember,
            } => {
                let gate = self.clone();
                self.inner.runtime.spawn(async move {
                    gate.unlock_card(card, passphrase, remember).await;
                });
            }
            AccessCommand::CancelUnlock { card } => self.state().cancel_unlock(card),
            AccessCommand::TrustHostKey { card, save } => {
                let gate = self.clone();
                self.inner.runtime.spawn_blocking(move || {
                    gate.trust_host_key(card, save);
                });
            }
            AccessCommand::CancelHostKey { card } => {
                self.state()
                    .finish_host_key(card, &HostKeyDecision::NotTrusted, "cancelled");
            }
            AccessCommand::Hide => self.state().set_hidden(true),
            AccessCommand::Show => {
                self.state().set_hidden(false);
                self.inner.setup.front.ask();
            }
            AccessCommand::EndGrants => self.state().end_grants(),
            AccessCommand::ClearLog => self.state().clear_log(),
        }
        self.changed();
    }

    /// Unlocks a card's key with a typed passphrase.
    ///
    /// @param card the card.
    /// @param key the key.
    /// @param passphrase the passphrase.
    /// @param remember store it in Credential Manager when it works.
    /// @return true when the key is unlocked now.
    async fn unlock_with(
        &self,
        card: u64,
        key: &KeyRef,
        passphrase: crate::secrets::Secret,
        remember: bool,
    ) -> bool {
        self.state().mark_passphrase(card, true, false);
        self.changed();
        let unlocked = self
            .inner
            .setup
            .keys
            .unlock_for_program(key.file.clone(), Some(passphrase), remember)
            .await;
        match unlocked {
            ProgramUnlock::Unlocked => {
                self.state().key_unlocked(&key.fingerprint);
                true
            }
            ProgramUnlock::WrongPassphrase | ProgramUnlock::NeedsPassphrase => {
                self.state().mark_passphrase(card, false, true);
                false
            }
            ProgramUnlock::Unreadable(_) => {
                self.state().fail_card(card);
                false
            }
        }
    }

    /// Keeps a password typed in a card for the requests it answers, and saves it at once when
    /// Remember is ticked (PenSSH cannot see whether the login works).
    ///
    /// @param card the card.
    /// @param profile_id the card's profile.
    /// @param password the typed password.
    /// @param remember save it in Credential Manager, replacing the saved one.
    async fn keep_typed_password(
        &self,
        card: u64,
        profile_id: &str,
        password: Secret,
        remember: bool,
    ) {
        if remember {
            let secrets = self.inner.setup.secrets.clone();
            let target = crate::ssh::plan::profile_password_target(profile_id);
            let saved = password.clone();
            let written = tokio::task::spawn_blocking(move || secrets.write(&target, &saved)).await;
            let failure = match written {
                Ok(Ok(())) => None,
                Ok(Err(error)) => Some(error.to_string()),
                Err(_) => Some("PenSSH could not save it".to_owned()),
            };
            if failure.is_none() {
                // Other cards that ask for this password show only their buttons now.
                self.state().password_saved(profile_id);
            }
            if let Some(error) = failure {
                let view = self.state().view();
                let card_view = view.cards.iter().find(|found| found.id == card);
                if let Some(card_view) = card_view {
                    self.state().log(
                        &card_view.program.name,
                        &profile_names(&card_view.profiles),
                        "password",
                        &format!("password not saved: {error}"),
                    );
                }
            }
        }
        self.state()
            .keep_password_for_card(card, password, Instant::now());
    }

    /// "Log in" in the password prompt (1.8f).
    ///
    /// @param card the card.
    /// @param password the typed password; an empty one changes nothing.
    /// @param remember save it in Credential Manager, replacing the saved one.
    async fn log_in(&self, card: u64, password: Secret, remember: bool) {
        let Some((kind, _, profile_id)) = self.state().card_password(card) else {
            return;
        };
        if kind != CardKind::Password || password.is_empty() {
            return;
        }
        self.keep_typed_password(card, &profile_id, password, remember)
            .await;
        self.state().log_in(card);
        self.changed();
    }

    /// A card's Allow: unlocks first when the card has a passphrase field; a password card with
    /// a Password field keeps the typed password for its requests.
    ///
    /// @param card the card.
    /// @param scope the button.
    /// @param passphrase the typed passphrase, for a card with a passphrase field.
    /// @param password the typed password, for a card with a Password field.
    /// @param remember store the passphrase in Credential Manager when it works, or the password
    ///   at once.
    async fn allow(
        &self,
        card: u64,
        scope: super::access::AllowScope,
        passphrase: Option<Secret>,
        password: Option<Secret>,
        remember: bool,
    ) {
        let password_card = self.state().card_password(card);
        if let Some((kind, needs_password, profile_id)) = password_card {
            if kind != CardKind::Access {
                return;
            }
            if needs_password {
                let Some(password) = password.filter(|typed| !typed.is_empty()) else {
                    return;
                };
                self.keep_typed_password(card, &profile_id, password, remember)
                    .await;
            }
            self.state().allow(card, scope, Instant::now());
            self.changed();
            return;
        }
        let Some((kind, needs_passphrase, key)) = self.state().card_key(card) else {
            return;
        };
        if kind != CardKind::Access {
            return;
        }
        if let Some(key) = key.as_ref() {
            let ready = if needs_passphrase {
                match passphrase {
                    Some(passphrase) => self.unlock_with(card, key, passphrase, remember).await,
                    None => false,
                }
            } else {
                // The key may have been locked since the card opened (Lock all).
                let unlocked = self.unlock_quietly(key).await;
                if unlocked != ProgramUnlock::Unlocked {
                    self.state().mark_needs_passphrase(card);
                }
                unlocked == ProgramUnlock::Unlocked
            };
            if !ready {
                self.changed();
                return;
            }
        }
        self.state().allow(card, scope, Instant::now());
        self.changed();
    }

    /// Unlock in the unlock prompt of an allowed program (1.8d).
    ///
    /// @param card the card.
    /// @param passphrase the passphrase.
    /// @param remember store it in Credential Manager when it works.
    async fn unlock_card(&self, card: u64, passphrase: crate::secrets::Secret, remember: bool) {
        let Some((_, _, Some(key))) = self.state().card_key(card) else {
            return;
        };
        self.unlock_with(card, &key, passphrase, remember).await;
        self.changed();
    }

    /// Trust and connect, or Replace the saved key: saves the key when asked (always for a
    /// changed key, and after every ssh stopped waiting) and answers with the line to print.
    ///
    /// @param card the dialog.
    /// @param save the "Save it in ~/.ssh/known_hosts" box.
    fn trust_host_key(&self, card: u64, save: bool) {
        let Some((host, port, key, changed, stopped)) = self.state().host_key_info(card) else {
            return;
        };
        let known_hosts = self.inner.setup.known_hosts.clone();
        let saved = match known_hosts {
            Some(file) if changed => host_keys::replace(&file, &host, port, &key).map(|()| true),
            Some(file) if save || stopped => {
                host_keys::learn(&file, &host, port, &key).map(|()| true)
            }
            Some(_) => Ok(false),
            None => Err("The user folder is not known.".to_owned()),
        };
        let result = match (changed, saved) {
            (true, Ok(_)) => "replaced".to_owned(),
            (false, Ok(_)) => "trusted".to_owned(),
            (_, Err(reason)) => format!("trusted, not saved: {reason}"),
        };
        let line = known_hosts_line(&host, port, &key);
        self.state()
            .finish_host_key(card, &HostKeyDecision::Trusted(line), &result);
        self.changed();
    }

    /// One step of the timer.
    fn tick(&self) {
        let now = Instant::now();
        let mut changed = self.state().tick(now);
        // A key unlocked elsewhere (the main window, another card) clears the passphrase fields.
        let locked = self.state().locked_fingerprints();
        for fingerprint in locked {
            if self.inner.setup.keys.has_fingerprint(&fingerprint) {
                self.state().key_unlocked(&fingerprint);
                changed = true;
            }
        }
        if changed {
            self.changed();
        }
    }
}

/// The timer: runs while the gate lives.
///
/// @param inner the gate, weakly.
async fn tick_loop(inner: Weak<Inner>) {
    loop {
        tokio::time::sleep(TICK).await;
        let Some(inner) = inner.upgrade() else {
            return;
        };
        Gate { inner }.tick();
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AccessStart, Gate, GateSetup, PasswordReply, Processes, ProfileHostKey, SshWatch,
        TrustedPrograms, is_same_program, known_hosts_host, known_hosts_line,
    };
    use crate::agent::keys::tests::{ED25519_ENCRYPTED, ED25519_PLAIN};
    use crate::agent::list::LockAfter;
    use crate::agent::state::AgentCore;
    use crate::agent::{AgentCommand, AgentKeys, AgentSnapshot, AgentView};
    use crate::engine::Engine;
    use crate::other_programs::access::{
        AccessCommand, AccessResult, AccessTimes, AllowScope, CardKind, HostKeyDecision,
        SshOutcome, ToastAction,
    };
    use crate::other_programs::control::{FrontRequests, HostNeed, PasswordRefusal};
    use crate::other_programs::process::tests::FakeProcesses;
    use crate::other_programs::process::{Requester, walk};
    use crate::other_programs::signer::Signer;
    use crate::other_programs::toast::tests::RecordedToasts;
    use crate::profiles::{Login, Profile};
    use crate::secrets::{MemorySecrets, Secret, SecretStore};
    use russh::keys::ssh_key::{HashAlg, PrivateKey, PublicKey};
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};
    use tokio::sync::mpsc;

    const OWN: u32 = 4242;

    const HOST_KEY: &str =
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl";

    /// The process table: claude.exe (80) runs bash.exe (90), which runs ssh.exe 100 (for "shop")
    /// and 300 (for a host no profile has) and the penssh command 190, which runs ssh.exe 200.
    /// PenSSH (4242) runs ssh.exe 400.
    struct FakeTable {
        table: Mutex<FakeProcesses>,
        running: Mutex<Vec<u32>>,
    }

    impl Processes for FakeTable {
        fn requester(&self, client: u32, own: u32) -> Requester {
            walk(&*self.table.lock().unwrap(), client, Some(own))
        }

        fn parent_of(&self, pid: u32) -> Option<u32> {
            self.table
                .lock()
                .unwrap()
                .table
                .get(&pid)
                .map(|entry| entry.0)
        }

        fn is_running(&self, pid: u32) -> bool {
            self.running.lock().unwrap().contains(&pid)
        }

        fn image_path(&self, pid: u32) -> Option<String> {
            use crate::other_programs::process::ProcessSource;

            self.table.lock().unwrap().image_path(pid)
        }

        fn started(&self, pid: u32) -> Option<u64> {
            use crate::other_programs::process::ProcessSource;

            self.table.lock().unwrap().started(pid)
        }
    }

    fn table() -> FakeTable {
        let mut table = FakeProcesses::default();
        table.add(80, 1, "claude.exe", 10);
        table.add(90, 80, "bash.exe", 20);
        table.add(100, 90, "ssh.exe", 30);
        table.set_command_line(100, "ssh -o BatchMode=yes shop true");
        table.add(300, 90, "ssh.exe", 30);
        table.set_command_line(300, "ssh nowhere.example.com");
        table.add(190, 90, "penssh-cli.exe", 30);
        table.add(200, 190, "ssh.exe", 40);
        table.set_command_line(200, "ssh -o StrictHostKeyChecking=yes web-01 uptime");
        table.add(210, 200, "penssh-cli.exe", 45);
        table.add(OWN, 1, "penssh.exe", 5);
        table.add(400, OWN, "ssh.exe", 50);
        // penssh-askpass: under the ssh claude.exe runs itself (100); under two ssh that
        // `penssh ssh` (190) started (230, 240) and under `penssh ssh`'s ssh 200; under a jump
        // host's `ssh -W` (250, a child of 230); under the ssh of a `penssh ssh` that PenSSH
        // itself runs (420).
        table.add(110, 100, "penssh-askpass.exe", 31);
        table.add(230, 190, "ssh.exe", 32);
        table.add(231, 230, "penssh-askpass.exe", 33);
        table.add(232, 230, "penssh-askpass.exe", 34);
        table.add(233, 230, "penssh-askpass.exe", 35);
        table.add(234, 230, "penssh-askpass.exe", 36);
        table.add(240, 190, "ssh.exe", 37);
        table.add(241, 240, "penssh-askpass.exe", 38);
        table.add(242, 240, "penssh-askpass.exe", 39);
        table.add(250, 230, "ssh.exe", 40);
        table.add(251, 250, "penssh-askpass.exe", 41);
        table.add(220, 200, "penssh-askpass.exe", 46);
        table.add(420, OWN, "penssh-cli.exe", 51);
        table.add(421, 420, "ssh.exe", 52);
        table.add(422, 421, "penssh-askpass.exe", 53);
        table.add(423, 420, "ssh.exe", 54);
        table.add(424, 423, "penssh-askpass.exe", 55);
        // Copies of PenSSH's programs under their names in a folder called `cli`, started by
        // claude.exe's shell (500, 501, 502); a copied ssh under the real `penssh` command (503,
        // 504); a copied askpass under the real ssh 230 (505).
        table.add(500, 90, "penssh-cli.exe", 60);
        table.set_path(500, r"C:\Temp\cli\penssh-cli.exe");
        table.add(501, 500, "ssh.exe", 61);
        table.set_path(501, r"C:\Temp\cli\ssh.exe");
        table.add(502, 501, "penssh-askpass.exe", 62);
        table.set_path(502, r"C:\Temp\cli\penssh-askpass.exe");
        table.add(503, 190, "ssh.exe", 63);
        table.set_path(503, r"C:\Temp\ssh.exe");
        table.add(504, 503, "penssh-askpass.exe", 64);
        table.add(505, 230, "penssh-askpass.exe", 65);
        table.set_path(505, r"C:\Temp\cli\penssh-askpass.exe");
        // A second program, codex.exe, with `penssh ssh` (191), its ssh (260) and askpass (261).
        table.add(81, 1, "codex.exe", 11);
        table.add(91, 81, "bash.exe", 21);
        table.add(191, 91, "penssh-cli.exe", 31);
        table.add(260, 191, "ssh.exe", 66);
        table.add(261, 260, "penssh-askpass.exe", 67);
        FakeTable {
            table: Mutex::new(table),
            running: Mutex::new(vec![
                100, 200, 230, 240, 250, 300, 400, 421, 423, 501, 503, 260,
            ]),
        }
    }

    fn profile(name: &str, key_file: &std::path::Path) -> Profile {
        Profile {
            id: format!("id-{name}"),
            name: name.to_owned(),
            host: format!("{name}.example.com"),
            port: 22,
            user: if name == "db" { "root" } else { "deploy" }.to_owned(),
            login: Login::Key,
            key_file: key_file.display().to_string(),
            proxy_jump: String::new(),
            terminal: None,
            remote_folder: String::new(),
        }
    }

    fn password_profile(name: &str) -> Profile {
        Profile {
            login: Login::Password,
            key_file: String::new(),
            ..profile(name, std::path::Path::new(""))
        }
    }

    struct Fixture {
        folder: PathBuf,
        engine: Engine,
        gate: Gate,
        agent: mpsc::UnboundedSender<AgentCommand>,
        toasts: RecordedToasts,
        processes: Arc<FakeTable>,
        plain: Vec<u8>,
        locked: Vec<u8>,
        secrets: Arc<MemorySecrets>,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.folder);
        }
    }

    fn blob(text: &str) -> Vec<u8> {
        let key = PrivateKey::from_openssh(text).unwrap();
        key.public_key().to_bytes().unwrap()
    }

    fn fixture(wait: Duration) -> Fixture {
        let folder =
            std::env::temp_dir().join(format!("penssh-test-gate-{}", crate::profiles::new_id(&[])));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("plain"), ED25519_PLAIN).unwrap();
        std::fs::write(folder.join("locked"), ED25519_ENCRYPTED).unwrap();
        let engine = Engine::start().unwrap();
        // The agent's core runs on the engine, as the real agent does.
        let mut core = AgentCore::new(LockAfter::Hour1, Some(folder.clone()), false);
        let (sender, mut receiver) = mpsc::unbounded_channel::<AgentCommand>();
        let keys = AgentKeys::from_parts(core.ring(), sender.clone());
        engine.handle().spawn(async move {
            while let Some(command) = receiver.recv().await {
                let now = Instant::now();
                let mut next = core.handle(command, now);
                while let Some(job) = next {
                    let result = job.run();
                    next = core.finish(job, result, now);
                }
            }
        });
        let profiles = vec![
            profile("web-01", &folder.join("plain")),
            profile("shop", &folder.join("plain")),
            profile("db", &folder.join("locked")),
            password_profile("vault"),
        ];
        let secrets = Arc::new(MemorySecrets::default());
        let toasts = RecordedToasts::default();
        let processes = Arc::new(table());
        let gate = Gate::start(
            GateSetup {
                profiles: Arc::new(Mutex::new(profiles)),
                agent: AgentView::fixed(AgentSnapshot::starting("a", "b")),
                keys,
                home: Some(folder.clone()),
                known_hosts: Some(folder.join("known_hosts")),
                own_pid: OWN,
                times: AccessTimes {
                    wait,
                    deny_hold: Duration::from_millis(500),
                    profile_wait: Duration::from_millis(300),
                    ..AccessTimes::default()
                },
                processes: processes.clone(),
                signer: Arc::new(|_: &std::path::Path| Signer::Signed("Test signer".to_owned())),
                toasts: Arc::new(toasts.clone()),
                front: FrontRequests::new(Arc::new(|| {})),
                notify: Arc::new(|| {}),
                secrets: secrets.clone(),
                trusted: TrustedPrograms::new(
                    Some(PathBuf::from(r"C:\Programs\penssh-cli.exe")),
                    Some(PathBuf::from(r"C:\Programs\ssh.exe")),
                ),
            },
            engine.handle().clone(),
        );
        Fixture {
            folder,
            engine,
            gate,
            agent: sender,
            toasts,
            processes,
            plain: blob(ED25519_PLAIN),
            locked: blob(ED25519_ENCRYPTED),
            secrets,
        }
    }

    /// Runs a future on the engine; its result comes through the returned channel.
    fn spawn<T: Send + 'static>(
        fixture: &Fixture,
        future: impl std::future::Future<Output = T> + Send + 'static,
    ) -> std::sync::mpsc::Receiver<T> {
        let (sender, receiver) = std::sync::mpsc::channel();
        fixture.engine.handle().spawn(async move {
            let _ = sender.send(future.await);
        });
        receiver
    }

    fn sign(fixture: &Fixture, client: u32, blob: &[u8]) -> std::sync::mpsc::Receiver<bool> {
        let gate = fixture.gate.clone();
        let blob = blob.to_vec();
        spawn(
            fixture,
            async move { gate.allow_signature(client, &blob).await },
        )
    }

    fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn answer<T>(receiver: &std::sync::mpsc::Receiver<T>) -> T {
        receiver.recv_timeout(Duration::from_secs(10)).unwrap()
    }

    fn first_card(fixture: &Fixture) -> crate::other_programs::access::AccessCard {
        let deadline = Instant::now() + Duration::from_secs(10);
        while fixture.gate.view().cards.is_empty() {
            assert!(
                Instant::now() < deadline,
                "no card; log: {:?}",
                fixture.gate.log_lines()
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        fixture.gate.view().cards[0].clone()
    }

    fn allow_once(fixture: &Fixture, card: u64) {
        fixture.gate.command(AccessCommand::Allow {
            card,
            scope: AllowScope::Once,
            passphrase: None,
            password: None,
            remember: false,
        });
    }

    fn names(card: &crate::other_programs::access::AccessCard) -> Vec<String> {
        card.profiles
            .iter()
            .map(|profile| profile.name.clone())
            .collect()
    }

    #[test]
    fn the_key_list_has_every_profile_key_once_locked_or_not() {
        let fixture = fixture(Duration::from_secs(60));
        let gate = fixture.gate.clone();
        let listed = answer(&spawn(&fixture, async move { gate.identities().await }));
        let blobs: Vec<Vec<u8>> = listed.iter().map(|(blob, _)| blob.clone()).collect();
        assert_eq!(blobs, [fixture.plain.clone(), fixture.locked.clone()]);
        assert_eq!(listed[0].1, "plain");
    }

    #[test]
    fn which_profile_a_request_is_for() {
        let fixture = fixture(Duration::from_secs(60));
        // The host of the ssh command line.
        let asked = sign(&fixture, 100, &fixture.plain);
        let card = first_card(&fixture);
        assert_eq!(names(&card), ["shop"]);
        assert_eq!(card.program.name, "claude.exe");
        assert_eq!(card.chain, "ssh.exe \u{2190} bash.exe \u{2190} claude.exe");
        assert_eq!(card.kind, CardKind::Access);
        assert!(!card.needs_passphrase);
        wait_until("the signer", || {
            fixture.gate.view().cards[0].program.signer
                == Some(Signer::Signed("Test signer".to_owned()))
        });
        allow_once(&fixture, card.id);
        assert!(answer(&asked));

        // No profile has that host: every profile with the key.
        let asked = sign(&fixture, 300, &fixture.plain);
        let card = first_card(&fixture);
        assert_eq!(names(&card), ["web-01", "shop"]);
        allow_once(&fixture, card.id);
        assert!(answer(&asked));

        // The profile `penssh ssh` named, with its command; the request waits for its message.
        let asked = sign(&fixture, 200, &fixture.plain);
        std::thread::sleep(Duration::from_millis(50));
        let gate = fixture.gate.clone();
        let watched = spawn(&fixture, async move {
            gate.watch_ssh(190, 200, "web-01", Some("uptime".to_owned()))
                .await
        });
        assert_eq!(answer(&watched), SshWatch::Waiting);
        let card = first_card(&fixture);
        assert_eq!(names(&card), ["web-01"]);
        assert_eq!(card.command.as_deref(), Some("uptime"));
        assert_eq!(
            card.chain,
            "ssh.exe \u{2190} penssh-cli.exe \u{2190} bash.exe \u{2190} claude.exe"
        );
        fixture.gate.command(AccessCommand::Deny { card: card.id });
        assert!(!answer(&asked));
        assert_eq!(
            fixture.gate.ssh_outcome(200),
            Some(SshOutcome::Denied {
                program: "claude.exe".to_owned(),
                profile: "web-01".to_owned()
            })
        );
        // Only the parent of an ssh can name its profile.
        let gate = fixture.gate.clone();
        let watched = spawn(&fixture, async move {
            gate.watch_ssh(80, 100, "web-01", None).await
        });
        assert_eq!(answer(&watched), SshWatch::NotYours);
    }

    #[test]
    fn allow_deny_and_no_answer() {
        let fixture = fixture(Duration::from_secs(1));
        // Allow for 1 hour: signed now and for the next request without a card.
        let asked = sign(&fixture, 100, &fixture.plain);
        let card = first_card(&fixture);
        assert_eq!(
            fixture.toasts.0.lock().unwrap().first(),
            Some(&ToastAction::Show {
                text: "claude.exe wants to log in to shop (deploy) \u{2014} confirm in PenSSH"
                    .to_owned(),
                sound: true
            })
        );
        fixture.gate.command(AccessCommand::Allow {
            card: card.id,
            scope: AllowScope::Hour,
            passphrase: None,
            password: None,
            remember: false,
        });
        assert!(answer(&asked));
        assert!(answer(&sign(&fixture, 100, &fixture.plain)));
        assert!(fixture.gate.view().cards.is_empty());
        assert!(
            fixture.gate.log_lines()[0]
                .result
                .starts_with("used, allowed until ")
        );
        assert_eq!(
            fixture.toasts.0.lock().unwrap().last(),
            Some(&ToastAction::Remove)
        );
        // Lock all ends the grant.
        fixture.gate.command(AccessCommand::EndGrants);
        assert!(fixture.gate.view().grants.is_empty());

        // Deny: refused, and refused again at once without a card.
        let asked = sign(&fixture, 300, &fixture.plain);
        let card = first_card(&fixture);
        fixture.gate.command(AccessCommand::Deny { card: card.id });
        assert!(!answer(&asked));
        assert!(!answer(&sign(&fixture, 300, &fixture.plain)));
        assert!(fixture.gate.view().cards.is_empty());
        assert_eq!(fixture.gate.log_lines()[0].result, "denied, asked 0 s ago");

        std::thread::sleep(Duration::from_millis(600));
        // No answer: the request fails after its wait and the card stays; a late Allow once
        // counts for the next try.
        let asked = sign(&fixture, 200, &fixture.plain);
        assert!(!answer(&asked));
        let card = first_card(&fixture);
        assert!(card.stopped_waiting);
        fixture.gate.command(AccessCommand::Allow {
            card: card.id,
            scope: AllowScope::Once,
            passphrase: None,
            password: None,
            remember: false,
        });
        wait_until("the late allow", || fixture.gate.view().cards.is_empty());
        assert!(answer(&sign(&fixture, 200, &fixture.plain)));
        assert_eq!(fixture.gate.log_lines()[0].result, "used, allowed once");
    }

    #[test]
    fn a_locked_key_asks_in_the_card_and_an_allowed_program_gets_only_the_unlock() {
        let fixture = fixture(Duration::from_secs(60));
        let asked = sign(&fixture, 300, &fixture.locked);
        let card = first_card(&fixture);
        assert_eq!(names(&card), ["db"]);
        assert!(card.needs_passphrase);
        assert!(card.root);
        // A wrong passphrase keeps the card and marks it.
        fixture.gate.command(AccessCommand::Allow {
            card: card.id,
            scope: AllowScope::Hour,
            passphrase: Some(Secret::from("nope")),
            password: None,
            remember: false,
        });
        wait_until("the wrong passphrase", || {
            fixture
                .gate
                .view()
                .cards
                .first()
                .is_some_and(|card| card.wrong_passphrase && !card.checking)
        });
        fixture.gate.command(AccessCommand::Allow {
            card: card.id,
            scope: AllowScope::Hour,
            passphrase: Some(Secret::from("correct horse")),
            password: None,
            remember: false,
        });
        assert!(answer(&asked));

        // Allowed already, but the key is locked again: only the unlock prompt.
        fixture.agent.send(AgentCommand::LockAll).unwrap();
        wait_until("the lock", || {
            !fixture.gate.inner.setup.keys.has_fingerprint(
                &PrivateKey::from_openssh(ED25519_ENCRYPTED)
                    .unwrap()
                    .public_key()
                    .fingerprint(HashAlg::Sha256)
                    .to_string(),
            )
        });
        let asked = sign(&fixture, 300, &fixture.locked);
        let card = first_card(&fixture);
        assert_eq!(card.kind, CardKind::Unlock);
        fixture.gate.command(AccessCommand::Unlock {
            card: card.id,
            passphrase: Secret::from("correct horse"),
            remember: false,
        });
        assert!(answer(&asked));
        assert_eq!(fixture.gate.log_lines()[0].result, "unlocked");

        // Cancel in the unlock prompt: the key stays locked.
        fixture.agent.send(AgentCommand::LockAll).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        let asked = sign(&fixture, 300, &fixture.locked);
        let card = first_card(&fixture);
        assert_eq!(card.kind, CardKind::Unlock);
        fixture
            .gate
            .command(AccessCommand::CancelUnlock { card: card.id });
        assert!(!answer(&asked));
    }

    #[test]
    fn penssh_itself_is_never_asked() {
        let fixture = fixture(Duration::from_secs(60));
        assert!(answer(&sign(&fixture, 400, &fixture.plain)));
        // Its locked key is not unlocked behind the user's back, and nothing is asked.
        assert!(!answer(&sign(&fixture, 400, &fixture.locked)));
        assert!(fixture.gate.view().cards.is_empty());
        // A key no profile uses is never signed.
        let other = PublicKey::from_openssh(HOST_KEY)
            .unwrap()
            .to_bytes()
            .unwrap();
        assert!(!answer(&sign(&fixture, 100, &other)));
    }

    #[test]
    fn more_than_sixteen_waiting_requests_are_refused() {
        let fixture = fixture(Duration::from_secs(60));
        let waiting: Vec<_> = (0..16)
            .map(|_| sign(&fixture, 100, &fixture.plain))
            .collect();
        wait_until("sixteen requests", || {
            fixture
                .gate
                .view()
                .cards
                .first()
                .is_some_and(|card| card.requests == 16)
        });
        assert!(!answer(&sign(&fixture, 300, &fixture.plain)));
        assert_eq!(
            fixture.gate.log_lines()[0].result,
            "too many requests waiting"
        );
        // A host key is not asked about either: busy, which `penssh ssh` tells apart from Cancel.
        let host_key = |host: &'static str| {
            let gate = fixture.gate.clone();
            let key = PublicKey::from_openssh(HOST_KEY).unwrap();
            answer(&spawn(&fixture, async move {
                gate.check_host_key(210, host, 22, &key).await
            }))
        };
        assert_eq!(host_key("web-01.example.com"), ProfileHostKey::Busy);
        assert!(fixture.gate.view().host_keys.is_empty());
        // A refused host is not checked at all.
        assert_eq!(host_key("*"), ProfileHostKey::NotChecked);
        let card = first_card(&fixture);
        fixture.gate.command(AccessCommand::Deny { card: card.id });
        for asked in waiting {
            assert!(!answer(&asked));
        }
    }

    #[test]
    fn penssh_request_waits_for_the_answer_and_allow_once_covers_the_next_connection() {
        let fixture = fixture(Duration::from_secs(60));
        // The `penssh` command (190) asks for web-01.
        let gate = fixture.gate.clone();
        let started = answer(&spawn(&fixture, async move {
            gate.request_access(190, "id-web-01").await
        }));
        let Some(AccessStart::Waiting { ticket, report }) = started else {
            panic!("{started:?}");
        };
        assert_eq!(report.program, "claude.exe");
        let card = first_card(&fixture);
        fixture.gate.command(AccessCommand::Allow {
            card: card.id,
            scope: AllowScope::Once,
            passphrase: None,
            password: None,
            remember: false,
        });
        let gate = fixture.gate.clone();
        let result = answer(&spawn(&fixture, async move {
            gate.wait_ticket(ticket, Duration::from_secs(5)).await
        }));
        assert_eq!(result, AccessResult::Allowed);
        // The next connection of claude.exe to web-01 goes through without a card, once.
        let gate = fixture.gate.clone();
        let watched = spawn(&fixture, async move {
            gate.watch_ssh(190, 200, "web-01", None).await
        });
        assert!(answer(&sign(&fixture, 200, &fixture.plain)));
        assert_eq!(fixture.gate.log_lines()[0].result, "used, allowed once");
        fixture
            .processes
            .running
            .lock()
            .unwrap()
            .retain(|pid| *pid != 200);
        assert_eq!(answer(&watched), SshWatch::Ended);

        // Ready at once while a grant covers it.
        let asked = sign(&fixture, 100, &fixture.plain);
        let card = first_card(&fixture);
        fixture.gate.command(AccessCommand::Allow {
            card: card.id,
            scope: AllowScope::UntilClose,
            passphrase: None,
            password: None,
            remember: false,
        });
        assert!(answer(&asked));
        let gate = fixture.gate.clone();
        let started = answer(&spawn(&fixture, async move {
            gate.request_access(190, "id-shop").await
        }));
        assert!(
            matches!(
                started,
                Some(AccessStart::Done(ref report)) if report.result == AccessResult::Allowed
            ),
            "{started:?}"
        );
        // A profile that is gone is not answered.
        let gate = fixture.gate.clone();
        assert!(
            answer(&spawn(&fixture, async move {
                gate.request_access(190, "id-gone").await
            }))
            .is_none()
        );
    }

    fn ask_password(fixture: &Fixture, client: u32) -> std::sync::mpsc::Receiver<PasswordReply> {
        let gate = fixture.gate.clone();
        spawn(
            fixture,
            async move { gate.password(client, "id-vault").await },
        )
    }

    /// `penssh ssh` (the `penssh` command `client`) tells PenSSH it started `ssh_pid` for a
    /// profile; returns once PenSSH noted it.
    fn penssh_ssh(fixture: &Fixture, client: u32, ssh_pid: u32, host: &str, command: Option<&str>) {
        let gate = fixture.gate.clone();
        let host = host.to_owned();
        let command = command.map(str::to_owned);
        let _watch = spawn(fixture, async move {
            gate.watch_ssh(client, ssh_pid, &host, command).await
        });
        wait_until("the ssh note", || {
            fixture.gate.state().ssh_note(ssh_pid).is_some()
        });
    }

    fn vault_target() -> String {
        crate::ssh::plan::profile_password_target("id-vault")
    }

    fn saved(fixture: &Fixture) -> Option<String> {
        fixture
            .secrets
            .read(&vault_target())
            .unwrap()
            .map(|secret| secret.expose().to_owned())
    }

    fn save(fixture: &Fixture, password: &str) {
        fixture
            .secrets
            .write(&vault_target(), &Secret::from(password))
            .unwrap();
    }

    fn password_of(reply: PasswordReply) -> String {
        match reply {
            PasswordReply::Password(password) => password.expose().to_owned(),
            other => panic!("no password: {other:?}"),
        }
    }

    fn refusal_of(reply: PasswordReply) -> PasswordRefusal {
        match reply {
            PasswordReply::Refused { reason, profile } => {
                assert_eq!(profile, "vault");
                reason
            }
            other => panic!("a password was given: {other:?}"),
        }
    }

    fn no_card(fixture: &Fixture) {
        std::thread::sleep(Duration::from_millis(50));
        assert!(fixture.gate.view().cards.is_empty());
    }

    #[test]
    fn a_saved_password_goes_to_an_allowed_program_and_a_refused_one_is_asked_again() {
        let fixture = fixture(Duration::from_secs(60));
        save(&fixture, "saved-password");
        penssh_ssh(&fixture, 190, 230, "vault", Some("uptime"));
        // Not allowed yet, a password saved: 1.8 without a Password field, with the command.
        let asked = ask_password(&fixture, 231);
        let card = first_card(&fixture);
        assert_eq!(card.kind, CardKind::Access);
        assert!(!card.needs_password);
        assert!(!card.password_rejected);
        assert_eq!(names(&card), ["vault"]);
        assert_eq!(card.command.as_deref(), Some("uptime"));
        assert_eq!(card.program.name, "claude.exe");
        allow_once(&fixture, card.id);
        assert_eq!(password_of(answer(&asked)), "saved-password");

        // ssh asks again: the server refused it. The password prompt opens with the red line.
        let asked = ask_password(&fixture, 232);
        let card = first_card(&fixture);
        assert_eq!(card.kind, CardKind::Password);
        assert!(card.password_rejected);
        assert_eq!(card.title(), "Password for vault");
        // Allow does nothing on a password prompt, nor does an empty password.
        allow_once(&fixture, card.id);
        fixture.gate.command(AccessCommand::LogIn {
            card: card.id,
            password: Secret::from(""),
            remember: false,
        });
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(fixture.gate.view().cards.len(), 1);
        fixture.gate.command(AccessCommand::LogIn {
            card: card.id,
            password: Secret::from("typed-password"),
            remember: true,
        });
        assert_eq!(password_of(answer(&asked)), "typed-password");
        // Remember replaced the saved password.
        assert_eq!(saved(&fixture).as_deref(), Some("typed-password"));

        // Cancel ends this ssh's asking: its next request fails at once, without a prompt.
        let asked = ask_password(&fixture, 233);
        let card = first_card(&fixture);
        assert_eq!(card.kind, CardKind::Password);
        fixture
            .gate
            .command(AccessCommand::CancelPassword { card: card.id });
        assert_eq!(refusal_of(answer(&asked)), PasswordRefusal::NoPassword);
        assert_eq!(
            refusal_of(answer(&ask_password(&fixture, 234))),
            PasswordRefusal::NoPassword
        );
        no_card(&fixture);
        let results: Vec<String> = fixture
            .gate
            .log_lines()
            .iter()
            .map(|line| line.result.clone())
            .collect();
        assert!(
            results.contains(&"password typed".to_owned()),
            "{results:?}"
        );
        assert!(results.contains(&"cancelled".to_owned()), "{results:?}");
        // The password never reaches the log.
        assert!(
            !format!("{:?}", fixture.gate.log_lines()).contains("password-"),
            "{:?}",
            fixture.gate.log_lines()
        );
    }

    #[test]
    fn a_program_types_the_password_in_the_card_and_remember_saves_it_at_once() {
        let fixture = fixture(Duration::from_secs(60));
        penssh_ssh(&fixture, 190, 240, "vault", None);
        // Not allowed, nothing saved: 1.8c, the card has a Password field.
        let asked = ask_password(&fixture, 241);
        let card = first_card(&fixture);
        assert_eq!(card.kind, CardKind::Access);
        assert!(card.needs_password);
        // Allow without a password does nothing.
        allow_once(&fixture, card.id);
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(fixture.gate.view().cards.len(), 1);
        fixture.gate.command(AccessCommand::Allow {
            card: card.id,
            scope: AllowScope::UntilClose,
            passphrase: None,
            password: Some(Secret::from("typed-password")),
            remember: true,
        });
        assert_eq!(password_of(answer(&asked)), "typed-password");
        assert_eq!(saved(&fixture).as_deref(), Some("typed-password"));

        // Allowed and saved now: the next ssh gets it without a card.
        penssh_ssh(&fixture, 190, 230, "vault", None);
        assert_eq!(
            password_of(answer(&ask_password(&fixture, 231))),
            "typed-password"
        );
        no_card(&fixture);
    }

    #[test]
    fn a_password_saved_in_one_card_takes_the_password_field_off_the_others() {
        let fixture = fixture(Duration::from_secs(60));
        penssh_ssh(&fixture, 190, 230, "vault", None);
        penssh_ssh(&fixture, 191, 260, "vault", None);
        // claude.exe and codex.exe both wait in 1.8c for vault.
        let claude = ask_password(&fixture, 231);
        let codex = ask_password(&fixture, 261);
        wait_until("two cards", || fixture.gate.view().cards.len() == 2);
        let cards = fixture.gate.view().cards;
        assert!(cards.iter().all(|card| card.needs_password));
        let first = cards
            .iter()
            .find(|card| card.program.name == "claude.exe")
            .unwrap()
            .id;
        let second = cards
            .iter()
            .find(|card| card.program.name == "codex.exe")
            .unwrap()
            .id;

        fixture.gate.command(AccessCommand::Allow {
            card: first,
            scope: AllowScope::Once,
            passphrase: None,
            password: Some(Secret::from("typed-password")),
            remember: true,
        });
        assert_eq!(password_of(answer(&claude)), "typed-password");
        // Saved: codex.exe's card shows only its buttons, and its Allow sends the saved one.
        let view = fixture.gate.view();
        let other = view.cards.iter().find(|card| card.id == second).unwrap();
        assert!(!other.needs_password);
        allow_once(&fixture, second);
        assert_eq!(password_of(answer(&codex)), "typed-password");
    }

    #[test]
    fn a_denied_password_request_fails_again_at_once_for_the_same_ssh_only() {
        let fixture = fixture(Duration::from_secs(60));
        penssh_ssh(&fixture, 190, 240, "vault", None);
        let asked = ask_password(&fixture, 241);
        let card = first_card(&fixture);
        fixture.gate.command(AccessCommand::Deny { card: card.id });
        assert_eq!(refusal_of(answer(&asked)), PasswordRefusal::Denied);
        assert_eq!(
            refusal_of(answer(&ask_password(&fixture, 242))),
            PasswordRefusal::Denied
        );
        no_card(&fixture);

        // Its id taken by a new ssh of `penssh ssh`: the new ssh is asked about again, and
        // without the "server did not accept" line.
        std::thread::sleep(Duration::from_millis(600));
        fixture
            .gate
            .state()
            .note_ssh(240, Some(37), "id-vault", None, Instant::now());
        let asked = ask_password(&fixture, 241);
        let card = first_card(&fixture);
        assert_eq!(card.kind, CardKind::Access);
        assert!(!card.password_rejected);
        fixture.gate.command(AccessCommand::Deny { card: card.id });
        assert_eq!(refusal_of(answer(&asked)), PasswordRefusal::Denied);
    }

    #[test]
    fn only_askpass_under_the_ssh_of_penssh_ssh_for_that_profile_gets_a_password() {
        let fixture = fixture(Duration::from_secs(60));
        save(&fixture, "saved-password");
        penssh_ssh(&fixture, 190, 230, "vault", None);
        penssh_ssh(&fixture, 190, 240, "web-01", None);
        // A jump host's `ssh -W` under the ssh of `penssh ssh`, an ssh the program runs itself,
        // an ssh noted for another profile, and a program that asks the pipe itself.
        for client in [251, 110, 241, 90] {
            assert_eq!(
                refusal_of(answer(&ask_password(&fixture, client))),
                PasswordRefusal::Denied,
                "{client}"
            );
        }
        no_card(&fixture);
        let refused = fixture
            .gate
            .log_lines()
            .iter()
            .filter(|line| line.result == "refused, not asked by penssh ssh")
            .count();
        assert_eq!(refused, 4);
        // An ssh `penssh ssh` never told about waits a moment for the note, then gets nothing.
        let started = Instant::now();
        assert_eq!(
            refusal_of(answer(&ask_password(&fixture, 220))),
            PasswordRefusal::Denied
        );
        assert!(started.elapsed() >= Duration::from_millis(250));
    }

    #[test]
    fn copies_of_penssh_programs_get_no_note_and_no_password() {
        let fixture = fixture(Duration::from_secs(60));
        save(&fixture, "saved-password");
        let watch = |client: u32, ssh_pid: u32| {
            let gate = fixture.gate.clone();
            answer(&spawn(&fixture, async move {
                gate.watch_ssh(client, ssh_pid, "vault", None).await
            }))
        };
        // A copied `penssh` command, and the real one telling about a copied ssh: no note.
        assert_eq!(watch(500, 501), SshWatch::NotYours);
        assert_eq!(watch(190, 503), SshWatch::NotYours);
        assert!(fixture.gate.state().ssh_note(501).is_none());
        assert!(fixture.gate.state().ssh_note(503).is_none());
        // Even with notes, copies get no password: a whole copied chain, a copied ssh under the
        // real command, and a copied askpass under the real ssh of `penssh ssh`.
        fixture
            .gate
            .state()
            .note_ssh(501, Some(61), "id-vault", None, Instant::now());
        fixture
            .gate
            .state()
            .note_ssh(503, Some(63), "id-vault", None, Instant::now());
        penssh_ssh(&fixture, 190, 230, "vault", None);
        for client in [502, 504, 505] {
            assert_eq!(
                refusal_of(answer(&ask_password(&fixture, client))),
                PasswordRefusal::Denied,
                "{client}"
            );
        }
        no_card(&fixture);

        // A note for an earlier process with the ssh's id (another start time) does not count.
        fixture
            .gate
            .state()
            .note_ssh(240, Some(999), "id-vault", None, Instant::now());
        assert_eq!(
            refusal_of(answer(&ask_password(&fixture, 241))),
            PasswordRefusal::Denied
        );
        no_card(&fixture);
    }

    #[test]
    fn a_program_path_is_compared_as_the_same_file() {
        let folder = std::env::temp_dir().join(format!(
            "penssh-test-same-program-{}",
            crate::profiles::new_id(&[])
        ));
        std::fs::create_dir_all(folder.join("cli")).unwrap();
        let file = folder.join("cli").join("penssh-askpass.exe");
        std::fs::write(&file, b"").unwrap();
        let text = file.display().to_string();
        let trusted = Some(file.as_path());
        assert!(is_same_program(Some(&text), trusted));
        assert!(is_same_program(Some(&text.to_uppercase()), trusted));
        assert!(is_same_program(Some(&format!(r"\\?\{text}")), trusted));
        assert!(is_same_program(Some(&text.replace('\\', "/")), trusted));
        let dotted = folder
            .join("cli")
            .join("..")
            .join("cli")
            .join("penssh-askpass.exe");
        assert!(is_same_program(
            Some(&dotted.display().to_string()),
            trusted
        ));
        // Another file with the same name, an unknown path or an unknown program: not the same.
        let other = folder.join("penssh-askpass.exe");
        std::fs::write(&other, b"").unwrap();
        assert!(!is_same_program(
            Some(&other.display().to_string()),
            trusted
        ));
        assert!(!is_same_program(None, trusted));
        assert!(!is_same_program(Some(&text), None));
        // Paths that do not exist are compared as text.
        assert!(is_same_program(
            Some(r"C:\Programs\SSH.exe"),
            Some(std::path::Path::new(r"c:/programs/ssh.exe"))
        ));
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn no_answer_to_the_password_prompt_is_no_password() {
        let fixture = fixture(Duration::from_millis(300));
        save(&fixture, "saved-password");
        penssh_ssh(&fixture, 190, 230, "vault", None);
        // Allowed until PenSSH closes, then the server refuses the password: 1.8f opens and
        // nobody answers it.
        let asked = ask_password(&fixture, 231);
        let card = first_card(&fixture);
        fixture.gate.command(AccessCommand::Allow {
            card: card.id,
            scope: AllowScope::UntilClose,
            passphrase: None,
            password: None,
            remember: false,
        });
        assert_eq!(password_of(answer(&asked)), "saved-password");
        let asked = ask_password(&fixture, 232);
        assert_eq!(first_card(&fixture).kind, CardKind::Password);
        assert_eq!(refusal_of(answer(&asked)), PasswordRefusal::NoPassword);
    }

    #[test]
    fn penssh_itself_gets_only_a_saved_password_and_is_never_asked() {
        let fixture = fixture(Duration::from_secs(60));
        penssh_ssh(&fixture, 420, 421, "vault", None);
        penssh_ssh(&fixture, 420, 423, "vault", None);
        assert_eq!(
            refusal_of(answer(&ask_password(&fixture, 422))),
            PasswordRefusal::NoPassword
        );
        no_card(&fixture);
        save(&fixture, "saved-password");
        // Another ssh of PenSSH's own gets the saved password.
        assert_eq!(
            password_of(answer(&ask_password(&fixture, 424))),
            "saved-password"
        );
        no_card(&fixture);
        // A key profile is not a password profile.
        let gate = fixture.gate.clone();
        let reply = answer(&spawn(&fixture, async move {
            gate.password(424, "id-web-01").await
        }));
        assert!(
            matches!(
                reply,
                PasswordReply::Refused { reason: PasswordRefusal::NoProfile, ref profile }
                    if profile == "id-web-01"
            ),
            "{reply:?}"
        );
    }

    #[test]
    fn penssh_request_keeps_a_typed_password_for_the_next_connection() {
        let fixture = fixture(Duration::from_secs(60));
        let gate = fixture.gate.clone();
        let started = answer(&spawn(&fixture, async move {
            gate.request_access(190, "id-vault").await
        }));
        let Some(AccessStart::Waiting { ticket, .. }) = started else {
            panic!("{started:?}");
        };
        let card = first_card(&fixture);
        assert!(card.needs_password);
        fixture.gate.command(AccessCommand::Allow {
            card: card.id,
            scope: AllowScope::Once,
            passphrase: None,
            password: Some(Secret::from("typed-password")),
            remember: false,
        });
        let gate = fixture.gate.clone();
        let result = answer(&spawn(&fixture, async move {
            gate.wait_ticket(ticket, Duration::from_secs(5)).await
        }));
        assert_eq!(result, AccessResult::Allowed);
        assert_eq!(saved(&fixture), None);
        // The next connection of claude.exe gets it, once, without a card.
        penssh_ssh(&fixture, 190, 200, "vault", None);
        assert_eq!(
            password_of(answer(&ask_password(&fixture, 220))),
            "typed-password"
        );
        no_card(&fixture);
    }

    #[test]
    fn host_status_tells_what_a_program_needs_without_asking() {
        let fixture = fixture(Duration::from_secs(60));
        let status = |profile: &'static str| {
            let gate = fixture.gate.clone();
            answer(&spawn(&fixture, async move {
                gate.host_status(190, profile).await
            }))
            .unwrap()
        };
        let vault = status("id-vault");
        assert_eq!(vault.program, "claude.exe");
        assert_eq!(vault.needs, [HostNeed::Approval, HostNeed::Password]);
        assert_eq!(vault.key, None);
        let web = status("id-web-01");
        assert_eq!(web.needs, [HostNeed::Approval]);
        assert_eq!(web.key.as_deref(), Some("plain"));
        let db = status("id-db");
        assert_eq!(db.needs, [HostNeed::Approval, HostNeed::Unlock]);
        assert_eq!(db.key.as_deref(), Some("locked"));
        no_card(&fixture);

        // Allowed until PenSSH closes and the password saved: ready.
        save(&fixture, "saved-password");
        penssh_ssh(&fixture, 190, 230, "vault", None);
        let asked = ask_password(&fixture, 231);
        let card = first_card(&fixture);
        fixture.gate.command(AccessCommand::Allow {
            card: card.id,
            scope: AllowScope::UntilClose,
            passphrase: None,
            password: None,
            remember: false,
        });
        assert_eq!(password_of(answer(&asked)), "saved-password");
        assert!(status("id-vault").needs.is_empty());
        let gate = fixture.gate.clone();
        assert!(
            answer(&spawn(&fixture, async move {
                gate.host_status(190, "id-gone").await
            }))
            .is_none()
        );
    }

    #[test]
    fn penssh_ssh_with_an_old_ssh_has_the_host_key_checked_by_penssh() {
        let fixture = fixture(Duration::from_millis(400));
        let host_key = PrivateKey::from_openssh(ED25519_PLAIN).unwrap();
        let port = answer(&spawn(
            &fixture,
            crate::ssh::server_key::tests::serve(host_key.clone()),
        ));
        let local = |id: &str, port: u16, jump: &str| Profile {
            id: id.to_owned(),
            host: "127.0.0.1".to_owned(),
            port,
            proxy_jump: jump.to_owned(),
            ..profile(id, &fixture.folder.join("plain"))
        };
        // A port nobody listens on.
        let closed = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let closed_port = closed.local_addr().unwrap().port();
        drop(closed);
        fixture.gate.inner.setup.profiles.lock().unwrap().extend([
            local("id-local", port, ""),
            local("id-jumped", port, "web-01"),
            local("id-closed", closed_port, ""),
        ]);
        let check = |id: &'static str| {
            let gate = fixture.gate.clone();
            spawn(&fixture, async move {
                gate.check_profile_host_key(190, id).await
            })
        };

        // Unknown: the dialog of 1.11 for the host and port; Trust gives the line ssh reads.
        let asked = check("id-local");
        wait_until("a host key dialog", || {
            !fixture.gate.view().host_keys.is_empty()
        });
        let dialog = fixture.gate.view().host_keys[0].clone();
        assert_eq!((dialog.host.as_str(), dialog.port), ("127.0.0.1", port));
        assert_eq!(
            dialog.fingerprint,
            crate::ssh::host_keys::fingerprint(host_key.public_key())
        );
        fixture.gate.command(AccessCommand::TrustHostKey {
            card: dialog.id,
            save: true,
        });
        let line = known_hosts_line("127.0.0.1", port, host_key.public_key());
        assert_eq!(
            answer(&asked),
            ProfileHostKey::Decided(HostKeyDecision::Trusted(line.clone()))
        );
        assert!(
            line.starts_with(&format!("[127.0.0.1]:{port} ssh-ed25519 ")),
            "{line}"
        );
        // Saved: known now, no dialog.
        assert_eq!(answer(&check("id-local")), ProfileHostKey::Known);
        assert!(fixture.gate.view().host_keys.is_empty());

        // Not checked: behind a jump host, a host that cannot be reached, a profile that is gone.
        assert_eq!(answer(&check("id-jumped")), ProfileHostKey::NotChecked);
        assert_eq!(answer(&check("id-closed")), ProfileHostKey::NotChecked);
        assert_eq!(answer(&check("id-gone")), ProfileHostKey::NotChecked);
        assert!(fixture.gate.view().host_keys.is_empty());
    }

    #[test]
    fn hosts_from_ssh_lose_their_port_and_patterns_are_refused() {
        // ssh's %H: `[host]:port` for ports other than 22.
        assert_eq!(
            known_hosts_host("[web-01.example.com]:2222", 2222).as_deref(),
            Some("web-01.example.com")
        );
        assert_eq!(
            known_hosts_host("[127.0.0.1]:2222", 2222).as_deref(),
            Some("127.0.0.1")
        );
        assert_eq!(
            known_hosts_host("[fe80::1%eth0]:2222", 2222).as_deref(),
            Some("fe80::1%eth0")
        );
        assert_eq!(
            known_hosts_host("web-01.example.com", 22).as_deref(),
            Some("web-01.example.com")
        );
        assert_eq!(
            known_hosts_host("web_01-alias", 2222).as_deref(),
            Some("web_01-alias")
        );
        for bad in [
            "",
            "*",
            "*.example.com",
            "web-0?",
            "!web-01",
            "a,b",
            "@revoked",
            "web 01",
            "web-01\nevil ssh-ed25519 AAAA",
            "|1|salt|hash",
            "-oProxyCommand",
            "[web-01]:22",
            "[web-01]",
            "[[web-01]:2222]:2222",
        ] {
            assert_eq!(known_hosts_host(bad, 2222), None, "{bad:?}");
        }

        // Such a host opens no dialog and is not trusted.
        let fixture = fixture(Duration::from_millis(400));
        let key = PublicKey::from_openssh(HOST_KEY).unwrap();
        let gate = fixture.gate.clone();
        let asked = spawn(
            &fixture,
            async move { gate.host_key(210, "*", 22, &key).await },
        );
        assert_eq!(answer(&asked), Some(HostKeyDecision::NotTrusted));
        assert!(fixture.gate.view().host_keys.is_empty());
        let saved = std::fs::read_to_string(fixture.folder.join("known_hosts")).unwrap_or_default();
        assert!(saved.is_empty(), "{saved}");
    }

    #[test]
    fn host_keys_known_trusted_replaced_and_cancelled() {
        let fixture = fixture(Duration::from_millis(400));
        let key = PublicKey::from_openssh(HOST_KEY).unwrap();
        let ask = |key: PublicKey| {
            let gate = fixture.gate.clone();
            spawn(&fixture, async move {
                gate.host_key(210, "[web-01.example.com]:2222", 2222, &key)
                    .await
            })
        };
        // Unknown: the dialog; Trust with the box ticked prints the line and saves it.
        let asked = ask(key.clone());
        wait_until("a host key dialog", || {
            !fixture.gate.view().host_keys.is_empty()
        });
        let dialog = fixture.gate.view().host_keys[0].clone();
        assert!(!dialog.changed);
        assert_eq!(
            (dialog.host.as_str(), dialog.port),
            ("web-01.example.com", 2222)
        );
        assert_eq!(dialog.saved_fingerprint, None);
        assert_eq!(dialog.program, "claude.exe");
        assert_eq!(
            dialog.chain,
            "ssh.exe \u{2190} penssh-cli.exe \u{2190} bash.exe \u{2190} claude.exe"
        );
        fixture.gate.command(AccessCommand::TrustHostKey {
            card: dialog.id,
            save: true,
        });
        let line = known_hosts_line("web-01.example.com", 2222, &key);
        assert_eq!(answer(&asked), Some(HostKeyDecision::Trusted(line.clone())));
        assert!(
            line.starts_with("[web-01.example.com]:2222 ssh-ed25519 AAAA"),
            "{line}"
        );
        // Now known: nothing to ask.
        assert_eq!(answer(&ask(key.clone())), None);

        // Changed: Cancel prints nothing.
        // Keys from ssh carry no comment.
        let other = PublicKey::new(
            PrivateKey::from_openssh(ED25519_PLAIN)
                .unwrap()
                .public_key()
                .key_data()
                .clone(),
            "",
        );
        let asked = ask(other.clone());
        wait_until("a changed host key", || {
            !fixture.gate.view().host_keys.is_empty()
        });
        let dialog = fixture.gate.view().host_keys[0].clone();
        assert!(dialog.changed);
        assert_eq!(
            dialog.saved_fingerprint,
            Some(crate::ssh::host_keys::fingerprint(&key))
        );
        assert_ne!(dialog.saved_fingerprint, Some(dialog.fingerprint.clone()));
        fixture
            .gate
            .command(AccessCommand::CancelHostKey { card: dialog.id });
        assert_eq!(answer(&asked), Some(HostKeyDecision::NotTrusted));
        assert_eq!(fixture.gate.log_lines()[0].result, "cancelled");

        // No answer: ssh stops; a late Replace saves the key so the next try passes.
        let asked = ask(other.clone());
        assert_eq!(answer(&asked), Some(HostKeyDecision::NotTrusted));
        let dialog = fixture.gate.view().host_keys[0].clone();
        assert!(dialog.stopped_waiting);
        fixture.gate.command(AccessCommand::TrustHostKey {
            card: dialog.id,
            save: false,
        });
        wait_until("the replace", || fixture.gate.view().host_keys.is_empty());
        assert_eq!(fixture.gate.log_lines()[0].result, "replaced");
        let saved = std::fs::read_to_string(fixture.folder.join("known_hosts")).unwrap();
        assert_eq!(
            crate::ssh::host_keys::check(
                &fixture.folder.join("known_hosts"),
                "web-01.example.com",
                2222,
                &other
            ),
            Ok(crate::ssh::host_keys::HostKeyStatus::Known),
            "{saved}"
        );
        assert_eq!(answer(&ask(other)), None);
    }

    /// Sends one agent message and reads the answer.
    async fn agent_round(stream: &mut tokio::io::DuplexStream, message: &[u8]) -> Vec<u8> {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let length = u32::try_from(message.len()).unwrap().to_be_bytes();
        stream.write_all(&length).await.unwrap();
        stream.write_all(message).await.unwrap();
        let mut length = [0_u8; 4];
        stream.read_exact(&mut length).await.unwrap();
        let mut answer = vec![0_u8; usize::try_from(u32::from_be_bytes(length)).unwrap()];
        stream.read_exact(&mut answer).await.unwrap();
        answer
    }

    /// An `SSH_AGENTC_SIGN_REQUEST` for a key blob.
    fn sign_request(blob: &[u8]) -> Vec<u8> {
        let mut message = vec![13_u8];
        for part in [blob, b"data to sign".as_slice()] {
            message.extend_from_slice(&u32::try_from(part.len()).unwrap().to_be_bytes());
            message.extend_from_slice(part);
        }
        message.extend_from_slice(&0_u32.to_be_bytes());
        message
    }

    #[test]
    fn the_pipe_for_programs_lists_every_key_and_signs_only_when_allowed() {
        let fixture = fixture(Duration::from_secs(60));
        let slot: crate::agent::ProgramsSlot =
            Arc::new(std::sync::RwLock::new(Some(fixture.gate.clone())));
        let ring = fixture.gate.inner.setup.keys.ring();
        let (mut client, server) = tokio::io::duplex(64 * 1024);
        fixture
            .engine
            .handle()
            .spawn(crate::agent::server::serve_programs(
                server, 100, ring, slot,
            ));
        let plain = fixture.plain.clone();
        let rounds = spawn(&fixture, async move {
            let listed = agent_round(&mut client, &[11]).await;
            let denied = agent_round(&mut client, &sign_request(&plain)).await;
            let allowed = agent_round(&mut client, &sign_request(&plain)).await;
            let other = agent_round(&mut client, &[17]).await;
            (listed, denied, allowed, other)
        });
        // The first sign request waits for its card: Deny.
        let card = first_card(&fixture);
        fixture.gate.command(AccessCommand::Deny { card: card.id });
        // The second is refused at once (denied a moment ago); wait out the hold, then a new
        // request opens a card that is allowed. Requests on one connection run one by one, so
        // the second waits behind the first.
        let (listed, denied, allowed_or_refused, other) = answer(&rounds);
        assert_eq!(listed[0], 12);
        assert_eq!(&listed[1..5], &2_u32.to_be_bytes());
        assert_eq!(denied, [5]);
        assert_eq!(allowed_or_refused, [5]);
        assert_eq!(other, [5]);

        std::thread::sleep(Duration::from_millis(600));
        let ring = fixture.gate.inner.setup.keys.ring();
        let slot: crate::agent::ProgramsSlot =
            Arc::new(std::sync::RwLock::new(Some(fixture.gate.clone())));
        let (mut client, server) = tokio::io::duplex(64 * 1024);
        fixture
            .engine
            .handle()
            .spawn(crate::agent::server::serve_programs(
                server, 100, ring, slot,
            ));
        let plain = fixture.plain.clone();
        let signed = spawn(&fixture, async move {
            agent_round(&mut client, &sign_request(&plain)).await
        });
        let card = first_card(&fixture);
        allow_once(&fixture, card.id);
        assert_eq!(answer(&signed)[0], 14);

        // Without a gate nothing is listed or signed.
        let empty: crate::agent::ProgramsSlot = Arc::new(std::sync::RwLock::new(None));
        let ring = fixture.gate.inner.setup.keys.ring();
        let (mut client, server) = tokio::io::duplex(64 * 1024);
        fixture
            .engine
            .handle()
            .spawn(crate::agent::server::serve_programs(
                server, 100, ring, empty,
            ));
        let plain = fixture.plain.clone();
        let rounds = spawn(&fixture, async move {
            (
                agent_round(&mut client, &[11]).await,
                agent_round(&mut client, &sign_request(&plain)).await,
            )
        });
        let (listed, refused) = answer(&rounds);
        assert_eq!(listed, [12, 0, 0, 0, 0]);
        assert_eq!(refused, [5]);
    }
}
