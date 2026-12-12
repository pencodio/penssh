//! The agent's state on the engine thread: the key files used since PenSSH started, the unlocked
//! keys, the Unlock key dialog and the lock timer. Commands from the UI change it; each change is
//! published as a snapshot. Nothing is written to a file: the keys a profile uses come from the
//! profile, and a key file is known by its SHA256 fingerprint, so several profiles with the same
//! key share one unlock.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use russh::keys::ssh_key::{HashAlg, PrivateKey};
use zeroize::Zeroizing;

use super::keys::{self, KeyFileInfo, LOOSE_ACL_WARNING, NO_PASSPHRASE_WARNING, UnlockError};
use super::list::LockAfter;
use super::public_keys;
use super::server::{KeyRing, ServedKey};
use super::{
    AgentCommand, AgentSnapshot, AgentStatus, KeyState, KeyView, TerminalOutcome, TerminalOutcomes,
    TerminalRequest, UnlockPrompt,
};
use crate::secrets::{self, Secret};

mod terminal;
mod unlocking;

/// A key a terminal is about to use that would lock sooner than this starts its lock time
/// again, so `ssh.exe` still finds it in the agent when it signs.
const TERMINAL_MARGIN: Duration = Duration::from_secs(60);

/// One key file on the list.
struct Entry {
    /// The path as stored and shown: `~/.ssh/id_ed25519`.
    stored: String,
    /// The full path.
    full: PathBuf,
    /// The public part, or why the file cannot be read.
    info: Result<KeyFileInfo, String>,
    /// The warnings under the key.
    warnings: Vec<String>,
    /// The fingerprint learned when the key was unlocked: an encrypted PEM key without a `.pub`
    /// shows it only then.
    learned: Option<String>,
    /// The decrypted key and when it was unlocked; change it with [`Entry::set_unlocked`].
    unlocked: Option<(Arc<PrivateKey>, Instant)>,
    /// The fingerprint, worked out again whenever `info`, `learned` or `unlocked` change.
    fingerprint: Option<String>,
}

impl Entry {
    /// Reads a key file's public part and warnings.
    ///
    /// @param stored the path as stored.
    /// @param home the user folder, for `~`.
    /// @return the entry, locked.
    fn read(stored: &str, home: Option<&Path>) -> Entry {
        let full = crate::paths::expand_tilde(stored, home);
        let mut entry = Entry {
            stored: stored.to_owned(),
            full,
            info: Err(String::new()),
            warnings: Vec::new(),
            learned: None,
            unlocked: None,
            fingerprint: None,
        };
        entry.refresh();
        entry
    }

    /// Reads the file again.
    ///
    /// @return the file's text, when it could be read.
    fn refresh(&mut self) -> Option<Zeroizing<String>> {
        self.warnings.clear();
        let text = match keys::read_key_text(&self.full) {
            Ok(text) => text,
            Err(message) => {
                self.warnings.push(message.clone());
                self.info = Err(message);
                self.update_fingerprint();
                return None;
            }
        };
        self.info = keys::inspect(&self.full, &text);
        self.update_fingerprint();
        match self.info.as_ref() {
            Ok(info) => {
                if !info.encrypted {
                    self.warnings.push(NO_PASSPHRASE_WARNING.to_owned());
                }
                if keys::readable_by_others(&self.full) {
                    self.warnings.push(LOOSE_ACL_WARNING.to_owned());
                }
                Some(text)
            }
            Err(message) => {
                self.warnings.push(message.clone());
                None
            }
        }
    }

    /// The fingerprint, when the public part is known.
    ///
    /// @return `SHA256:…`.
    fn fingerprint(&self) -> Option<&str> {
        self.fingerprint.as_deref()
    }

    /// Works the fingerprint out again: the unlocked key's, else the file's, else the learned
    /// one.
    fn update_fingerprint(&mut self) {
        self.fingerprint = match self.unlocked.as_ref() {
            Some((key, _)) => Some(key.public_key().fingerprint(HashAlg::Sha256).to_string()),
            None => self
                .info
                .as_ref()
                .ok()
                .and_then(KeyFileInfo::fingerprint)
                .or_else(|| self.learned.clone()),
        };
    }

