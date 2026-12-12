//! The agent's state on the engine thread: the key files used since PenSSH started, the unlocked
//! keys, the Unlock key dialog and the lock timer. Commands from the UI change it; each change is
//! published as a snapshot. Nothing is written to a file: the keys a profile uses come from the
//! profile, and a key file is known by its SHA256 fingerprint, so several profiles with the same
//! key share one unlock.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use russh::keys::ssh_key::{HashAlg, PrivateKey};
use tokio::sync::mpsc;
use zeroize::Zeroizing;

use super::keys::{self, KeyFileInfo, LOOSE_ACL_WARNING, NO_PASSPHRASE_WARNING, UnlockError};
use super::list::LockAfter;
use super::pipe::AgentPipe;
use super::public_keys;
use super::server::{KeyRing, ServedKey};
use super::{
    AgentCommand, AgentSnapshot, AgentStatus, KeyState, KeyView, Notify, TerminalOutcome,
    TerminalOutcomes, TerminalRequest, UnlockPrompt,
};
use crate::secrets::{self, Secret};

/// How often the lock timer runs.
const TICK: Duration = Duration::from_secs(1);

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
    /// The decrypted key and when it was unlocked.
    unlocked: Option<(Arc<PrivateKey>, Instant)>,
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
                return None;
            }
        };
        self.info = keys::inspect(&self.full, &text);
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
    fn fingerprint(&self) -> Option<String> {
        if let Some((key, _)) = self.unlocked.as_ref() {
            return Some(key.public_key().fingerprint(HashAlg::Sha256).to_string());
        }
        self.info
            .as_ref()
            .ok()
            .and_then(KeyFileInfo::fingerprint)
            .or_else(|| self.learned.clone())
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
                    .and_then(Entry::fingerprint);
                for entry in &mut self.entries {
                    let same_key = fingerprint.is_some() && entry.fingerprint() == fingerprint;
                    if entry.stored == key || same_key {
                        entry.unlocked = None;
                    }
                }
                self.rebuild_ring();
                None
            }
            AgentCommand::LockAll => {
                for entry in &mut self.entries {
                    entry.unlocked = None;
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
                    entry.unlocked = Some((key.0, now));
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
                            secrets::read(&secrets::key_target(&fingerprint)).ok()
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

    /// Starts making a profile's key ready for a terminal (docs/spec.md, Milestone 10, "Using a
    /// key"): a file that is gone or unreadable ends the request at once; an unlocked key makes
    /// it ready at once; otherwise the key is unlocked without a dialog when it can be, else the
    /// passphrase dialog opens (after any dialog that is open now).
    ///
    /// @param request the terminal request.
    /// @param now the current time.
    /// @return a decryption to run, if one is needed now.
    fn request_terminal(&mut self, request: TerminalRequest, now: Instant) -> Option<UnlockJob> {
        let id = self.add(&request.key_file);
        let unreadable = self.entry_mut(&id).and_then(|entry| {
            entry.refresh();
            entry.info.as_ref().err().cloned()
        });
        if let Some(reason) = unreadable {
            self.push_outcome(request.id, TerminalOutcome::Failed(reason));
            return None;
        }
        if let Some(prompt) = self.prompt.as_mut()
            && prompt.key == id
            && prompt.profile.is_none()
        {
            prompt.profile = Some(request.profile.clone());
        }
        self.pending.push((id, request));
        self.resolve_requests(now);
        self.next_unlock()
    }

    /// Ends every waiting terminal request whose key is unlocked now: its public key file is
    /// written and the terminal may start. A key that would lock within [`TERMINAL_MARGIN`] stays
    /// unlocked for a whole lock time from now, so `ssh.exe` still finds it in the agent. Closes
    /// a passphrase dialog whose key got unlocked elsewhere.
    ///
    /// @param now the current time.
    fn resolve_requests(&mut self, now: Instant) {
        let mut waiting = Vec::new();
        for (key, request) in std::mem::take(&mut self.pending) {
            match self.held_key(&key) {
                Some((private, name, full)) => {
                    self.keep_unlocked_for_terminal(&key, now);
                    let outcome = self.identity_outcome(&private, &name, &full);
                    self.push_outcome(request.id, outcome);
                }
                None => waiting.push((key, request)),
            }
        }
        self.pending = waiting;
        let prompt_done = self
            .prompt
            .as_ref()
            .is_some_and(|prompt| self.held_key(&prompt.key).is_some());
        if prompt_done {
            self.prompt = None;
        }
    }

    /// Starts the lock time again from now for a key a terminal is about to use, when it would
    /// lock within [`TERMINAL_MARGIN`].
    ///
    /// @param key the key id.
    /// @param now the current time.
    fn keep_unlocked_for_terminal(&mut self, key: &str, now: Instant) {
        let Some(limit) = self.lock_after.duration() else {
            return;
        };
        let fingerprint = self
            .entries
            .iter()
            .find(|entry| entry.stored == key)
            .and_then(Entry::fingerprint);
        for entry in &mut self.entries {
            let same_key = entry.stored == key
                || (fingerprint.is_some() && entry.fingerprint() == fingerprint);
            if !same_key {
                continue;
            }
            if let Some((_, at)) = entry.unlocked.as_mut()
                && now.saturating_duration_since(*at) + TERMINAL_MARGIN >= limit
            {
                *at = now;
            }
        }
    }

    /// Writes the public key file of an unlocked key for a terminal. When it cannot be written,
    /// the terminal names the private key file instead, which works as well for most keys; the
    /// reason shows in the status bar.
    ///
    /// @param private the unlocked key.
    /// @param name the key file's name, for the file's comment.
    /// @param full the private key file, the fallback.
    /// @return Ready with the file to pass to `-i`.
    fn identity_outcome(
        &mut self,
        private: &PrivateKey,
        name: &str,
        full: &Path,
    ) -> TerminalOutcome {
        let written = match self.public_dir.as_deref() {
            Some(folder) => public_keys::write_public_file(folder, private.public_key(), name),
            None => Err(
                "PenSSH has no folder for public key files (LOCALAPPDATA is not set).".to_owned(),
            ),
        };
        match written {
            Ok(public_file) => TerminalOutcome::Ready {
                identity_file: public_file,
            },
            Err(message) => {
                self.message = Some(format!(
                    "{message} Terminals use the private key file instead."
                ));
                TerminalOutcome::Ready {
                    identity_file: full.to_path_buf(),
                }
            }
        }
    }

    /// Starts unlocking the key of the first waiting terminal, unless a passphrase dialog is
    /// open.
    ///
    /// @return a decryption to run, if one is needed now.
    fn next_unlock(&mut self) -> Option<UnlockJob> {
        loop {
            if self.prompt.is_some() {
                return None;
            }
            let (key, _) = self.pending.first()?;
            let key = key.clone();
            let job = self.unlock(&key);
            if job.is_some() || self.prompt.is_some() {
                return job;
            }
            // Neither unlocked nor asked: the file could not be read after all.
            let reason = self
                .entries
                .iter()
                .find(|entry| entry.stored == key)
                .and_then(|entry| entry.info.as_ref().err().cloned())
                .unwrap_or_else(|| "The key could not be unlocked.".to_owned());
            self.end_requests(&key, &TerminalOutcome::Failed(reason));
        }
    }

    /// Ends every waiting terminal request for a key the same way.
    ///
    /// @param key the key id.
    /// @param outcome how they end.
    fn end_requests(&mut self, key: &str, outcome: &TerminalOutcome) {
        let mut waiting = Vec::new();
        for (pending_key, request) in std::mem::take(&mut self.pending) {
            if pending_key == key {
                self.push_outcome(request.id, outcome.clone());
            } else {
                waiting.push((pending_key, request));
            }
        }
        self.pending = waiting;
    }

    /// Hands the UI the outcome of a terminal request.
    ///
    /// @param id the request id.
    /// @param outcome how it ended.
    fn push_outcome(&self, id: u64, outcome: TerminalOutcome) {
        match self.outcomes.lock() {
            Ok(mut outcomes) => outcomes.push((id, outcome)),
            Err(poisoned) => poisoned.into_inner().push((id, outcome)),
        }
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
            (other.fingerprint().as_deref() == Some(fingerprint.as_str()))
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
            && let Some(id) = self.find_fingerprint(&fingerprint)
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
            (other.fingerprint().as_deref() == Some(fingerprint.as_str())).then_some(*at)
        })
    }

    /// Finds the key file with a fingerprint.
    ///
    /// @param fingerprint the SHA256 fingerprint: `SHA256:…`.
    /// @return the key id, or None when no key file used so far has it.
    fn find_fingerprint(&self, fingerprint: &str) -> Option<String> {
        self.entries
            .iter()
            .find(|entry| entry.fingerprint().as_deref() == Some(fingerprint))
            .map(|entry| entry.stored.clone())
    }

    /// Starts unlocking a key: at once without a passphrase, else with the stored passphrase,
    /// else by opening the dialog.
    ///
    /// @param key the key id.
    /// @return the decryption to run.
    fn unlock(&mut self, key: &str) -> Option<UnlockJob> {
        let credentials = self.credentials;
        // One unlock per key: an unlocked key (from this file or another file with the same key)
        // is used as it is, with its own lock time.
        let held = self
            .entries
            .iter()
            .find(|entry| entry.stored == key)
            .is_some_and(|entry| self.unlocked_at(entry).is_some());
        if held {
            return None;
        }
        let entry = self.entry_mut(key)?;
        let text = entry.refresh()?;
        let encrypted = entry.info.as_ref().is_ok_and(|info| info.encrypted);
        if !encrypted {
            return Some(UnlockJob {
                key: key.to_owned(),
                text,
                encrypted,
                passphrase: None,
                remember: false,
                from_store: false,
                reply: None,
            });
        }
        let stored = if credentials {
            entry
                .fingerprint()
                .and_then(|fingerprint| secrets::read(&secrets::key_target(&fingerprint)).ok())
                .flatten()
        } else {
            None
        };
        match stored {
            Some(passphrase) => Some(UnlockJob {
                key: key.to_owned(),
                text,
                encrypted,
                passphrase: Some(passphrase),
                remember: false,
                from_store: true,
                reply: None,
            }),
            None => {
                self.open_prompt(key, false);
                None
            }
        }
    }

    /// Checks a passphrase typed in the dialog.
    ///
    /// @param key the key id.
    /// @param passphrase the passphrase.
    /// @param remember store it when it works.
    /// @return the decryption to run.
    fn submit(&mut self, key: &str, passphrase: Secret, remember: bool) -> Option<UnlockJob> {
        let entry = self.entry_mut(key)?;
        let text = entry.refresh();
        let encrypted = entry.info.as_ref().is_ok_and(|info| info.encrypted);
        let Some(text) = text else {
            self.prompt = None;
            return None;
        };
        if let Some(prompt) = self.prompt.as_mut() {
            prompt.checking = true;
        }
        Some(UnlockJob {
            key: key.to_owned(),
            text,
            encrypted,
            passphrase: Some(passphrase),
            remember,
            from_store: false,
            reply: None,
        })
    }

    /// Takes the result of a decryption.
    ///
    /// @param job the job that ran.
    /// @param result its result.
    /// @param now the current time.
    /// @return the next decryption to run, for a terminal still waiting for its key.
    pub(crate) fn finish(
        &mut self,
        job: UnlockJob,
        result: Result<PrivateKey, UnlockError>,
        now: Instant,
    ) -> Option<UnlockJob> {
        match result {
            Ok(key) => {
                let fingerprint = key.public_key().fingerprint(HashAlg::Sha256).to_string();
                if job.remember
                    && self.credentials
                    && let Some(passphrase) = job.passphrase.as_ref()
                    && let Err(error) =
                        secrets::write(&secrets::key_target(&fingerprint), passphrase)
                {
                    self.message = Some(format!(
                        "The key is unlocked, but its passphrase could not be remembered: {error}"
                    ));
                }
                if self
                    .prompt
                    .as_ref()
                    .is_some_and(|prompt| prompt.key == job.key)
                {
                    self.prompt = None;
                }
                // An encrypted PEM key without a `.pub` shows its fingerprint only now. When
                // another file with the same key holds it unlocked already, that one is used.
                let held_elsewhere = self.entries.iter().any(|entry| {
                    entry.stored != job.key
                        && entry.unlocked.is_some()
                        && entry.fingerprint().as_deref() == Some(fingerprint.as_str())
                });
                // Another copy of the same file (a second path to that key, also without a
                // `.pub`) learns it too, so it is not asked for again.
                for entry in &mut self.entries {
                    if entry.stored != job.key
                        && entry.fingerprint().is_none()
                        && keys::read_key_text(&entry.full)
                            .is_ok_and(|text| text.as_str() == job.text.as_str())
                    {
                        entry.learned = Some(fingerprint.clone());
                    }
                }
                if let Some(entry) = self.entry_mut(&job.key) {
                    entry.learned = Some(fingerprint);
                    if !held_elsewhere {
                        entry.unlocked = Some((Arc::new(key), now));
                    }
                }
                self.rebuild_ring();
                if let Some(reply) = job.reply.as_ref() {
                    reply.send(super::ProgramUnlock::Unlocked);
                }
            }
            // Another program's unlock answers its prompt and opens no dialog here.
            Err(error @ (UnlockError::NeedsPassphrase | UnlockError::WrongPassphrase))
                if job.reply.is_some() =>
            {
                // A saved passphrase that no longer works means the user has to type it.
                let answer = if error == UnlockError::WrongPassphrase && !job.from_store {
                    super::ProgramUnlock::WrongPassphrase
                } else {
                    super::ProgramUnlock::NeedsPassphrase
                };
                if let Some(reply) = job.reply.as_ref() {
                    reply.send(answer);
                }
            }
            Err(UnlockError::NeedsPassphrase) => self.open_prompt(&job.key, false),
            Err(UnlockError::WrongPassphrase) => self.open_prompt(&job.key, !job.from_store),
            Err(UnlockError::Unreadable(message)) => {
                if let Some(entry) = self.entry_mut(&job.key) {
                    entry.warnings.push(message.clone());
                }
                if let Some(reply) = job.reply.as_ref() {
                    reply.send(super::ProgramUnlock::Unreadable(message.clone()));
                } else {
                    self.prompt = None;
                }
                self.end_requests(&job.key, &TerminalOutcome::Failed(message));
            }
        }
        // Terminals waiting for this key start now; the next waiting key is asked for.
        self.resolve_requests(now);
        self.next_unlock()
    }

    /// Opens (or updates) the Unlock key dialog for a key.
    ///
    /// @param key the key id.
    /// @param wrong true after a wrong passphrase.
    fn open_prompt(&mut self, key: &str, wrong: bool) {
        let Some(entry) = self.entries.iter().find(|entry| entry.stored == key) else {
            return;
        };
        self.prompt = Some(UnlockPrompt {
            key: key.to_owned(),
            name: entry.name(),
            path: entry.stored.clone(),
            type_label: entry.type_label(),
            wrong,
            checking: false,
            profile: self
                .pending
                .iter()
                .find(|(pending_key, _)| pending_key == key)
                .map(|(_, request)| request.profile.clone()),
        });
    }

    /// Locks a key, takes it off the list and deletes its stored passphrase.
    ///
    /// @param key the key id.
    fn remove(&mut self, key: &str) {
        let Some(index) = self.entries.iter().position(|entry| entry.stored == key) else {
            return;
        };
        let fingerprint = self.entries.get(index).and_then(Entry::fingerprint);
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
                entry.unlocked = None;
                locked = true;
            }
        }
        if locked {
            self.rebuild_ring();
        }
        locked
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
                    .map(|full| keys::short_fingerprint(&full)),
                sha256: entry.fingerprint(),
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
        }
    }
}

