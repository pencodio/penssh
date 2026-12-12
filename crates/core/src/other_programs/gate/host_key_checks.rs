//! Host keys of other programs: the known_hosts lines, and checking and trusting the host key of
//! a connection a program makes.

use super::{Gate, HostKeyDecision, HostKeyStatus, Instant, MAX_WAITING, PublicKey, host_keys};

/// What the host key check of `penssh ssh` found (see [`Gate::check_profile_host_key`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProfileHostKey {
    /// In `~/.ssh/known_hosts`.
    Known,
    /// The user's answer in the host key dialog.
    Decided(HostKeyDecision),
    /// Not checked: the profile is gone, has a ProxyJump, its host could not be reached or is
    /// not a plain host name or address.
    NotChecked,
    /// Not asked: too many requests are waiting.
    Busy,
}

/// A known_hosts line for a host key: `host key` for port 22, `[host]:port key` otherwise.
///
/// @param host the host.
/// @param port the port.
/// @param key the key.
/// @return the line, without its line end.
pub fn known_hosts_line(host: &str, port: u16, key: &PublicKey) -> String {
    let name = if port == 22 {
        host.to_owned()
    } else {
        format!("[{host}]:{port}")
    };
    let openssh = key.to_openssh().unwrap_or_default();
    // The comment is not part of the line ssh compares.
    let mut words = openssh.split_whitespace();
    let algorithm = words.next().unwrap_or_default();
    let data = words.next().unwrap_or_default();
    format!("{name} {algorithm} {data}")
}

/// The host name of `penssh host-key` as `known_hosts` keeps it. ssh passes `%H` as
/// `[host]:port` for ports other than 22, so the brackets and port are taken off (the port
/// comes on its own). Names that could match other hosts or break the file (patterns such as
/// `*`, lists with `,`, markers such as `@`, spaces and line ends) are refused.
///
/// @param ssh_host the host as ssh passed it.
/// @param port the port as ssh passed it.
/// @return the plain host, or None when it is not a host name or address.
pub fn known_hosts_host(ssh_host: &str, port: u16) -> Option<String> {
    let host = match ssh_host.strip_prefix('[') {
        Some(rest) => {
            let (inside, after) = rest.rsplit_once("]:")?;
            if after.parse::<u16>().ok()? != port {
                return None;
            }
            inside
        }
        None => ssh_host,
    };
    let plain = !host.is_empty()
        && !host.starts_with('-')
        && host.chars().all(|letter| {
            letter.is_alphanumeric() || matches!(letter, '.' | '-' | '_' | ':' | '%')
        });
    plain.then(|| host.to_owned())
}
impl Gate {
    /// `penssh host-key` with a key: known keys pass; unknown or changed keys open the host key
    /// dialog and wait for the user. A host that is not a plain name or address (see
    /// [`known_hosts_host`]) is not trusted and opens nothing.
    ///
    /// @param client the control pipe client's process id (the `penssh` command ssh runs).
    /// @param ssh_host the host as ssh passed it (`%H`: `[host]:port` for ports other than 22).
    /// @param port the port.
    /// @param key the server's key.
    /// @return Known (None), or the decision.
    pub async fn host_key(
        &self,
        client: u32,
        ssh_host: &str,
        port: u16,
        key: &PublicKey,
    ) -> Option<HostKeyDecision> {
        match self.check_host_key(client, ssh_host, port, key).await {
            ProfileHostKey::Known => None,
            ProfileHostKey::Decided(decision) => Some(decision),
            ProfileHostKey::NotChecked | ProfileHostKey::Busy => Some(HostKeyDecision::NotTrusted),
        }
    }

