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
    GrantCheck, HostKeyDecision, KeyRef, LogLine, MAX_WAITING, ProfileRef, SshOutcome, outcome_of,
    profile_names,
};
use super::alias;
use super::control::FrontRequests;
use super::process::{Requester, SystemProcesses};
use super::signer::{Signer, SignerCache};
use super::toast::ToastSink;
use crate::agent::{AgentKeys, AgentView, Notify, ProgramUnlock};
use crate::profiles::{Login, Profile};
use crate::ssh::host_keys::{self, HostKeyStatus};

/// How often the timer looks at grants, cards and keys unlocked elsewhere.
const TICK: Duration = Duration::from_millis(250);

/// How often a waiting control request looks again.
const POLL: Duration = Duration::from_millis(50);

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
            .access(&requester, profiles, Some(key.key), command, false, None)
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
            let deadline = Instant::now() + self.inner.setup.times.profile_wait;
            loop {
                let note = self.state().ssh_note(ssh_pid);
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
    /// @param requester who asks.
    /// @param profiles the profiles it is for (each must be covered).
    /// @param key the key, None for a password.
    /// @param command the remote command `penssh ssh` told.
    /// @param from_request true for `penssh request`: Allow once covers the next connection.
    /// @param opened told the ticket's card when a prompt opens (`penssh request`).
    /// @return how it ended.
    async fn access(
        &self,
        requester: &Requester,
        profiles: Vec<ProfileRef>,
        key: Option<KeyRef>,
        command: Option<String>,
        from_request: bool,
        opened: Option<oneshot::Sender<()>>,
    ) -> AccessReport {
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
        let check = self
            .state()
            .check_grants(&program_key, &profiles, Instant::now());
        let kind = match check {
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
                    None => ProgramUnlock::Unlocked,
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
                        CardKind::Unlock
                    }
                }
            }
            GrantCheck::NotAllowed => CardKind::Access,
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
    /// runs the command, and tells at once whether one opened.
    ///
    /// @param client the control pipe client's process id (the `penssh` command).
    /// @param profile_id the profile.
    /// @return the end, or a ticket while a prompt is open; None when the profile is gone or is
    ///   not a key profile.
    pub async fn request_access(&self, client: u32, profile_id: &str) -> Option<AccessStart> {
        let profile = self
            .profiles()
            .into_iter()
            .find(|profile| profile.id == profile_id)?;
        if profile.login != Login::Key {
            return None;
        }
        let catalog = self.catalog_async().await;
        let key = catalog
            .fingerprint_of(&profile.id)
            .and_then(|fingerprint| catalog.by_fingerprint(fingerprint))
            .map(|key| key.key.clone());
        let requester = self.requester(client).await;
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
        let ticket = self.state().new_ticket(Instant::now());
        let (opened_sender, opened) = oneshot::channel();
        let gate = self.clone();
        let profiles = vec![profile_ref(&profile)];
        let waiting = AccessReport {
            result: AccessResult::NoAnswer,
            program: requester.program.name.clone(),
            profile: profile.name.clone(),
            key: Some(key.name.clone()),
        };
        let task = self.inner.runtime.spawn(async move {
            let report = if requester.own {
                let result = if gate.unlock_quietly(&key).await == ProgramUnlock::Unlocked {
                    AccessResult::Allowed
                } else {
                    AccessResult::Locked
                };
                AccessReport {
                    result,
                    program: requester.program.name.clone(),
                    profile: profile.name.clone(),
                    key: Some(key.name.clone()),
                }
            } else {
                gate.access(
                    &requester,
                    profiles,
                    Some(key),
                    None,
                    true,
                    Some(opened_sender),
                )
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
    /// prompt opens for it or it ends.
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
        let parent = tokio::task::spawn_blocking(move || processes.parent_of(ssh_pid))
            .await
            .ok()
            .flatten();
        if parent != Some(client) {
            return SshWatch::NotYours;
        }
        let profiles = self.profiles();
        let Some(profile) =
            alias::find_profile(&profiles, host).and_then(|index| profiles.get(index))
        else {
            return SshWatch::NotYours;
        };
        self.state()
            .note_ssh(ssh_pid, &profile.id, command, Instant::now());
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
                remember,
            } => {
                let gate = self.clone();
                self.inner.runtime.spawn(async move {
                    gate.allow(card, scope, passphrase, remember).await;
                });
            }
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

    /// A card's Allow: unlocks first when the card has a passphrase field.
    ///
    /// @param card the card.
    /// @param scope the button.
    /// @param passphrase the typed passphrase, for a card with a passphrase field.
    /// @param remember store it in Credential Manager when it works.
    async fn allow(
        &self,
        card: u64,
        scope: super::access::AllowScope,
        passphrase: Option<crate::secrets::Secret>,
        remember: bool,
    ) {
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
        AccessStart, Gate, GateSetup, Processes, ProfileHostKey, SshWatch, known_hosts_host,
        known_hosts_line,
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
    use crate::other_programs::control::FrontRequests;
    use crate::other_programs::process::tests::FakeProcesses;
    use crate::other_programs::process::{Requester, walk};
    use crate::other_programs::signer::Signer;
    use crate::other_programs::toast::tests::RecordedToasts;
    use crate::profiles::{Login, Profile};
    use crate::secrets::Secret;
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
        FakeTable {
            table: Mutex::new(table),
            running: Mutex::new(vec![100, 200, 300, 400]),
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

    struct Fixture {
        folder: PathBuf,
        engine: Engine,
        gate: Gate,
        agent: mpsc::UnboundedSender<AgentCommand>,
        toasts: RecordedToasts,
        processes: Arc<FakeTable>,
        plain: Vec<u8>,
        locked: Vec<u8>,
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
        ];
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
