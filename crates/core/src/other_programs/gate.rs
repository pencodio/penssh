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

mod answers;
mod host_key_checks;
mod watch;

pub use host_key_checks::*;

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
mod tests;
