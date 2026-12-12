//! Access control's state (docs/spec.md, Milestone 11, "Access control" and "Host keys of other
//! programs"): the cards of the Access requests dialog, the host key dialogs of other programs,
//! the grants, the denials, the Program access log and what `penssh ssh` asks about its ssh.
//!
//! Everything here is plain state changed under one lock, with the time passed in, so the rules
//! are tested without waiting. The async side that reads processes, unlocks keys and waits for
//! answers is `gate.rs`. Grants, the log and the cards live in memory only; nothing here is a
//! secret (passphrases go straight from a command to the agent).

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use russh::keys::ssh_key::PublicKey;
use tokio::sync::oneshot;

use super::process::Requester;
use super::signer::Signer;
use crate::secrets::Secret;

mod host_key_cards;
mod passwords;
mod ssh_notes;
mod types;

pub use types::*;

/// One request waiting on a card.
struct Waiter {
    id: u64,
    ssh_pid: Option<u32>,
    /// It came from `penssh request`: an Allow once also covers the next connection.
    from_request: bool,
    reply: Option<oneshot::Sender<AccessResult>>,
}

/// A card and what only the state needs of it.
struct CardState {
    view: AccessCard,
    program_key: String,
    waiters: Vec<Waiter>,
    last_arrival: Instant,
}

impl CardState {
    /// The waiters that still wait.
    ///
    /// @return the count.
    fn live(&self) -> usize {
        self.waiters
            .iter()
            .filter(|waiter| waiter.reply.is_some())
            .count()
    }
}

/// One ssh waiting on a host key dialog.
struct HostKeyWaiter {
    id: u64,
    ssh_pid: Option<u32>,
    reply: Option<oneshot::Sender<HostKeyDecision>>,
}

/// A host key dialog and what only the state needs of it.
struct HostKeyState {
    view: HostKeyCard,
    key: PublicKey,
    waiters: Vec<HostKeyWaiter>,
    last_arrival: Instant,
}

/// When a grant ends.
#[derive(Debug, Clone, PartialEq, Eq)]
enum GrantUntil {
    /// Covers the next request only, until then.
    Once(Instant),
    /// Ends at that moment, shown as the local time.
    At(Instant, String),
    /// Ends when PenSSH closes (or at Lock all).
    Close,
}

/// A grant for (program, profile).
#[derive(Debug, Clone)]
struct Grant {
    program_key: String,
    program: String,
    program_path: Option<String>,
    profile_id: String,
    profile: String,
    until: GrantUntil,
}

/// A password typed in a card, kept in memory for the ssh it is for (docs/spec.md, "Secrets"):
/// the requests that wait on the card, or, when none waits (a `penssh request`, or a program
/// that stopped waiting), the next connection of that program and profile within 10 minutes.
/// It is wiped when used up, at its time, or at Lock all.
struct KeptPassword {
    program_key: String,
    profile_id: String,
    password: Secret,
    /// How many requests may still take it.
    uses: usize,
    until: Instant,
}

/// What became of the password requests of one `ssh.exe` (docs/spec.md, the second-request
/// rule): a second request after a password was given means the server refused it; a second
/// request after one that failed fails the same way at once, so ssh's further prompts never
/// wait for the user again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasswordAsk {
    /// A password was given to it.
    Given,
    /// Its request ended without a password.
    Failed(AccessResult),
}

/// A card's Deny, which refuses the same program and profile for a while without a card.
struct Denial {
    program_key: String,
    profile_id: String,
    at: Instant,
}

/// What `penssh ssh` told about an `ssh.exe` it started, and what happened to its requests.
#[derive(Debug, Clone)]
pub struct SshNote {
    /// The profile it connects to.
    pub profile_id: String,
    /// When that ssh started: with its id it names the process exactly.
    pub started: Option<u64>,
    /// The remote command, if any.
    pub command: Option<String>,
    /// A prompt opened for one of its requests.
    pub prompt_opened: bool,
    /// The last request that ended without access.
    pub outcome: Option<SshOutcome>,
    /// When it was noted (or last changed).
    noted: Instant,
}

