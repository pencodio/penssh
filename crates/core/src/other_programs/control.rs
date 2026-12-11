//! The control pipe, `\\.\pipe\penssh-control-<user>` (docs/spec.md, Milestone 11, "penssh and
//! penssh-askpass", "Control pipe messages"): how `penssh` and `penssh-askpass` talk to the
//! running PenSSH. It is open to the current user only, refuses remote clients and is made as the
//! first instance, like the agent pipe. Each connection carries one request and one answer,
//! each a JSON object after its length (4 bytes, little-endian), at most 64 KiB.
//!
//! The messages hold no secret in this step. A request that would need the user (access, host
//! keys) is answered without a prompt until the prompts exist.

use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeServer};
use zeroize::Zeroizing;

use super::access::{AccessResult, HostKeyDecision, SshOutcome};
use super::alias;
use super::gate::{AccessStart, Gate, PasswordReply, ProfileHostKey, SshWatch};
use crate::agent::security::PipeSecurity;
use crate::agent::{AgentView, KeyState, Notify};
use crate::profiles::{Login, Profile};

/// The largest request or answer, in bytes (the JSON without its length).
pub const MAX_MESSAGE: usize = 64 * 1024;

/// How long a request may take to arrive, and an answer to come back, except while a prompt
/// waits for the user.
pub const ANSWER_TIME: Duration = Duration::from_secs(5);

/// The message of [`ControlAnswer::NotSupported`] for a request this PenSSH cannot answer yet.
pub const NOT_SUPPORTED_YET: &str = "This PenSSH cannot answer this request yet.";

/// How long `access_wait` waits for the user at most: the 60 s of a request and some room.
pub const ACCESS_WAIT_TIME: Duration = Duration::from_secs(70);

/// What a program asks PenSSH.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "request", rename_all = "snake_case")]
pub enum ControlRequest {
    /// Whether PenSSH runs, its version and process, the unlocked keys (`penssh status`).
    Status,
    /// The profile a host name means: its alias, then its name, ignoring case.
    Profile { host: String },
    /// Allow the asking program to use a profile (`penssh request <host>`): answered at once,
    /// or with `waiting` and a ticket while the prompt is open.
    Access { host: String },
    /// Waits for the end of a `penssh request` whose prompt is open.
    AccessWait { ticket: u64 },
    /// `penssh ssh` started an `ssh.exe` for a host: noted, then answered when a prompt opens
    /// for it (`ssh_waiting`) or it ends (`ssh_ended`).
    SshStarted {
        ssh_pid: u32,
        host: String,
        #[serde(default)]
        command: Option<String>,
    },
    /// What happened to the requests of an `ssh.exe` that `penssh ssh` started.
    SshOutcome { ssh_pid: u32 },
    /// A server key that ssh met, from `penssh host-key` (`KnownHostsCommand`).
    HostKey {
        /// `HOSTNAME` or `ADDRESS` (ssh's `%I`).
        reason: String,
        /// The host as ssh connects to it (`%H`).
        host: String,
        /// The port (`%p`).
        port: u16,
        /// The key type: `ssh-ed25519` (`%t`).
        key_type: String,
        /// The key in base64 (`%K`).
        key: String,
    },
    /// `penssh ssh` with an ssh older than 8.5 (no `KnownHostsCommand`): check the profile's
    /// host key before ssh starts. Answered with `host_key`.
    CheckHostKey { host: String },
    /// Bring PenSSH's main window to the front (`penssh open`).
    Open,
    /// `penssh-askpass`: the password of a profile for the ssh that runs it (the profile id
    /// from `PENSSH_PROFILE`). Answered with `password` or `password_refused`, after the user
    /// was asked when needed.
    Password { profile: String },
    /// `penssh status <host>`: what the asking program needs before it can use the profile.
    /// It never opens a prompt.
    HostStatus { host: String },
}

/// The answer to a `penssh host-key` whose host is not a plain host name or address.
///
/// @return the answer.
fn bad_host() -> ControlAnswer {
    ControlAnswer::BadRequest {
        message: "The host name is not valid.".to_owned(),
    }
}

/// What PenSSH answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "answer", rename_all = "snake_case")]
pub enum ControlAnswer {
    /// The answer to [`ControlRequest::Status`].
    Status(StatusAnswer),
    /// The profile a host name means.
    Profile(ProfileAnswer),
    /// No profile has that alias or name.
    NoProfile { host: String },
    /// What PenSSH says about a server key; with the `known_hosts` line to print when trusted.
    HostKey {
        result: HostKeyResult,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        line: Option<String>,
    },
    /// How a `penssh request` stands.
    Access(AccessAnswer),
    /// A prompt opened for the `ssh.exe` that `penssh ssh` named.
    SshWaiting,
    /// That `ssh.exe` ended without a prompt.
    SshEnded,
    /// What happened to that `ssh.exe`'s requests; None when nothing went wrong in PenSSH.
    SshOutcome { outcome: Option<SshOutcome> },
    /// The main window was asked to come to the front.
    Opened,
    /// The password for `penssh-askpass`, the only answer that holds a secret.
    Password { password: PasswordText },
    /// No password for `penssh-askpass`, and why.
    PasswordRefused {
        reason: PasswordRefusal,
        /// The profile's name (its id when PenSSH does not know it).
        profile: String,
    },
    /// What the asking program needs before it can use a profile (`penssh status <host>`).
    HostStatus(HostStatusAnswer),
    /// PenSSH understood the request but does not answer it yet.
    NotSupported { message: String },
    /// The request could not be read.
    BadRequest { message: String },
}

/// The status of the running PenSSH.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusAnswer {
    /// The app's version: "0.2.0".
    pub version: String,
    /// The app's process id.
    pub pid: u32,
    /// The unlocked keys, each once.
    pub keys: Vec<UnlockedKeyAnswer>,
    /// The generated ssh config's full path, or None when `LOCALAPPDATA` is not set.
    pub ssh_config: Option<String>,
    /// The active grants.
    #[serde(default)]
    pub allowed: Vec<AllowedAnswer>,
    /// Whether `~/.ssh/config` includes the generated config; None when it cannot be read.
    #[serde(default)]
    pub included: Option<bool>,
}

/// What a program needs before it can use a profile (`penssh status <host>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostStatusAnswer {
    /// The profile's alias.
    pub host: String,
    /// The program the user would be asked about: `claude.exe`.
    pub program: String,
    /// What the user must do first; empty when the program can connect now.
    pub needs: Vec<HostNeed>,
    /// The key's name, for "key <name> is locked".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
}

/// One thing the user must do before a program can use a profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostNeed {
    /// Allow the program.
    Approval,
    /// Unlock the profile's key.
    Unlock,
    /// Type the profile's password (none is saved).
    Password,
}

/// Why `penssh-askpass` gets no password.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PasswordRefusal {
    /// The user denied the program (or did so a moment ago).
    Denied,
    /// The user did not answer the access prompt in time.
    NoAnswer,
    /// Too many requests wait already.
    Busy,
    /// No password: the password prompt got none, or none could be read.
    NoPassword,
    /// No password profile has that id.
    NoProfile,
}

