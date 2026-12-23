//! The built-in SSH agent: unlocked keys live only in PenSSH's memory and are served to
//! `ssh.exe` on a named pipe that only the current user can open.
//!
//! The UI reads an [`AgentSnapshot`] every frame and sends [`AgentCommand`]s; the work (reading
//! and decrypting key files, Credential Manager, the lock timer and the pipe) runs on the engine
//! thread, so the UI never waits for it. A key file is added when it is first used and is known
//! by its SHA256 fingerprint, so profiles with the same key share one unlock; nothing is written
//! to a file. See `docs/spec.md`, Milestones 5 and 10.

pub mod key_info;
pub mod keys;
pub mod list;
pub mod pipe;
pub mod public_keys;
pub mod security;
pub mod server;
pub(crate) mod state;
mod task;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use russh::keys::ssh_key::{HashAlg, PrivateKey};
use tokio::sync::mpsc;

pub use crate::settings::LockAfter;
pub use server::{KeyRing, ServedKey};

use crate::engine::Engine;
use crate::secrets::Secret;

/// Called after the snapshot changed, so the UI draws again.
pub type Notify = Arc<dyn Fn() + Send + Sync>;

/// Whether the pipe is open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentStatus {
    /// The engine has not opened the pipe yet.
    Starting,
    /// Serving keys on the pipe.
    Running,
    /// The pipe could not be created; the text says why.
    NotRunning(String),
}

/// Whether a key is unlocked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyState {
    Locked,
    /// Unlocked; it locks itself at `locks_at`, or never when None.
    Unlocked {
        locks_at: Option<Instant>,
    },
}

/// One key of the agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyView {
    /// The path as first used (`~` form); it names the key in commands.
    pub id: String,
    /// The file name: `servers_ed25519`.
    pub name: String,
    /// The path as shown: `~/.ssh/servers_ed25519`.
    pub path: String,
    /// The type chip: "ED25519", "RSA 4096 · PPK v3"; None when unknown.
    pub type_label: Option<String>,
    /// The SHA256 fingerprint, shortened in the middle; None when unknown.
    pub fingerprint: Option<String>,
    /// The whole SHA256 fingerprint (`SHA256:…`) that identifies the key; None when unknown.
    pub sha256: Option<String>,
    /// The key file's full path.
    pub file: PathBuf,
    pub state: KeyState,
    /// The warnings under the key, in order.
    pub warnings: Vec<String>,
    /// False for a file that cannot be read.
    pub can_unlock: bool,
}

impl KeyView {
    /// The minutes until the key locks itself, rounded up.
    ///
    /// @param now the current time.
    /// @return the minutes, or None for a locked key or one that never locks.
    pub fn minutes_left(&self, now: Instant) -> Option<u64> {
        match self.state {
            KeyState::Unlocked {
                locks_at: Some(locks_at),
            } => Some(minutes_rounded_up(locks_at.saturating_duration_since(now))),
            _ => None,
        }
    }
}

/// Whole minutes, rounded up: 61 seconds is 2 minutes.
///
/// @param time the time left.
/// @return the minutes.
pub fn minutes_rounded_up(time: Duration) -> u64 {
    let seconds = time.as_secs() + u64::from(time.subsec_nanos() > 0);
    seconds.div_ceil(60)
}

/// The open Unlock key dialog (screens 1.3b and 1.3c, and 1.6 and 1.6b before a terminal).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnlockPrompt {
    /// The key id.
    pub key: String,
    /// The file name, for the title.
    pub name: String,
    /// The path as shown.
    pub path: String,
    /// The type chip text, when known.
    pub type_label: Option<String>,
    /// The last passphrase was wrong (screens 1.3c, 1.6b).
    pub wrong: bool,
    /// A passphrase is being checked.
    pub checking: bool,
    /// The profile whose terminal waits for this key (screen 1.6), or None for a request without a terminal.
    pub profile: Option<String>,
}

/// A terminal that waits for its profile's key (docs/spec.md, Milestone 10, "Using a key").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalRequest {
    /// Picked by the UI, to match the outcome with its terminal.
    pub id: u64,
    /// The profile's key file, full path.
    pub key_file: PathBuf,
    /// The profile's name, for the passphrase dialog.
    pub profile: String,
}