/// What [`AccessState::check_grants`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GrantCheck {
    /// Denied with a card's Deny this long ago.
    DeniedRecently(Duration),
    /// Every profile is covered; the log's "used, …" text.
    Allowed(String),
    /// Not (yet) allowed.
    NotAllowed,
}

/// Who asks and what about, for a new card.
pub struct CardRequest<'a> {
    pub requester: &'a Requester,
    pub kind: CardKind,
    pub profiles: Vec<ProfileRef>,
    pub key: Option<KeyRef>,
    pub command: Option<String>,
    pub needs_passphrase: bool,
    /// A password card (1.8c) without a saved password: it gets a Password field.
    pub needs_password: bool,
    /// The password prompt (1.8f) after the server refused the last password.
    pub password_rejected: bool,
    pub from_request: bool,
    /// The program's signer, when the cache knows it already.
    pub signer: Option<Signer>,
}

/// A card or host key dialog that a request was put on.
pub struct Opened<T> {
    pub card: u64,
    pub waiter: u64,
    /// True when the request made a new card (not one it joined).
    pub new_card: bool,
    pub answer: oneshot::Receiver<T>,
}

/// The state of access control.
pub struct AccessState {
    times: AccessTimes,
    next_id: u64,
    cards: Vec<CardState>,
    host_keys: Vec<HostKeyState>,
    grants: Vec<Grant>,
    denials: Vec<Denial>,
    log: VecDeque<LogLine>,
    hidden: bool,
    ssh: HashMap<u32, SshNote>,
    /// The results of `penssh request` tickets, by ticket.
    tickets: HashMap<u64, (Option<AccessResult>, Instant)>,
    /// Passwords typed in cards, until their ssh takes them.
    kept_passwords: Vec<KeptPassword>,
    /// What became of each `ssh.exe`'s password requests, and when.
    password_asks: HashMap<u32, (PasswordAsk, Instant)>,
    /// The prompts the toast last showed, and its text.
    toast_count: usize,
    toast_text: Option<String>,
    /// "Windows notifications are off for PenSSH" was logged this run.
    toast_off_logged: bool,
}

/// The local time of day now, for the log.
///
/// @return `12:44:31`.
fn clock_now() -> String {
    crate::time::local_time_of_day()
}

/// The local hours and minutes of a moment some time from now: `13:41`.
///
/// @param after how long from now.
/// @return the time.
fn hours_minutes_after(after: Duration) -> String {
    let seconds = i64::try_from(after.as_secs()).unwrap_or(0);
    crate::time::format_local_hours_minutes(crate::time::now_unix() + seconds)
}

/// The names of profiles for the log and messages: "web-01 or shop-staging".
///
/// @param profiles the profiles.
/// @return the names.
pub fn profile_names(profiles: &[ProfileRef]) -> String {
    profiles
        .iter()
        .map(|profile| profile.name.as_str())
        .collect::<Vec<&str>>()
        .join(" or ")
}

impl AccessState {
    /// An empty state.
    ///
    /// @param times the waits.
    /// @return the state.
    pub fn new(times: AccessTimes) -> AccessState {
        AccessState {
            times,
            next_id: 1,
            cards: Vec::new(),
            host_keys: Vec::new(),
            grants: Vec::new(),
            denials: Vec::new(),
            log: VecDeque::new(),
            hidden: false,
            ssh: HashMap::new(),
            tickets: HashMap::new(),
            kept_passwords: Vec::new(),
            password_asks: HashMap::new(),
            toast_count: 0,
            toast_text: None,
            toast_off_logged: false,
        }
    }

    /// The waits.
    ///
    /// @return the times.
    pub fn times(&self) -> AccessTimes {
        self.times
    }

