//! Unlocking a key in the agent state: asking for the passphrase, submitting it, and finishing or
//! cancelling the unlock.

use super::{
    AgentCore, Arc, HashAlg, Instant, PrivateKey, Secret, TerminalOutcome, UnlockError, UnlockJob,
    UnlockPrompt, keys, secrets,
};

impl AgentCore {
    /// Starts unlocking a key: at once without a passphrase, else with the stored passphrase,
    /// else by opening the dialog.
    ///
    /// @param key the key id.
    /// @return the decryption to run.
    pub(super) fn unlock(&mut self, key: &str) -> Option<UnlockJob> {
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
    pub(super) fn submit(
        &mut self,
        key: &str,
        passphrase: Secret,
        remember: bool,
    ) -> Option<UnlockJob> {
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
                    reply.send(super::super::ProgramUnlock::Unlocked);
                }
            }
            // Another program's unlock answers its prompt and opens no dialog here.
            Err(error @ (UnlockError::NeedsPassphrase | UnlockError::WrongPassphrase))
                if job.reply.is_some() =>
            {
                // A saved passphrase that no longer works means the user has to type it.
                let answer = if error == UnlockError::WrongPassphrase && !job.from_store {
                    super::super::ProgramUnlock::WrongPassphrase
                } else {
                    super::super::ProgramUnlock::NeedsPassphrase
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
                    reply.send(super::super::ProgramUnlock::Unreadable(message.clone()));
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
    pub(super) fn open_prompt(&mut self, key: &str, wrong: bool) {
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
}
