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

/// How long the rules of access control wait (docs/spec.md, "Waiting"); tests use shorter
/// ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccessTimes {
    /// How long one request waits for the user: 60 s.
    pub wait: Duration,
    /// How long a card stays after its program stopped waiting: 10 minutes.
    pub keep: Duration,
    /// How long a card's Deny refuses the same program and profile without a card: 60 s.
    pub deny_hold: Duration,
    /// How long an Allow once given after the program stopped waiting (or for `penssh
    /// request`) covers the next request: 10 minutes.
    pub once: Duration,
    /// How long a request from an `ssh.exe` that `penssh ssh` started waits for its profile:
    /// 1 s.
    pub profile_wait: Duration,
    /// How long `penssh ssh` can ask what happened to its ssh's requests: 5 minutes.
    pub outcome_keep: Duration,
}

impl Default for AccessTimes {
    fn default() -> AccessTimes {
        AccessTimes {
            wait: Duration::from_secs(60),
            keep: Duration::from_secs(600),
            deny_hold: Duration::from_secs(60),
            once: Duration::from_secs(600),
            profile_wait: Duration::from_secs(1),
            outcome_keep: Duration::from_secs(300),
        }
    }
}

/// More waiting requests than this are refused at once.
pub const MAX_WAITING: usize = 16;

/// The Program access log keeps this many lines.
pub const MAX_LOG: usize = 500;

/// How long an Allow for 1 hour lasts.
pub const HOUR: Duration = Duration::from_secs(3600);

/// The three Allow buttons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AllowScope {
    /// Allow once: answers the card's requests and remembers nothing (or, after the program
    /// stopped waiting, covers its next request within 10 minutes).
    Once,
    /// Allow for 1 hour from the click.
    Hour,
    /// Allow until PenSSH closes.
    UntilClose,
}

/// How a request of another program ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccessResult {
    /// Allowed, and the key is unlocked.
    Allowed,
    /// The user denied it (or denied the same program and profile a moment ago).
    Denied,
    /// The user did not answer within the wait.
    NoAnswer,
    /// The key stayed locked (no answer or Cancel in a prompt with a passphrase).
    Locked,
    /// Too many requests wait already.
    Busy,
    /// The password prompt of an allowed program (screen 1.8f) got no password: no answer, or
    /// Cancel.
    NoPassword,
}

/// A profile as a card shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileRef {
    pub id: String,
    pub name: String,
    /// The user name; empty lets ssh use the Windows user name.
    pub user: String,
    /// `user@host:port`, as `Profile::address` writes it.
    pub address: String,
}

/// A key as a card shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyRef {
    /// The key's name: its file name, `servers_ed25519`.
    pub name: String,
    /// The key file.
    pub file: PathBuf,
    /// `SHA256:…`.
    pub fingerprint: String,
    /// The type chip: "ED25519", when known.
    pub type_label: Option<String>,
}

/// What a card asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardKind {
    /// May this program use this profile? (screens 1.8, 1.8b; with a passphrase field when
    /// `needs_passphrase`; 1.8c for a password, with a Password field when `needs_password`.)
    Access,
    /// The program is allowed, but its key is locked: only the unlock prompt (screen 1.8d).
    Unlock,
    /// The program is allowed, but no password is saved, or the server did not accept the last
    /// one (`password_rejected`): only the password prompt (screen 1.8f).
    Password,
}

/// The program as a card shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgramView {
    /// The exe's name, in bold: `claude.exe`.
    pub name: String,
    /// Its full path, under the name.
    pub path: Option<String>,
    /// Its signer; None while it is checked.
    pub signer: Option<Signer>,
    /// Its process id, for "PID 4812 · started 12:31:05".
    pub pid: Option<u32>,
    /// Its start time: `12:31:05`, local.
    pub started: Option<String>,
    /// Its own command line, elided to one line in the card; None when Windows refuses.
    pub command_line: Option<String>,
}

/// One card of the Access requests dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessCard {
    pub id: u64,
    pub kind: CardKind,
    pub program: ProgramView,
    /// "Started by": `ssh.exe ← bash.exe ← claude.exe`.
    pub chain: String,
    /// The remote command, when the request came through `penssh ssh` with one.
    pub command: Option<String>,
    /// The profile, or every profile the key could be for ("web-01 or shop-staging"); the
    /// grant covers each of them.
    pub profiles: Vec<ProfileRef>,
    /// The key it wants; None when it wants the profile's password ("It wants the password of
    /// this profile.").
    pub key: Option<KeyRef>,
    /// The key is locked and no saved passphrase works: the card has a Passphrase field, and
    /// its Allow buttons unlock first (screen 1.8b).
    pub needs_passphrase: bool,
    /// No password is saved for the profile: the access card (1.8c) has a Password field,
    /// Remember and its hint, and its Allow buttons are off while the field is empty.
    pub needs_password: bool,
    /// The server did not accept the password this ssh got before: the red line "The server
    /// did not accept the password. Type it again." (screen 1.8f).
    pub password_rejected: bool,
    /// The last passphrase was wrong: "Wrong passphrase. Try again."
    pub wrong_passphrase: bool,
    /// A passphrase is being checked.
    pub checking: bool,
    /// How many requests share the card: the "2 requests" chip when above 1.
    pub requests: usize,
    /// Every request stopped waiting: "The program stopped waiting. Your answer counts for its
    /// next try." (screen 1.8g).
    pub stopped_waiting: bool,
    /// A profile logs in as `root`: Allow once is the primary button.
    pub root: bool,
}