    /// A new id for a card, request or ticket.
    ///
    /// @return the id.
    fn take_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    /// Adds a line to the Program access log, newest first, at most [`MAX_LOG`].
    ///
    /// @param program the program's name.
    /// @param profile the profile's name(s).
    /// @param what what was asked for.
    /// @param result what happened.
    pub fn log(&mut self, program: &str, profile: &str, what: &str, result: &str) {
        self.log.push_front(LogLine {
            time: clock_now(),
            program: program.to_owned(),
            profile: profile.to_owned(),
            what: what.to_owned(),
            result: result.to_owned(),
        });
        self.log.truncate(MAX_LOG);
    }

    /// Logs once per run that Windows does not show PenSSH's toasts.
    ///
    /// @param reason why: "Windows notifications are off for PenSSH".
    pub fn log_toast_problem(&mut self, reason: &str) {
        if self.toast_off_logged {
            return;
        }
        self.toast_off_logged = true;
        self.log(crate::DISPLAY_NAME, "", "Windows notification", reason);
    }

    /// The log, newest first.
    ///
    /// @return the lines.
    pub fn log_lines(&self) -> Vec<LogLine> {
        self.log.iter().cloned().collect()
    }

    /// How many requests wait for the user now (cards and host key dialogs).
    ///
    /// @return the count of live requests.
    pub fn waiting_requests(&self) -> usize {
        let cards: usize = self.cards.iter().map(CardState::live).sum();
        let host_keys: usize = self
            .host_keys
            .iter()
            .map(|dialog| {
                dialog
                    .waiters
                    .iter()
                    .filter(|waiter| waiter.reply.is_some())
                    .count()
            })
            .sum();
        cards + host_keys
    }

    /// Checks the grants and denials of a program for profiles. An Allow once grant that covers
    /// them is used up.
    ///
    /// @param program_key the program's grant key.
    /// @param profiles the profiles the request could be for; all must be covered.
    /// @param now the current time.
    /// @return denied a moment ago, allowed (with the log text), or not allowed.
    pub fn check_grants(
        &mut self,
        program_key: &str,
        profiles: &[ProfileRef],
        now: Instant,
    ) -> GrantCheck {
        self.grants_for(program_key, profiles, now, true)
    }

    /// [`AccessState::check_grants`] without using up an Allow once grant: for `penssh status
    /// <host>` and `penssh request`, which connect to nothing, so the next connection still
    /// finds the grant.
    ///
    /// @param program_key the program's grant key.
    /// @param profiles the profiles the request could be for; all must be covered.
    /// @param now the current time.
    /// @return denied a moment ago, allowed (with the log text), or not allowed.
    pub fn peek_grants(
        &mut self,
        program_key: &str,
        profiles: &[ProfileRef],
        now: Instant,
    ) -> GrantCheck {
        self.grants_for(program_key, profiles, now, false)
    }

    /// The check behind [`AccessState::check_grants`] and [`AccessState::peek_grants`].
    ///
    /// @param program_key the program's grant key.
    /// @param profiles the profiles; all must be covered.
    /// @param now the current time.
    /// @param use_once true to use up the Allow once grants that cover them.
    /// @return denied a moment ago, allowed (with the log text), or not allowed.
    fn grants_for(
        &mut self,
        program_key: &str,
        profiles: &[ProfileRef],
        now: Instant,
        use_once: bool,
    ) -> GrantCheck {
        self.drop_old(now);
        let denied = self
            .denials
            .iter()
            .filter(|denial| {
                denial.program_key == program_key
                    && profiles
                        .iter()
                        .any(|profile| profile.id == denial.profile_id)
            })
            .map(|denial| now.saturating_duration_since(denial.at))
            .min();
        if let Some(ago) = denied {
            return GrantCheck::DeniedRecently(ago);
        }
        if profiles.is_empty() {
            return GrantCheck::NotAllowed;
        }
        let mut texts: Vec<String> = Vec::new();
        let mut once_used: Vec<usize> = Vec::new();
        for profile in profiles {
            let found = self.grants.iter().enumerate().find(|(_, grant)| {
                grant.program_key == program_key && grant.profile_id == profile.id
            });
            let Some((index, grant)) = found else {
                return GrantCheck::NotAllowed;
            };
            texts.push(match &grant.until {
                GrantUntil::Once(_) => {
                    once_used.push(index);
                    "used, allowed once".to_owned()
                }
                GrantUntil::At(_, text) => format!("used, allowed until {text}"),
                GrantUntil::Close => "used, allowed until PenSSH closes".to_owned(),
            });
        }
        once_used.sort_unstable();
        if use_once {
            for index in once_used.into_iter().rev() {
                self.grants.remove(index);
            }
        }
        texts.dedup();
        GrantCheck::Allowed(texts.join("; "))
    }