/// A password on its way from PenSSH to `penssh-askpass`. In JSON it is the hex of its UTF-8
/// bytes, so the JSON reader never copies it through an escape buffer; every copy is wiped when
/// dropped, and it never prints.
#[derive(Clone, PartialEq, Eq)]
pub struct PasswordText(zeroize::Zeroizing<Vec<u8>>);

impl PasswordText {
    /// Makes the text of a password.
    ///
    /// @param password the password.
    /// @return the text.
    pub fn new(password: &crate::secrets::Secret) -> PasswordText {
        PasswordText(zeroize::Zeroizing::new(
            password.expose().as_bytes().to_vec(),
        ))
    }

    /// The password's UTF-8 bytes.
    ///
    /// @return the bytes.
    pub fn bytes(&self) -> &[u8] {
        &self.0
    }
}

impl std::fmt::Debug for PasswordText {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("PasswordText(hidden)")
    }
}

/// The hex digits, lower case.
const HEX_DIGITS: &[u8; 16] = b"0123456789abcdef";

impl Serialize for PasswordText {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut hex = zeroize::Zeroizing::new(String::with_capacity(self.0.len() * 2));
        for byte in self.0.iter() {
            hex.push(char::from(HEX_DIGITS[usize::from(byte >> 4)]));
            hex.push(char::from(HEX_DIGITS[usize::from(byte & 0x0f)]));
        }
        serializer.serialize_str(&hex)
    }
}

/// The value of one hex digit.
///
/// @param digit the digit's byte.
/// @return 0 to 15, or None when it is not a hex digit.
fn hex_value(digit: u8) -> Option<u8> {
    match digit {
        b'0'..=b'9' => Some(digit - b'0'),
        b'a'..=b'f' => Some(digit - b'a' + 10),
        b'A'..=b'F' => Some(digit - b'A' + 10),
        _ => None,
    }
}

/// Reads a [`PasswordText`] from its hex.
struct PasswordTextVisitor;

impl serde::de::Visitor<'_> for PasswordTextVisitor {
    type Value = PasswordText;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("the hex of a password")
    }

    fn visit_str<E: serde::de::Error>(self, hex: &str) -> Result<PasswordText, E> {
        let digits = hex.as_bytes();
        let (pairs, rest) = digits.as_chunks::<2>();
        if !rest.is_empty() {
            return Err(E::custom("the password's hex has an odd length"));
        }
        let mut bytes = zeroize::Zeroizing::new(Vec::with_capacity(pairs.len()));
        for [high, low] in pairs {
            let (Some(high), Some(low)) = (hex_value(*high), hex_value(*low)) else {
                return Err(E::custom(
                    "the password's hex has a character that is not hex",
                ));
            };
            bytes.push((high << 4) | low);
        }
        Ok(PasswordText(bytes))
    }

    fn visit_string<E: serde::de::Error>(self, hex: String) -> Result<PasswordText, E> {
        let hex = zeroize::Zeroizing::new(hex);
        self.visit_str(&hex)
    }
}

impl<'de> Deserialize<'de> for PasswordText {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<PasswordText, D::Error> {
        deserializer.deserialize_str(PasswordTextVisitor)
    }
}

/// One active grant in the status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AllowedAnswer {
    /// The program's exe name.
    pub program: String,
    /// The profile's name.
    pub profile: String,
    /// `13:41`, or None until PenSSH closes (or for an Allow once).
    pub until: Option<String>,
    /// It covers the program's next connection only (an Allow once).
    #[serde(default)]
    pub once: bool,
}

/// How a `penssh request` stands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccessAnswer {
    pub result: AccessAnswerResult,
    /// The ticket to wait with, while `waiting`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ticket: Option<u64>,
    /// The program the user is asked about.
    pub program: String,
    /// The profile's name.
    pub profile: String,
    /// The key's name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
}

/// The result of a `penssh request`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccessAnswerResult {
    /// Allowed, and the key is unlocked.
    Ready,
    /// A prompt is open: wait with the ticket.
    Waiting,
    Denied,
    NoAnswer,
    Locked,
    /// Too many requests wait already.
    Busy,
    /// The password prompt got no password (no answer, or Cancel).
    NoPassword,
}

impl AccessAnswerResult {
    /// The answer for how an access request ended.
    ///
    /// @param result how it ended.
    /// @return the answer's result.
    pub fn from_result(result: AccessResult) -> AccessAnswerResult {
        match result {
            AccessResult::Allowed => AccessAnswerResult::Ready,
            AccessResult::Denied => AccessAnswerResult::Denied,
            AccessResult::NoAnswer => AccessAnswerResult::NoAnswer,
            AccessResult::Locked => AccessAnswerResult::Locked,
            AccessResult::Busy => AccessAnswerResult::Busy,
            AccessResult::NoPassword => AccessAnswerResult::NoPassword,
        }
    }
}

/// One unlocked key in the status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnlockedKeyAnswer {
    /// The key's file name: `servers_ed25519`.
    pub name: String,
    /// `SHA256:…`, when known.
    pub fingerprint: Option<String>,
    /// Minutes until it locks itself, rounded up; None when it never locks.
    pub locks_in_minutes: Option<u64>,
}

/// One profile, without secrets or key file paths.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileAnswer {
    /// The profile id (the Credential Manager target is `penssh/<id>`).
    pub id: String,
    /// The profile's name.
    pub name: String,
    /// The alias, the host name for ssh.
    pub host: String,
    /// The server's host name or address.
    pub hostname: String,
    pub port: u16,
    /// The user name; empty lets ssh use the Windows user name.
    pub user: String,
    /// `key` or `password`.
    pub login: Login,
    /// ProxyJump hops; empty for none.
    pub proxy_jump: String,
    /// False for a key profile without a key.
    pub has_key: bool,
}

/// What PenSSH says about a server key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostKeyResult {
    /// It is in `~/.ssh/known_hosts` for this host and port.
    Known,
    /// The user trusted it in PenSSH: print the line so ssh goes on.
    Trusted,
    /// It is unknown or changed and the user did not trust it: ssh must stop.
    NotTrusted,
    /// Not checked (`check_host_key` only): a ProxyJump profile, or a host that could not be
    /// reached; ssh checks it as usual.
    NotChecked,
    /// Not asked (`check_host_key` only): too many requests are waiting in PenSSH.
    Busy,
}

/// Why a request to the control pipe got no answer.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ControlError {
    /// No PenSSH has the pipe open.
    #[error("PenSSH is not running.")]
    NotRunning,
    /// PenSSH did not answer in time.
    #[error("PenSSH did not answer in time.")]
    TimedOut,
    /// The request is larger than [`MAX_MESSAGE`].
    #[error("The request is too long.")]
    TooLong,
    /// The answer could not be read.
    #[error("PenSSH's answer could not be read: {0}")]
    BadAnswer(String),
    /// The pipe failed.
    #[error("The control pipe failed: {0}")]
    Pipe(String),
    /// The pipe belongs to another Windows account: not this user's PenSSH.
    #[error("The control pipe belongs to another Windows account, so it is not your PenSSH.")]
    NotOwnPipe,
}

/// Why a message could not be read.
#[derive(Debug)]
pub enum FrameError {
    /// Its length is over [`MAX_MESSAGE`]; nothing more was read.
    TooLong(usize),
    /// The stream failed or ended early.
    Io(io::Error),
}

