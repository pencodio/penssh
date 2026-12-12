//! The host key cards of access control: opening a card for a host key of another program, the
//! answer and the result.

use super::{
    AccessState, HostKeyCard, HostKeyDecision, HostKeyState, HostKeyWaiter, Instant, Opened,
    PublicKey, Requester, SshOutcome, oneshot,
};

impl AccessState {
    /// Puts a host key request on a dialog: the same host, port and key share one.
    ///
    /// @param requester who asks.
    /// @param host the host.
    /// @param port the port.
    /// @param key the server's key.
    /// @param saved_fingerprint the saved key's fingerprint when another key is saved.
    /// @param now the current time.
    /// @return the dialog, the request and where its answer comes.
    pub fn open_host_key(
        &mut self,
        requester: &Requester,
        host: &str,
        port: u16,
        key: &PublicKey,
        saved_fingerprint: Option<String>,
        now: Instant,
    ) -> Opened<HostKeyDecision> {
        let waiter_id = self.take_id();
        let (sender, answer) = oneshot::channel();
        let waiter = HostKeyWaiter {
            id: waiter_id,
            ssh_pid: requester.ssh_pid,
            reply: Some(sender),
        };
        let joined = self.host_keys.iter_mut().find(|dialog| {
            dialog.view.host == host && dialog.view.port == port && &dialog.key == key
        });
        if let Some(dialog) = joined {
            dialog.waiters.push(waiter);
            dialog.last_arrival = now;
            dialog.view.requests = dialog.waiters.len();
            dialog.view.stopped_waiting = false;
            return Opened {
                card: dialog.view.id,
                waiter: waiter_id,
                new_card: false,
                answer,
            };
        }
        let id = self.take_id();
        self.host_keys.push(HostKeyState {
            view: HostKeyCard {
                id,
                host: host.to_owned(),
                port,
                key_type: crate::agent::keys::algorithm_label(key),
                fingerprint: crate::ssh::host_keys::fingerprint(key),
                changed: saved_fingerprint.is_some(),
                saved_fingerprint,
                program: requester.program.name.clone(),
                chain: requester.chain_text(),
                stopped_waiting: false,
                requests: 1,
            },
            key: key.clone(),
            waiters: vec![waiter],
            last_arrival: now,
        });
        self.hidden = false;
        Opened {
            card: id,
            waiter: waiter_id,
            new_card: true,
            answer,
        }
    }

    /// A host key request stopped waiting: ssh stops; the dialog stays.
    ///
    /// @param card the dialog.
    /// @param waiter the request.
    pub fn host_key_stop_waiting(&mut self, card: u64, waiter: u64) {
        let Some(dialog) = self
            .host_keys
            .iter_mut()
            .find(|dialog| dialog.view.id == card)
        else {
            return;
        };
        let host = crate::ssh::host_keys::host_text(&dialog.view.host, dialog.view.port);
        if let Some(found) = dialog.waiters.iter_mut().find(|found| found.id == waiter) {
            found.reply = None;
            if let Some(note) = found.ssh_pid.and_then(|pid| self.ssh.get_mut(&pid)) {
                note.outcome = Some(SshOutcome::HostKeyNotTrusted { host });
            }
        }
        dialog.view.stopped_waiting = dialog.waiters.iter().all(|found| found.reply.is_none());
    }

    /// Takes a host key dialog away for its answer.
    ///
    /// @param card the dialog.
    /// @return the dialog's host, port, key, whether it changed and whether every ssh stopped
    ///   waiting; None when it is gone.
    pub fn host_key_info(&self, card: u64) -> Option<(String, u16, PublicKey, bool, bool)> {
        let dialog = self
            .host_keys
            .iter()
            .find(|dialog| dialog.view.id == card)?;
        Some((
            dialog.view.host.clone(),
            dialog.view.port,
            dialog.key.clone(),
            dialog.view.changed,
            dialog.view.stopped_waiting,
        ))
    }

    /// Answers a host key dialog and takes it away.
    ///
    /// @param card the dialog.
    /// @param decision the answer for every ssh that still waits.
    /// @param result the log's result: "trusted", "replaced", "cancelled".
    pub fn finish_host_key(&mut self, card: u64, decision: &HostKeyDecision, result: &str) {
        let Some(index) = self
            .host_keys
            .iter()
            .position(|dialog| dialog.view.id == card)
        else {
            return;
        };
        let mut dialog = self.host_keys.remove(index);
        let host = crate::ssh::host_keys::host_text(&dialog.view.host, dialog.view.port);
        for waiter in &mut dialog.waiters {
            if let Some(reply) = waiter.reply.take() {
                let _ = reply.send(decision.clone());
            }
            if *decision == HostKeyDecision::NotTrusted
                && let Some(note) = waiter.ssh_pid.and_then(|pid| self.ssh.get_mut(&pid))
            {
                note.outcome = Some(SshOutcome::HostKeyNotTrusted { host: host.clone() });
            }
        }
        self.log(
            &dialog.view.program,
            "",
            &format!("host key of {host}"),
            result,
        );
    }
}