/// How a terminal request ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalOutcome {
    /// The key is unlocked in the agent: start the terminal with `-i <identity_file>`. That is
    /// the key's public key file, or the private key file when no public file could be written
    /// (then `ssh.exe` reads the public part from it, or from its `.pub`).
    Ready { identity_file: PathBuf },
    /// The key file is gone or cannot be read: the reason ("File not found").
    Failed(String),
    /// Cancel or Escape in the passphrase dialog: no terminal.
    Cancelled,
}

/// Everything the status bar, the profile dialog and the passphrase dialog show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentSnapshot {
    /// The agent pipe for other programs: `\\.\pipe\penssh-agent-<user>`.
    pub pipe_name: String,
    /// The agent pipe of PenSSH's own terminals: `<pipe_name>-<16 hex digits>`, new at each
    /// start (docs/spec.md, Milestone 11, "Two agent pipes").
    pub terminal_pipe_name: String,
    pub status: AgentStatus,
    pub lock_after: LockAfter,
    pub keys: Vec<KeyView>,
    /// The dialog asking for a passphrase, when open.
    pub prompt: Option<UnlockPrompt>,
    /// A problem of the agent (Credential Manager, a public key file, a pipe that stopped),
    /// shown in the main window banner.
    pub message: Option<String>,
    /// The terminals' pipe stopped while the pipe for other programs still serves: new
    /// terminals get no `IdentityAgent`.
    pub terminal_pipe_stopped: bool,
}

impl AgentSnapshot {
    /// An empty snapshot before the engine has started.
    ///
    /// @param pipe_name the agent pipe for other programs.
    /// @param terminal_pipe_name the agent pipe of PenSSH's own terminals.
    /// @return the snapshot.
    pub fn starting(pipe_name: &str, terminal_pipe_name: &str) -> AgentSnapshot {
        AgentSnapshot {
            pipe_name: pipe_name.to_owned(),
            terminal_pipe_name: terminal_pipe_name.to_owned(),
            status: AgentStatus::Starting,
            lock_after: LockAfter::default(),
            keys: Vec::new(),
            prompt: None,
            message: None,
            terminal_pipe_stopped: false,
        }
    }

    /// How many keys are unlocked.
    ///
    /// @return the count.
    pub fn unlocked_count(&self) -> usize {
        // Two files with the same key are one unlocked key.
        let mut seen: Vec<&str> = Vec::new();
        for key in &self.keys {
            if !matches!(key.state, KeyState::Unlocked { .. }) {
                continue;
            }
            let name = key.sha256.as_deref().unwrap_or(&key.id);
            if !seen.contains(&name) {
                seen.push(name);
            }
        }
        seen.len()
    }

    /// The pipe for the `IdentityAgent` of PenSSH's own terminals, while the agent runs. Other
    /// programs use `pipe_name`.
    ///
    /// @return the terminal pipe's name, or None when the agent does not run or that pipe
    ///   stopped.
    pub fn terminal_pipe(&self) -> Option<&str> {
        match self.status {
            AgentStatus::Running if !self.terminal_pipe_stopped => Some(&self.terminal_pipe_name),
            _ => None,
        }
    }

    /// Tells whether a profile's key is unlocked: the state chip of the profile dialog's key.
    /// The key is found by its fingerprint, or by its file when the fingerprint is not known
    /// before unlocking (an encrypted PEM key without a `.pub`).
    ///
    /// @param fingerprint the SHA256 fingerprint (`SHA256:…`) from the key info, if known.
    /// @param file the key file's full path.
    /// @return true when that key is unlocked.
    pub fn is_unlocked(&self, fingerprint: Option<&str>, file: &Path) -> bool {
        let wanted_file = file.display().to_string().to_lowercase();
        self.keys.iter().any(|key| {
            let same_key = match fingerprint {
                Some(fingerprint) => key.sha256.as_deref() == Some(fingerprint),
                None => key.file.display().to_string().to_lowercase() == wanted_file,
            };
            same_key && matches!(key.state, KeyState::Unlocked { .. })
        })
    }
}