/// Writes one message: its length (4 bytes, little-endian), then the bytes.
///
/// @param writer the stream.
/// @param message the JSON bytes.
/// @return an error for a message over [`MAX_MESSAGE`] (nothing is written) or a failed write.
pub async fn write_message<W: AsyncWrite + Unpin>(
    writer: &mut W,
    message: &[u8],
) -> io::Result<()> {
    if message.len() > MAX_MESSAGE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the message is over 64 KiB",
        ));
    }
    let length = u32::try_from(message.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "the message is too long"))?;
    // The answer to `penssh-askpass` holds a password: the frame is wiped like the message.
    let mut frame = Zeroizing::new(Vec::with_capacity(4 + message.len()));
    frame.extend_from_slice(&length.to_le_bytes());
    frame.extend_from_slice(message);
    writer.write_all(&frame).await?;
    writer.flush().await
}

/// Reads one message written by [`write_message`].
///
/// @param reader the stream.
/// @return the JSON bytes (wiped when dropped: an answer may hold a password), or why they
///   could not be read.
pub async fn read_message<R: AsyncRead + Unpin>(
    reader: &mut R,
) -> Result<Zeroizing<Vec<u8>>, FrameError> {
    let mut length = [0_u8; 4];
    reader
        .read_exact(&mut length)
        .await
        .map_err(FrameError::Io)?;
    let length = usize::try_from(u32::from_le_bytes(length)).unwrap_or(usize::MAX);
    if length > MAX_MESSAGE {
        return Err(FrameError::TooLong(length));
    }
    let mut message = Zeroizing::new(vec![0_u8; length]);
    reader
        .read_exact(&mut message)
        .await
        .map_err(FrameError::Io)?;
    Ok(message)
}

/// Counts the bytes written to it.
struct ByteCount(usize);

impl io::Write for ByteCount {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 += bytes.len();
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Writes a value as JSON into a buffer that is wiped when dropped. The buffer gets its full
/// size first, so it never grows and leaves no unwiped copy behind (the answer to
/// `penssh-askpass` holds a password).
///
/// @param value the value.
/// @return the JSON bytes, or the serializer's error.
pub fn wiped_json<T: Serialize>(value: &T) -> serde_json::Result<Zeroizing<Vec<u8>>> {
    let mut count = ByteCount(0);
    serde_json::to_writer(&mut count, value)?;
    let mut bytes = Zeroizing::new(Vec::with_capacity(count.0));
    serde_json::to_writer(&mut *bytes, value)?;
    Ok(bytes)
}

/// What the control pipe answers from: the profiles, the agent and the files of PenSSH.
#[derive(Clone)]
pub struct ControlState {
    /// The profiles as PenSSH has them, in their saved order.
    pub profiles: Arc<Mutex<Vec<Profile>>>,
    /// The agent's snapshot, for the unlocked keys.
    pub agent: AgentView,
    /// The generated ssh config.
    pub ssh_config: Option<PathBuf>,
    /// `~/.ssh/known_hosts`.
    pub known_hosts: Option<PathBuf>,
    /// The user folder, for `~/.ssh/config` and its `Include` lines (the status's
    /// `included`); None leaves `included` unknown.
    pub home: Option<PathBuf>,
    /// The app's version.
    pub version: String,
    /// The app's process id.
    pub pid: u32,
    /// Where `penssh open` asks the main window to come to the front.
    pub front: FrontRequests,
    /// Access control; None answers access as `not_supported` and host keys from
    /// `known_hosts` only (tests of the plain messages).
    pub gate: Option<Gate>,
}

/// The requests of `penssh open` to bring the main window to the front, until the app takes
/// them. Several requests before the app looks are one.
#[derive(Clone)]
pub struct FrontRequests {
    asked: Arc<AtomicBool>,
    notify: Notify,
}

impl FrontRequests {
    /// Makes an empty request slot.
    ///
    /// @param notify wakes the app when a request comes in.
    /// @return the slot.
    pub fn new(notify: Notify) -> FrontRequests {
        FrontRequests {
            asked: Arc::new(AtomicBool::new(false)),
            notify,
        }
    }

    /// Records a request and wakes the app.
    pub fn ask(&self) {
        self.asked.store(true, Ordering::SeqCst);
        (self.notify)();
    }

    /// Takes the request, if one came in since the last call.
    ///
    /// @return true once per request.
    pub fn take(&self) -> bool {
        self.asked.swap(false, Ordering::SeqCst)
    }
}

impl ControlState {
    /// Answers one request. It may read `known_hosts`, so run it off the engine's tasks
    /// (`spawn_blocking`).
    ///
    /// @param request the request.
    /// @return the answer.
    pub fn answer(&self, request: ControlRequest) -> ControlAnswer {
        match request {
            ControlRequest::Status => ControlAnswer::Status(self.status()),
            ControlRequest::Profile { host } => self.profile(&host),
            ControlRequest::Access { host } => match self.profile(&host) {
                ControlAnswer::Profile(_) => ControlAnswer::NotSupported {
                    message: NOT_SUPPORTED_YET.to_owned(),
                },
                other => other,
            },
            ControlRequest::AccessWait { .. }
            | ControlRequest::SshStarted { .. }
            | ControlRequest::CheckHostKey { .. }
            | ControlRequest::SshOutcome { .. }
            | ControlRequest::Password { .. }
            | ControlRequest::HostStatus { .. } => ControlAnswer::NotSupported {
                message: NOT_SUPPORTED_YET.to_owned(),
            },
            ControlRequest::HostKey {
                reason: _,
                host,
                port,
                key_type,
                key,
            } => self.host_key(&host, port, &key_type, &key),
            ControlRequest::Open => {
                self.front.ask();
                ControlAnswer::Opened
            }
        }
    }

    /// The status answer.
    ///
    /// @return the version, process, unlocked keys and the generated config's path.
    fn status(&self) -> StatusAnswer {
        let snapshot = self.agent.snapshot();
        let now = std::time::Instant::now();
        let mut keys: Vec<UnlockedKeyAnswer> = Vec::new();
        for key in &snapshot.keys {
            if !matches!(key.state, KeyState::Unlocked { .. }) {
                continue;
            }
            // Two files with the same key are one unlocked key.
            let seen = keys.iter().any(|other| {
                key.sha256.is_some() && other.fingerprint.as_deref() == key.sha256.as_deref()
            });
            if seen {
                continue;
            }
            keys.push(UnlockedKeyAnswer {
                name: key.name.clone(),
                fingerprint: key.sha256.clone(),
                locks_in_minutes: key.minutes_left(now),
            });
        }
        StatusAnswer {
            version: self.version.clone(),
            pid: self.pid,
            keys,
            ssh_config: self
                .ssh_config
                .as_ref()
                .map(|path| path.display().to_string()),
            allowed: self
                .gate
                .as_ref()
                .map(|gate| {
                    gate.view()
                        .grants
                        .into_iter()
                        .map(|grant| AllowedAnswer {
                            program: grant.program,
                            profile: grant.profile,
                            until: grant.until,
                            once: grant.once,
                        })
                        .collect()
                })
                .unwrap_or_default(),
            included: match (self.ssh_config.as_deref(), self.home.as_deref()) {
                (Some(generated), Some(home)) => super::include::included(generated, home),
                _ => None,
            },
        }
    }

