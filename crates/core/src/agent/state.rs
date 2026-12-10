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
use super::server::{KeyRing, ServedKey};
use super::{AgentCommand, AgentSnapshot, AgentStatus, KeyState, KeyView, Notify, UnlockPrompt};
use crate::secrets::{self, Secret};

/// How often the lock timer runs.
const TICK: Duration = Duration::from_secs(1);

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
        }
    }

    /// The keys the pipe serves.
    ///
    /// @return the shared ring.
    pub(crate) fn ring(&self) -> KeyRing {
        self.ring.clone()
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
            AgentCommand::Unlock(key) => self.unlock(&key),
            AgentCommand::SubmitPassphrase {
                key,
                passphrase,
                remember,
            } => self.submit(&key, passphrase, remember),
            AgentCommand::CancelPrompt => {
                self.prompt = None;
                None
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
                None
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
                None
            }
        }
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
        })
    }

    /// Takes the result of a decryption.
    ///
    /// @param job the job that ran.
    /// @param result its result.
    /// @param now the current time.
    pub(crate) fn finish(
        &mut self,
        job: UnlockJob,
        result: Result<PrivateKey, UnlockError>,
        now: Instant,
    ) {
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
                if let Some(entry) = self.entry_mut(&job.key) {
                    entry.learned = Some(fingerprint);
                    if !held_elsewhere {
                        entry.unlocked = Some((Arc::new(key), now));
                    }
                }
                self.rebuild_ring();
            }
            Err(UnlockError::NeedsPassphrase) => self.open_prompt(&job.key, false),
            Err(UnlockError::WrongPassphrase) => self.open_prompt(&job.key, !job.from_store),
            Err(UnlockError::Unreadable(message)) => {
                if let Some(entry) = self.entry_mut(&job.key) {
                    entry.warnings.push(message);
                }
                self.prompt = None;
            }
        }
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
/// @param pipe_name the pipe name.
/// @param notify called after each publish.
pub(crate) async fn run(
    mut core: AgentCore,
    mut commands: mpsc::UnboundedReceiver<AgentCommand>,
    shared: Arc<Mutex<AgentSnapshot>>,
    pipe_name: String,
    notify: Notify,
) {
    let status = match AgentPipe::create(&pipe_name) {
        Ok(pipe) => {
            tokio::spawn(pipe.run(core.ring()));
            AgentStatus::Running
        }
        Err(error) => AgentStatus::NotRunning(pipe_error_text(&error)),
    };
    let publish = |core: &AgentCore| {
        if let Ok(mut snapshot) = shared.lock() {
            *snapshot = core.snapshot(&pipe_name, &status);
        }
        notify();
    };
    publish(&core);
    let mut timer = tokio::time::interval(TICK);
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            command = commands.recv() => {
                let Some(command) = command else {
                    break;
                };
                if let Some(job) = core.handle(command, Instant::now()) {
                    // Show "checking" while the key is decrypted.
                    publish(&core);
                    let (job, result) = match tokio::task::spawn_blocking(move || {
                        let result = job.run();
                        (job, result)
                    })
                    .await
                    {
                        Ok(done) => done,
                        Err(_) => continue,
                    };
                    core.finish(job, result, Instant::now());
                }
                publish(&core);
            }
            _ = timer.tick() => {
                if core.tick(Instant::now()) {
                    publish(&core);
                }
            }
        }
    }
    // The UI is gone: wipe every key before the task ends.
    core.handle(super::AgentCommand::LockAll, Instant::now());
}

/// The Keys page's text for a pipe that could not be created.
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
    use crate::agent::{AgentCommand, AgentStatus, KeyState, UnlockedKey};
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
        if let Some(job) = core.handle(command, now) {
            let result = job.run();
            core.finish(job, result, now);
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
}