/// What the UI asks the agent to do.
#[derive(Debug, Clone)]
pub enum AgentCommand {
    /// Add a key file (once; a file with the same key as one already added counts as that one)
    /// and unlock it, unless that key is unlocked already.
    AddAndUnlock(PathBuf),
    /// Make a profile's key ready for a terminal: unlocked already, or unlocked without a
    /// dialog (no passphrase, or the saved one works), or by the passphrase dialog (1.6). The
    /// outcome comes back through [`KeyAgent::take_terminal_outcomes`].
    UnlockForTerminal(TerminalRequest),
    /// Unlock a key on the list: at once without a passphrase, else with the stored passphrase,
    /// else by opening the Unlock key dialog.
    Unlock(String),
    /// The passphrase typed in the Unlock key dialog.
    SubmitPassphrase {
        key: String,
        passphrase: Secret,
        /// Store it in Credential Manager when it works.
        remember: bool,
    },
    /// Cancel or Escape in the Unlock key dialog.
    CancelPrompt,
    /// Wipe one key from memory.
    Lock(String),
    /// Wipe every key from memory.
    LockAll,
    /// Lock a key, take it off the list and delete its stored passphrase.
    Remove(String),
    /// Change the lock time.
    SetLockAfter(LockAfter),
    /// Add a key file (once) that an SFTP window unlocked, already decrypted.
    AddUnlocked { path: PathBuf, key: UnlockedKey },
    /// Unlock a key for another program (docs/spec.md, Milestone 11, "Access control"), without
    /// the agent's own dialog: with no passphrase it unlocks only a key without one, or with
    /// its saved passphrase; with one it tries that passphrase. The answer comes back on
    /// `reply`.
    UnlockForProgram {
        key_file: PathBuf,
        passphrase: Option<Secret>,
        /// Store the passphrase in Credential Manager when it works.
        remember: bool,
        reply: ProgramReply,
    },
}

/// How an unlock for another program ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProgramUnlock {
    /// The key is unlocked (or was already).
    Unlocked,
    /// It needs a passphrase the user has to type (none given, and no saved one works).
    NeedsPassphrase,
    /// The typed passphrase is wrong.
    WrongPassphrase,
    /// The key file cannot be read: the reason.
    Unreadable(String),
}

/// Where the agent answers an [`AgentCommand::UnlockForProgram`]; it can be answered once.
#[derive(Clone)]
pub struct ProgramReply(Arc<Mutex<Option<tokio::sync::oneshot::Sender<ProgramUnlock>>>>);

impl ProgramReply {
    /// Makes a reply slot and the receiver of its answer.
    ///
    /// @return the slot and the receiver.
    pub fn new() -> (ProgramReply, tokio::sync::oneshot::Receiver<ProgramUnlock>) {
        let (sender, receiver) = tokio::sync::oneshot::channel();
        (ProgramReply(Arc::new(Mutex::new(Some(sender)))), receiver)
    }

    /// Answers; a second answer, or one nobody waits for any more, is dropped.
    ///
    /// @param answer how the unlock ended.
    pub fn send(&self, answer: ProgramUnlock) {
        let sender = match self.0.lock() {
            Ok(mut slot) => slot.take(),
            Err(poisoned) => poisoned.into_inner().take(),
        };
        if let Some(sender) = sender {
            let _ = sender.send(answer);
        }
    }
}

impl std::fmt::Debug for ProgramReply {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("ProgramReply")
    }
}

/// Where the agent pipe for other programs finds the gate that decides who may sign
/// (`other_programs::gate`). Until PenSSH sets it, the pipe lists no keys and signs nothing.
pub type ProgramsSlot = Arc<std::sync::RwLock<Option<crate::other_programs::gate::Gate>>>;

/// A key decrypted outside the main window (by an SFTP window), handed to the agent. It never
/// prints its secret part.
#[derive(Clone)]
pub struct UnlockedKey(pub Arc<PrivateKey>);

impl std::fmt::Debug for UnlockedKey {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("UnlockedKey(hidden)")
    }
}