    /// The profile a host name means.
    ///
    /// @param host the host name as given.
    /// @return the profile, or `NoProfile`.
    fn profile(&self, host: &str) -> ControlAnswer {
        let profiles = match self.profiles.lock() {
            Ok(profiles) => profiles.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        };
        let aliases = alias::aliases(&profiles);
        let found = alias::find_profile(&profiles, host)
            .and_then(|index| Some((profiles.get(index)?, aliases.get(index)?)));
        match found {
            Some((profile, alias)) => ControlAnswer::Profile(ProfileAnswer {
                id: profile.id.clone(),
                name: profile.name.clone(),
                host: alias.clone(),
                hostname: profile.host.clone(),
                port: profile.port,
                user: profile.user.clone(),
                login: profile.login,
                proxy_jump: profile.proxy_jump.clone(),
                has_key: profile.login == Login::Password || !profile.key_file.trim().is_empty(),
            }),
            None => ControlAnswer::NoProfile {
                host: host.to_owned(),
            },
        }
    }

    /// Checks a server key against `known_hosts` when there is no gate (tests that serve the
    /// pipe themselves): a key that is not there is not trusted.
    ///
    /// @param host the host as ssh passed it (`%H`).
    /// @param port the port.
    /// @param key_type the key type.
    /// @param key the key in base64.
    /// @return the answer.
    fn host_key(&self, host: &str, port: u16, key_type: &str, key: &str) -> ControlAnswer {
        let Some(host) = super::gate::known_hosts_host(host, port) else {
            return bad_host();
        };
        let host = host.as_str();
        let parsed = russh::keys::ssh_key::PublicKey::from_openssh(&format!("{key_type} {key}"));
        let Ok(public) = parsed else {
            return ControlAnswer::BadRequest {
                message: "The host key could not be read.".to_owned(),
            };
        };
        let known = self.known_hosts.as_deref().is_some_and(|known_hosts| {
            matches!(
                crate::ssh::host_keys::check(known_hosts, host, port, &public),
                Ok(crate::ssh::host_keys::HostKeyStatus::Known)
            )
        });
        let result = if known {
            HostKeyResult::Known
        } else {
            HostKeyResult::NotTrusted
        };
        ControlAnswer::HostKey { result, line: None }
    }

    /// Answers one request, through access control when there is a gate. Requests that wait for
    /// the user wait here; the rest run off the async tasks.
    ///
    /// @param request the request.
    /// @param client the pipe client's process id (0 when unknown).
    /// @return the answer.
    pub async fn answer_async(&self, request: ControlRequest, client: u32) -> ControlAnswer {
        let Some(gate) = self.gate.clone() else {
            return self.answer_blocking(request).await;
        };
        match request {
            ControlRequest::Access { host } => {
                let profile = match self.answer_blocking(ControlRequest::Profile { host }).await {
                    ControlAnswer::Profile(profile) => profile,
                    other => return other,
                };
                match gate.request_access(client, &profile.id).await {
                    Some(AccessStart::Done(report)) => ControlAnswer::Access(AccessAnswer {
                        result: AccessAnswerResult::from_result(report.result),
                        ticket: None,
                        program: report.program,
                        profile: report.profile,
                        key: report.key,
                    }),
                    Some(AccessStart::Waiting { ticket, report }) => {
                        ControlAnswer::Access(AccessAnswer {
                            result: AccessAnswerResult::Waiting,
                            ticket: Some(ticket),
                            program: report.program,
                            profile: report.profile,
                            key: report.key,
                        })
                    }
                    None => ControlAnswer::NotSupported {
                        message: NOT_SUPPORTED_YET.to_owned(),
                    },
                }
            }
            ControlRequest::AccessWait { ticket } => {
                let result = gate.wait_ticket(ticket, ACCESS_WAIT_TIME).await;
                ControlAnswer::Access(AccessAnswer {
                    result: AccessAnswerResult::from_result(result),
                    ticket: None,
                    program: String::new(),
                    profile: String::new(),
                    key: None,
                })
            }
            ControlRequest::SshStarted {
                ssh_pid,
                host,
                command,
            } => match gate.watch_ssh(client, ssh_pid, &host, command).await {
                SshWatch::Waiting => ControlAnswer::SshWaiting,
                SshWatch::Ended | SshWatch::NotYours => ControlAnswer::SshEnded,
            },
            ControlRequest::SshOutcome { ssh_pid } => ControlAnswer::SshOutcome {
                outcome: gate.ssh_outcome(ssh_pid),
            },
            ControlRequest::HostKey {
                reason: _,
                host,
                port,
                key_type,
                key,
            } => {
                if super::gate::known_hosts_host(&host, port).is_none() {
                    return bad_host();
                }
                let parsed =
                    russh::keys::ssh_key::PublicKey::from_openssh(&format!("{key_type} {key}"));
                let Ok(public) = parsed else {
                    return ControlAnswer::BadRequest {
                        message: "The host key could not be read.".to_owned(),
                    };
                };
                match gate.host_key(client, &host, port, &public).await {
                    None => ControlAnswer::HostKey {
                        result: HostKeyResult::Known,
                        line: None,
                    },
                    Some(HostKeyDecision::Trusted(line)) => ControlAnswer::HostKey {
                        result: HostKeyResult::Trusted,
                        line: Some(line),
                    },
                    Some(HostKeyDecision::NotTrusted) => ControlAnswer::HostKey {
                        result: HostKeyResult::NotTrusted,
                        line: None,
                    },
                }
            }
            ControlRequest::CheckHostKey { host } => {
                let profile = match self.answer_blocking(ControlRequest::Profile { host }).await {
                    ControlAnswer::Profile(profile) => profile,
                    other => return other,
                };
                let (result, line) = match gate.check_profile_host_key(client, &profile.id).await {
                    ProfileHostKey::Known => (HostKeyResult::Known, None),
                    ProfileHostKey::NotChecked => (HostKeyResult::NotChecked, None),
                    ProfileHostKey::Busy => (HostKeyResult::Busy, None),
                    ProfileHostKey::Decided(HostKeyDecision::Trusted(line)) => {
                        (HostKeyResult::Trusted, Some(line))
                    }
                    ProfileHostKey::Decided(HostKeyDecision::NotTrusted) => {
                        (HostKeyResult::NotTrusted, None)
                    }
                };
                ControlAnswer::HostKey { result, line }
            }
            ControlRequest::Password { profile } => match gate.password(client, &profile).await {
                PasswordReply::Password(password) => ControlAnswer::Password {
                    password: PasswordText::new(&password),
                },
                PasswordReply::Refused { reason, profile } => {
                    ControlAnswer::PasswordRefused { reason, profile }
                }
            },
            ControlRequest::HostStatus { host } => {
                let profile = match self.answer_blocking(ControlRequest::Profile { host }).await {
                    ControlAnswer::Profile(profile) => profile,
                    other => return other,
                };
                match gate.host_status(client, &profile.id).await {
                    Some(status) => ControlAnswer::HostStatus(HostStatusAnswer {
                        host: profile.host,
                        program: status.program,
                        needs: status.needs,
                        key: status.key,
                    }),
                    None => ControlAnswer::NoProfile { host: profile.host },
                }
            }
            other => self.answer_blocking(other).await,
        }
    }

