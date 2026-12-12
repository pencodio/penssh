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
use super::system_ssh::SshVersion;
use crate::agent::security::PipeSecurity;
use crate::agent::{AgentView, KeyState, Notify};
use crate::profiles::{Login, Profile};

mod messages;

pub use messages::*;

/// The largest request or answer, in bytes (the JSON without its length).
pub const MAX_MESSAGE: usize = 64 * 1024;

/// How long a request may take to arrive, and an answer to come back, except while a prompt
/// waits for the user.
pub const ANSWER_TIME: Duration = Duration::from_secs(5);

/// The message of [`ControlAnswer::NotSupported`] for a request this PenSSH cannot answer yet.
pub const NOT_SUPPORTED_YET: &str = "This PenSSH cannot answer this request yet.";

/// How long `access_wait` waits for the user at most: the 60 s of a request and some room.
pub const ACCESS_WAIT_TIME: Duration = Duration::from_secs(70);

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
    /// The version of the ssh of Windows, once PenSSH has checked it.
    pub ssh_version: SshVersionSource,
}

/// Where the control pipe finds the version of the ssh of Windows: the config writer checks it
/// once at start (`ssh -V`).
pub type SshVersionSource = Arc<dyn Fn() -> Option<SshVersion> + Send + Sync>;

/// A source that never knows the version (tests, and PenSSH without a config writer).
///
/// @return the source.
pub fn no_ssh_version() -> SshVersionSource {
    Arc::new(|| None)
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
            ControlRequest::Ping => self.pong(),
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

    /// The answer to `ping`: nothing in it reads a file.
    ///
    /// @return the process id and the ssh version.
    fn pong(&self) -> ControlAnswer {
        ControlAnswer::Pong(PongAnswer {
            pid: self.pid,
            ssh_version: (self.ssh_version)(),
        })
    }

    /// The status answer.
    ///
    /// @return the version, process, unlocked keys and the generated config's path.
    fn status(&self) -> StatusAnswer {
        let snapshot = self.agent.shared();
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
                        .iter()
                        .map(|grant| AllowedAnswer {
                            program: grant.program.clone(),
                            profile: grant.profile.clone(),
                            until: grant.until.clone(),
                            once: grant.once,
                        })
                        .collect()
                })
                .unwrap_or_default(),
            included: match (self.ssh_config.as_deref(), self.home.as_deref()) {
                (Some(generated), Some(home)) => super::include::included(generated, home),
                _ => None,
            },
            ssh_version: (self.ssh_version)(),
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
            // Answered here: it reads nothing.
            ControlRequest::Ping => self.pong(),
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
    /// @return only when the pipe cannot get a listening instance back
    ///   (`agent::pipe::accept_clients`).
    pub async fn run(self, state: ControlState) -> io::Result<()> {
        let serve = |connected: NamedPipeServer| {
            let client = crate::agent::pipe::client_process_id(&connected);
            tokio::spawn(serve_connection(
                connected,
                state.clone(),
                ANSWER_TIME,
                client,
            ));
        };
        crate::agent::pipe::accept_clients(&self.name, &self.security, self.next, serve).await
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
mod tests;