/// Runs the agent on the engine thread until the UI's handle is dropped.
///
/// @param core the agent's state.
/// @param commands the UI's commands.
/// @param shared where the snapshot is published.
/// @param pipe_name the agent pipe for other programs; the terminals' pipe comes from `core`.
/// @param programs_slot the gate of the pipe for other programs.
/// @param notify called after each publish.
pub(crate) async fn run(
    mut core: AgentCore,
    mut commands: mpsc::UnboundedReceiver<AgentCommand>,
    shared: Arc<Mutex<AgentSnapshot>>,
    pipe_name: String,
    programs_slot: super::ProgramsSlot,
    notify: Notify,
) {
    // The pipe for other programs first: its name is fixed, so it tells whether another PenSSH
    // runs. Both serve the same unlocked keys; the pipe for other programs asks its gate first
    // (docs/spec.md, Milestone 11, "Keys on the pipe for other programs").
    let pipes = AgentPipe::create(&pipe_name)
        .and_then(|programs| Ok((programs, AgentPipe::create(&core.terminal_pipe)?)));
    // A pipe that stops for good (no new instance can be made) sends its error here, so the
    // status bar no longer says the agent runs.
    let (lost_sender, mut lost) = mpsc::unbounded_channel::<std::io::Error>();
    let mut status = match pipes {
        Ok((programs, terminals)) => {
            let programs_lost = lost_sender.clone();
            let ring = core.ring();
            tokio::spawn(async move {
                if let Err(error) = programs.run_for_programs(ring, programs_slot).await {
                    let _ = programs_lost.send(error);
                }
            });
            let ring = core.ring();
            tokio::spawn(async move {
                if let Err(error) = terminals.run(ring).await {
                    let _ = lost_sender.send(error);
                }
            });
            AgentStatus::Running
        }
        Err(error) => AgentStatus::NotRunning(pipe_error_text(&error)),
    };
    let publish = |core: &AgentCore, status: &AgentStatus| {
        if let Ok(mut snapshot) = shared.lock() {
            *snapshot = core.snapshot(&pipe_name, status);
        }
        notify();
    };
    publish(&core, &status);
    let mut timer = tokio::time::interval(TICK);
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            command = commands.recv() => {
                let Some(command) = command else {
                    break;
                };
                let mut next = core.handle(command, Instant::now());
                while let Some(job) = next {
                    // Show "checking" while the key is decrypted.
                    publish(&core, &status);
                    let (job, result) = match tokio::task::spawn_blocking(move || {
                        let result = job.run();
                        (job, result)
                    })
                    .await
                    {
                        Ok(done) => done,
                        Err(_) => break,
                    };
                    next = core.finish(job, result, Instant::now());
                }
                publish(&core, &status);
            }
            Some(error) = lost.recv() => {
                status = AgentStatus::NotRunning(pipe_lost_text(&error));
                publish(&core, &status);
            }
            _ = timer.tick() => {
                if core.tick(Instant::now()) {
                    publish(&core, &status);
                }
            }
        }
    }
    // The UI is gone: wipe every key before the task ends.
    core.handle(super::AgentCommand::LockAll, Instant::now());
}