    /// [`ControlState::answer`] off the async tasks (it may read files).
    ///
    /// @param request the request.
    /// @return the answer.
    async fn answer_blocking(&self, request: ControlRequest) -> ControlAnswer {
        let state = self.clone();
        tokio::task::spawn_blocking(move || state.answer(request))
            .await
            .unwrap_or_else(|_| ControlAnswer::BadRequest {
                message: "PenSSH could not answer.".to_owned(),
            })
    }
}

/// The control pipe, listening for clients.
pub struct ControlPipe {
    name: String,
    security: PipeSecurity,
    next: NamedPipeServer,
}

impl ControlPipe {
    /// Creates the pipe as its first instance, so a second PenSSH (or any other program that got
    /// there first) cannot share the name. Needs a tokio runtime.
    ///
    /// @param name the pipe name: `\\.\pipe\penssh-control-<user>`.
    /// @return the pipe, or why it could not be created.
    pub fn create(name: &str) -> io::Result<ControlPipe> {
        let security = PipeSecurity::current_user_only()?;
        let next = crate::agent::pipe::create_instance(name, &security, true)?;
        Ok(ControlPipe {
            name: name.to_owned(),
            security,
            next,
        })
    }

    /// Accepts clients for ever, each served on its own task.
    ///
    /// @param state what the answers come from.
    /// @return only when a new pipe instance cannot be created.
    pub async fn run(mut self, state: ControlState) -> io::Result<()> {
        loop {
            self.next.connect().await?;
            let fresh = crate::agent::pipe::create_instance(&self.name, &self.security, false)?;
            let connected = std::mem::replace(&mut self.next, fresh);
            let client = crate::agent::pipe::client_process_id(&connected);
            tokio::spawn(serve_connection(
                connected,
                state.clone(),
                ANSWER_TIME,
                client,
            ));
        }
    }
}

/// Serves one connection: reads its request, answers it and closes. A request that does not
/// arrive in time, or is over the limit, is closed without an answer.
///
/// @param stream the connection.
/// @param state what the answers come from.
/// @param request_time how long the request may take to arrive.
/// @param client the client's process id (0 when unknown).
pub async fn serve_connection<S: AsyncRead + AsyncWrite + Unpin>(
    mut stream: S,
    state: ControlState,
    request_time: Duration,
    client: u32,
) {
    let message = match tokio::time::timeout(request_time, read_message(&mut stream)).await {
        Ok(Ok(message)) => message,
        Ok(Err(_)) | Err(_) => return,
    };
    let answer = match serde_json::from_slice::<ControlRequest>(&message) {
        Ok(request) => state.answer_async(request, client).await,
        Err(error) => ControlAnswer::BadRequest {
            message: format!("The request could not be read: {error}"),
        },
    };
    let Ok(bytes) = wiped_json(&answer) else {
        return;
    };
    // The client may be gone already; nothing to do then.
    let _ = write_message(&mut stream, &bytes).await;
}

/// Asks the running PenSSH one thing over a stream that is already open.
///
/// @param stream the connection.
/// @param request the request.
/// @return the answer, or why there is none.
pub async fn ask_over<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    request: &ControlRequest,
) -> Result<ControlAnswer, ControlError> {
    let bytes =
        serde_json::to_vec(request).map_err(|error| ControlError::BadAnswer(error.to_string()))?;
    if bytes.len() > MAX_MESSAGE {
        return Err(ControlError::TooLong);
    }
    write_message(stream, &bytes)
        .await
        .map_err(|error| ControlError::Pipe(error.to_string()))?;
    let answer = read_message(stream).await.map_err(|error| match error {
        FrameError::TooLong(length) => {
            ControlError::BadAnswer(format!("{length} bytes is over the limit"))
        }
        FrameError::Io(error) => ControlError::Pipe(error.to_string()),
    })?;
    serde_json::from_slice(&answer).map_err(|error| ControlError::BadAnswer(error.to_string()))
}

/// Asks the running PenSSH one thing through its control pipe. The pipe's owner must be this
/// Windows user: another account could create the pipe name first and pretend to be PenSSH.
///
/// @param pipe the control pipe's name (`pipe_names::control_pipe`).
/// @param request the request.
/// @param answer_time how long to wait for the pipe and the answer: [`ANSWER_TIME`], or longer
///   for a request that may wait for the user.
/// @return the answer, or why there is none.
pub async fn ask(
    pipe: &str,
    request: &ControlRequest,
    answer_time: Duration,
) -> Result<ControlAnswer, ControlError> {
    let user = crate::agent::security::UserSid::current()
        .and_then(|sid| sid.to_sddl())
        .map_err(|error| ControlError::Pipe(error.to_string()))?;
    ask_with_owner(pipe, request, answer_time, &user).await
}

/// [`ask`] with the owner the pipe must have.
///
/// @param pipe the control pipe's name.
/// @param request the request.
/// @param answer_time how long to wait for the pipe and the answer.
/// @param owner the SID the pipe's owner must have, as text.
/// @return the answer, or why there is none.
async fn ask_with_owner(
    pipe: &str,
    request: &ControlRequest,
    answer_time: Duration,
    owner: &str,
) -> Result<ControlAnswer, ControlError> {
    tokio::time::timeout(answer_time, async {
        let mut client = loop {
            match ClientOptions::new().open(pipe) {
                Ok(client) => break client,
                // ERROR_PIPE_BUSY: every instance is taken for a moment; try again.
                Err(error) if error.raw_os_error() == Some(231) => {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    return Err(ControlError::NotRunning);
                }
                Err(error) => return Err(ControlError::Pipe(error.to_string())),
            }
        };
        let found = crate::agent::security::object_owner_sddl(&client)
            .map_err(|error| ControlError::Pipe(error.to_string()))?;
        if !found.eq_ignore_ascii_case(owner) {
            return Err(ControlError::NotOwnPipe);
        }
        ask_over(&mut client, request).await
    })
    .await
    .unwrap_or(Err(ControlError::TimedOut))
}

/// Tells whether a control pipe exists: a PenSSH (or another program) has the name. A PenSSH
/// started with `--minimized` checks this first and ends when the pipe is taken, so it never
/// runs beside the PenSSH that has it.
///
/// @param pipe the control pipe's name.
/// @return true unless no program has the pipe.
pub fn pipe_taken(pipe: &str) -> bool {
    !matches!(
        ask_blocking(pipe, &ControlRequest::Status, ANSWER_TIME),
        Err(ControlError::NotRunning)
    )
}

/// [`ask`] for a program without a tokio runtime (`penssh`, `penssh-askpass`).
///
/// @param pipe the control pipe's name.
/// @param request the request.
/// @param answer_time how long to wait for the pipe and the answer.
/// @return the answer, or why there is none.
pub fn ask_blocking(
    pipe: &str,
    request: &ControlRequest,
    answer_time: Duration,
) -> Result<ControlAnswer, ControlError> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| ControlError::Pipe(error.to_string()))?;
    runtime.block_on(ask(pipe, request, answer_time))
}