    /// Sets or clears the decrypted key.
    ///
    /// @param unlocked the key and when it was unlocked, or None to lock it.
    fn set_unlocked(&mut self, unlocked: Option<(Arc<PrivateKey>, Instant)>) {
        self.unlocked = unlocked;
        self.update_fingerprint();
    }

    /// Sets the fingerprint learned when the key was unlocked.
    ///
    /// @param fingerprint `SHA256:…`.
    fn set_learned(&mut self, fingerprint: String) {
        self.learned = Some(fingerprint);
        self.update_fingerprint();
    }

    /// The file name: `servers_ed25519`.
    ///
    /// @return the name.
    fn name(&self) -> String {
        self.full.file_name().map_or_else(
            || self.stored.clone(),
            |name| name.to_string_lossy().into_owned(),
        )
    }

    /// The type chip text.
    ///
    /// @return the label, when known.
    fn type_label(&self) -> Option<String> {
        self.info.as_ref().ok().and_then(KeyFileInfo::type_label)
    }
}

/// A decryption to run off the engine's async loop (it can take a second).
pub(crate) struct UnlockJob {
    key: String,
    text: Zeroizing<String>,
    encrypted: bool,
    passphrase: Option<Secret>,
    /// Store the passphrase in Credential Manager when it works.
    remember: bool,
    /// The passphrase came from Credential Manager.
    from_store: bool,
    /// Set for an unlock asked by another program: it answers here and opens no dialog.
    reply: Option<super::ProgramReply>,
}

impl UnlockJob {
    /// Decrypts the key.
    ///
    /// @return the key, or why not.
    pub(crate) fn run(&self) -> Result<PrivateKey, UnlockError> {
        keys::unlock(&self.text, self.encrypted, self.passphrase.as_ref())
    }
}

/// The agent's state.
pub(crate) struct AgentCore {
    lock_after: LockAfter,
    entries: Vec<Entry>,
    prompt: Option<UnlockPrompt>,
    message: Option<String>,
    home: Option<PathBuf>,
    /// Use Credential Manager (off in tests).
    credentials: bool,
    ring: KeyRing,
    /// Where public key files for terminals go, or None when unknown.
    public_dir: Option<PathBuf>,
    /// Terminals waiting for a key, with the key id, in the order they were asked for.
    pending: Vec<(String, TerminalRequest)>,
    /// How terminal requests ended, for the UI.
    outcomes: TerminalOutcomes,
    /// The agent pipe of PenSSH's own terminals, shown in the snapshot.
    terminal_pipe: String,
}

impl AgentCore {
    /// Builds the state with no keys.
    ///
    /// @param lock_after how long a key stays unlocked (from `settings.toml`).
    /// @param home the user folder, for `~`.
    /// @param credentials true to read and write Credential Manager.
    /// @return the state.
    pub(crate) fn new(
        lock_after: LockAfter,
        home: Option<PathBuf>,
        credentials: bool,
    ) -> AgentCore {
        AgentCore {
            lock_after,
            entries: Vec::new(),
            prompt: None,
            message: None,
            home,
            credentials,
            ring: Arc::new(RwLock::new(Vec::new())),
            public_dir: None,
            pending: Vec::new(),
            outcomes: Arc::new(Mutex::new(Vec::new())),
            terminal_pipe: String::new(),
        }
    }

    /// Sets where public key files for terminals go.
    ///
    /// @param public_dir the folder: `%LOCALAPPDATA%\penssh\public`, or None when unknown.
    /// @return the state.
    pub(crate) fn with_public_dir(mut self, public_dir: Option<PathBuf>) -> AgentCore {
        self.public_dir = public_dir;
        self
    }

    /// Sets the name of the terminals' agent pipe.
    ///
    /// @param terminal_pipe the pipe: `<pipe for other programs>-<16 hex digits>`.
    /// @return the state.
    pub(crate) fn with_terminal_pipe(mut self, terminal_pipe: String) -> AgentCore {
        self.terminal_pipe = terminal_pipe;
        self
    }

    /// Puts a message in the main window's banner (see `AgentSnapshot::message`).
    ///
    /// @param message the text; never a secret.
    pub(crate) fn report(&mut self, message: String) {
        self.message = Some(message);
    }

