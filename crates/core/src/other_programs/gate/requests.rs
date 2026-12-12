//! How the gate waits for the answer of a request: putting a card on the Access requests dialog
//! and waiting for the user, and asking for a password.

use super::{
    AccessAsk, AccessReport, AccessResult, AccessStart, Gate, Instant, Login, PasswordAsk,
    PasswordRefusal, PasswordReply, ProgramUnlock, Requester, Secret, SshOutcome, oneshot,
    profile_ref, refusal_of,
};

impl Gate {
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
    pub(super) async fn password_ready(&self, requester: &Requester, profile_id: &str) -> bool {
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
    pub(super) async fn password_saved(&self, profile_id: &str) -> bool {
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
    pub(super) async fn password_for(&self, program_key: &str, profile_id: &str) -> Option<Secret> {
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
}