impl AccessCard {
    /// The card's title: "Allow access to web-01 (deploy)"; for the password prompt (1.8f)
    /// "Password for web-01".
    ///
    /// @return the title.
    pub fn title(&self) -> String {
        match self.kind {
            CardKind::Password => format!("Password for {}", profile_names(&self.profiles)),
            CardKind::Access | CardKind::Unlock => {
                format!("Allow access to {}", profiles_title(&self.profiles))
            }
        }
    }
}

/// The profiles of a card as its title and the toast name them: "web-01 (deploy)", or "web-01
/// or shop-staging (deploy)" when the key is used by both.
///
/// @param profiles the profiles.
/// @return the text.
pub fn profiles_title(profiles: &[ProfileRef]) -> String {
    let names: Vec<&str> = profiles
        .iter()
        .map(|profile| profile.name.as_str())
        .collect();
    let mut users: Vec<&str> = profiles
        .iter()
        .map(|profile| profile.user.as_str())
        .filter(|user| !user.is_empty())
        .collect();
    users.dedup();
    let names = names.join(" or ");
    if users.is_empty() {
        names
    } else {
        format!("{names} ({})", users.join(", "))
    }
}

/// One host key dialog of another program's ssh (screens 1.11, 1.11b).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostKeyCard {
    pub id: u64,
    pub host: String,
    pub port: u16,
    /// The key type as 2.3 shows it: "ED25519".
    pub key_type: String,
    /// `SHA256:…`.
    pub fingerprint: String,
    /// The saved key is another one (screen 1.11b).
    pub changed: bool,
    /// The saved key's `SHA256:...` fingerprint, for 1.11b's "Saved key" row; None for an
    /// unknown key.
    pub saved_fingerprint: Option<String>,
    /// The program's exe name, for "<program> is connecting (…).".
    pub program: String,
    /// The chain: `ssh.exe ← bash.exe ← claude.exe`.
    pub chain: String,
    /// Every ssh that asked stopped waiting; Trust then saves the key so the next try passes.
    pub stopped_waiting: bool,
    /// How many ssh processes share the dialog.
    pub requests: usize,
}

/// One active grant, for the status bar and `penssh status`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrantView {
    /// The program's exe name.
    pub program: String,
    /// Its full path, when known.
    pub program_path: Option<String>,
    /// The profile's name.
    pub profile: String,
    /// `13:41` for a grant that ends then; None until PenSSH closes.
    pub until: Option<String>,
    /// An Allow once that covers the program's next connection only (given for `penssh request`,
    /// or after the program stopped waiting).
    pub once: bool,
}

/// One line of the Program access log (screen 1.9).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogLine {
    /// `12:44:31`, local.
    pub time: String,
    /// The program's exe name.
    pub program: String,
    /// The profile's name (or names).
    pub profile: String,
    /// What: "key servers_ed25519", "password", "host key of web-01.example.com:22".
    pub what: String,
    /// The result: "allowed once", "used, allowed until 13:41", "denied", …
    pub result: String,
}

/// What the UI shows of access control.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AccessView {
    /// The cards, oldest first.
    pub cards: Vec<AccessCard>,
    /// The host key dialogs, oldest first.
    pub host_keys: Vec<HostKeyCard>,
    /// Escape or the close button hid the dialog; the requests keep waiting.
    pub hidden: bool,
    /// The active grants.
    pub grants: Vec<GrantView>,
}

impl AccessView {
    /// How many prompts wait: cards and host key dialogs.
    ///
    /// @return the count.
    pub fn waiting(&self) -> usize {
        self.cards.len() + self.host_keys.len()
    }

    /// How many programs have an active grant: "· 1 program allowed".
    ///
    /// @return the count of different programs.
    pub fn programs_allowed(&self) -> usize {
        let mut programs: Vec<String> = self
            .grants
            .iter()
            .map(|grant| {
                grant
                    .program_path
                    .clone()
                    .unwrap_or_else(|| grant.program.clone())
                    .to_lowercase()
            })
            .collect();
        programs.sort();
        programs.dedup();
        programs.len()
    }

    /// The program names that two or more cards come from: the dialog's "Two requests come from
    /// <program>." line.
    ///
    /// @return the names, each once.
    pub fn repeated_programs(&self) -> Vec<String> {
        let mut repeated: Vec<String> = Vec::new();
        for (index, card) in self.cards.iter().enumerate() {
            let key = card.program.path.as_deref().unwrap_or(&card.program.name);
            let again =
                self.cards.iter().skip(index + 1).any(|other| {
                    other.program.path.as_deref().unwrap_or(&other.program.name) == key
                });
            if again && !repeated.contains(&card.program.name) {
                repeated.push(card.program.name.clone());
            }
        }
        repeated
    }
}