    /// The pipe of PenSSH's own terminals.
    ///
    /// @return its name.
    pub(crate) fn terminal_pipe(&self) -> &str {
        &self.terminal_pipe
    }

    /// The keys the pipe serves.
    ///
    /// @return the shared ring.
    pub(crate) fn ring(&self) -> KeyRing {
        self.ring.clone()
    }

    /// The outcomes of terminal requests, shared with the UI.
    ///
    /// @return the shared list.
    pub(crate) fn outcomes(&self) -> TerminalOutcomes {
        self.outcomes.clone()
    }

    /// Carries out a command.
    ///
    /// @param command the command.
    /// @param now the current time.
    /// @return a decryption to run, if the command needs one.
    pub(crate) fn handle(&mut self, command: AgentCommand, now: Instant) -> Option<UnlockJob> {
        match command {
            AgentCommand::AddAndUnlock(path) => {
                let key = self.add(&path);
                self.unlock(&key)
            }
            AgentCommand::UnlockForTerminal(request) => self.request_terminal(request, now),
            AgentCommand::Unlock(key) => self.unlock(&key),
            AgentCommand::SubmitPassphrase {
                key,
                passphrase,
                remember,
            } => self.submit(&key, passphrase, remember),
            AgentCommand::CancelPrompt => {
                if let Some(prompt) = self.prompt.take() {
                    self.end_requests(&prompt.key, &TerminalOutcome::Cancelled);
                }
                self.next_unlock()
            }
            AgentCommand::Lock(key) => {
                // Every file with this key shows it unlocked, so each of them locks it.
                let fingerprint = self
                    .entries
                    .iter()
                    .find(|entry| entry.stored == key)
                    .and_then(|entry| entry.fingerprint().map(str::to_owned));
                for entry in &mut self.entries {
                    let same_key =
                        fingerprint.is_some() && entry.fingerprint() == fingerprint.as_deref();
                    if entry.stored == key || same_key {
                        entry.set_unlocked(None);
                    }
                }
                self.rebuild_ring();
                None
            }
            AgentCommand::LockAll => {
                for entry in &mut self.entries {
                    entry.set_unlocked(None);
                }
                self.rebuild_ring();
                None
            }
            AgentCommand::Remove(key) => {
                self.remove(&key);
                // Terminals waiting for a removed key start nothing; the next key is asked for.
                self.end_requests(&key, &TerminalOutcome::Cancelled);
                self.next_unlock()
            }
            AgentCommand::SetLockAfter(lock_after) => {
                self.lock_after = lock_after;
                self.tick(now);
                None
            }
            AgentCommand::AddUnlocked { path, key } => {
                let fingerprint = key.0.public_key().fingerprint(HashAlg::Sha256).to_string();
                let id = match self.find_fingerprint(&fingerprint) {
                    Some(id) => id,
                    None => self.add(&path),
                };
                // A key that is already unlocked keeps its own lock time.
                let held = self
                    .entries
                    .iter()
                    .find(|entry| entry.stored == id)
                    .is_some_and(|entry| self.unlocked_at(entry).is_some());
                if !held && let Some(entry) = self.entry_mut(&id) {
                    entry.set_unlocked(Some((key.0, now)));
                    self.rebuild_ring();
                }
                // A terminal waiting for this key can start now.
                self.resolve_requests(now);
                self.next_unlock()
            }
            AgentCommand::UnlockForProgram {
                key_file,
                passphrase,
                remember,
                reply,
            } => self.unlock_for_program(&key_file, passphrase, remember, reply),
        }
    }