#[cfg(test)]
mod tests {
    use super::{
        ANSWER_TIME, ControlAnswer, ControlError, ControlPipe, ControlRequest, ControlState,
        FrameError, FrontRequests, HostKeyResult, MAX_MESSAGE, NOT_SUPPORTED_YET, ask,
        ask_blocking, ask_over, ask_with_owner, pipe_taken, read_message, serve_connection,
        write_message,
    };
    use crate::agent::{AgentSnapshot, AgentStatus, AgentView, KeyState, KeyView};
    use crate::profiles::{Login, Profile};
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    fn profile(name: &str, login: Login, key_file: &str) -> Profile {
        Profile {
            id: format!("id-{name}"),
            name: name.to_owned(),
            host: format!("{}.example.com", name.to_lowercase().replace(' ', "-")),
            port: 2222,
            user: "deploy".to_owned(),
            login,
            key_file: key_file.to_owned(),
            proxy_jump: String::new(),
            terminal: None,
            remote_folder: String::new(),
        }
    }

    fn key(name: &str, sha256: &str, state: KeyState) -> KeyView {
        KeyView {
            id: format!("~/.ssh/{name}"),
            name: name.to_owned(),
            path: format!("~/.ssh/{name}"),
            type_label: None,
            fingerprint: None,
            sha256: Some(sha256.to_owned()),
            file: PathBuf::from(name),
            state,
            warnings: Vec::new(),
            can_unlock: true,
        }
    }

    fn state(known_hosts: Option<PathBuf>) -> ControlState {
        let mut snapshot = AgentSnapshot::starting("pipe", "pipe-terminal");
        snapshot.status = AgentStatus::Running;
        snapshot.keys = vec![
            key(
                "servers_ed25519",
                "SHA256:one",
                KeyState::Unlocked {
                    locks_at: Some(Instant::now() + Duration::from_secs(47 * 60 - 10)),
                },
            ),
            key(
                "copy_of_it",
                "SHA256:one",
                KeyState::Unlocked { locks_at: None },
            ),
            key("locked", "SHA256:two", KeyState::Locked),
            key(
                "forever",
                "SHA256:three",
                KeyState::Unlocked { locks_at: None },
            ),
        ];
        ControlState {
            profiles: Arc::new(Mutex::new(vec![
                profile("web-01", Login::Key, "~/.ssh/servers_ed25519"),
                profile("Shop staging", Login::Key, ""),
                profile("DB (backup)", Login::Password, ""),
            ])),
            agent: AgentView::fixed(snapshot),
            ssh_config: Some(PathBuf::from(
                r"C:\Users\dev\AppData\Local\penssh\ssh_config",
            )),
            known_hosts,
            home: None,
            version: "0.2.0".to_owned(),
            pid: 4812,
            front: FrontRequests::new(Arc::new(|| {})),
            gate: None,
        }
    }

