//! The terminal side of the agent state: the requests of a terminal for a key, answering them
//! when the key is unlocked, and the outcomes handed back.

use super::{
    AgentCore, Instant, Path, PrivateKey, TERMINAL_MARGIN, TerminalOutcome, TerminalRequest,
    UnlockJob, public_keys,
};

impl AgentCore {
    /// Starts making a profile's key ready for a terminal (docs/spec.md, Milestone 10, "Using a
    /// key"): a file that is gone or unreadable ends the request at once; an unlocked key makes
    /// it ready at once; otherwise the key is unlocked without a dialog when it can be, else the
    /// passphrase dialog opens (after any dialog that is open now).
    ///
    /// @param request the terminal request.
    /// @param now the current time.
    /// @return a decryption to run, if one is needed now.
    pub(super) fn request_terminal(
        &mut self,
        request: TerminalRequest,
        now: Instant,
    ) -> Option<UnlockJob> {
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
    pub(super) fn resolve_requests(&mut self, now: Instant) {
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
    pub(super) fn keep_unlocked_for_terminal(&mut self, key: &str, now: Instant) {
        let Some(limit) = self.lock_after.duration() else {
            return;
        };
        let fingerprint = self
            .entries
            .iter()
            .find(|entry| entry.stored == key)
            .and_then(|entry| entry.fingerprint().map(str::to_owned));
        for entry in &mut self.entries {
            let same_key = entry.stored == key
                || (fingerprint.is_some() && entry.fingerprint() == fingerprint.as_deref());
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
    pub(super) fn identity_outcome(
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
    pub(super) fn next_unlock(&mut self) -> Option<UnlockJob> {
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
    pub(super) fn end_requests(&mut self, key: &str, outcome: &TerminalOutcome) {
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
    pub(super) fn push_outcome(&self, id: u64, outcome: TerminalOutcome) {
        match self.outcomes.lock() {
            Ok(mut outcomes) => outcomes.push((id, outcome)),
            Err(poisoned) => poisoned.into_inner().push((id, outcome)),
        }
    }
}