/// What an SFTP window may use of the agent: the unlocked keys, in memory, and a way to hand it
/// a key the window unlocked.
#[derive(Clone)]
pub struct AgentKeys {
    ring: KeyRing,
    commands: Option<mpsc::UnboundedSender<AgentCommand>>,
}

impl AgentKeys {
    /// Keys that only the given ring holds, with no agent behind them (tests, fixtures).
    ///
    /// @param keys the unlocked keys and their names.
    /// @return the access.
    pub fn fixed(keys: Vec<ServedKey>) -> AgentKeys {
        AgentKeys {
            ring: Arc::new(std::sync::RwLock::new(keys)),
            commands: None,
        }
    }

    /// The keys unlocked right now.
    ///
    /// @return copies of the served keys.
    pub fn unlocked(&self) -> Vec<ServedKey> {
        match self.ring.read() {
            Ok(keys) => keys.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        }
    }

    /// Tells whether a key is unlocked right now.
    ///
    /// @param fingerprint the SHA256 fingerprint: `SHA256:…`.
    /// @return true when the agent holds a key with that fingerprint.
    pub fn has_fingerprint(&self, fingerprint: &str) -> bool {
        self.unlocked().iter().any(|served| {
            served
                .key
                .public_key()
                .fingerprint(HashAlg::Sha256)
                .to_string()
                == fingerprint
        })
    }

    /// Keys that the given ring holds, with commands going to a channel the caller reads (tests
    /// that play the agent).
    ///
    /// @param keys the unlocked keys.
    /// @param commands where the commands go.
    /// @return the access and the shared ring.
    pub fn with_commands(
        keys: Vec<ServedKey>,
        commands: mpsc::UnboundedSender<AgentCommand>,
    ) -> (AgentKeys, KeyRing) {
        let ring: KeyRing = Arc::new(std::sync::RwLock::new(keys));
        (
            AgentKeys {
                ring: ring.clone(),
                commands: Some(commands),
            },
            ring,
        )
    }

    /// Access to a ring and a command channel (tests that run an agent core themselves).
    ///
    /// @param ring the unlocked keys.
    /// @param commands where the commands go.
    /// @return the access.
    #[cfg(test)]
    pub(crate) fn from_parts(
        ring: KeyRing,
        commands: mpsc::UnboundedSender<AgentCommand>,
    ) -> AgentKeys {
        AgentKeys {
            ring,
            commands: Some(commands),
        }
    }

    /// The shared ring of unlocked keys.
    ///
    /// @return the ring.
    pub fn ring(&self) -> KeyRing {
        self.ring.clone()
    }

    /// Asks the agent to unlock a key for another program (see
    /// [`AgentCommand::UnlockForProgram`]).
    ///
    /// @param key_file the key file.
    /// @param passphrase the typed passphrase, or None to unlock without asking.
    /// @param remember store a working passphrase in Credential Manager.
    /// @return how it ended; NeedsPassphrase when there is no agent behind this access.
    pub async fn unlock_for_program(
        &self,
        key_file: PathBuf,
        passphrase: Option<Secret>,
        remember: bool,
    ) -> ProgramUnlock {
        let Some(commands) = self.commands.as_ref() else {
            return ProgramUnlock::NeedsPassphrase;
        };
        let (reply, answer) = ProgramReply::new();
        let sent = commands.send(AgentCommand::UnlockForProgram {
            key_file,
            passphrase,
            remember,
            reply,
        });
        if sent.is_err() {
            return ProgramUnlock::NeedsPassphrase;
        }
        answer.await.unwrap_or(ProgramUnlock::NeedsPassphrase)
    }

    /// Hands the agent a key decrypted elsewhere. A key the agent already holds (the same
    /// fingerprint, under any path) is not added again.
    ///
    /// @param path the key file.
    /// @param key the decrypted key.
    pub fn add_unlocked(&self, path: PathBuf, key: Arc<PrivateKey>) {
        if let Some(commands) = self.commands.as_ref() {
            // The engine only stops when the app closes, so a failed send changes nothing.
            let _ = commands.send(AgentCommand::AddUnlocked {
                path,
                key: UnlockedKey(key),
            });
        }
    }
}