    /// Puts a request on a card: a card for the same program and profiles (and kind) is joined,
    /// otherwise a new one is made, and the dialog shows again.
    ///
    /// @param request who asks and what about.
    /// @param now the current time.
    /// @return the card, the request and where its answer comes.
    pub fn open_card(&mut self, request: CardRequest<'_>, now: Instant) -> Opened<AccessResult> {
        let program_key = request.requester.program.grant_key();
        let profile_ids: Vec<&str> = request
            .profiles
            .iter()
            .map(|profile| profile.id.as_str())
            .collect();
        let waiter_id = self.take_id();
        let (sender, answer) = oneshot::channel();
        let waiter = Waiter {
            id: waiter_id,
            ssh_pid: request.requester.ssh_pid,
            from_request: request.from_request,
            reply: Some(sender),
        };
        let joined = self.cards.iter_mut().find(|card| {
            card.program_key == program_key
                && card.view.kind == request.kind
                && card
                    .view
                    .profiles
                    .iter()
                    .map(|profile| profile.id.as_str())
                    .eq(profile_ids.iter().copied())
        });
        if let Some(card) = joined {
            card.waiters.push(waiter);
            card.last_arrival = now;
            card.view.requests = card.waiters.len();
            card.view.stopped_waiting = false;
            if request.password_rejected {
                card.view.password_rejected = true;
            }
            if card.view.command.is_none() {
                card.view.command = request.command;
            }
            return Opened {
                card: card.view.id,
                waiter: waiter_id,
                new_card: false,
                answer,
            };
        }
        let card_id = self.take_id();
        let program = &request.requester.program;
        let root = request
            .profiles
            .iter()
            .any(|profile| profile.user == "root");
        self.cards.push(CardState {
            view: AccessCard {
                id: card_id,
                kind: request.kind,
                program: ProgramView {
                    name: program.name.clone(),
                    path: program.path.clone(),
                    signer: request.signer,
                    pid: program.pid,
                    started: program.started.map(|started| {
                        crate::time::format_local_clock(super::process::filetime_to_unix(started))
                    }),
                    command_line: program.command_line.clone(),
                },
                chain: request.requester.chain_text(),
                command: request.command,
                profiles: request.profiles,
                key: request.key,
                needs_passphrase: request.needs_passphrase,
                needs_password: request.needs_password,
                password_rejected: request.password_rejected,
                wrong_passphrase: false,
                checking: false,
                requests: 1,
                stopped_waiting: false,
                root,
            },
            program_key,
            waiters: vec![waiter],
            last_arrival: now,
        });
        self.hidden = false;
        Opened {
            card: card_id,
            waiter: waiter_id,
            new_card: true,
            answer,
        }
    }

    /// Fills in a program's signer on every card of that path once it is known.
    ///
    /// @param path the program's path.
    /// @param signer its signer.
    pub fn set_signer(&mut self, path: &str, signer: &Signer) {
        for card in &mut self.cards {
            if card
                .view
                .program
                .path
                .as_deref()
                .is_some_and(|own| own.eq_ignore_ascii_case(path))
            {
                card.view.program.signer = Some(signer.clone());
            }
        }
    }

