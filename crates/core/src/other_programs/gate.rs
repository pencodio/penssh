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
mod changes;
mod host_key_checks;
mod key_files;
mod processes;
mod requests;
mod watch;

use changes::{Changes, StateGuard, ViewCache};
use key_files::KeyFileCache;

pub use processes::*;

pub use host_key_checks::*;

/// How often the timer looks at open prompts (their wait, and keys unlocked elsewhere).
const TICK: Duration = Duration::from_millis(250);

/// The askpass helper of `penssh ssh`, the only program that gets passwords.
const ASKPASS_EXE: &str = "penssh-askpass.exe";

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

/// The gate for something that the gate itself holds.
pub(super) struct WeakGate(Weak<Inner>);

impl WeakGate {
    pub(super) fn upgrade(&self) -> Option<Gate> {
        self.0.upgrade().map(|inner| Gate { inner })
    }
}

struct Inner {
    setup: GateSetup,
    state: Mutex<AccessState>,
    signers: SignerCache,
    runtime: tokio::runtime::Handle,
    /// What a change to the state wakes; shared with the timer, which holds no gate.
    changes: Arc<Changes>,
    /// The view and log the UI read last.
    views: ViewCache,
    /// The profiles' key files, read again only when they change.
    key_files: KeyFileCache,
}

impl Drop for Inner {
    fn drop(&mut self) {
        // The timer may sleep with nothing to wait for: it wakes, finds the gate gone and ends.
        self.changes.timer.notify_one();
    }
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
                changes: Arc::new(Changes::default()),
                views: ViewCache::default(),
                key_files: KeyFileCache::default(),
            }),
        };
        let weak = Arc::downgrade(&gate.inner);
        runtime.spawn(tick_loop(weak, gate.inner.changes.clone()));
        gate
    }

    pub(super) fn downgrade(&self) -> WeakGate {
        WeakGate(Arc::downgrade(&self.inner))
    }

    /// The state, locked. A use that can change it wakes the waiting requests and the timer.
    ///
    /// @return the guard.
    fn state(&self) -> StateGuard<'_> {
        changes::lock_state(&self.inner.state, &self.inner.changes)
    }

    /// Tells the toast and the UI about a change.
    fn changed(&self) {
        let toast = self.state().toast_change();
        if let Some(action) = toast {
            self.inner.setup.toasts.act(action);
        }
        (self.inner.setup.notify)();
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

    /// The id and key file of every key profile.
    ///
    /// @return the pairs, in the profiles' order.
    fn key_profiles(&self) -> Vec<(String, String)> {
        let profiles = match self.inner.setup.profiles.lock() {
            Ok(profiles) => profiles,
            Err(poisoned) => poisoned.into_inner(),
        };
        profiles
            .iter()
            .filter(|profile| profile.login == Login::Key && !profile.key_file.trim().is_empty())
            .map(|profile| (profile.id.clone(), profile.key_file.trim().to_owned()))
            .collect()
    }

    /// The keys of every key profile. Key files are read only when they changed since the last
    /// time (see [`KeyFileCache`]); still, run it off the async tasks.
    ///
    /// @return the catalog.
    fn catalog(&self) -> Catalog {
        let setup = &self.inner.setup;
        let mut catalog = Catalog::default();
        for (profile_id, key_file) in self.key_profiles() {
            let file = crate::paths::expand_tilde(&key_file, setup.home.as_deref());
            let facts = self.inner.key_files.facts(&file);
            let type_label = facts.type_label;
            // An encrypted PEM key without a `.pub` shows its public part once unlocked.
            let public = facts.public.or_else(|| {
                let snapshot = setup.agent.shared();
                let fingerprint = snapshot
                    .keys
                    .iter()
                    .find(|key| key.file == file)
                    .and_then(|key| key.sha256.clone())?;
                setup
                    .keys
                    .unlocked()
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
            catalog.uses.push((profile_id, fingerprint.clone()));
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
            // Only an ssh that `penssh ssh` started gets its note waited for.
            let deadline = if requester.started_by_penssh {
                Instant::now() + self.inner.setup.times.profile_wait
            } else {
                Instant::now()
            };
            let note = self.wait_for_note(ssh_pid, started, deadline).await;
            if let Some((profile_id, command)) = note {
                let named = profiles
                    .iter()
                    .find(|profile| profile.id == profile_id && uses_key(profile));
                if let Some(profile) = named {
                    return (vec![profile_ref(profile)], command);
                }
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

    /// One step of the timer. It locks the state without marking a change, and marks one (without
    /// waking itself) only when something changed.
    fn tick(&self) {
        let now = Instant::now();
        let mut changed = self.state_unmarked().tick(now);
        // A key unlocked elsewhere (the main window, another card) clears the passphrase fields.
        let locked = self.state_unmarked().locked_fingerprints();
        for fingerprint in locked {
            if self.inner.setup.keys.has_fingerprint(&fingerprint) {
                self.state_unmarked().key_unlocked(&fingerprint);
                changed = true;
            }
        }
        if changed {
            let toast = self.state_unmarked().toast_change();
            self.inner.changes.mark(false);
            if let Some(action) = toast {
                self.inner.setup.toasts.act(action);
            }
            (self.inner.setup.notify)();
        }
    }

    /// The state, locked without counting a change: only for the timer, which marks its changes
    /// itself.
    ///
    /// @return the guard.
    fn state_unmarked(&self) -> MutexGuard<'_, AccessState> {
        match self.inner.state.lock() {
            Ok(state) => state,
            Err(poisoned) => poisoned.into_inner(),
        }
    }
}

/// The timer: runs while the gate lives, but only while something can expire. It sleeps until
/// the state's next deadline (every [`TICK`] while a prompt is open) and is woken by every change
/// of the state, which may bring a nearer deadline.
///
/// @param inner the gate, weakly.
/// @param changes what wakes the timer.
async fn tick_loop(inner: Weak<Inner>, changes: Arc<Changes>) {
    loop {
        let next = {
            let Some(strong) = inner.upgrade() else {
                return;
            };
            let gate = Gate { inner: strong };
            gate.state_unmarked().next_tick(Instant::now(), TICK)
        };
        match next {
            None => changes.timer.notified().await,
            Some(at) => {
                tokio::select! {
                    () = changes.timer.notified() => {}
                    () = tokio::time::sleep_until(tokio::time::Instant::from_std(at)) => {}
                }
            }
        }
        let Some(inner) = inner.upgrade() else {
            return;
        };
        Gate { inner }.tick();
    }
}

#[cfg(test)]
mod tests;
