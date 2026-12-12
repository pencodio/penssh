//! The ssh notes of access control: what `penssh ssh` reports about its ssh, the tickets that wait
//! for it and the outcome shown in the log.

use super::{AccessResult, AccessState, Instant, SshNote, SshOutcome};

impl AccessState {
    /// Notes an `ssh.exe` that `penssh ssh` started. What became of the password requests of an
    /// earlier process with the same id is forgotten: a reused id is a new ssh.
    ///
    /// @param ssh_pid its process id.
    /// @param started when it started.
    /// @param profile_id the profile it connects to.
    /// @param command the remote command, if any.
    /// @param now the current time.
    pub fn note_ssh(
        &mut self,
        ssh_pid: u32,
        started: Option<u64>,
        profile_id: &str,
        command: Option<String>,
        now: Instant,
    ) {
        self.password_asks.remove(&ssh_pid);
        self.ssh.insert(
            ssh_pid,
            SshNote {
                profile_id: profile_id.to_owned(),
                started,
                command,
                prompt_opened: false,
                outcome: None,
                noted: now,
            },
        );
    }

    /// What `penssh ssh` told about an `ssh.exe`.
    ///
    /// @param ssh_pid its process id.
    /// @return the note, if any.
    pub fn ssh_note(&self, ssh_pid: u32) -> Option<SshNote> {
        self.ssh.get(&ssh_pid).cloned()
    }

    /// The note of exactly one `ssh.exe`: its id and its start time must both match, so a
    /// process that got the id of an ended ssh is not taken for it.
    ///
    /// @param ssh_pid its process id.
    /// @param started when the process with that id now started.
    /// @return the note, or None.
    pub fn ssh_note_of(&self, ssh_pid: u32, started: Option<u64>) -> Option<SshNote> {
        let started = started?;
        self.ssh
            .get(&ssh_pid)
            .filter(|note| note.started == Some(started))
            .cloned()
    }

    /// Marks that a prompt opened for an `ssh.exe`, so `penssh ssh` prints its waiting line.
    ///
    /// @param ssh_pid its process id.
    pub fn mark_prompt_opened(&mut self, ssh_pid: Option<u32>) {
        if let Some(note) = ssh_pid.and_then(|pid| self.ssh.get_mut(&pid)) {
            note.prompt_opened = true;
        }
    }

    /// Records why a request of an `ssh.exe` ended without access.
    ///
    /// @param ssh_pid its process id.
    /// @param outcome what happened.
    pub fn set_ssh_outcome(&mut self, ssh_pid: Option<u32>, outcome: SshOutcome) {
        if let Some(note) = ssh_pid.and_then(|pid| self.ssh.get_mut(&pid)) {
            note.outcome = Some(outcome);
        }
    }

    /// Makes a ticket for a `penssh request` whose prompt is open.
    ///
    /// @param now the current time.
    /// @return the ticket.
    pub fn new_ticket(&mut self, now: Instant) -> u64 {
        let ticket = self.take_id();
        self.tickets.insert(ticket, (None, now));
        ticket
    }

    /// Records the result of a ticket.
    ///
    /// @param ticket the ticket.
    /// @param result how the request ended.
    pub fn finish_ticket(&mut self, ticket: u64, result: AccessResult) {
        if let Some(entry) = self.tickets.get_mut(&ticket) {
            entry.0 = Some(result);
        }
    }

    /// The result of a ticket.
    ///
    /// @param ticket the ticket.
    /// @return None while it waits; Some(None) for a ticket that is not known.
    pub fn ticket(&self, ticket: u64) -> Option<Option<AccessResult>> {
        match self.tickets.get(&ticket) {
            Some((Some(result), _)) => Some(Some(*result)),
            Some((None, _)) => None,
            None => Some(None),
        }
    }
}