    /// A request stopped waiting (its 60 s are over): its card stays, and the result says why
    /// it failed.
    ///
    /// @param card the card.
    /// @param waiter the request.
    /// @return NoAnswer, or Locked when the card asked for a passphrase or an unlock.
    pub fn stop_waiting(&mut self, card: u64, waiter: u64) -> AccessResult {
        let Some(state) = self.cards.iter_mut().find(|state| state.view.id == card) else {
            return AccessResult::NoAnswer;
        };
        if let Some(found) = state.waiters.iter_mut().find(|found| found.id == waiter) {
            found.reply = None;
        }
        state.view.stopped_waiting = state.live() == 0;
        card_timeout_result(&state.view)
    }

    /// What a card needs before its Allow can be answered.
    ///
    /// @param card the card.
    /// @return the key to unlock first (None when no passphrase is needed), or None when the card
    ///   is gone.
    pub fn card_key(&self, card: u64) -> Option<(CardKind, bool, Option<KeyRef>)> {
        let state = self.cards.iter().find(|state| state.view.id == card)?;
        Some((
            state.view.kind,
            state.view.needs_passphrase,
            state.view.key.clone(),
        ))
    }

    /// Marks a card while its passphrase is checked, or after it was wrong.
    ///
    /// @param card the card.
    /// @param checking true while checking.
    /// @param wrong true after a wrong passphrase.
    pub fn mark_passphrase(&mut self, card: u64, checking: bool, wrong: bool) {
        if let Some(state) = self.cards.iter_mut().find(|state| state.view.id == card) {
            state.view.checking = checking;
            state.view.wrong_passphrase = wrong;
        }
    }

    /// Gives a card its passphrase field: its key was locked again before the Allow.
    ///
    /// @param card the card.
    pub fn mark_needs_passphrase(&mut self, card: u64) {
        if let Some(state) = self.cards.iter_mut().find(|state| state.view.id == card) {
            state.view.needs_passphrase = true;
            state.view.checking = false;
        }
    }

    /// Answers every live request of a card and takes the card away.
    ///
    /// @param card the card.
    /// @param result the answer.
    /// @return the card, when it was there.
    fn finish_card(&mut self, card: u64, result: AccessResult) -> Option<CardState> {
        let index = self.cards.iter().position(|state| state.view.id == card)?;
        let mut state = self.cards.remove(index);
        for waiter in &mut state.waiters {
            if let Some(reply) = waiter.reply.take() {
                let _ = reply.send(result);
            }
            if result != AccessResult::Allowed
                && let Some(pid) = waiter.ssh_pid
            {
                let outcome = outcome_for(&state.view, result);
                if let (Some(outcome), Some(note)) = (outcome, self.ssh.get_mut(&pid)) {
                    note.outcome = Some(outcome);
                }
            }
        }
        Some(state)
    }

    /// "What" a card asks for, in the log: "key servers_ed25519".
    ///
    /// @param view the card.
    /// @return the text.
    fn card_what(view: &AccessCard) -> String {
        match view.key.as_ref() {
            Some(key) => format!("key {}", key.name),
            None => "password".to_owned(),
        }
    }

    /// One of a card's Allow buttons, after its key was unlocked when it had to be: grants for
    /// each profile and answers its requests.
    ///
    /// @param card the card.
    /// @param scope the button.
    /// @param now the current time.
    pub fn allow(&mut self, card: u64, scope: AllowScope, now: Instant) {
        let Some(state) = self.finish_card(card, AccessResult::Allowed) else {
            return;
        };
        let program_waited = state.waiters.iter().any(|waiter| waiter.from_request);
        let stopped = state.view.stopped_waiting;
        let until = match scope {
            AllowScope::Once if stopped || program_waited => {
                Some(GrantUntil::Once(now + self.times.once))
            }
            AllowScope::Once => None,
            AllowScope::Hour => Some(GrantUntil::At(now + HOUR, hours_minutes_after(HOUR))),
            AllowScope::UntilClose => Some(GrantUntil::Close),
        };
        if state.view.kind == CardKind::Access
            && let Some(until) = until
        {
            for profile in &state.view.profiles {
                self.grants.retain(|grant| {
                    !(grant.program_key == state.program_key && grant.profile_id == profile.id)
                });
                self.grants.push(Grant {
                    program_key: state.program_key.clone(),
                    program: state.view.program.name.clone(),
                    program_path: state.view.program.path.clone(),
                    profile_id: profile.id.clone(),
                    profile: profile.name.clone(),
                    until: until.clone(),
                });
            }
        }
        let result = match (state.view.kind, scope) {
            (CardKind::Unlock, _) => "unlocked".to_owned(),
            (CardKind::Password, _) => "password typed".to_owned(),
            (CardKind::Access, AllowScope::Once) => "allowed once".to_owned(),
            (CardKind::Access, AllowScope::Hour) => "allowed for 1 hour".to_owned(),
            (CardKind::Access, AllowScope::UntilClose) => "allowed until PenSSH closes".to_owned(),
        };
        self.log(
            &state.view.program.name,
            &profile_names(&state.view.profiles),
            &AccessState::card_what(&state.view),
            &result,
        );
    }