/// What the UI asks access control to do.
#[derive(Debug, Clone)]
pub enum AccessCommand {
    /// One of a card's Allow buttons. A card with a passphrase field unlocks first with
    /// `passphrase`; a card with a password field (1.8c) passes the typed `password`, which
    /// the program's ssh gets (the buttons are off while the field is empty).
    Allow {
        card: u64,
        scope: AllowScope,
        passphrase: Option<Secret>,
        password: Option<Secret>,
        /// "Remember in Windows Credential Manager": a passphrase is saved once it works, a
        /// password at once.
        remember: bool,
    },
    /// A card's Deny.
    Deny { card: u64 },
    /// Unlock in the unlock prompt of an allowed program (screen 1.8d).
    Unlock {
        card: u64,
        passphrase: Secret,
        remember: bool,
    },
    /// Cancel (or Escape) in the unlock prompt (screen 1.8d).
    CancelUnlock { card: u64 },
    /// "Log in" in the password prompt of an allowed program (screen 1.8f); Remember saves the
    /// password at once (replacing the saved one).
    LogIn {
        card: u64,
        password: Secret,
        remember: bool,
    },
    /// Cancel (or Escape) in the password prompt (screen 1.8f).
    CancelPassword { card: u64 },
    /// "Trust and connect" or "Replace the saved key" in a host key dialog.
    TrustHostKey {
        card: u64,
        /// "Save it in ~/.ssh/known_hosts" (always saved after the program stopped waiting, and
        /// for a changed key).
        save: bool,
    },
    /// Cancel in a host key dialog.
    CancelHostKey { card: u64 },
    /// Escape or the close button: hide the dialog, answer nothing.
    Hide,
    /// The status bar's Open, or a click on the toast: show the dialog again.
    Show,
    /// Lock all ends every grant.
    EndGrants,
    /// Clear in the Program access log.
    ClearLog,
}

/// What a host key dialog answers `penssh host-key`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostKeyDecision {
    /// Trusted: the `known_hosts` line to print.
    Trusted(String),
    /// Cancelled, or no answer in time.
    NotTrusted,
}

/// What happened to the requests of one `ssh.exe` that `penssh ssh` started, for its exit code
/// (docs/spec.md, "What `penssh ssh` says").
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SshOutcome {
    /// Exit 9: "The user denied <program> access to <profile> in PenSSH."
    Denied { program: String, profile: String },
    /// Exit 11: "PenSSH is waiting for the user to approve access to <profile>."
    NoAnswer { profile: String },
    /// Exit 8: "PenSSH is waiting for the user to unlock key <key>."
    Locked { key: String },
    /// Exit 10: "The host key of <host> was not trusted in PenSSH."
    HostKeyNotTrusted { host: String },
    /// Exit 11: "PenSSH is waiting for the user to type the password of <profile>."
    NoPassword { profile: String },
}