    /// Starts an unlock for another program (docs/spec.md, Milestone 11, "Keys on the pipe for
    /// other programs"): an unlocked key answers at once; without a passphrase only a key
    /// without one, or one whose saved passphrase works, is unlocked; the agent's own dialog
    /// never opens.
    ///
    /// @param key_file the key file.
    /// @param passphrase the passphrase typed in the access prompt, if any.
    /// @param remember store it in Credential Manager when it works.
    /// @param reply where the answer goes.
    /// @return a decryption to run, if one is needed.
    fn unlock_for_program(
        &mut self,
        key_file: &Path,
        passphrase: Option<Secret>,
        remember: bool,
        reply: super::ProgramReply,
    ) -> Option<UnlockJob> {
        let id = self.add(key_file);
        let held = self
            .entries
            .iter()
            .find(|entry| entry.stored == id)
            .is_some_and(|entry| self.unlocked_at(entry).is_some());
        if held {
            reply.send(super::ProgramUnlock::Unlocked);
            return None;
        }
        let credentials = self.credentials;
        let Some(entry) = self.entry_mut(&id) else {
            reply.send(super::ProgramUnlock::Unreadable(
                "The key could not be read.".to_owned(),
            ));
            return None;
        };
        let Some(text) = entry.refresh() else {
            let reason = entry
                .info
                .as_ref()
                .err()
                .cloned()
                .unwrap_or_else(|| "The key could not be read.".to_owned());
            reply.send(super::ProgramUnlock::Unreadable(reason));
            return None;
        };
        let encrypted = entry.info.as_ref().is_ok_and(|info| info.encrypted);
        let (passphrase, from_store) = match passphrase {
            Some(typed) => (Some(typed), false),
            None if !encrypted => (None, false),
            None => {
                let saved = if credentials {
                    entry
                        .fingerprint()
                        .and_then(|fingerprint| {
                            secrets::read(&secrets::key_target(fingerprint)).ok()
                        })
                        .flatten()
                } else {
                    None
                };
                match saved {
                    Some(saved) => (Some(saved), true),
                    None => {
                        reply.send(super::ProgramUnlock::NeedsPassphrase);
                        return None;
                    }
                }
            }
        };
        Some(UnlockJob {
            key: id,
            text,
            encrypted,
            passphrase,
            remember: remember && !from_store,
            from_store,
            reply: Some(reply),
        })
    }

    /// The unlocked key of a key file: its own, or that of another file with the same key.
    ///
    /// @param key the key id.
    /// @return the decrypted key, the file's name and its full path, or None while it is locked.
    fn held_key(&self, key: &str) -> Option<(Arc<PrivateKey>, String, PathBuf)> {
        let entry = self.entries.iter().find(|entry| entry.stored == key)?;
        if let Some((private, _)) = entry.unlocked.as_ref() {
            return Some((private.clone(), entry.name(), entry.full.clone()));
        }
        let fingerprint = entry.fingerprint()?;
        self.entries.iter().find_map(|other| {
            let (private, _) = other.unlocked.as_ref()?;
            (other.fingerprint() == Some(fingerprint))
                .then(|| (private.clone(), entry.name(), entry.full.clone()))
        })
    }

    /// Adds a key file, once: a file already known by its path, or a file with the same key (the
    /// same SHA256 fingerprint) under another path, gives the key it was first added as.
    ///
    /// @param path the key file.
    /// @return the key id.
    fn add(&mut self, path: &Path) -> String {
        let wanted = path.display().to_string().to_lowercase();
        if let Some(entry) = self
            .entries
            .iter()
            .find(|entry| entry.full.display().to_string().to_lowercase() == wanted)
        {
            return entry.stored.clone();
        }
        let stored = crate::paths::contract_tilde(path, self.home.as_deref());
        let entry = Entry::read(&stored, self.home.as_deref());
        if let Some(fingerprint) = entry.fingerprint()
            && let Some(id) = self.find_fingerprint(fingerprint)
        {
            return id;
        }
        self.entries.push(entry);
        stored
    }

    /// When a key file's key was unlocked: by this file, or by another file with the same key.
    ///
    /// @param entry the key file.
    /// @return the time of the unlock, or None while the key is locked.
    fn unlocked_at(&self, entry: &Entry) -> Option<Instant> {
        if let Some((_, at)) = entry.unlocked.as_ref() {
            return Some(*at);
        }
        let fingerprint = entry.fingerprint()?;
        self.entries.iter().find_map(|other| {
            let (_, at) = other.unlocked.as_ref()?;
            (other.fingerprint() == Some(fingerprint)).then_some(*at)
        })
    }