    /// A card's Deny: answers its requests, and refuses the same program and profiles for a
    /// while without a card.
    ///
    /// @param card the card.
    /// @param now the current time.
    pub fn deny(&mut self, card: u64, now: Instant) {
        let Some(state) = self.finish_card(card, AccessResult::Denied) else {
            return;
        };
        for profile in &state.view.profiles {
            self.denials.push(Denial {
                program_key: state.program_key.clone(),
                profile_id: profile.id.clone(),
                at: now,
            });
        }
        self.log(
            &state.view.program.name,
            &profile_names(&state.view.profiles),
            &AccessState::card_what(&state.view),
            "denied",
        );
    }

    /// Cancel in the unlock prompt of an allowed program: its requests fail with a locked key.
    ///
    /// @param card the card.
    pub fn cancel_unlock(&mut self, card: u64) {
        let Some(state) = self.finish_card(card, AccessResult::Locked) else {
            return;
        };
        self.log(
            &state.view.program.name,
            &profile_names(&state.view.profiles),
            &AccessState::card_what(&state.view),
            "cancelled",
        );
    }

    /// A card whose key cannot be read any more: its requests fail with a locked key.
    ///
    /// @param card the card.
    pub fn fail_card(&mut self, card: u64) {
        let Some(state) = self.finish_card(card, AccessResult::Locked) else {
            return;
        };
        self.log(
            &state.view.program.name,
            &profile_names(&state.view.profiles),
            &AccessState::card_what(&state.view),
            "key locked",
        );
    }

    /// A key was unlocked (in a card, or anywhere else): every card waiting on it loses its
    /// passphrase field, and the unlock prompts of allowed programs on it are answered.
    ///
    /// @param fingerprint the key's fingerprint.
    pub fn key_unlocked(&mut self, fingerprint: &str) {
        let unlock_cards: Vec<u64> = self
            .cards
            .iter()
            .filter(|state| {
                state.view.kind == CardKind::Unlock
                    && state
                        .view
                        .key
                        .as_ref()
                        .is_some_and(|key| key.fingerprint == fingerprint)
            })
            .map(|state| state.view.id)
            .collect();
        for state in &mut self.cards {
            if state
                .view
                .key
                .as_ref()
                .is_some_and(|key| key.fingerprint == fingerprint)
            {
                state.view.needs_passphrase = false;
                state.view.wrong_passphrase = false;
                state.view.checking = false;
            }
        }
        for card in unlock_cards {
            if let Some(state) = self.finish_card(card, AccessResult::Allowed) {
                self.log(
                    &state.view.program.name,
                    &profile_names(&state.view.profiles),
                    &AccessState::card_what(&state.view),
                    "unlocked",
                );
            }
        }
    }

    /// The fingerprints of the keys that cards ask a passphrase for.
    ///
    /// @return the fingerprints, each once.
    pub fn locked_fingerprints(&self) -> Vec<String> {
        let mut found: Vec<String> = self
            .cards
            .iter()
            .filter(|state| state.view.needs_passphrase || state.view.kind == CardKind::Unlock)
            .filter_map(|state| state.view.key.as_ref().map(|key| key.fingerprint.clone()))
            .collect();
        found.sort();
        found.dedup();
        found
    }