/// Where the engine publishes the agent's snapshot: a new one is built only when the agent
/// changes, so readers share it instead of copying it.
pub(crate) type SharedSnapshot = Arc<Mutex<Arc<AgentSnapshot>>>;

/// Makes a published snapshot.
///
/// @param snapshot the first snapshot.
/// @return the shared slot.
fn shared_snapshot(snapshot: AgentSnapshot) -> SharedSnapshot {
    Arc::new(Mutex::new(Arc::new(snapshot)))
}

/// The snapshot published now.
///
/// @param shared the shared slot.
/// @return the snapshot, shared (no copy is made).
fn published(shared: &SharedSnapshot) -> Arc<AgentSnapshot> {
    match shared.lock() {
        Ok(snapshot) => snapshot.clone(),
        Err(poisoned) => poisoned.into_inner().clone(),
    }
}

/// Reads the agent's snapshot from any thread; it can change nothing.
#[derive(Clone)]
pub struct AgentView {
    shared: SharedSnapshot,
}

impl AgentView {
    /// A view of a fixed snapshot (tests).
    ///
    /// @param snapshot what to show.
    /// @return the view.
    pub fn fixed(snapshot: AgentSnapshot) -> AgentView {
        AgentView {
            shared: shared_snapshot(snapshot),
        }
    }

    /// The current state.
    ///
    /// @return a copy of the snapshot.
    pub fn snapshot(&self) -> AgentSnapshot {
        AgentSnapshot::clone(&published(&self.shared))
    }

    /// The current state without copying it: cheap enough for every frame.
    ///
    /// @return the snapshot, shared.
    pub fn shared(&self) -> Arc<AgentSnapshot> {
        published(&self.shared)
    }
}

/// What other programs' access control needs of the agent: its snapshot, its keys and the slot
/// where the pipe for other programs finds its gate.
#[derive(Clone)]
pub struct AgentLink {
    pub view: AgentView,
    pub keys: AgentKeys,
    pub programs: ProgramsSlot,
}

impl AgentLink {
    /// A link to a fixed snapshot with no keys and no agent behind it (tests).
    ///
    /// @param snapshot what the snapshot shows.
    /// @return the link.
    pub fn fixed(snapshot: AgentSnapshot) -> AgentLink {
        AgentLink {
            view: AgentView::fixed(snapshot),
            keys: AgentKeys::fixed(Vec::new()),
            programs: Arc::new(std::sync::RwLock::new(None)),
        }
    }
}

fn clear_ring(ring: &KeyRing) {
    match ring.write() {
        Ok(mut keys) => keys.clear(),
        Err(poisoned) => poisoned.into_inner().clear(),
    }
}

/// The outcomes of terminal requests, shared by the engine and the UI.
pub type TerminalOutcomes = Arc<Mutex<Vec<(u64, TerminalOutcome)>>>;

/// The UI's handle on the agent.
pub struct KeyAgent {
    shared: SharedSnapshot,
    /// The unlocked keys, shared with the engine.
    ring: KeyRing,
    /// How terminal requests ended, not yet taken by the UI.
    outcomes: TerminalOutcomes,
    /// None for a fixed snapshot (fixtures and tests).
    commands: Option<mpsc::UnboundedSender<AgentCommand>>,
    /// Commands sent to a fixed snapshot, for tests.
    sent: Vec<AgentCommand>,
    /// The gate of the agent pipe for other programs, set by `OtherPrograms`.
    programs: ProgramsSlot,
}

impl KeyAgent {
    /// Starts the agent on the engine thread with no keys: creates the pipe and serves it.
    ///
    /// @param engine the engine thread.
    /// @param lock_after how long a key stays unlocked (`settings.toml`).
    /// @param notify called after each change of the snapshot.
    /// @return the handle.
    pub fn start(engine: &Engine, lock_after: LockAfter, notify: Notify) -> KeyAgent {
        KeyAgent::start_with_pipe(
            engine,
            lock_after,
            &pipe::pipe_name(),
            crate::paths::public_keys_dir(),
            notify,
        )
    }