/// The text for a pipe that stopped while PenSSH ran: Windows refused every new instance.
///
/// @param error the last error.
/// @return the reason.
fn pipe_lost_text(error: &std::io::Error) -> String {
    format!("The agent pipe stopped working: {error}")
}

/// The text for a pipe that could not be created.
///
/// @param error the error.
/// @return the reason.
fn pipe_error_text(error: &std::io::Error) -> String {
    // ERROR_ACCESS_DENIED and ERROR_PIPE_BUSY: the name is already taken.
    match error.raw_os_error() {
        Some(5 | 231) => {
            "Another PenSSH (or another program) already uses the agent pipe.".to_owned()
        }
        _ => format!("The agent pipe could not be created: {error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::AgentCore;
    use crate::agent::keys::tests::{ED25519_ENCRYPTED, ED25519_PLAIN, RSA_PEM_ENCRYPTED};
    use crate::agent::keys::{LOOSE_ACL_WARNING, NO_PASSPHRASE_WARNING};
    use crate::agent::list::LockAfter;
    use crate::agent::{
        AgentCommand, AgentStatus, KeyState, TerminalOutcome, TerminalRequest, UnlockedKey,
    };
    use crate::secrets::Secret;
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    struct Folder(PathBuf);

    impl Folder {
        fn new() -> Folder {
            let path = std::env::temp_dir().join(format!(
                "penssh-test-agent-{}",
                crate::profiles::new_id(&[])
            ));
            std::fs::create_dir_all(&path).unwrap();
            std::fs::write(path.join("plain"), ED25519_PLAIN).unwrap();
            std::fs::write(path.join("locked"), ED25519_ENCRYPTED).unwrap();
            Folder(path)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Runs a command and its decryption, as the engine loop does.
    fn run(core: &mut AgentCore, command: AgentCommand, now: Instant) {
        let mut next = core.handle(command, now);
        while let Some(job) = next {
            let result = job.run();
            next = core.finish(job, result, now);
        }
    }

    #[test]
    fn unlocks_locks_and_removes() {
        let folder = Folder::new();
        let mut core = AgentCore::new(LockAfter::Hour1, Some(folder.0.clone()), false);
        let now = Instant::now();

        // A key without a passphrase unlocks at once and is added once.
        run(
            &mut core,
            AgentCommand::AddAndUnlock(folder.0.join("plain")),
            now,
        );
        run(
            &mut core,
            AgentCommand::AddAndUnlock(folder.0.join("plain")),
            now,
        );
        let snapshot = core.snapshot("pipe", &AgentStatus::Running);
        assert_eq!(snapshot.keys.len(), 1);
        assert_eq!(snapshot.keys[0].path, "~/plain");
        assert_eq!(snapshot.keys[0].type_label.as_deref(), Some("ED25519"));
        assert!(
            snapshot.keys[0]
                .warnings
                .contains(&NO_PASSPHRASE_WARNING.to_owned())
        );
        assert!(
            !snapshot.keys[0]
                .warnings
                .contains(&LOOSE_ACL_WARNING.to_owned())
        );
        assert_eq!(snapshot.unlocked_count(), 1);
        assert_eq!(core.ring().read().unwrap().len(), 1);

        // A key with a passphrase opens the dialog; a wrong one marks it.
        run(
            &mut core,
            AgentCommand::AddAndUnlock(folder.0.join("locked")),
            now,
        );
        let prompt = core.snapshot("pipe", &AgentStatus::Running).prompt.unwrap();
        assert_eq!(prompt.name, "locked");
        assert!(!prompt.wrong);
        run(
            &mut core,
            AgentCommand::SubmitPassphrase {
                key: prompt.key.clone(),
                passphrase: Secret::from("nope"),
                remember: false,
            },
            now,
        );
        assert!(
            core.snapshot("pipe", &AgentStatus::Running)
                .prompt
                .unwrap()
                .wrong
        );
        run(
            &mut core,
            AgentCommand::SubmitPassphrase {
                key: prompt.key.clone(),
                passphrase: Secret::from("correct horse"),
                remember: false,
            },
            now,
        );
        let snapshot = core.snapshot("pipe", &AgentStatus::Running);
        assert!(snapshot.prompt.is_none());
        assert_eq!(snapshot.unlocked_count(), 2);
        assert_eq!(core.ring().read().unwrap().len(), 2);

        // Lock, Lock all and Remove.
        run(&mut core, AgentCommand::Lock(prompt.key.clone()), now);
        assert_eq!(core.ring().read().unwrap().len(), 1);
        run(&mut core, AgentCommand::LockAll, now);
        assert!(core.ring().read().unwrap().is_empty());
        run(&mut core, AgentCommand::Remove(prompt.key), now);
        let snapshot = core.snapshot("pipe", &AgentStatus::Running);
        let paths: Vec<&str> = snapshot.keys.iter().map(|key| key.path.as_str()).collect();
        assert_eq!(paths, ["~/plain"]);

        // The agent writes no key list.
        let files: Vec<String> = std::fs::read_dir(&folder.0)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(!files.contains(&"keys.toml".to_owned()), "{files:?}");
        assert_eq!(files.len(), 2, "{files:?}");
    }

    #[test]
    fn one_unlock_serves_every_file_with_the_same_key() {
        let folder = Folder::new();
        // Two profiles with the same key: one names the file, the other a copy of it.
        std::fs::write(folder.0.join("locked-copy"), ED25519_ENCRYPTED).unwrap();
        let mut core = AgentCore::new(LockAfter::Hour1, Some(folder.0.clone()), false);
        let now = Instant::now();

        run(
            &mut core,
            AgentCommand::AddAndUnlock(folder.0.join("locked")),
            now,
        );
        let prompt = core.snapshot("pipe", &AgentStatus::Running).prompt.unwrap();
        run(
            &mut core,
            AgentCommand::SubmitPassphrase {
                key: prompt.key,
                passphrase: Secret::from("correct horse"),
                remember: false,
            },
            now,
        );
        let snapshot = core.snapshot("pipe", &AgentStatus::Running);
        assert_eq!(snapshot.unlocked_count(), 1);
        let fingerprint = snapshot.keys[0].sha256.clone().unwrap();
        assert!(fingerprint.starts_with("SHA256:"));
        assert!(snapshot.is_unlocked(Some(&fingerprint), &folder.0.join("other")));
        assert!(!snapshot.is_unlocked(Some("SHA256:other"), &folder.0.join("locked")));

        // The second profile's file is the same key: no decryption, no dialog, no second key.
        let later = now + Duration::from_secs(60);
        for path in [
            folder.0.join("locked-copy"),
            folder.0.join("LOCKED"),
            folder.0.join("locked"),
        ] {
            assert!(
                core.handle(AgentCommand::AddAndUnlock(path), later)
                    .is_none()
            );
        }
        let snapshot = core.snapshot("pipe", &AgentStatus::Running);
        assert!(snapshot.prompt.is_none());
        assert_eq!(snapshot.keys.len(), 1);
        assert_eq!(snapshot.keys[0].path, "~/locked");
        // It keeps the lock time of its first unlock.
        assert_eq!(
            snapshot.keys[0].state,
            KeyState::Unlocked {
                locks_at: Some(now + Duration::from_secs(3600))
            }
        );
        assert_eq!(core.ring().read().unwrap().len(), 1);
    }

    #[test]
    fn a_key_unlocked_by_an_sftp_window_is_found_by_its_fingerprint() {
        let folder = Folder::new();
        std::fs::write(folder.0.join("plain-copy"), ED25519_PLAIN).unwrap();
        let mut core = AgentCore::new(LockAfter::Hour1, Some(folder.0.clone()), false);
        let now = Instant::now();
        let key = crate::agent::keys::unlock(ED25519_PLAIN, false, None).unwrap();
        let key = std::sync::Arc::new(key);

        run(
            &mut core,
            AgentCommand::AddUnlocked {
                path: folder.0.join("plain"),
                key: UnlockedKey(key.clone()),
            },
            now,
        );
        // The same key from another file, as another window unlocked it.
        run(
            &mut core,
            AgentCommand::AddUnlocked {
                path: folder.0.join("plain-copy"),
                key: UnlockedKey(key),
            },
            now + Duration::from_secs(30),
        );
        let snapshot = core.snapshot("pipe", &AgentStatus::Running);
        assert_eq!(snapshot.keys.len(), 1);
        assert_eq!(snapshot.keys[0].path, "~/plain");
        assert_eq!(
            snapshot.keys[0].state,
            KeyState::Unlocked {
                locks_at: Some(now + Duration::from_secs(3600))
            }
        );
        // A profile naming the copy then needs no unlock.
        assert!(
            core.handle(AgentCommand::AddAndUnlock(folder.0.join("plain-copy")), now)
                .is_none()
        );
        assert_eq!(core.ring().read().unwrap().len(), 1);
    }

    #[test]
    fn keys_lock_when_their_time_is_up() {
        let folder = Folder::new();
        let mut core = AgentCore::new(LockAfter::Minutes15, Some(folder.0.clone()), false);
        let start = Instant::now();
        run(
            &mut core,
            AgentCommand::AddAndUnlock(folder.0.join("plain")),
            start,
        );
        let snapshot = core.snapshot("pipe", &AgentStatus::Running);
        assert_eq!(snapshot.lock_after, LockAfter::Minutes15);
        assert_eq!(
            snapshot.keys[0].state,
            KeyState::Unlocked {
                locks_at: Some(start + Duration::from_secs(900))
            }
        );
        assert_eq!(snapshot.keys[0].minutes_left(start), Some(15));
        assert!(!core.tick(start + Duration::from_secs(899)));
        assert!(core.tick(start + Duration::from_secs(900)));
        assert_eq!(
            core.snapshot("pipe", &AgentStatus::Running)
                .unlocked_count(),
            0
        );

        // Until PenSSH closes keeps it unlocked.
        run(
            &mut core,
            AgentCommand::SetLockAfter(LockAfter::Never),
            start,
        );
        run(&mut core, AgentCommand::Unlock("~/plain".to_owned()), start);
        assert!(!core.tick(start + Duration::from_secs(100_000)));
        assert_eq!(
            core.snapshot("pipe", &AgentStatus::Running)
                .unlocked_count(),
            1
        );
    }

    #[test]
    fn a_pem_key_without_a_pub_file_shows_unlocked_after_its_unlock() {
        let folder = Folder::new();
        std::fs::write(folder.0.join("pem"), RSA_PEM_ENCRYPTED).unwrap();
        std::fs::write(folder.0.join("pem-copy"), RSA_PEM_ENCRYPTED).unwrap();
        let mut core = AgentCore::new(LockAfter::Hour1, Some(folder.0.clone()), false);
        let now = Instant::now();
        let file = folder.0.join("pem");

        run(&mut core, AgentCommand::AddAndUnlock(file.clone()), now);
        let snapshot = core.snapshot("pipe", &AgentStatus::Running);
        // The fingerprint is unknown before the unlock.
        assert_eq!(snapshot.keys[0].sha256, None);
        assert!(!snapshot.is_unlocked(None, &file));
        let prompt = snapshot.prompt.unwrap();
        run(
            &mut core,
            AgentCommand::SubmitPassphrase {
                key: prompt.key,
                passphrase: Secret::from("correct horse"),
                remember: false,
            },
            now,
        );
        let snapshot = core.snapshot("pipe", &AgentStatus::Running);
        // The dialog finds it by its file (its key info has no fingerprint).
        assert!(snapshot.is_unlocked(None, &file));
        let fingerprint = snapshot.keys[0].sha256.clone().unwrap();
        assert!(snapshot.is_unlocked(Some(&fingerprint), &file));

        // A copy of the same file needs its passphrase once to show its key; after that it is
        // the same unlocked key, not a second one.
        run(
            &mut core,
            AgentCommand::AddAndUnlock(folder.0.join("pem-copy")),
            now,
        );
        let prompt = core.snapshot("pipe", &AgentStatus::Running).prompt.unwrap();
        run(
            &mut core,
            AgentCommand::SubmitPassphrase {
                key: prompt.key,
                passphrase: Secret::from("correct horse"),
                remember: false,
            },
            now,
        );
        let snapshot = core.snapshot("pipe", &AgentStatus::Running);
        assert_eq!(snapshot.unlocked_count(), 1);
        assert!(snapshot.is_unlocked(None, &folder.0.join("pem-copy")));
        assert_eq!(core.ring().read().unwrap().len(), 1);
        // Locked, it keeps its fingerprint, and both files lock together.
        run(&mut core, AgentCommand::Lock("~/pem-copy".to_owned()), now);
        let snapshot = core.snapshot("pipe", &AgentStatus::Running);
        assert_eq!(snapshot.unlocked_count(), 0);
        assert_eq!(
            snapshot.keys[0].sha256.as_deref(),
            Some(fingerprint.as_str())
        );
    }

    /// An agent core that writes public key files into the test folder.
    fn terminal_core(folder: &Folder) -> AgentCore {
        AgentCore::new(LockAfter::Hour1, Some(folder.0.clone()), false)
            .with_public_dir(Some(folder.0.join("public")))
    }

    /// A terminal request for a key file of the test folder.
    fn request(folder: &Folder, id: u64, file: &str, profile: &str) -> AgentCommand {
        AgentCommand::UnlockForTerminal(TerminalRequest {
            id,
            key_file: folder.0.join(file),
            profile: profile.to_owned(),
        })
    }

    /// Takes the outcomes the UI would see.
    fn outcomes(core: &AgentCore) -> Vec<(u64, TerminalOutcome)> {
        std::mem::take(&mut *core.outcomes().lock().unwrap())
    }

    /// The public file of a Ready outcome, checked to hold one public key line.
    fn ready_file(outcome: &TerminalOutcome) -> PathBuf {
        let TerminalOutcome::Ready {
            identity_file: public_file,
        } = outcome
        else {
            panic!("not ready: {outcome:?}");
        };
        let text = std::fs::read_to_string(public_file).unwrap();
        assert!(text.starts_with("ssh-ed25519 AAAA"), "{text}");
        assert!(!text.contains("PRIVATE"), "{text}");
        public_file.clone()
    }

    #[test]
    fn a_key_without_a_passphrase_is_ready_at_once() {
        let folder = Folder::new();
        let mut core = terminal_core(&folder);
        run(
            &mut core,
            request(&folder, 1, "plain", "web-01"),
            Instant::now(),
        );
        let done = outcomes(&core);
        assert_eq!(done.len(), 1);
        assert_eq!(done[0].0, 1);
        let file = ready_file(&done[0].1);
        assert!(file.starts_with(folder.0.join("public")));
        assert!(file.to_string_lossy().ends_with(".pub"));
        assert!(
            core.snapshot("pipe", &AgentStatus::Running)
                .prompt
                .is_none()
        );
        assert_eq!(core.ring().read().unwrap().len(), 1);

        // Unlocked now: the next terminal opens at once, without a decryption.
        assert!(
            core.handle(request(&folder, 2, "plain", "web-01"), Instant::now())
                .is_none()
        );
        let done = outcomes(&core);
        assert_eq!(ready_file(&done[0].1), file);
    }

    #[test]
    fn a_locked_key_asks_once_for_every_profile_that_uses_it() {
        let folder = Folder::new();
        std::fs::write(folder.0.join("locked-copy"), ED25519_ENCRYPTED).unwrap();
        let mut core = terminal_core(&folder);
        let now = Instant::now();
        run(&mut core, request(&folder, 1, "locked", "web-01"), now);
        // A second profile with the same key (another copy of the file) waits for the same
        // dialog.
        run(
            &mut core,
            request(&folder, 2, "locked-copy", "shop-staging"),
            now,
        );
        assert!(outcomes(&core).is_empty());
        let prompt = core.snapshot("pipe", &AgentStatus::Running).prompt.unwrap();
        assert_eq!(prompt.profile.as_deref(), Some("web-01"));
        assert_eq!(prompt.name, "locked");

        // A wrong passphrase keeps the dialog open, marked, and starts nothing.
        run(
            &mut core,
            AgentCommand::SubmitPassphrase {
                key: prompt.key.clone(),
                passphrase: Secret::from("nope"),
                remember: false,
            },
            now,
        );
        let again = core.snapshot("pipe", &AgentStatus::Running).prompt.unwrap();
        assert!(again.wrong);
        assert_eq!(again.profile.as_deref(), Some("web-01"));
        assert!(outcomes(&core).is_empty());

        run(
            &mut core,
            AgentCommand::SubmitPassphrase {
                key: prompt.key,
                passphrase: Secret::from("correct horse"),
                remember: false,
            },
            now,
        );
        let done = outcomes(&core);
        let ids: Vec<u64> = done.iter().map(|(id, _)| *id).collect();
        assert_eq!(ids, [1, 2]);
        assert_eq!(ready_file(&done[0].1), ready_file(&done[1].1));
        let snapshot = core.snapshot("pipe", &AgentStatus::Running);
        assert!(snapshot.prompt.is_none());
        assert_eq!(snapshot.unlocked_count(), 1);
    }

    #[test]
    fn cancel_opens_no_terminal_and_asks_for_the_next_key() {
        let folder = Folder::new();
        std::fs::write(folder.0.join("other-locked"), RSA_PEM_ENCRYPTED).unwrap();
        let mut core = terminal_core(&folder);
        let now = Instant::now();
        run(&mut core, request(&folder, 1, "locked", "web-01"), now);
        run(
            &mut core,
            request(&folder, 2, "other-locked", "storage"),
            now,
        );
        let prompt = core.snapshot("pipe", &AgentStatus::Running).prompt.unwrap();
        assert_eq!(prompt.profile.as_deref(), Some("web-01"));

        run(&mut core, AgentCommand::CancelPrompt, now);
        assert_eq!(outcomes(&core), [(1, TerminalOutcome::Cancelled)]);
        // The other key's dialog follows.
        let next = core.snapshot("pipe", &AgentStatus::Running).prompt.unwrap();
        assert_eq!(next.name, "other-locked");
        assert_eq!(next.profile.as_deref(), Some("storage"));
        run(&mut core, AgentCommand::CancelPrompt, now);
        assert_eq!(outcomes(&core), [(2, TerminalOutcome::Cancelled)]);
        assert_eq!(core.ring().read().unwrap().len(), 0);
    }

    #[test]
    fn a_missing_key_file_fails_the_terminal() {
        let folder = Folder::new();
        let mut core = terminal_core(&folder);
        run(
            &mut core,
            request(&folder, 7, "gone", "web-01"),
            Instant::now(),
        );
        assert_eq!(
            outcomes(&core),
            [(7, TerminalOutcome::Failed("File not found".to_owned()))]
        );
        assert!(
            core.snapshot("pipe", &AgentStatus::Running)
                .prompt
                .is_none()
        );

        // A file that is not a key fails the same way.
        std::fs::write(folder.0.join("notes.txt"), "hello").unwrap();
        run(
            &mut core,
            request(&folder, 8, "notes.txt", "web-01"),
            Instant::now(),
        );
        let done = outcomes(&core);
        assert!(
            matches!(&done[0], (8, TerminalOutcome::Failed(reason)) if reason == "Not a private key file"),
            "{done:?}"
        );
    }

    #[test]
    fn a_key_unlocked_by_an_sftp_window_starts_a_waiting_terminal() {
        let folder = Folder::new();
        let mut core = terminal_core(&folder);
        let now = Instant::now();
        run(&mut core, request(&folder, 3, "locked", "web-01"), now);
        assert!(
            core.snapshot("pipe", &AgentStatus::Running)
                .prompt
                .is_some()
        );
        let key = crate::agent::keys::unlock(
            ED25519_ENCRYPTED,
            true,
            Some(&Secret::from("correct horse")),
        )
        .unwrap();
        run(
            &mut core,
            AgentCommand::AddUnlocked {
                path: folder.0.join("locked"),
                key: UnlockedKey(std::sync::Arc::new(key)),
            },
            now,
        );
        let done = outcomes(&core);
        assert_eq!(done.len(), 1);
        ready_file(&done[0].1);
        assert!(
            core.snapshot("pipe", &AgentStatus::Running)
                .prompt
                .is_none()
        );
    }

    #[test]
    fn removing_a_waiting_key_cancels_its_terminals_and_asks_for_the_next() {
        let folder = Folder::new();
        std::fs::write(folder.0.join("other-locked"), RSA_PEM_ENCRYPTED).unwrap();
        let mut core = terminal_core(&folder);
        let now = Instant::now();
        run(&mut core, request(&folder, 1, "locked", "web-01"), now);
        run(
            &mut core,
            request(&folder, 2, "other-locked", "storage"),
            now,
        );
        let prompt = core.snapshot("pipe", &AgentStatus::Running).prompt.unwrap();
        run(&mut core, AgentCommand::Remove(prompt.key), now);
        assert_eq!(outcomes(&core), [(1, TerminalOutcome::Cancelled)]);
        let next = core.snapshot("pipe", &AgentStatus::Running).prompt.unwrap();
        assert_eq!(next.profile.as_deref(), Some("storage"));
    }

    #[test]
    fn without_a_public_key_folder_the_terminal_uses_the_private_file() {
        let folder = Folder::new();
        let mut core = AgentCore::new(LockAfter::Hour1, Some(folder.0.clone()), false);
        run(
            &mut core,
            request(&folder, 4, "plain", "web-01"),
            Instant::now(),
        );
        assert_eq!(
            outcomes(&core),
            [(
                4,
                TerminalOutcome::Ready {
                    identity_file: folder.0.join("plain")
                }
            )]
        );
        let message = core
            .snapshot("pipe", &AgentStatus::Running)
            .message
            .unwrap();
        assert!(message.contains("private key file instead"), "{message}");
    }

    #[test]
    fn two_copies_of_a_pem_key_without_a_pub_file_ask_once() {
        let folder = Folder::new();
        std::fs::write(folder.0.join("pem-a"), RSA_PEM_ENCRYPTED).unwrap();
        std::fs::write(folder.0.join("pem-b"), RSA_PEM_ENCRYPTED).unwrap();
        let mut core = terminal_core(&folder);
        let now = Instant::now();
        run(&mut core, request(&folder, 1, "pem-a", "web-01"), now);
        run(&mut core, request(&folder, 2, "pem-b", "shop-staging"), now);
        let prompt = core.snapshot("pipe", &AgentStatus::Running).prompt.unwrap();
        assert_eq!(prompt.name, "pem-a");
        run(
            &mut core,
            AgentCommand::SubmitPassphrase {
                key: prompt.key,
                passphrase: Secret::from("correct horse"),
                remember: false,
            },
            now,
        );
        let done = outcomes(&core);
        let ids: Vec<u64> = done.iter().map(|(id, _)| *id).collect();
        assert_eq!(ids, [1, 2], "{done:?}");
        assert!(
            core.snapshot("pipe", &AgentStatus::Running)
                .prompt
                .is_none()
        );
    }

    #[test]
    fn a_key_about_to_lock_stays_unlocked_for_its_terminal() {
        let folder = Folder::new();
        let mut core = terminal_core(&folder);
        let start = Instant::now();
        let hour = Duration::from_secs(3600);
        run(&mut core, request(&folder, 1, "plain", "web-01"), start);
        outcomes(&core);

        // With plenty of time left the lock time does not change.
        run(
            &mut core,
            request(&folder, 2, "plain", "web-01"),
            start + hour / 2,
        );
        outcomes(&core);
        assert!(core.tick(start + hour));
        assert_eq!(core.ring().read().unwrap().len(), 0);

        run(
            &mut core,
            request(&folder, 3, "plain", "web-01"),
            start + hour,
        );
        outcomes(&core);
        // Thirty seconds before it locks a terminal uses it: a whole hour starts again.
        let late = start + hour + hour - Duration::from_secs(30);
        run(&mut core, request(&folder, 4, "plain", "web-01"), late);
        assert!(matches!(
            outcomes(&core).as_slice(),
            [(4, TerminalOutcome::Ready { .. })]
        ));
        assert!(!core.tick(start + hour * 2 + Duration::from_secs(60)));
        assert_eq!(core.ring().read().unwrap().len(), 1);
        assert!(core.tick(late + hour));
    }

    #[test]
    fn a_missing_file_cannot_be_unlocked() {
        let folder = Folder::new();
        let mut core = AgentCore::new(LockAfter::Hour1, Some(folder.0.clone()), false);
        run(
            &mut core,
            AgentCommand::AddAndUnlock(folder.0.join("gone")),
            Instant::now(),
        );
        let snapshot = core.snapshot("pipe", &AgentStatus::Running);
        assert_eq!(snapshot.keys[0].warnings, ["File not found"]);
        assert!(!snapshot.keys[0].can_unlock);
        assert_eq!(snapshot.unlocked_count(), 0);
    }

    /// Sends an unlock for another program and returns its answer.
    fn unlock_for_program(
        core: &mut AgentCore,
        file: PathBuf,
        passphrase: Option<&str>,
    ) -> crate::agent::ProgramUnlock {
        let (reply, mut answer) = crate::agent::ProgramReply::new();
        run(
            core,
            AgentCommand::UnlockForProgram {
                key_file: file,
                passphrase: passphrase.map(Secret::from),
                remember: false,
                reply,
            },
            Instant::now(),
        );
        answer.try_recv().unwrap()
    }

    #[test]
    fn another_programs_unlock_never_opens_the_dialog() {
        use crate::agent::ProgramUnlock;

        let folder = Folder::new();
        let mut core = AgentCore::new(LockAfter::Hour1, Some(folder.0.clone()), false);
        // A key without a passphrase opens at once; asked again, it is unlocked already.
        assert_eq!(
            unlock_for_program(&mut core, folder.0.join("plain"), None),
            ProgramUnlock::Unlocked
        );
        assert_eq!(
            unlock_for_program(&mut core, folder.0.join("plain"), None),
            ProgramUnlock::Unlocked
        );
        // A locked key without a saved passphrase needs one; the agent's own dialog stays shut.
        let locked = folder.0.join("locked");
        assert_eq!(
            unlock_for_program(&mut core, locked.clone(), None),
            ProgramUnlock::NeedsPassphrase
        );
        assert!(
            core.snapshot("pipe", &AgentStatus::Running)
                .prompt
                .is_none()
        );
        assert_eq!(
            unlock_for_program(&mut core, locked.clone(), Some("nope")),
            ProgramUnlock::WrongPassphrase
        );
        assert!(
            core.snapshot("pipe", &AgentStatus::Running)
                .prompt
                .is_none()
        );
        assert_eq!(
            unlock_for_program(&mut core, locked, Some("correct horse")),
            ProgramUnlock::Unlocked
        );
        assert_eq!(core.ring().read().unwrap().len(), 2);
        // A missing file says why.
        assert!(matches!(
            unlock_for_program(&mut core, folder.0.join("gone"), None),
            ProgramUnlock::Unreadable(_)
        ));
        assert!(
            core.snapshot("pipe", &AgentStatus::Running)
                .prompt
                .is_none()
        );
    }
}