    /// Escape or the close button: hide the dialog.
    ///
    /// @param hidden true to hide, false to show again.
    pub fn set_hidden(&mut self, hidden: bool) {
        self.hidden = hidden;
    }

    /// Lock all: every grant ends, and every kept password is wiped.
    pub fn end_grants(&mut self) {
        self.grants.clear();
        self.kept_passwords.clear();
    }

    /// Clear in the Program access log.
    pub fn clear_log(&mut self) {
        self.log.clear();
    }

    /// Drops what is over: grants, denials, notes and tickets.
    ///
    /// @param now the current time.
    fn drop_old(&mut self, now: Instant) {
        self.grants.retain(|grant| match grant.until {
            GrantUntil::Once(until) | GrantUntil::At(until, _) => until > now,
            GrantUntil::Close => true,
        });
        let hold = self.times.deny_hold;
        self.denials
            .retain(|denial| now.saturating_duration_since(denial.at) < hold);
        let keep = self.times.outcome_keep;
        self.ssh
            .retain(|_, note| now.saturating_duration_since(note.noted) < keep);
        self.tickets
            .retain(|_, (_, at)| now.saturating_duration_since(*at) < keep);
        self.password_asks
            .retain(|_, (_, at)| now.saturating_duration_since(*at) < keep);
        // A kept password that ran out is wiped as it is dropped.
        self.kept_passwords.retain(|kept| kept.until > now);
    }

    /// The timer: drops what is over, and takes away the cards and dialogs whose 10 minutes
    /// after the last request's wait are over ("no answer").
    ///
    /// @param now the current time.
    /// @return true when something the UI shows changed.
    pub fn tick(&mut self, now: Instant) -> bool {
        let before = self.grants.len();
        self.drop_old(now);
        let mut changed = before != self.grants.len();
        let limit = self.times.wait + self.times.keep;
        let expired: Vec<u64> = self
            .cards
            .iter()
            .filter(|state| {
                state.live() == 0 && now.saturating_duration_since(state.last_arrival) >= limit
            })
            .map(|state| state.view.id)
            .collect();
        for card in expired {
            if let Some(state) = self.finish_card(card, AccessResult::NoAnswer) {
                let result = if state.view.kind == CardKind::Unlock || state.view.needs_passphrase {
                    "key locked"
                } else {
                    "no answer"
                };
                self.log(
                    &state.view.program.name,
                    &profile_names(&state.view.profiles),
                    &AccessState::card_what(&state.view),
                    result,
                );
                changed = true;
            }
        }
        let expired: Vec<u64> = self
            .host_keys
            .iter()
            .filter(|dialog| {
                dialog.waiters.iter().all(|waiter| waiter.reply.is_none())
                    && now.saturating_duration_since(dialog.last_arrival) >= limit
            })
            .map(|dialog| dialog.view.id)
            .collect();
        for card in expired {
            self.finish_host_key(card, &HostKeyDecision::NotTrusted, "no answer");
            changed = true;
        }
        changed
    }

    /// What the UI shows.
    ///
    /// @return the view.
    pub fn view(&self) -> AccessView {
        AccessView {
            cards: self.cards.iter().map(|state| state.view.clone()).collect(),
            host_keys: self
                .host_keys
                .iter()
                .map(|dialog| dialog.view.clone())
                .collect(),
            hidden: self.hidden,
            grants: self
                .grants
                .iter()
                .map(|grant| GrantView {
                    program: grant.program.clone(),
                    program_path: grant.program_path.clone(),
                    profile: grant.profile.clone(),
                    until: match &grant.until {
                        GrantUntil::At(_, text) => Some(text.clone()),
                        GrantUntil::Once(_) | GrantUntil::Close => None,
                    },
                    once: matches!(grant.until, GrantUntil::Once(_)),
                })
                .collect(),
        }
    }