    /// Starts the agent with a given pipe name and public key folder (tests use their own).
    ///
    /// @param engine the engine thread.
    /// @param lock_after how long a key stays unlocked.
    /// @param pipe_name the pipe name.
    /// @param public_dir where public key files for terminals go, or None when unknown.
    /// @param notify called after each change of the snapshot.
    /// @return the handle.
    pub fn start_with_pipe(
        engine: &Engine,
        lock_after: LockAfter,
        pipe_name: &str,
        public_dir: Option<PathBuf>,
        notify: Notify,
    ) -> KeyAgent {
        let terminal_pipe = crate::pipe_names::terminal_pipe_for(pipe_name);
        let mut starting = AgentSnapshot::starting(pipe_name, &terminal_pipe);
        starting.lock_after = lock_after;
        let shared = shared_snapshot(starting);
        let (sender, receiver) = mpsc::unbounded_channel();
        let core = state::AgentCore::new(lock_after, crate::paths::home_dir(), true)
            .with_public_dir(public_dir)
            .with_terminal_pipe(terminal_pipe);
        let ring = core.ring();
        let outcomes = core.outcomes();
        let programs: ProgramsSlot = Arc::new(std::sync::RwLock::new(None));
        engine.handle().spawn(task::run(
            core,
            receiver,
            shared.clone(),
            pipe_name.to_owned(),
            programs.clone(),
            notify,
        ));
        KeyAgent {
            shared,
            ring,
            outcomes,
            commands: Some(sender),
            sent: Vec::new(),
            programs,
        }
    }

    /// What other programs' access control needs of the agent.
    ///
    /// @return the link.
    pub fn link(&self) -> AgentLink {
        AgentLink {
            view: self.view(),
            keys: self.keys(),
            programs: self.programs.clone(),
        }
    }

    /// Where the agent pipe for other programs finds its gate.
    ///
    /// @return the shared slot.
    pub fn programs_slot(&self) -> ProgramsSlot {
        self.programs.clone()
    }

    /// A handle that only shows a given snapshot: nothing is read, unlocked or served.
    ///
    /// @param snapshot what to show.
    /// @return the handle.
    pub fn fixed(snapshot: AgentSnapshot) -> KeyAgent {
        KeyAgent {
            shared: shared_snapshot(snapshot),
            ring: Arc::new(std::sync::RwLock::new(Vec::new())),
            outcomes: Arc::new(Mutex::new(Vec::new())),
            commands: None,
            sent: Vec::new(),
            programs: Arc::new(std::sync::RwLock::new(None)),
        }
    }

    /// Takes the outcomes of terminal requests that ended since the last call.
    ///
    /// @return the request ids and their outcomes, in order.
    pub fn take_terminal_outcomes(&self) -> Vec<(u64, TerminalOutcome)> {
        match self.outcomes.lock() {
            Ok(mut outcomes) => std::mem::take(&mut *outcomes),
            Err(poisoned) => std::mem::take(&mut *poisoned.into_inner()),
        }
    }

    /// Ends a terminal request of a fixed snapshot, as the engine would (design preview and
    /// tests).
    ///
    /// @param id the request id.
    /// @param outcome how it ended.
    pub fn end_fixed_request(&self, id: u64, outcome: TerminalOutcome) {
        if self.commands.is_some() {
            return;
        }
        if let Ok(mut outcomes) = self.outcomes.lock() {
            outcomes.push((id, outcome));
        }
    }

    /// What SFTP windows may use: the unlocked keys and adding a key they unlocked.
    ///
    /// @return the access.
    pub fn keys(&self) -> AgentKeys {
        AgentKeys {
            ring: self.ring.clone(),
            commands: self.commands.clone(),
        }
    }

    /// A reader of the snapshot for other threads (the control pipe's status answer).
    ///
    /// @return the reader.
    pub fn view(&self) -> AgentView {
        AgentView {
            shared: self.shared.clone(),
        }
    }

    /// The current state, shared: a new snapshot is built only when the agent changes, so this
    /// is cheap enough for every frame.
    ///
    /// @return the snapshot.
    pub fn snapshot(&self) -> Arc<AgentSnapshot> {
        published(&self.shared)
    }

