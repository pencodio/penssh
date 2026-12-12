//! The public types of access control: the times, the cards, the views, the commands and the
//! outcomes the gate and the UI exchange with the state.

use super::{Duration, PathBuf, Secret, Signer, profile_names};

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