    /// The toast's text for the prompts that wait now.
    ///
    /// @return the text, or None when nothing waits.
    fn toast_text(&self) -> Option<String> {
        let count = self.cards.len() + self.host_keys.len();
        if count >= 2 {
            return Some(format!(
                "{count} access requests waiting \u{2014} confirm in PenSSH"
            ));
        }
        if let Some(card) = self.cards.first() {
            return Some(format!(
                "{} wants to log in to {} \u{2014} confirm in PenSSH",
                card.view.program.name,
                profiles_title(&card.view.profiles)
            ));
        }
        self.host_keys.first().map(|dialog| {
            format!(
                "{} is connecting to {}, whose host key PenSSH does not know \u{2014} check it in PenSSH",
                dialog.view.program, dialog.view.host
            )
        })
    }

    /// What the toast must do after the last change: shown with sound when a new prompt came,
    /// replaced silently when the count went down, removed when nothing waits. Requests that
    /// join a card change nothing.
    ///
    /// @return the action, or None.
    pub fn toast_change(&mut self) -> Option<ToastAction> {
        let count = self.cards.len() + self.host_keys.len();
        let text = self.toast_text();
        let previous = self.toast_count;
        self.toast_count = count;
        if count == 0 {
            return self.toast_text.take().map(|_| ToastAction::Remove);
        }
        if text == self.toast_text {
            return None;
        }
        self.toast_text = text.clone();
        let text = text?;
        Some(ToastAction::Show {
            text,
            sound: count >= previous,
        })
    }
}

/// How a card's request ends when its wait is over: a key card that asks for a passphrase
/// leaves the key locked, the password prompt (1.8f) leaves the ssh without a password, and
/// the rest got no answer.
///
/// @param view the card.
/// @return Locked, NoPassword or NoAnswer.
fn card_timeout_result(view: &AccessCard) -> AccessResult {
    if view.kind == CardKind::Unlock || view.needs_passphrase {
        AccessResult::Locked
    } else if view.kind == CardKind::Password {
        AccessResult::NoPassword
    } else {
        AccessResult::NoAnswer
    }
}

/// What a finished card means for the `penssh ssh` that started an ssh.
///
/// @param view the card.
/// @param result how it ended.
/// @return the outcome, or None for Allowed and Busy.
fn outcome_for(view: &AccessCard, result: AccessResult) -> Option<SshOutcome> {
    let profile = profile_names(&view.profiles);
    let key = view
        .key
        .as_ref()
        .map_or_else(String::new, |key| key.name.clone());
    let result = match result {
        AccessResult::NoAnswer => card_timeout_result(view),
        other => other,
    };
    match result {
        AccessResult::Denied => Some(SshOutcome::Denied {
            program: view.program.name.clone(),
            profile,
        }),
        AccessResult::NoAnswer => Some(SshOutcome::NoAnswer { profile }),
        AccessResult::Locked => Some(SshOutcome::Locked { key }),
        AccessResult::NoPassword => Some(SshOutcome::NoPassword { profile }),
        AccessResult::Allowed | AccessResult::Busy => None,
    }
}

/// The outcome to note for a request that ended without access.
///
/// @param result how it ended.
/// @param program the program's name.
/// @param profiles the profiles.
/// @param key the key's name.
/// @return the outcome, or None for Allowed and Busy.
pub fn outcome_of(
    result: AccessResult,
    program: &str,
    profiles: &[ProfileRef],
    key: &str,
) -> Option<SshOutcome> {
    let profile = profile_names(profiles);
    match result {
        AccessResult::Denied => Some(SshOutcome::Denied {
            program: program.to_owned(),
            profile,
        }),
        AccessResult::NoAnswer => Some(SshOutcome::NoAnswer { profile }),
        AccessResult::Locked => Some(SshOutcome::Locked {
            key: key.to_owned(),
        }),
        AccessResult::NoPassword => Some(SshOutcome::NoPassword { profile }),
        AccessResult::Allowed | AccessResult::Busy => None,
    }
}

#[cfg(test)]
mod tests;
