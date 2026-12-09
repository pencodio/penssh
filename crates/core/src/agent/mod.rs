//! The built-in SSH agent: keys unlocked on the Keys page live only in PenSSH's memory and are
//! served to `ssh.exe` on a named pipe that only the current user can open.
//!
//! The UI reads an [`AgentSnapshot`] every frame and sends [`AgentCommand`]s; the work (reading
//! and decrypting key files, Credential Manager, the lock timer and the pipe) runs on the engine
//! thread, so the UI never waits for it. See `docs/spec.md`, Milestone 5.

pub mod keys;
pub mod list;
pub mod pipe;
pub mod security;
pub mod server;
mod state;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::sync::mpsc;

pub use list::LockAfter;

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

/// One key on the Keys page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyView {
    /// The path as stored in `keys.toml`; it names the key in commands.
    pub id: String,
    /// The file name: `servers_ed25519`.
    pub name: String,
    /// The path as shown: `~/.ssh/servers_ed25519`.
    pub path: String,
    /// The type chip: "ED25519", "RSA 4096 · PPK v3"; None when unknown.
    pub type_label: Option<String>,
    /// The SHA256 fingerprint, shortened in the middle; None when unknown.
    pub fingerprint: Option<String>,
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

/// The open Unlock key dialog (screens 1.3b and 1.3c).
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
    /// The last passphrase was wrong (screen 1.3c).
    pub wrong: bool,
    /// A passphrase is being checked.
    pub checking: bool,
}

/// Everything the Keys page and the agent card show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentSnapshot {
    /// `\\.\pipe\penssh-agent-<user>`.
    pub pipe_name: String,
    pub status: AgentStatus,
    pub lock_after: LockAfter,
    pub keys: Vec<KeyView>,
    /// The dialog asking for a passphrase, when open.
    pub prompt: Option<UnlockPrompt>,
    /// A problem with `keys.toml` or Credential Manager, shown on the Keys page.
    pub message: Option<String>,
}

impl AgentSnapshot {
    /// An empty snapshot before the engine has started.
    ///
    /// @param pipe_name the pipe name.
    /// @return the snapshot.
    pub fn starting(pipe_name: &str) -> AgentSnapshot {
        AgentSnapshot {
            pipe_name: pipe_name.to_owned(),
            status: AgentStatus::Starting,
            lock_after: LockAfter::default(),
            keys: Vec::new(),
            prompt: None,
            message: None,
        }
    }

    /// How many keys are unlocked.
    ///
    /// @return the count.
    pub fn unlocked_count(&self) -> usize {
        self.keys
            .iter()
            .filter(|key| matches!(key.state, KeyState::Unlocked { .. }))
            .count()
    }

    /// The pipe for ssh's `IdentityAgent`, while the agent runs.
    ///
    /// @return the pipe name, or None when the agent does not run.
    pub fn serving_pipe(&self) -> Option<&str> {
        match self.status {
            AgentStatus::Running => Some(&self.pipe_name),
            _ => None,
        }
    }
}

/// What the UI asks the agent to do.
#[derive(Debug, Clone)]
pub enum AgentCommand {
    /// Add a key file picked by Unlock key… (once) and unlock it.
    AddAndUnlock(PathBuf),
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
}

/// The UI's handle on the agent.
pub struct KeyAgent {
    shared: Arc<Mutex<AgentSnapshot>>,
    /// None for a fixed snapshot (fixtures and tests).
    commands: Option<mpsc::UnboundedSender<AgentCommand>>,
    /// Commands sent to a fixed snapshot, for tests.
    sent: Vec<AgentCommand>,
}

impl KeyAgent {
    /// Starts the agent on the engine thread: reads the key list, creates the pipe and serves it.
    ///
    /// @param engine the engine thread.
    /// @param list_file `%APPDATA%\penssh\keys.toml`, or None to keep the list in memory.
    /// @param notify called after each change of the snapshot.
    /// @return the handle.
    pub fn start(engine: &Engine, list_file: Option<PathBuf>, notify: Notify) -> KeyAgent {
        KeyAgent::start_with_pipe(engine, list_file, &pipe::pipe_name(), notify)
    }

    /// Starts the agent with a given pipe name (tests use their own).
    ///
    /// @param engine the engine thread.
    /// @param list_file the key list file, or None to keep the list in memory.
    /// @param pipe_name the pipe name.
    /// @param notify called after each change of the snapshot.
    /// @return the handle.
    pub fn start_with_pipe(
        engine: &Engine,
        list_file: Option<PathBuf>,
        pipe_name: &str,
        notify: Notify,
    ) -> KeyAgent {
        let shared = Arc::new(Mutex::new(AgentSnapshot::starting(pipe_name)));
        let (sender, receiver) = mpsc::unbounded_channel();
        let list = match list_file {
            Some(path) => list::KeyList::open(path),
            None => list::KeyList::in_memory(),
        };
        let core = state::AgentCore::new(list, crate::paths::home_dir(), true);
        engine.handle().spawn(state::run(
            core,
            receiver,
            shared.clone(),
            pipe_name.to_owned(),
            notify,
        ));
        KeyAgent {
            shared,
            commands: Some(sender),
            sent: Vec::new(),
        }
    }

    /// A handle that only shows a given snapshot: nothing is read, unlocked or served.
    ///
    /// @param snapshot what to show.
    /// @return the handle.
    pub fn fixed(snapshot: AgentSnapshot) -> KeyAgent {
        KeyAgent {
            shared: Arc::new(Mutex::new(snapshot)),
            commands: None,
            sent: Vec::new(),
        }
    }

    /// The current state.
    ///
    /// @return a copy of the snapshot.
    pub fn snapshot(&self) -> AgentSnapshot {
        match self.shared.lock() {
            Ok(snapshot) => snapshot.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        }
    }

    /// Changes a fixed snapshot (design preview and tests).
    ///
    /// @param change what to change.
    pub fn edit_fixed(&self, change: impl FnOnce(&mut AgentSnapshot)) {
        if self.commands.is_some() {
            return;
        }
        if let Ok(mut snapshot) = self.shared.lock() {
            change(&mut snapshot);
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

    /// The commands sent to a fixed snapshot.
    ///
    /// @return the commands in order.
    pub fn sent(&self) -> &[AgentCommand] {
        &self.sent
    }
}

#[cfg(test)]
mod tests {
    use super::{AgentSnapshot, KeyState, KeyView, minutes_rounded_up};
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
            state,
            warnings: Vec::new(),
            can_unlock: true,
        };
        let mut snapshot = AgentSnapshot::starting("pipe");
        snapshot.keys = vec![
            key(KeyState::Locked),
            key(KeyState::Unlocked {
                locks_at: Some(now + Duration::from_secs(12 * 60 - 30)),
            }),
            key(KeyState::Unlocked { locks_at: None }),
        ];
        assert_eq!(snapshot.unlocked_count(), 2);
        assert_eq!(snapshot.keys[0].minutes_left(now), None);
        assert_eq!(snapshot.keys[1].minutes_left(now), Some(12));
        assert_eq!(snapshot.keys[2].minutes_left(now), None);
        assert_eq!(snapshot.serving_pipe(), None);
    }
}