    #[test]
    fn messages_are_tagged_json() {
        let request = serde_json::to_string(&ControlRequest::Profile {
            host: "web-01".to_owned(),
        })
        .unwrap();
        assert_eq!(request, r#"{"request":"profile","host":"web-01"}"#);
        assert_eq!(
            serde_json::to_string(&ControlRequest::Status).unwrap(),
            r#"{"request":"status"}"#
        );
        let answer = serde_json::to_string(&ControlAnswer::HostKey {
            result: HostKeyResult::NotTrusted,
            line: None,
        })
        .unwrap();
        assert_eq!(answer, r#"{"answer":"host_key","result":"not_trusted"}"#);
        let host_key: ControlRequest = serde_json::from_str(
            r#"{"request":"host_key","reason":"HOSTNAME","host":"h","port":22,"key_type":"ssh-ed25519","key":"AAAA"}"#,
        )
        .unwrap();
        assert!(matches!(host_key, ControlRequest::HostKey { port: 22, .. }));
    }

    #[test]
    fn access_host_key_and_ssh_messages_are_tagged_json() {
        use super::{AccessAnswer, AccessAnswerResult};
        use crate::other_programs::access::SshOutcome;

        let waiting = ControlAnswer::Access(AccessAnswer {
            result: AccessAnswerResult::Waiting,
            ticket: Some(7),
            program: "claude.exe".to_owned(),
            profile: "web-01".to_owned(),
            key: None,
        });
        assert_eq!(
            serde_json::to_string(&waiting).unwrap(),
            r#"{"answer":"access","result":"waiting","ticket":7,"program":"claude.exe","profile":"web-01"}"#
        );
        let trusted = ControlAnswer::HostKey {
            result: HostKeyResult::Trusted,
            line: Some("h ssh-ed25519 AAAA".to_owned()),
        };
        assert_eq!(
            serde_json::to_string(&trusted).unwrap(),
            r#"{"answer":"host_key","result":"trusted","line":"h ssh-ed25519 AAAA"}"#
        );
        let outcome = ControlAnswer::SshOutcome {
            outcome: Some(SshOutcome::Locked {
                key: "servers_ed25519".to_owned(),
            }),
        };
        let text = serde_json::to_string(&outcome).unwrap();
        assert_eq!(
            text,
            r#"{"answer":"ssh_outcome","outcome":{"kind":"locked","key":"servers_ed25519"}}"#
        );
        assert_eq!(
            serde_json::from_str::<ControlAnswer>(&text).unwrap(),
            outcome
        );
        let started: ControlRequest =
            serde_json::from_str(r#"{"request":"ssh_started","ssh_pid":5,"host":"web-01"}"#)
                .unwrap();
        assert_eq!(
            started,
            ControlRequest::SshStarted {
                ssh_pid: 5,
                host: "web-01".to_owned(),
                command: None
            }
        );
    }

    #[test]
    fn password_and_status_messages_are_tagged_json_and_the_password_is_hex() {
        use super::{
            AllowedAnswer, HostNeed, HostStatusAnswer, PasswordRefusal, PasswordText, wiped_json,
        };
        use crate::secrets::Secret;

        let request: ControlRequest =
            serde_json::from_str(r#"{"request":"password","profile":"id-db"}"#).unwrap();
        assert_eq!(
            request,
            ControlRequest::Password {
                profile: "id-db".to_owned()
            }
        );
        let request: ControlRequest =
            serde_json::from_str(r#"{"request":"host_status","host":"web-01"}"#).unwrap();
        assert_eq!(
            request,
            ControlRequest::HostStatus {
                host: "web-01".to_owned()
            }
        );

        // The password goes as the hex of its UTF-8 bytes, quotes and all.
        let password = ControlAnswer::Password {
            password: PasswordText::new(&Secret::from("p\u{e4}ss\"1")),
        };
        let bytes = wiped_json(&password).unwrap();
        assert_eq!(
            std::str::from_utf8(&bytes).unwrap(),
            r#"{"answer":"password","password":"70c3a473732231"}"#
        );
        assert_eq!(serde_json::to_vec(&password).unwrap(), *bytes);
        let back: ControlAnswer = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(back, password);
        match back {
            ControlAnswer::Password { password } => {
                assert_eq!(password.bytes(), "p\u{e4}ss\"1".as_bytes());
                assert_eq!(format!("{password:?}"), "PasswordText(hidden)");
            }
            other => panic!("{other:?}"),
        }
        for broken in [r#""7""#, r#""zz""#, "12"] {
            let text = format!(r#"{{"answer":"password","password":{broken}}}"#);
            assert!(
                serde_json::from_str::<ControlAnswer>(&text).is_err(),
                "{text}"
            );
        }

        let refused = ControlAnswer::PasswordRefused {
            reason: PasswordRefusal::NoPassword,
            profile: "db".to_owned(),
        };
        assert_eq!(
            serde_json::to_string(&refused).unwrap(),
            r#"{"answer":"password_refused","reason":"no_password","profile":"db"}"#
        );
        let host = ControlAnswer::HostStatus(HostStatusAnswer {
            host: "web-01".to_owned(),
            program: "claude.exe".to_owned(),
            needs: vec![HostNeed::Approval, HostNeed::Unlock, HostNeed::Password],
            key: None,
        });
        let text = serde_json::to_string(&host).unwrap();
        assert_eq!(
            text,
            r#"{"answer":"host_status","host":"web-01","program":"claude.exe","needs":["approval","unlock","password"]}"#
        );
        assert_eq!(serde_json::from_str::<ControlAnswer>(&text).unwrap(), host);

        // A status from an older PenSSH has no `included` or `once`.
        let grant: AllowedAnswer =
            serde_json::from_str(r#"{"program":"claude.exe","profile":"db","until":null}"#)
                .unwrap();
        assert!(!grant.once);
    }

    #[test]
    fn open_asks_the_app_to_come_to_the_front_once() {
        assert_eq!(
            serde_json::to_string(&ControlRequest::Open).unwrap(),
            r#"{"request":"open"}"#
        );
        assert_eq!(
            serde_json::to_string(&ControlAnswer::Opened).unwrap(),
            r#"{"answer":"opened"}"#
        );
        let woken = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = woken.clone();
        let mut control = state(None);
        control.front = FrontRequests::new(Arc::new(move || {
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }));
        assert!(!control.front.take());
        assert_eq!(control.answer(ControlRequest::Open), ControlAnswer::Opened);
        assert_eq!(control.answer(ControlRequest::Open), ControlAnswer::Opened);
        assert_eq!(woken.load(std::sync::atomic::Ordering::SeqCst), 2);
        // Two requests before the app looks are one.
        assert!(control.front.take());
        assert!(!control.front.take());
    }

    #[test]
    fn a_message_round_trips_and_the_limit_holds_both_ways() {
        runtime().block_on(async {
            let (mut client, mut server) = tokio::io::duplex(4 * MAX_MESSAGE);
            let largest = vec![b'x'; MAX_MESSAGE];
            write_message(&mut client, &largest).await.unwrap();
            assert_eq!(*read_message(&mut server).await.unwrap(), largest);

            // Over the limit: nothing is written.
            let too_long = vec![b'x'; MAX_MESSAGE + 1];
            assert!(write_message(&mut client, &too_long).await.is_err());

            // A length over the limit is refused before its bytes are read.
            let length = u32::try_from(MAX_MESSAGE + 1).unwrap();
            client.write_all(&length.to_le_bytes()).await.unwrap();
            match read_message(&mut server).await {
                Err(FrameError::TooLong(length)) => assert_eq!(length, MAX_MESSAGE + 1),
                other => panic!("expected TooLong, got {other:?}"),
            }
        });
        runtime().block_on(async {
            // A stream that ends inside a message is an error, not a short message.
            let (mut client, mut server) = tokio::io::duplex(1024);
            client.write_all(&10_u32.to_le_bytes()).await.unwrap();
            client.write_all(b"abc").await.unwrap();
            drop(client);
            assert!(matches!(
                read_message(&mut server).await,
                Err(FrameError::Io(_))
            ));
        });
    }

    #[test]
    fn status_lists_each_unlocked_key_once() {
        let ControlAnswer::Status(status) = state(None).answer(ControlRequest::Status) else {
            panic!("expected a status");
        };
        assert_eq!(status.version, "0.2.0");
        assert_eq!(status.pid, 4812);
        assert_eq!(
            status.ssh_config.as_deref(),
            Some(r"C:\Users\dev\AppData\Local\penssh\ssh_config")
        );
        let names: Vec<&str> = status.keys.iter().map(|key| key.name.as_str()).collect();
        assert_eq!(names, ["servers_ed25519", "forever"]);
        assert_eq!(status.keys[0].locks_in_minutes, Some(47));
        assert_eq!(status.keys[0].fingerprint.as_deref(), Some("SHA256:one"));
        assert_eq!(status.keys[1].locks_in_minutes, None);
    }

    #[test]
    fn a_profile_is_found_by_alias_or_name() {
        let state = state(None);
        let ControlAnswer::Profile(web) = state.answer(ControlRequest::Profile {
            host: "WEB-01".to_owned(),
        }) else {
            panic!("expected web-01");
        };
        assert_eq!(web.id, "id-web-01");
        assert_eq!(web.host, "web-01");
        assert_eq!(web.hostname, "web-01.example.com");
        assert_eq!(web.port, 2222);
        assert_eq!(web.login, Login::Key);
        assert!(web.has_key);

        let ControlAnswer::Profile(shop) = state.answer(ControlRequest::Profile {
            host: "shop staging".to_owned(),
        }) else {
            panic!("expected Shop staging");
        };
        assert_eq!(shop.host, "shop-staging");
        assert!(!shop.has_key);

        let ControlAnswer::Profile(backup) = state.answer(ControlRequest::Profile {
            host: "db-backup".to_owned(),
        }) else {
            panic!("expected DB (backup)");
        };
        assert_eq!(backup.login, Login::Password);
        assert!(backup.has_key);

        assert_eq!(
            state.answer(ControlRequest::Profile {
                host: "nothing".to_owned()
            }),
            ControlAnswer::NoProfile {
                host: "nothing".to_owned()
            }
        );
        // The JSON names the login as the profile file does.
        let json = serde_json::to_string(&ControlAnswer::Profile(backup)).unwrap();
        assert!(json.contains(r#""login":"password""#), "{json}");
        assert!(json.starts_with(r#"{"answer":"profile","#), "{json}");
    }

    #[test]
    fn access_is_not_answered_yet_but_an_unknown_host_says_so() {
        let state = state(None);
        assert_eq!(
            state.answer(ControlRequest::Access {
                host: "web-01".to_owned()
            }),
            ControlAnswer::NotSupported {
                message: NOT_SUPPORTED_YET.to_owned()
            }
        );
        assert_eq!(
            state.answer(ControlRequest::Access {
                host: "nothing".to_owned()
            }),
            ControlAnswer::NoProfile {
                host: "nothing".to_owned()
            }
        );
    }

    #[test]
    fn a_host_key_is_known_only_when_known_hosts_has_it() {
        let folder = std::env::temp_dir().join(format!(
            "penssh-test-control-{}",
            crate::profiles::new_id(&[])
        ));
        std::fs::create_dir_all(&folder).unwrap();
        let known_hosts = folder.join("known_hosts");
        let key = crate::agent::keys::unlock(crate::agent::keys::tests::ED25519_PLAIN, false, None)
            .unwrap();
        let public = key.public_key().clone();
        crate::ssh::host_keys::learn(&known_hosts, "web-01.example.com", 22, &public).unwrap();
        let line = public.to_openssh().unwrap();
        let (key_type, base64) = line.split_once(' ').unwrap();
        let base64 = base64.split(' ').next().unwrap();
        let request = |host: &str, port: u16| ControlRequest::HostKey {
            reason: "HOSTNAME".to_owned(),
            host: host.to_owned(),
            port,
            key_type: key_type.to_owned(),
            key: base64.to_owned(),
        };
        let state = state(Some(known_hosts.clone()));
        assert_eq!(
            state.answer(request("web-01.example.com", 22)),
            ControlAnswer::HostKey {
                result: HostKeyResult::Known,
                line: None
            }
        );
        assert_eq!(
            state.answer(request("web-01.example.com", 2222)),
            ControlAnswer::HostKey {
                result: HostKeyResult::NotTrusted,
                line: None
            }
        );
        assert_eq!(
            state.answer(request("other.example.com", 22)),
            ControlAnswer::HostKey {
                result: HostKeyResult::NotTrusted,
                line: None
            }
        );
        assert!(matches!(
            state.answer(ControlRequest::HostKey {
                reason: "HOSTNAME".to_owned(),
                host: "h".to_owned(),
                port: 22,
                key_type: "ssh-ed25519".to_owned(),
                key: "not base64".to_owned(),
            }),
            ControlAnswer::BadRequest { .. }
        ));
        // ssh passes `[host]:port` for other ports: a key saved for that port is known.
        crate::ssh::host_keys::learn(&known_hosts, "web-01.example.com", 2222, &public).unwrap();
        assert_eq!(
            state.answer(request("[web-01.example.com]:2222", 2222)),
            ControlAnswer::HostKey {
                result: HostKeyResult::Known,
                line: None
            }
        );
        // Patterns, lists and line ends are not host names.
        for bad in [
            "*",
            "a,b",
            "@cert-authority",
            "web 01",
            "web-01\nx",
            "[web-01]:2223",
        ] {
            assert_eq!(
                state.answer(request(bad, 2222)),
                ControlAnswer::BadRequest {
                    message: "The host name is not valid.".to_owned()
                },
                "{bad:?}"
            );
        }
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn a_connection_gets_one_answer_and_bad_requests_are_told_so() {
        runtime().block_on(async {
            let (mut client, server) = tokio::io::duplex(4 * MAX_MESSAGE);
            let served = tokio::spawn(serve_connection(server, state(None), ANSWER_TIME, 0));
            let answer = ask_over(&mut client, &ControlRequest::Status)
                .await
                .unwrap();
            assert!(matches!(answer, ControlAnswer::Status(_)));
            served.await.unwrap();
            // The server closed the connection after its one answer.
            let mut rest = Vec::new();
            client.read_to_end(&mut rest).await.unwrap();
            assert!(rest.is_empty());

            let (mut client, server) = tokio::io::duplex(4 * MAX_MESSAGE);
            let served = tokio::spawn(serve_connection(server, state(None), ANSWER_TIME, 0));
            write_message(&mut client, br#"{"request":"fly"}"#)
                .await
                .unwrap();
            let answer = read_message(&mut client).await.unwrap();
            let answer: ControlAnswer = serde_json::from_slice(&answer).unwrap();
            assert!(
                matches!(answer, ControlAnswer::BadRequest { .. }),
                "{answer:?}"
            );
            served.await.unwrap();
        });
    }

    #[test]
    fn a_request_over_the_limit_or_too_slow_gets_no_answer() {
        runtime().block_on(async {
            let (mut client, server) = tokio::io::duplex(1024);
            let served = tokio::spawn(serve_connection(server, state(None), ANSWER_TIME, 0));
            let length = u32::try_from(MAX_MESSAGE + 1).unwrap();
            client.write_all(&length.to_le_bytes()).await.unwrap();
            served.await.unwrap();
            let mut rest = Vec::new();
            client.read_to_end(&mut rest).await.unwrap();
            assert!(rest.is_empty());

            // A client that sends nothing is closed after the request time.
            let (mut client, server) = tokio::io::duplex(1024);
            let started = Instant::now();
            let served = tokio::spawn(serve_connection(
                server,
                state(None),
                Duration::from_millis(100),
                0,
            ));
            served.await.unwrap();
            assert!(started.elapsed() < ANSWER_TIME);
            let mut rest = Vec::new();
            client.read_to_end(&mut rest).await.unwrap();
            assert!(rest.is_empty());
        });
        // A request over the limit is not even sent.
        let huge = ControlRequest::Profile {
            host: "x".repeat(MAX_MESSAGE),
        };
        let pipe = format!(
            r"\\.\pipe\penssh-test-control-{}",
            crate::profiles::new_id(&[])
        );
        let runtime = runtime();
        runtime.block_on(async {
            let pipe_server = ControlPipe::create(&pipe).unwrap();
            tokio::spawn(pipe_server.run(state(None)));
            assert_eq!(
                ask(&pipe, &huge, ANSWER_TIME).await,
                Err(ControlError::TooLong)
            );
        });
    }

    #[test]
    fn the_pipe_answers_and_refuses_a_second_server() {
        let pipe = format!(
            r"\\.\pipe\penssh-test-control-{}",
            crate::profiles::new_id(&[])
        );
        // Nobody has the pipe yet.
        assert!(!pipe_taken(&pipe));
        assert_eq!(
            ask_blocking(&pipe, &ControlRequest::Status, ANSWER_TIME),
            Err(ControlError::NotRunning)
        );
        // The server runs on an engine thread, as in the app.
        let engine = crate::engine::Engine::start().unwrap();
        let handle = engine.handle().clone();
        let entered = handle.enter();
        let pipe_server = ControlPipe::create(&pipe).unwrap();
        assert!(ControlPipe::create(&pipe).is_err());
        drop(entered);
        handle.spawn(pipe_server.run(state(None)));
        // Several clients one after the other, each on its own connection.
        for _ in 0..3 {
            let answer = ask_blocking(&pipe, &ControlRequest::Status, ANSWER_TIME).unwrap();
            let ControlAnswer::Status(status) = answer else {
                panic!("expected a status, got {answer:?}");
            };
            assert_eq!(status.pid, 4812);
        }
        let answer = ask_blocking(
            &pipe,
            &ControlRequest::Profile {
                host: "web-01".to_owned(),
            },
            ANSWER_TIME,
        )
        .unwrap();
        assert!(matches!(answer, ControlAnswer::Profile(_)));
        assert!(pipe_taken(&pipe));
        // A pipe owned by another account (SYSTEM here) is not this user's PenSSH: nothing is
        // sent to it.
        let runtime = runtime();
        assert_eq!(
            runtime.block_on(ask_with_owner(
                &pipe,
                &ControlRequest::Status,
                ANSWER_TIME,
                "S-1-5-18"
            )),
            Err(ControlError::NotOwnPipe)
        );
        let owner = crate::agent::security::UserSid::current()
            .unwrap()
            .to_sddl()
            .unwrap();
        assert!(matches!(
            runtime.block_on(ask_with_owner(
                &pipe,
                &ControlRequest::Status,
                ANSWER_TIME,
                &owner
            )),
            Ok(ControlAnswer::Status(_))
        ));
    }
}