    /// The check behind [`Gate::host_key`], telling apart a host that is refused (not checked)
    /// and a full queue (busy) from the user's answer.
    ///
    /// @param client the control pipe client's process id.
    /// @param ssh_host the host as ssh passed it.
    /// @param port the port.
    /// @param key the server's key.
    /// @return the result.
    pub(super) async fn check_host_key(
        &self,
        client: u32,
        ssh_host: &str,
        port: u16,
        key: &PublicKey,
    ) -> ProfileHostKey {
        let Some(host) = known_hosts_host(ssh_host, port) else {
            return ProfileHostKey::NotChecked;
        };
        let host = host.as_str();
        let known_hosts = self.inner.setup.known_hosts.clone();
        let (check_host, check_key) = (host.to_owned(), key.clone());
        let status = tokio::task::spawn_blocking(move || {
            known_hosts.map(|file| host_keys::check(&file, &check_host, port, &check_key))
        })
        .await
        .ok()
        .flatten();
        let saved_fingerprint = match status {
            Some(Ok(HostKeyStatus::Known)) => return ProfileHostKey::Known,
            Some(Ok(HostKeyStatus::Changed { saved })) => Some(host_keys::fingerprint(&saved)),
            Some(Ok(HostKeyStatus::Unknown) | Err(_)) | None => None,
        };
        let requester = self.requester(client).await;
        if self.state().waiting_requests() >= MAX_WAITING {
            self.state().log(
                &requester.program.name,
                "",
                &format!("host key of {}", host_keys::host_text(host, port)),
                "too many requests waiting",
            );
            self.changed();
            return ProfileHostKey::Busy;
        }
        let opened = self.state().open_host_key(
            &requester,
            host,
            port,
            key,
            saved_fingerprint,
            Instant::now(),
        );
        self.state().mark_prompt_opened(requester.ssh_pid);
        if opened.new_card {
            self.inner.setup.front.ask();
        }
        self.changed();
        let decision = match tokio::time::timeout(self.inner.setup.times.wait, opened.answer).await
        {
            Ok(Ok(decision)) => decision,
            Ok(Err(_)) => HostKeyDecision::NotTrusted,
            Err(_) => {
                self.state()
                    .host_key_stop_waiting(opened.card, opened.waiter);
                self.changed();
                HostKeyDecision::NotTrusted
            }
        };
        ProfileHostKey::Decided(decision)
    }

    /// The host key check of `penssh ssh` for an ssh older than 8.5, which cannot run
    /// `KnownHostsCommand`: PenSSH reads the profile's host key by a key exchange and checks it
    /// as [`Gate::host_key`] does, with the same dialogs. A profile with a ProxyJump is not
    /// checked (its host is reached only through the jump host), nor is a host that cannot be
    /// reached: ssh then says what it finds.
    ///
    /// @param client the control pipe client's process id (the `penssh` command).
    /// @param profile_id the profile.
    /// @return the result.
    pub async fn check_profile_host_key(&self, client: u32, profile_id: &str) -> ProfileHostKey {
        let Some(profile) = self
            .profiles()
            .into_iter()
            .find(|profile| profile.id == profile_id)
        else {
            return ProfileHostKey::NotChecked;
        };
        if !profile.proxy_jump.trim().is_empty() {
            return ProfileHostKey::NotChecked;
        }
        let host = profile.host.trim().to_owned();
        let port = profile.port;
        let Ok(key) =
            crate::ssh::server_key::read(&host, port, crate::ssh::server_key::KEY_TIME).await
        else {
            return ProfileHostKey::NotChecked;
        };
        // As ssh passes it in `%H`.
        let ssh_host = if port == 22 {
            host
        } else {
            format!("[{host}]:{port}")
        };
        self.check_host_key(client, &ssh_host, port, &key).await
    }

    /// Trust and connect, or Replace the saved key: saves the key when asked (always for a
    /// changed key, and after every ssh stopped waiting) and answers with the line to print.
    ///
    /// @param card the dialog.
    /// @param save the "Save it in ~/.ssh/known_hosts" box.
    pub(super) fn trust_host_key(&self, card: u64, save: bool) {
        let Some((host, port, key, changed, stopped)) = self.state().host_key_info(card) else {
            return;
        };
        let known_hosts = self.inner.setup.known_hosts.clone();
        let saved = match known_hosts {
            Some(file) if changed => host_keys::replace(&file, &host, port, &key).map(|()| true),
            Some(file) if save || stopped => {
                host_keys::learn(&file, &host, port, &key).map(|()| true)
            }
            Some(_) => Ok(false),
            None => Err("The user folder is not known.".to_owned()),
        };
        let result = match (changed, saved) {
            (true, Ok(_)) => "replaced".to_owned(),
            (false, Ok(_)) => "trusted".to_owned(),
            (_, Err(reason)) => format!("trusted, not saved: {reason}"),
        };
        let line = known_hosts_line(&host, port, &key);
        self.state()
            .finish_host_key(card, &HostKeyDecision::Trusted(line), &result);
        self.changed();
    }
}
