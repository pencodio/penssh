//! The ssh side of the gate: finding the penssh ssh a program started, the host status, and
//! watching the ssh run until it ends.

use super::{
    AccessResult, Duration, Gate, GrantCheck, HostNeed, HostStatus, Instant, KeyRef, Login, POLL,
    Requester, SshOutcome, SshWatch, alias, is_same_program, profile_ref,
};

impl Gate {
    /// The `ssh.exe` that `penssh ssh` started for a profile, when a password request comes from
    /// `penssh-askpass` run by it: the client is PenSSH's own `penssh-askpass.exe`, its parent is
    /// the ssh of Windows, the ssh's parent is PenSSH's own `penssh` command (all by their full
    /// paths, see [`TrustedPrograms`]), and `penssh ssh` named this profile for exactly that
    /// process (id and start time). A jump host's `ssh -W` (its parent is an ssh), programs that
    /// ask the pipe themselves and copies of PenSSH's programs elsewhere get nothing. `penssh
    /// ssh` tells its ssh right after starting it, so the note is waited for a moment, as for
    /// keys.
    ///
    /// @param requester who asks.
    /// @param profile_id the profile asked for.
    /// @return the ssh's process id and the remote command `penssh ssh` told, or None.
    pub(super) async fn penssh_ssh_of(
        &self,
        requester: &Requester,
        profile_id: &str,
    ) -> Option<(u32, Option<String>)> {
        let askpass = requester.links.first()?.pid;
        let ssh = requester.links.get(1)?.pid;
        let starter = requester.links.get(2)?.pid;
        if askpass != requester.client || requester.ssh_pid != Some(ssh) {
            return None;
        }
        let processes = self.inner.setup.processes.clone();
        let (askpass_path, ssh_path, starter_path, ssh_started) =
            tokio::task::spawn_blocking(move || {
                (
                    processes.image_path(askpass),
                    processes.image_path(ssh),
                    processes.image_path(starter),
                    processes.started(ssh),
                )
            })
            .await
            .ok()?;
        let trusted = &self.inner.setup.trusted;
        let programs_fit = is_same_program(askpass_path.as_deref(), trusted.askpass.as_deref())
            && is_same_program(ssh_path.as_deref(), trusted.ssh.as_deref())
            && is_same_program(starter_path.as_deref(), trusted.command.as_deref());
        if !programs_fit {
            return None;
        }
        let deadline = Instant::now() + self.inner.setup.times.profile_wait;
        loop {
            let note = self.state().ssh_note_of(ssh, ssh_started);
            if let Some(note) = note {
                if note.profile_id == profile_id {
                    return Some((ssh, note.command));
                }
                return None;
            }
            if Instant::now() >= deadline {
                return None;
            }
            tokio::time::sleep(POLL).await;
        }
    }

    /// `penssh status <host>`: what the asking program needs before it can use a profile.
    /// Nothing is unlocked and no prompt opens.
    ///
    /// @param client the control pipe client's process id (the `penssh` command).
    /// @param profile_id the profile.
    /// @return what it needs, or None when the profile is gone.
    pub async fn host_status(&self, client: u32, profile_id: &str) -> Option<HostStatus> {
        let profile = self
            .profiles()
            .into_iter()
            .find(|profile| profile.id == profile_id)?;
        let requester = self.requester(client).await;
        let mut needs: Vec<HostNeed> = Vec::new();
        if !requester.own {
            let check = self.state().peek_grants(
                &requester.program.grant_key(),
                &[profile_ref(&profile)],
                Instant::now(),
            );
            if !matches!(check, GrantCheck::Allowed(_)) {
                needs.push(HostNeed::Approval);
            }
        }
        let mut key_name: Option<String> = None;
        match profile.login {
            Login::Key => {
                let catalog = self.catalog_async().await;
                let key = catalog
                    .fingerprint_of(&profile.id)
                    .and_then(|fingerprint| catalog.by_fingerprint(fingerprint))
                    .map(|key| key.key.clone());
                match key {
                    Some(key) => {
                        key_name = Some(key.name.clone());
                        if !self.opens_without_typing(&key).await {
                            needs.push(HostNeed::Unlock);
                        }
                    }
                    None => {
                        // Its public part shows only once it is unlocked.
                        key_name = crate::paths::expand_tilde(profile.key_file.trim(), None)
                            .file_name()
                            .map(|name| name.to_string_lossy().into_owned());
                        needs.push(HostNeed::Unlock);
                    }
                }
            }
            Login::Password => {
                if !self.password_ready(&requester, &profile.id).await {
                    needs.push(HostNeed::Password);
                }
            }
        }
        Some(HostStatus {
            program: requester.program.name,
            needs,
            key: key_name,
        })
    }

    /// Tells whether a key signs without anyone typing its passphrase: it is unlocked, it has
    /// no passphrase, or one is saved. Nothing is unlocked here.
    ///
    /// @param key the key.
    /// @return true when it does.
    pub(super) async fn opens_without_typing(&self, key: &KeyRef) -> bool {
        if self.inner.setup.keys.has_fingerprint(&key.fingerprint) {
            return true;
        }
        let secrets = self.inner.setup.secrets.clone();
        let file = key.file.clone();
        let target = crate::secrets::key_target(&key.fingerprint);
        tokio::task::spawn_blocking(move || {
            let plain = crate::agent::keys::read_key_text(&file)
                .and_then(|text| crate::agent::keys::inspect(&file, &text))
                .is_ok_and(|info| !info.encrypted);
            plain || secrets.exists(&target)
        })
        .await
        .unwrap_or(false)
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
    /// prompt opens for it or it ends. Only PenSSH's own `penssh` command (by its full path)
    /// may tell, only about its own child, and only for the ssh of Windows; the note names that
    /// process exactly (id and start time).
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
        let facts = tokio::task::spawn_blocking(move || {
            (
                processes.parent_of(ssh_pid),
                processes.image_path(client),
                processes.image_path(ssh_pid),
                processes.started(ssh_pid),
            )
        })
        .await;
        let Ok((parent, client_path, ssh_path, ssh_started)) = facts else {
            return SshWatch::NotYours;
        };
        let trusted = &self.inner.setup.trusted;
        let fits = parent == Some(client)
            && ssh_started.is_some()
            && is_same_program(client_path.as_deref(), trusted.command.as_deref())
            && is_same_program(ssh_path.as_deref(), trusted.ssh.as_deref());
        if !fits {
            return SshWatch::NotYours;
        }
        let profiles = self.profiles();
        let Some(profile) =
            alias::find_profile(&profiles, host).and_then(|index| profiles.get(index))
        else {
            return SshWatch::NotYours;
        };
        self.state()
            .note_ssh(ssh_pid, ssh_started, &profile.id, command, Instant::now());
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
}