/// What the toast should do after a change (docs/spec.md, "The toast").
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToastAction {
    /// Show (or replace) the one toast of PenSSH; with sound for a new prompt, silently when
    /// only the count went down.
    Show { text: String, sound: bool },
    /// The last prompt went: take the toast out of the notification centre.
    Remove,
}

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

    /// What a password card needs before its Allow can be answered.
    ///
    /// @param card the card.
    /// @return its kind, whether it has a Password field (1.8c) and its profile id, or None
    ///   when the card is gone or asks for a key.
    pub fn card_password(&self, card: u64) -> Option<(CardKind, bool, String)> {
        let state = self.cards.iter().find(|state| state.view.id == card)?;
        if state.view.key.is_some() {
            return None;
        }
        let profile = state.view.profiles.first()?;
        Some((
            state.view.kind,
            state.view.needs_password,
            profile.id.clone(),
        ))
    }

    /// Keeps a password typed in a card for the requests it answers: each live request that
    /// takes passwords, and the next connection of that program and profile when none waits
    /// (`penssh request`, or a program that stopped waiting).
    ///
    /// @param card the card.
    /// @param password the typed password.
    /// @param now the current time.
    pub fn keep_password_for_card(&mut self, card: u64, password: Secret, now: Instant) {
        let Some(state) = self.cards.iter().find(|state| state.view.id == card) else {
            return;
        };
        let Some(profile) = state.view.profiles.first() else {
            return;
        };
        let takers = state
            .waiters
            .iter()
            .filter(|waiter| waiter.reply.is_some() && !waiter.from_request)
            .count();
        let for_next = takers == 0 || state.waiters.iter().any(|waiter| waiter.from_request);
        let uses = takers + usize::from(for_next);
        let program_key = state.program_key.clone();
        let profile_id = profile.id.clone();
        self.kept_passwords
            .retain(|kept| !(kept.program_key == program_key && kept.profile_id == profile_id));
        self.kept_passwords.push(KeptPassword {
            program_key,
            profile_id,
            password,
            uses,
            until: now + self.times.once,
        });
    }

    /// A password was saved for a profile: the open cards that ask for it (1.8c) show only their
    /// buttons now, as with a password saved before.
    ///
    /// @param profile_id the profile.
    pub fn password_saved(&mut self, profile_id: &str) {
        for state in &mut self.cards {
            let for_profile = state
                .view
                .profiles
                .first()
                .is_some_and(|profile| profile.id == profile_id);
            if for_profile && state.view.key.is_none() {
                state.view.needs_password = false;
            }
        }
    }

    /// Takes a kept password for a request of a program.
    ///
    /// @param program_key the program's grant key.
    /// @param profile_id the profile.
    /// @param now the current time.
    /// @return the password, when one is kept and not used up.
    pub fn take_password(
        &mut self,
        program_key: &str,
        profile_id: &str,
        now: Instant,
    ) -> Option<Secret> {
        self.drop_old(now);
        let index = self
            .kept_passwords
            .iter()
            .position(|kept| kept.program_key == program_key && kept.profile_id == profile_id)?;
        let kept = self.kept_passwords.get_mut(index)?;
        kept.uses = kept.uses.saturating_sub(1);
        let password = kept.password.clone();
        if kept.uses == 0 {
            self.kept_passwords.remove(index);
        }
        Some(password)
    }

    /// Tells whether a password is kept for a program and profile.
    ///
    /// @param program_key the program's grant key.
    /// @param profile_id the profile.
    /// @param now the current time.
    /// @return true when one is kept.
    pub fn has_kept_password(&mut self, program_key: &str, profile_id: &str, now: Instant) -> bool {
        self.drop_old(now);
        self.kept_passwords
            .iter()
            .any(|kept| kept.program_key == program_key && kept.profile_id == profile_id)
    }

    /// Drops a kept password: the server did not accept it.
    ///
    /// @param program_key the program's grant key.
    /// @param profile_id the profile.
    pub fn drop_kept_password(&mut self, program_key: &str, profile_id: &str) {
        self.kept_passwords
            .retain(|kept| !(kept.program_key == program_key && kept.profile_id == profile_id));
    }

    /// What became of the earlier password requests of an `ssh.exe`.
    ///
    /// @param ssh_pid its process id.
    /// @param now the current time.
    /// @return the last one, if any.
    pub fn password_ask(&mut self, ssh_pid: u32, now: Instant) -> Option<PasswordAsk> {
        self.drop_old(now);
        self.password_asks.get(&ssh_pid).map(|(ask, _)| *ask)
    }

    /// Notes what became of a password request of an `ssh.exe`.
    ///
    /// @param ssh_pid its process id.
    /// @param ask given, or how it failed.
    /// @param now the current time.
    pub fn note_password_ask(&mut self, ssh_pid: u32, ask: PasswordAsk, now: Instant) {
        self.password_asks.insert(ssh_pid, (ask, now));
    }

    /// "Log in" in the password prompt (1.8f): answers its requests; their password was kept
    /// with [`AccessState::keep_password_for_card`] first.
    ///
    /// @param card the card.
    pub fn log_in(&mut self, card: u64) {
        let Some(state) = self.finish_card(card, AccessResult::Allowed) else {
            return;
        };
        self.log(
            &state.view.program.name,
            &profile_names(&state.view.profiles),
            "password",
            "password typed",
        );
    }

    /// Cancel in the password prompt (1.8f): its requests get no password.
    ///
    /// @param card the card.
    pub fn cancel_password(&mut self, card: u64) {
        let Some(state) = self.finish_card(card, AccessResult::NoPassword) else {
            return;
        };
        self.log(
            &state.view.program.name,
            &profile_names(&state.view.profiles),
            "password",
            "cancelled",
        );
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
mod tests {
    use super::{
        AccessResult, AccessState, AccessTimes, AllowScope, CardKind, CardRequest, GrantCheck,
        HostKeyDecision, KeyRef, PasswordAsk, ProfileRef, SshOutcome, ToastAction,
    };
    use crate::other_programs::process::{ChainLink, Program, Requester};
    use crate::secrets::Secret;
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    fn requester(path: &str, ssh_pid: Option<u32>) -> Requester {
        let name = path.rsplit('\\').next().unwrap().to_owned();
        Requester {
            client: 100,
            links: vec![
                ChainLink {
                    pid: 100,
                    name: "ssh.exe".to_owned(),
                },
                ChainLink {
                    pid: 80,
                    name: name.clone(),
                },
            ],
            ended: false,
            own: false,
            program: Program {
                name,
                path: Some(path.to_owned()),
                pid: Some(80),
                started: None,
                command_line: Some("claude --resume".to_owned()),
            },
            ssh_pid,
            ssh_command_line: None,
            started_by_penssh: false,
        }
    }

    fn profile(name: &str, user: &str) -> ProfileRef {
        ProfileRef {
            id: format!("id-{name}"),
            name: name.to_owned(),
            user: user.to_owned(),
            address: format!("{user}@{name}.example.com"),
        }
    }

    fn key(fingerprint: &str) -> KeyRef {
        KeyRef {
            name: "servers_ed25519".to_owned(),
            file: PathBuf::from(r"C:\keys\servers_ed25519"),
            fingerprint: fingerprint.to_owned(),
            type_label: Some("ED25519".to_owned()),
        }
    }

    fn card_request(
        requester: &Requester,
        profiles: Vec<ProfileRef>,
        kind: CardKind,
        needs_passphrase: bool,
    ) -> CardRequest<'_> {
        CardRequest {
            requester,
            kind,
            profiles,
            key: Some(key("SHA256:a")),
            command: None,
            needs_passphrase,
            needs_password: false,
            password_rejected: false,
            from_request: false,
            signer: None,
        }
    }

    const CLAUDE: &str = r"C:\Tools\claude.exe";

    fn claude_key() -> String {
        CLAUDE.to_lowercase()
    }

    #[test]
    fn a_grant_for_one_profile_never_covers_another() {
        for scope in [AllowScope::Hour, AllowScope::UntilClose] {
            let mut state = AccessState::new(AccessTimes::default());
            let now = Instant::now();
            let asking = requester(CLAUDE, None);
            let web = vec![profile("web-01", "deploy")];
            let opened = state.open_card(
                card_request(&asking, web.clone(), CardKind::Access, false),
                now,
            );
            state.allow(opened.card, scope, now);
            assert!(matches!(
                state.check_grants(&claude_key(), &web, now),
                GrantCheck::Allowed(_)
            ));
            // The same program, another profile; another program, the same profile.
            assert_eq!(
                state.check_grants(&claude_key(), &[profile("shop", "deploy")], now),
                GrantCheck::NotAllowed
            );
            assert_eq!(
                state.check_grants(r"c:\tools\other.exe", &web, now),
                GrantCheck::NotAllowed
            );
            // Both profiles must be covered when the key could be for either.
            assert_eq!(
                state.check_grants(
                    &claude_key(),
                    &[profile("web-01", "deploy"), profile("shop", "deploy")],
                    now
                ),
                GrantCheck::NotAllowed
            );
        }
    }

    #[test]
    fn allow_once_remembers_nothing_an_hour_ends_and_lock_all_ends_every_grant() {
        let mut state = AccessState::new(AccessTimes::default());
        let now = Instant::now();
        let asking = requester(CLAUDE, None);
        let web = vec![profile("web-01", "deploy")];
        let mut opened = state.open_card(
            card_request(&asking, web.clone(), CardKind::Access, false),
            now,
        );
        state.allow(opened.card, AllowScope::Once, now);
        assert_eq!(opened.answer.try_recv().unwrap(), AccessResult::Allowed);
        assert_eq!(state.log_lines()[0].result, "allowed once");
        assert_eq!(
            state.check_grants(&claude_key(), &web, now),
            GrantCheck::NotAllowed
        );

        let opened = state.open_card(
            card_request(&asking, web.clone(), CardKind::Access, false),
            now,
        );
        state.allow(opened.card, AllowScope::Hour, now);
        assert_eq!(state.log_lines()[0].result, "allowed for 1 hour");
        let grant = state.check_grants(&claude_key(), &web, now + Duration::from_secs(3599));
        let GrantCheck::Allowed(text) = grant else {
            panic!("{grant:?}");
        };
        assert!(text.starts_with("used, allowed until "), "{text}");
        assert!(state.view().grants[0].until.is_some());
        assert_eq!(
            state.check_grants(&claude_key(), &web, now + Duration::from_secs(3601)),
            GrantCheck::NotAllowed
        );

        // Until PenSSH closes lasts until Lock all.
        let opened = state.open_card(
            card_request(&asking, web.clone(), CardKind::Access, false),
            now,
        );
        state.allow(opened.card, AllowScope::UntilClose, now);
        assert_eq!(state.log_lines()[0].result, "allowed until PenSSH closes");
        assert_eq!(
            state.check_grants(&claude_key(), &web, now + Duration::from_secs(86_400)),
            GrantCheck::Allowed("used, allowed until PenSSH closes".to_owned())
        );
        assert_eq!(state.view().grants.len(), 1);
        assert_eq!(state.view().grants[0].until, None);
        assert_eq!(state.view().programs_allowed(), 1);
        state.end_grants();
        assert_eq!(
            state.check_grants(&claude_key(), &web, now),
            GrantCheck::NotAllowed
        );
        assert!(state.view().grants.is_empty());
    }

    #[test]
    fn a_typed_password_is_kept_for_its_requests_only_and_lock_all_wipes_it() {
        let mut state = AccessState::new(AccessTimes::default());
        let now = Instant::now();
        let asking = requester(CLAUDE, Some(100));
        let db = vec![profile("db", "root")];
        let password_card = |needs_password: bool| CardRequest {
            key: None,
            needs_password,
            ..card_request(&asking, db.clone(), CardKind::Access, false)
        };

        // One request waits: the password is kept for it alone.
        let mut opened = state.open_card(password_card(true), now);
        let view = state.view();
        assert!(view.cards[0].needs_password);
        assert_eq!(
            state.card_password(opened.card),
            Some((CardKind::Access, true, "id-db".to_owned()))
        );
        state.keep_password_for_card(opened.card, Secret::from("typed"), now);
        state.allow(opened.card, AllowScope::Once, now);
        assert_eq!(opened.answer.try_recv().unwrap(), AccessResult::Allowed);
        assert_eq!(state.log_lines()[0].result, "allowed once");
        assert!(state.has_kept_password(&claude_key(), "id-db", now));
        let taken = state.take_password(&claude_key(), "id-db", now).unwrap();
        assert_eq!(taken.expose(), "typed");
        assert!(state.take_password(&claude_key(), "id-db", now).is_none());

        // An Allow once of `penssh request` is not used up by looking at it.
        let mut opened = state.open_card(
            CardRequest {
                from_request: true,
                ..password_card(true)
            },
            now,
        );
        state.keep_password_for_card(opened.card, Secret::from("typed"), now);
        state.allow(opened.card, AllowScope::Once, now);
        assert_eq!(opened.answer.try_recv().unwrap(), AccessResult::Allowed);
        for _ in 0..2 {
            assert!(matches!(
                state.peek_grants(&claude_key(), &db, now),
                GrantCheck::Allowed(_)
            ));
        }
        // It covers the next connection, for ten minutes at most.
        assert!(state.has_kept_password(&claude_key(), "id-db", now));
        assert!(!state.has_kept_password(
            &claude_key(),
            "id-db",
            now + AccessTimes::default().once + Duration::from_secs(1)
        ));

        // Lock all wipes kept passwords with the grants.
        let opened = state.open_card(
            CardRequest {
                from_request: true,
                ..password_card(true)
            },
            now,
        );
        state.keep_password_for_card(opened.card, Secret::from("typed"), now);
        state.allow(opened.card, AllowScope::UntilClose, now);
        state.end_grants();
        assert!(!state.has_kept_password(&claude_key(), "id-db", now));

        // The password prompt: Cancel is no password, and so is no answer.
        let mut opened = state.open_card(
            CardRequest {
                kind: CardKind::Password,
                password_rejected: true,
                ..password_card(false)
            },
            now,
        );
        assert_eq!(state.view().cards[0].title(), "Password for db");
        assert!(state.view().cards[0].password_rejected);
        state.cancel_password(opened.card);
        assert_eq!(opened.answer.try_recv().unwrap(), AccessResult::NoPassword);
        assert_eq!(state.log_lines()[0].result, "cancelled");
        let opened = state.open_card(
            CardRequest {
                kind: CardKind::Password,
                ..password_card(false)
            },
            now,
        );
        assert_eq!(
            state.stop_waiting(opened.card, opened.waiter),
            AccessResult::NoPassword
        );
        // A key card is not a password card.
        let opened = state.open_card(
            card_request(&asking, db.clone(), CardKind::Access, false),
            now,
        );
        assert_eq!(state.card_password(opened.card), None);

        // What became of an ssh's password request is kept a while.
        state.note_password_ask(100, PasswordAsk::Given, now);
        assert_eq!(state.password_ask(100, now), Some(PasswordAsk::Given));
        assert_eq!(state.password_ask(101, now), None);
    }

    #[test]
    fn deny_holds_for_a_minute_and_hiding_denies_nothing() {
        let mut state = AccessState::new(AccessTimes::default());
        let now = Instant::now();
        let asking = requester(CLAUDE, None);
        let web = vec![profile("web-01", "deploy")];
        let mut opened = state.open_card(
            card_request(&asking, web.clone(), CardKind::Access, false),
            now,
        );
        state.set_hidden(true);
        assert!(state.view().hidden);
        assert!(
            opened.answer.try_recv().is_err(),
            "hiding answered the card"
        );
        assert_eq!(
            state.check_grants(&claude_key(), &web, now),
            GrantCheck::NotAllowed
        );
        state.deny(opened.card, now);
        assert_eq!(opened.answer.try_recv().unwrap(), AccessResult::Denied);
        assert_eq!(
            state.check_grants(&claude_key(), &web, now + Duration::from_secs(12)),
            GrantCheck::DeniedRecently(Duration::from_secs(12))
        );
        // Another profile is not held.
        assert_eq!(
            state.check_grants(&claude_key(), &[profile("shop", "deploy")], now),
            GrantCheck::NotAllowed
        );
        assert_eq!(
            state.check_grants(&claude_key(), &web, now + Duration::from_secs(61)),
            GrantCheck::NotAllowed
        );
        let log = state.log_lines();
        assert_eq!(log[0].result, "denied");
        assert_eq!(log[0].what, "key servers_ed25519");
        assert_eq!(log[0].program, "claude.exe");
        assert_eq!(log[0].profile, "web-01");
    }

    #[test]
    fn a_new_card_shows_the_hidden_dialog_again() {
        let mut state = AccessState::new(AccessTimes::default());
        let now = Instant::now();
        let asking = requester(CLAUDE, None);
        state.open_card(
            card_request(
                &asking,
                vec![profile("web-01", "deploy")],
                CardKind::Access,
                false,
            ),
            now,
        );
        state.set_hidden(true);
        // A request that joins a card leaves it hidden; a new card shows it.
        state.open_card(
            card_request(
                &asking,
                vec![profile("web-01", "deploy")],
                CardKind::Access,
                false,
            ),
            now,
        );
        assert!(state.view().hidden);
        state.open_card(
            card_request(
                &asking,
                vec![profile("shop", "deploy")],
                CardKind::Access,
                false,
            ),
            now,
        );
        assert!(!state.view().hidden);
    }

    #[test]
    fn requests_for_the_same_program_and_profile_share_a_card_and_time_out_one_by_one() {
        let mut state = AccessState::new(AccessTimes::default());
        let now = Instant::now();
        let asking = requester(CLAUDE, None);
        let web = vec![profile("web-01", "deploy")];
        let first = state.open_card(
            card_request(&asking, web.clone(), CardKind::Access, false),
            now,
        );
        let mut second = state.open_card(
            card_request(&asking, web.clone(), CardKind::Access, false),
            now + Duration::from_secs(30),
        );
        assert!(first.new_card);
        assert!(!second.new_card);
        assert_eq!(first.card, second.card);
        assert_eq!(state.view().cards[0].requests, 2);
        // Another profile, or another program, gets its own card.
        let other = requester(r"C:\Tools\cursor.exe", None);
        let third = state.open_card(card_request(&other, web, CardKind::Access, false), now);
        let fourth = state.open_card(
            card_request(
                &asking,
                vec![profile("shop", "deploy")],
                CardKind::Access,
                false,
            ),
            now,
        );
        assert!(third.new_card && fourth.new_card);
        assert_eq!(state.view().cards.len(), 3);
        assert_eq!(state.view().repeated_programs(), ["claude.exe"]);

        // The first request stops waiting; the card stays for the second.
        assert_eq!(
            state.stop_waiting(first.card, first.waiter),
            AccessResult::NoAnswer
        );
        assert!(!state.view().cards[0].stopped_waiting);
        assert_eq!(state.waiting_requests(), 3);
        state.allow(first.card, AllowScope::Once, now + Duration::from_secs(40));
        assert_eq!(second.answer.try_recv().unwrap(), AccessResult::Allowed);
        assert_eq!(state.view().cards.len(), 2);
    }

    #[test]
    fn a_card_stays_ten_minutes_and_a_late_allow_counts_for_the_next_try() {
        let mut state = AccessState::new(AccessTimes::default());
        let now = Instant::now();
        let asking = requester(CLAUDE, None);
        let web = vec![profile("web-01", "deploy")];
        let opened = state.open_card(
            card_request(&asking, web.clone(), CardKind::Access, false),
            now,
        );
        let after_wait = now + Duration::from_secs(60);
        state.stop_waiting(opened.card, opened.waiter);
        assert!(state.view().cards[0].stopped_waiting);
        assert!(!state.tick(after_wait + Duration::from_secs(599)));
        assert_eq!(state.view().cards.len(), 1);
        // Allow once now covers the next request within 10 minutes, once.
        let clicked = after_wait + Duration::from_secs(599);
        state.allow(opened.card, AllowScope::Once, clicked);
        let later = clicked + Duration::from_secs(599);
        assert_eq!(
            state.check_grants(&claude_key(), &web, later),
            GrantCheck::Allowed("used, allowed once".to_owned())
        );
        assert_eq!(
            state.check_grants(&claude_key(), &web, later),
            GrantCheck::NotAllowed
        );

        // Unanswered, the card goes as "no answer" after its 10 minutes.
        let opened = state.open_card(
            card_request(&asking, web.clone(), CardKind::Access, false),
            now,
        );
        state.stop_waiting(opened.card, opened.waiter);
        assert!(state.tick(after_wait + Duration::from_secs(600)));
        assert!(state.view().cards.is_empty());
        assert_eq!(state.log_lines()[0].result, "no answer");

        // A late Allow once ends after its 10 minutes when no request came.
        let opened = state.open_card(
            card_request(&asking, web.clone(), CardKind::Access, false),
            now,
        );
        state.stop_waiting(opened.card, opened.waiter);
        state.allow(opened.card, AllowScope::Once, now);
        assert_eq!(
            state.check_grants(&claude_key(), &web, now + Duration::from_secs(601)),
            GrantCheck::NotAllowed
        );
    }

    #[test]
    fn a_locked_key_times_out_as_locked_and_one_unlock_serves_every_card() {
        let mut state = AccessState::new(AccessTimes::default());
        let now = Instant::now();
        let asking = requester(CLAUDE, None);
        let other = requester(r"C:\Tools\cursor.exe", None);
        let first = state.open_card(
            card_request(
                &asking,
                vec![profile("web-01", "deploy")],
                CardKind::Access,
                true,
            ),
            now,
        );
        let mut unlock = state.open_card(
            card_request(
                &other,
                vec![profile("web-01", "deploy")],
                CardKind::Unlock,
                false,
            ),
            now,
        );
        assert_eq!(
            state.stop_waiting(first.card, first.waiter),
            AccessResult::Locked
        );
        assert_eq!(state.locked_fingerprints(), ["SHA256:a"]);
        state.key_unlocked("SHA256:a");
        let view = state.view();
        // The access card keeps only its buttons; the unlock prompt is answered.
        assert_eq!(view.cards.len(), 1);
        assert!(!view.cards[0].needs_passphrase);
        assert_eq!(unlock.answer.try_recv().unwrap(), AccessResult::Allowed);
        assert_eq!(state.log_lines()[0].result, "unlocked");
        assert!(state.locked_fingerprints().is_empty());

        // Unanswered after its 10 minutes, a card with a passphrase goes as "key locked".
        let opened = state.open_card(
            card_request(
                &asking,
                vec![profile("shop", "deploy")],
                CardKind::Access,
                true,
            ),
            now,
        );
        state.stop_waiting(opened.card, opened.waiter);
        state.tick(now + Duration::from_secs(660));
        assert_eq!(state.log_lines()[0].result, "key locked");
    }

    #[test]
    fn cancel_in_the_unlock_prompt_fails_with_a_locked_key() {
        let mut state = AccessState::new(AccessTimes::default());
        let now = Instant::now();
        let asking = requester(CLAUDE, Some(100));
        state.note_ssh(100, Some(30), "id-web-01", None, now);
        let mut opened = state.open_card(
            card_request(
                &asking,
                vec![profile("web-01", "deploy")],
                CardKind::Unlock,
                false,
            ),
            now,
        );
        state.cancel_unlock(opened.card);
        assert_eq!(opened.answer.try_recv().unwrap(), AccessResult::Locked);
        assert_eq!(
            state.ssh_note(100).unwrap().outcome,
            Some(SshOutcome::Locked {
                key: "servers_ed25519".to_owned()
            })
        );
        assert_eq!(state.log_lines()[0].result, "cancelled");
    }

    #[test]
    fn root_makes_allow_once_the_primary_and_titles_name_the_users() {
        let mut state = AccessState::new(AccessTimes::default());
        let now = Instant::now();
        let asking = requester(CLAUDE, None);
        state.open_card(
            card_request(
                &asking,
                vec![profile("web-01", "deploy"), profile("shop", "deploy")],
                CardKind::Access,
                false,
            ),
            now,
        );
        state.open_card(
            card_request(
                &asking,
                vec![profile("db", "root")],
                CardKind::Access,
                false,
            ),
            now,
        );
        let view = state.view();
        assert_eq!(
            view.cards[0].title(),
            "Allow access to web-01 or shop (deploy)"
        );
        assert!(!view.cards[0].root);
        assert_eq!(view.cards[1].title(), "Allow access to db (root)");
        assert!(view.cards[1].root);
        assert_eq!(view.cards[0].chain, "ssh.exe \u{2190} claude.exe");
        assert_eq!(view.waiting(), 2);
    }

    #[test]
    fn one_toast_is_shown_replaced_and_removed() {
        let mut state = AccessState::new(AccessTimes::default());
        let now = Instant::now();
        let asking = requester(CLAUDE, None);
        let web = vec![profile("web-01", "deploy")];
        let first = state.open_card(
            card_request(&asking, web.clone(), CardKind::Access, false),
            now,
        );
        let one = "claude.exe wants to log in to web-01 (deploy) \u{2014} confirm in PenSSH";
        assert_eq!(
            state.toast_change(),
            Some(ToastAction::Show {
                text: one.to_owned(),
                sound: true
            })
        );
        // A request that joins the card changes nothing.
        state.open_card(card_request(&asking, web, CardKind::Access, false), now);
        assert_eq!(state.toast_change(), None);
        let second = state.open_card(
            card_request(
                &asking,
                vec![profile("shop", "deploy")],
                CardKind::Access,
                false,
            ),
            now,
        );
        assert_eq!(
            state.toast_change(),
            Some(ToastAction::Show {
                text: "2 access requests waiting \u{2014} confirm in PenSSH".to_owned(),
                sound: true
            })
        );
        // One answered: replaced silently.
        state.deny(second.card, now);
        assert_eq!(
            state.toast_change(),
            Some(ToastAction::Show {
                text: one.to_owned(),
                sound: false
            })
        );
        state.deny(first.card, now);
        assert_eq!(state.toast_change(), Some(ToastAction::Remove));
        assert_eq!(state.toast_change(), None);
    }

    #[test]
    fn host_key_dialogs_are_shared_and_answered() {
        use russh::keys::ssh_key::PublicKey;

        let key = PublicKey::from_openssh(
            "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl",
        )
        .unwrap();
        let mut state = AccessState::new(AccessTimes::default());
        let now = Instant::now();
        let asking = requester(CLAUDE, Some(100));
        state.note_ssh(100, Some(30), "id-web-01", None, now);
        let first = state.open_host_key(&asking, "web-01.example.com", 22, &key, None, now);
        let mut second = state.open_host_key(&asking, "web-01.example.com", 22, &key, None, now);
        assert_eq!(first.card, second.card);
        assert_eq!(state.view().host_keys.len(), 1);
        assert_eq!(state.view().host_keys[0].key_type, "ED25519");
        assert_eq!(
            state.toast_change(),
            Some(ToastAction::Show {
                text: "claude.exe is connecting to web-01.example.com, whose host key PenSSH does not know \u{2014} check it in PenSSH".to_owned(),
                sound: true
            })
        );
        // The first ssh stops waiting; it is told the key was not trusted.
        state.host_key_stop_waiting(first.card, first.waiter);
        assert_eq!(
            state.ssh_note(100).unwrap().outcome,
            Some(SshOutcome::HostKeyNotTrusted {
                host: "web-01.example.com:22".to_owned()
            })
        );
        assert!(!state.view().host_keys[0].stopped_waiting);
        state.finish_host_key(
            first.card,
            &HostKeyDecision::Trusted("web-01.example.com ssh-ed25519 AAAA".to_owned()),
            "trusted",
        );
        assert!(matches!(
            second.answer.try_recv().unwrap(),
            HostKeyDecision::Trusted(_)
        ));
        let log = &state.log_lines()[0];
        assert_eq!(log.what, "host key of web-01.example.com:22");
        assert_eq!(log.result, "trusted");
        assert!(state.view().host_keys.is_empty());
    }

    #[test]
    fn the_log_keeps_five_hundred_lines_and_clears() {
        let mut state = AccessState::new(AccessTimes::default());
        for index in 0..510 {
            state.log("claude.exe", "web-01", "key a", &format!("line {index}"));
        }
        let log = state.log_lines();
        assert_eq!(log.len(), 500);
        assert_eq!(log[0].result, "line 509");
        state.clear_log();
        assert!(state.log_lines().is_empty());
        // The toast problem is logged once per run.
        state.log_toast_problem("Windows notifications are off for PenSSH");
        state.log_toast_problem("Windows notifications are off for PenSSH");
        assert_eq!(state.log_lines().len(), 1);
    }
}
