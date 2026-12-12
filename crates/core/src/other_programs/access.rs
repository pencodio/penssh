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

mod card_answers;
mod host_key_cards;
mod passwords;
mod ssh_notes;
mod types;
mod view;

pub use view::*;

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

    /// When the timer must run next: every `tick` while a card or host key dialog is open
    /// (their waits, and keys unlocked elsewhere), else when the first grant, denial, note,
    /// ticket or kept password runs out.
    ///
    /// @param now the current time.
    /// @param tick how often the timer looks at open prompts.
    /// @return the time, or None when nothing can run out (the timer sleeps until a change).
    pub fn next_tick(&self, now: Instant, tick: Duration) -> Option<Instant> {
        if !self.cards.is_empty() || !self.host_keys.is_empty() {
            return Some(now + tick);
        }
        let keep = self.times.outcome_keep;
        let grants = self.grants.iter().filter_map(|grant| match grant.until {
            GrantUntil::Once(until) | GrantUntil::At(until, _) => Some(until),
            GrantUntil::Close => None,
        });
        let denials = self
            .denials
            .iter()
            .map(|denial| denial.at + self.times.deny_hold);
        let notes = self.ssh.values().map(|note| note.noted + keep);
        let tickets = self.tickets.values().map(|(_, at)| *at + keep);
        let asks = self.password_asks.values().map(|(_, at)| *at + keep);
        let kept = self.kept_passwords.iter().map(|kept| kept.until);
        grants
            .chain(denials)
            .chain(notes)
            .chain(tickets)
            .chain(asks)
            .chain(kept)
            .min()
    }
}

#[cfg(test)]
mod tests;