    /// Changes a fixed snapshot (design preview and tests).
    ///
    /// @param change what to change.
    pub fn edit_fixed(&self, change: impl FnOnce(&mut AgentSnapshot)) {
        if self.commands.is_some() {
            return;
        }
        if let Ok(mut snapshot) = self.shared.lock() {
            change(Arc::make_mut(&mut snapshot));
        }
    }

    /// Sends a command to the engine.
    ///
    /// @param command the command.
    pub fn send(&mut self, command: AgentCommand) {
        match self.commands.as_ref() {
            // The engine only stops when the app closes, so a failed send changes nothing.
            Some(sender) => {
                let _ = sender.send(command);
            }
            None => self.sent.push(command),
        }
    }

    /// Wipes every unlocked key at once, whoever still holds the ring. Call it when the engine has
    /// stopped: until then a running unlock can add a key again.
    pub fn wipe_keys(&self) {
        clear_ring(&self.ring);
    }

    /// The commands sent to a fixed snapshot.
    ///
    /// @return the commands in order.
    pub fn sent(&self) -> &[AgentCommand] {
        &self.sent
    }
}

#[cfg(test)]
mod tests {
    use super::{AgentKeys, AgentSnapshot, KeyState, KeyView, ServedKey, minutes_rounded_up};
    use russh::keys::ssh_key::HashAlg;
    use std::time::{Duration, Instant};

    #[test]
    fn minutes_round_up() {
        assert_eq!(minutes_rounded_up(Duration::from_secs(0)), 0);
        assert_eq!(minutes_rounded_up(Duration::from_millis(400)), 1);
        assert_eq!(minutes_rounded_up(Duration::from_secs(60)), 1);
        assert_eq!(minutes_rounded_up(Duration::from_secs(61)), 2);
        assert_eq!(minutes_rounded_up(Duration::from_secs(47 * 60 + 1)), 48);
    }

    #[test]
    fn counts_unlocked_keys_and_minutes_left() {
        let now = Instant::now();
        let key = |state| KeyView {
            id: "k".to_owned(),
            name: "k".to_owned(),
            path: "k".to_owned(),
            type_label: None,
            fingerprint: None,
            sha256: None,
            file: std::path::PathBuf::from("k"),
            state,
            warnings: Vec::new(),
            can_unlock: true,
        };
        let mut snapshot = AgentSnapshot::starting("pipe", "pipe-terminal");
        snapshot.keys = vec![
            key(KeyState::Locked),
            key(KeyState::Unlocked {
                locks_at: Some(now + Duration::from_secs(12 * 60 - 30)),
            }),
            key(KeyState::Unlocked { locks_at: None }),
        ];
        for (index, key) in snapshot.keys.iter_mut().enumerate() {
            key.id = format!("k{index}");
        }
        assert_eq!(snapshot.unlocked_count(), 2);
        // Two files with the same key count once.
        let mut twins = snapshot.clone();
        for key in &mut twins.keys {
            key.sha256 = Some("SHA256:same".to_owned());
        }
        assert_eq!(twins.unlocked_count(), 1);
        assert_eq!(snapshot.keys[0].minutes_left(now), None);
        assert_eq!(snapshot.keys[1].minutes_left(now), Some(12));
        assert_eq!(snapshot.keys[2].minutes_left(now), None);
        assert_eq!(snapshot.terminal_pipe(), None);
        let mut running = snapshot.clone();
        running.status = super::AgentStatus::Running;
        assert_eq!(running.terminal_pipe(), Some("pipe-terminal"));
    }

    #[test]
    fn unlocked_keys_are_found_by_fingerprint() {
        let key = crate::agent::keys::unlock(crate::agent::keys::tests::ED25519_PLAIN, false, None)
            .unwrap();
        let fingerprint = key.public_key().fingerprint(HashAlg::Sha256).to_string();
        let served = ServedKey::new(std::sync::Arc::new(key), "plain").unwrap();
        let keys = AgentKeys::fixed(vec![served]);
        assert!(keys.has_fingerprint(&fingerprint));
        assert!(!keys.has_fingerprint("SHA256:someone-else"));
        assert!(!AgentKeys::fixed(Vec::new()).has_fingerprint(&fingerprint));
    }
}
