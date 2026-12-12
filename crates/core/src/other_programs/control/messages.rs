//! The messages of the control pipe: the requests and answers, the password text that wipes
//! itself, and reading and writing one framed message.

use super::super::system_ssh::SshVersion;
use super::{
    AccessResult, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, Deserialize, Login,
    MAX_MESSAGE, Serialize, SshOutcome, Zeroizing, io,
};

/// What a program asks PenSSH.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "request", rename_all = "snake_case")]
pub enum ControlRequest {
    /// Whether PenSSH runs, its version and process, the unlocked keys (`penssh status`).
    Status,
    /// Whether PenSSH runs, cheaply: its process and the ssh version it knows, and nothing that
    /// reads a file (`penssh ssh` and `penssh open` before they start PenSSH).
    Ping,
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
pub(super) fn bad_host() -> ControlAnswer {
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
    /// The answer to [`ControlRequest::Ping`].
    Pong(PongAnswer),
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
    /// The version of the ssh of Windows (`ssh -V`); None until PenSSH has checked it.
    #[serde(default)]
    pub ssh_version: Option<SshVersion>,
}

/// The answer to [`ControlRequest::Ping`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PongAnswer {
    /// The app's process id.
    pub pid: u32,
    /// The version of the ssh of Windows; None until PenSSH has checked it (just after it
    /// started) or without the OpenSSH Client.
    #[serde(default)]
    pub ssh_version: Option<SshVersion>,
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
pub(super) const HEX_DIGITS: &[u8; 16] = b"0123456789abcdef";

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
pub(super) fn hex_value(digit: u8) -> Option<u8> {
    match digit {
        b'0'..=b'9' => Some(digit - b'0'),
        b'a'..=b'f' => Some(digit - b'a' + 10),
        b'A'..=b'F' => Some(digit - b'A' + 10),
        _ => None,
    }
}

/// Reads a [`PasswordText`] from its hex.
pub(super) struct PasswordTextVisitor;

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
pub(super) struct ByteCount(usize);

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