    /// Finds the key file with a fingerprint.
    ///
    /// @param fingerprint the SHA256 fingerprint: `SHA256:…`.
    /// @return the key id, or None when no key file used so far has it.
    fn find_fingerprint(&self, fingerprint: &str) -> Option<String> {
        self.entries
            .iter()
            .find(|entry| entry.fingerprint() == Some(fingerprint))
            .map(|entry| entry.stored.clone())
    }

    /// Locks a key, takes it off the list and deletes its stored passphrase.
    ///
    /// @param key the key id.
    fn remove(&mut self, key: &str) {
        let Some(index) = self.entries.iter().position(|entry| entry.stored == key) else {
            return;
        };
        let fingerprint = self
            .entries
            .get(index)
            .and_then(|entry| entry.fingerprint().map(str::to_owned));
        self.entries.remove(index);
        if self.prompt.as_ref().is_some_and(|prompt| prompt.key == key) {
            self.prompt = None;
        }
        if self.credentials
            && let Some(fingerprint) = fingerprint
            && let Err(error) = secrets::delete(&secrets::key_target(&fingerprint))
        {
            self.message = Some(format!(
                "The stored passphrase could not be deleted: {error}"
            ));
        }
        self.rebuild_ring();
    }

    /// Locks every key whose time is up.
    ///
    /// @param now the current time.
    /// @return true when a key was locked.
    pub(crate) fn tick(&mut self, now: Instant) -> bool {
        let Some(limit) = self.lock_after.duration() else {
            return false;
        };
        let mut locked = false;
        for entry in &mut self.entries {
            if let Some((_, at)) = entry.unlocked.as_ref()
                && now.saturating_duration_since(*at) >= limit
            {
                entry.set_unlocked(None);
                locked = true;
            }
        }
        if locked {
            self.rebuild_ring();
        }
        locked
    }

    /// When the next unlocked key locks itself, for the lock timer.
    ///
    /// @return the time, or None when no key is unlocked or keys never lock.
    pub(crate) fn next_lock(&self) -> Option<Instant> {
        let limit = self.lock_after.duration()?;
        self.entries
            .iter()
            .filter_map(|entry| entry.unlocked.as_ref().map(|(_, at)| *at + limit))
            .min()
    }

    /// Finds a key.
    ///
    /// @param key the key id.
    /// @return the entry.
    fn entry_mut(&mut self, key: &str) -> Option<&mut Entry> {
        self.entries.iter_mut().find(|entry| entry.stored == key)
    }

    /// Puts the unlocked keys in the ring the pipe serves.
    fn rebuild_ring(&self) {
        let served: Vec<ServedKey> = self
            .entries
            .iter()
            .filter_map(|entry| {
                let (key, _) = entry.unlocked.as_ref()?;
                ServedKey::new(key.clone(), &entry.name())
            })
            .collect();
        if let Ok(mut ring) = self.ring.write() {
            *ring = served;
        }
    }

    /// Builds the snapshot the UI shows.
    ///
    /// @param pipe_name the pipe name.
    /// @param status the pipe's state.
    /// @return the snapshot.
    pub(crate) fn snapshot(&self, pipe_name: &str, status: &AgentStatus) -> AgentSnapshot {
        let limit = self.lock_after.duration();
        let keys = self
            .entries
            .iter()
            .map(|entry| KeyView {
                id: entry.stored.clone(),
                name: entry.name(),
                path: entry.stored.clone(),
                type_label: entry.type_label(),
                fingerprint: entry
                    .fingerprint()
                    .map(keys::short_fingerprint),
                sha256: entry.fingerprint().map(str::to_owned),
                file: entry.full.clone(),
                state: match self.unlocked_at(entry) {
                    Some(at) => KeyState::Unlocked {
                        locks_at: limit.map(|limit| at + limit),
                    },
                    None => KeyState::Locked,
                },
                warnings: entry.warnings.clone(),
                can_unlock: entry.info.is_ok(),
            })
            .collect();
        AgentSnapshot {
            pipe_name: pipe_name.to_owned(),
            terminal_pipe_name: self.terminal_pipe.clone(),
            status: status.clone(),
            lock_after: self.lock_after,
            keys,
            prompt: self.prompt.clone(),
            message: self.message.clone(),
            terminal_pipe_stopped: false,
        }
    }
}

#[cfg(test)]
mod tests;
