// Based on e-sh (https://github.com/Nexetry/e-sh), Copyright (c) 2026 Nexetry, MIT License.

//! Connecting an SFTP window: each hop of the ProxyJump chain is reached through a
//! `direct-tcpip` channel of the one before (as e-sh's `establish_session` does), checks its host
//! key against `known_hosts`, logs in, and keeps alive with keepalives. The last hop opens the
//! `sftp` subsystem.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use russh::client::{self, DisconnectReason, Handle};
use russh::keys::PublicKeyOrCertificate;
use russh::keys::ssh_key::PublicKey;
use russh_sftp::client::{RawSftpSession, SftpSession};

use super::host_keys::{self, HostKeyStatus};
use super::plan::{Hop, Plan};
use super::{LogLevel, Prompt, PromptAnswer, Settings, SharedAnswers, Talk, lock_answers};
use crate::agent::AgentKeys;
use crate::errors;

/// The receive window of each channel. Downloads move at most one window per round trip; with
/// russh's 2 MiB default a 64 MiB download from `cayhost-buondua` (~210 ms) ran at 4.3 MB/s, with
/// 8 MiB at 8.9 MB/s (see `transfer::pipelined::IN_FLIGHT`).
const CHANNEL_WINDOW: u32 = 8 * 1024 * 1024;

/// The result of the host key check of one connection try.
#[derive(Debug, Clone)]
enum KeyCheck {
    /// In `known_hosts`.
    Known,
    /// Trusted earlier in this window without saving.
    TrustedHere,
    /// Not in `known_hosts`.
    Unknown(PublicKey),
    /// Another key is saved.
    Changed { saved: PublicKey, new: PublicKey },
    /// `known_hosts` could not be read.
    Unreadable(String),
}

/// The russh handler of one hop: checks the host key and reports a dropped connection.
pub struct Client {
    host: String,
    port: u16,
    known_hosts: PathBuf,
    answers: SharedAnswers,
    check: Arc<Mutex<Option<KeyCheck>>>,
    talk: Talk,
    /// Set once the whole chain is up; only then a drop counts as a lost connection.
    up: Arc<AtomicBool>,
}

impl client::Handler for Client {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let key = server_public_key.public_key();
        let trusted =
            lock_answers(&self.answers)
                .trusted_keys
                .iter()
                .any(|(host, port, trusted)| {
                    *host == self.host && *port == self.port && *trusted == key
                });
        let result = if trusted {
            KeyCheck::TrustedHere
        } else {
            // Reading `known_hosts` must not stall the engine thread.
            let known_hosts = self.known_hosts.clone();
            let host = self.host.clone();
            let port = self.port;
            let checked_key = key.clone();
            let checked = tokio::task::spawn_blocking(move || {
                host_keys::check(&known_hosts, &host, port, &checked_key)
            })
            .await
            .unwrap_or_else(|_| Err("known_hosts could not be read.".to_owned()));
            match checked {
                Ok(HostKeyStatus::Known) => KeyCheck::Known,
                Ok(HostKeyStatus::Unknown) => KeyCheck::Unknown(key),
                Ok(HostKeyStatus::Changed { saved }) => KeyCheck::Changed {
                    saved: *saved,
                    new: key,
                },
                Err(message) => KeyCheck::Unreadable(message),
            }
        };
        let accept = matches!(result, KeyCheck::Known | KeyCheck::TrustedHere);
        if let Ok(mut slot) = self.check.lock() {
            *slot = Some(result);
        }
        Ok(accept)
    }

    async fn disconnected(
        &mut self,
        reason: DisconnectReason<Self::Error>,
    ) -> Result<(), Self::Error> {
        let text = match &reason {
            DisconnectReason::ReceivedDisconnect(info) if info.message.trim().is_empty() => {
                "The server closed the connection.".to_owned()
            }
            DisconnectReason::ReceivedDisconnect(info) => errors::sentence(&format!(
                "The server closed the connection: {}",
                info.message.trim()
            )),
            DisconnectReason::Error(error) => errors::ssh_text(error),
        };
        if self.up.load(Ordering::SeqCst) {
            self.talk.lost(text);
        }
        match reason {
            DisconnectReason::ReceivedDisconnect(_) => Ok(()),
            DisconnectReason::Error(error) => Err(error),
        }
    }
}

/// Why a connection attempt stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    /// The sentence for the banner.
    pub reason: String,
    /// False when trying again cannot help (host key, login): no automatic reconnect.
    pub retry_can_help: bool,
}

impl Failure {
    /// A failure that trying again may fix (network, timeout).
    ///
    /// @param reason the sentence.
    /// @return the failure.
    pub fn network(reason: impl Into<String>) -> Failure {
        Failure {
            reason: reason.into(),
            retry_can_help: true,
        }
    }

    /// A failure that needs the user (host key, login).
    ///
    /// @param reason the sentence.
    /// @return the failure.
    pub fn needs_user(reason: impl Into<String>) -> Failure {
        Failure {
            reason: reason.into(),
            retry_can_help: false,
        }
    }
}

/// A connected chain and its SFTP session.
pub struct Live {
    /// The hops' sessions, the destination last. Dropping them disconnects.
    pub handles: Vec<Arc<Handle<Client>>>,
    pub sftp: Arc<SftpSession>,
    /// The listing session: an SFTP channel of its own that the remote pane lists with, so the
    /// long names (owner and group) are kept. None when the server refused the channel; the
    /// first session lists then.
    pub listing: Option<Arc<RawSftpSession>>,
    /// The login folder (`realpath .`), or None when the server did not say it (a delete on
    /// the server is then refused: "Not connected.").
    pub home: Option<String>,
}

impl Live {
    /// Tells whether a hop's session has ended.
    ///
    /// @return true when the connection is gone.
    pub fn is_closed(&self) -> bool {
        self.handles.iter().any(|handle| handle.is_closed())
    }
}

/// Everything one connection attempt uses.
pub struct Attempt<'a> {
    pub plan: &'a Plan,
    pub settings: &'a Settings,
    pub agent: &'a AgentKeys,
    pub answers: &'a SharedAnswers,
    pub talk: &'a Talk,
}

/// Connects the whole chain, logs in on every hop and opens SFTP on the last one.
///
/// @param attempt what to connect and how to ask.
/// @return the live connection, or why it stopped.
pub async fn connect(attempt: &Attempt<'_>) -> Result<Live, Failure> {
    let up = Arc::new(AtomicBool::new(false));
    let mut handles: Vec<Arc<Handle<Client>>> = Vec::new();
    let last = attempt.plan.hops.len().saturating_sub(1);
    for (index, hop) in attempt.plan.hops.iter().enumerate() {
        let via = index
            .checked_sub(1)
            .and_then(|previous| attempt.plan.hops.get(previous));
        match via {
            Some(via) => attempt.talk.log(
                LogLevel::Info,
                format!("Connecting to {} via {}…", hop.address(), via.label),
            ),
            None => attempt
                .talk
                .log(LogLevel::Info, format!("Connecting to {}…", hop.address())),
        }
        let mut handle = open_checked(attempt, hop, handles.last().map(Arc::as_ref), &up)
            .await
            .map_err(|failure| name_jump(failure, hop, index < last))?;
        let method = super::auth::login(&mut handle, hop, attempt)
            .await
            .map_err(|failure| name_jump(failure, hop, index < last))?;
        attempt.talk.log(
            LogLevel::Info,
            format!("Logged in to {} as {} with {method}.", hop.label, hop.user),
        );
        handles.push(Arc::new(handle));
    }
    let Some(destination) = handles.last() else {
        return Err(Failure::needs_user("There is no host to connect to."));
    };
    let sftp = open_sftp(destination).await?;
    let listing = open_listing(destination).await.map(Arc::new);
    let home = sftp.canonicalize(".").await.ok();
    up.store(true, Ordering::SeqCst);
    let live = Live {
        handles,
        sftp: Arc::new(sftp),
        listing,
        home,
    };
    if live.is_closed() {
        return Err(Failure::network(errors::RESET));
    }
    Ok(live)
}

/// Puts the jump host's name in front of a failure that happened on a jump host.
///
/// @param failure the failure.
/// @param hop the hop it happened on.
/// @param jump true for a jump host.
/// @return the failure.
fn name_jump(failure: Failure, hop: &Hop, jump: bool) -> Failure {
    if !jump {
        return failure;
    }
    Failure {
        reason: format!("Jump host {}: {}", hop.label, failure.reason),
        ..failure
    }
}

/// Opens one hop, asking the user about an unknown or changed host key and trying again after
/// the answer.
///
/// @param attempt the attempt.
/// @param hop the hop.
/// @param via the previous hop's session, or None for the first hop.
/// @param up the chain's "connected" flag.
/// @return the session, before login.
async fn open_checked(
    attempt: &Attempt<'_>,
    hop: &Hop,
    via: Option<&Handle<Client>>,
    up: &Arc<AtomicBool>,
) -> Result<Handle<Client>, Failure> {
    let host_text = host_keys::host_text(&hop.host, hop.port);
    loop {
        let check = Arc::new(Mutex::new(None));
        let client = Client {
            host: hop.host.clone(),
            port: hop.port,
            known_hosts: attempt.settings.known_hosts.clone(),
            answers: attempt.answers.clone(),
            check: check.clone(),
            talk: attempt.talk.clone(),
            up: up.clone(),
        };
        let result = tokio::time::timeout(hop.connect_timeout, open(hop, via, client)).await;
        let checked = check.lock().ok().and_then(|mut slot| slot.take());
        let error = match result {
            Ok(Ok(handle)) => {
                if matches!(checked, Some(KeyCheck::Known)) {
                    attempt.talk.log(
                        LogLevel::Info,
                        format!("The host key of {} matches ~/.ssh/known_hosts.", hop.label),
                    );
                }
                return Ok(handle);
            }
            Ok(Err(error)) => error,
            Err(_) => return Err(Failure::network(errors::TIMED_OUT)),
        };
        match checked {
            Some(KeyCheck::Unknown(key)) => {
                let answer = attempt
                    .talk
                    .ask(Prompt::HostKeyNew {
                        hop: hop.label.clone(),
                        host: host_text.clone(),
                        key_type: crate::agent::keys::algorithm_label(&key),
                        fingerprint: host_keys::fingerprint(&key),
                    })
                    .await;
                match answer {
                    PromptAnswer::TrustHostKey { save: true } => {
                        match host_keys::learn(
                            &attempt.settings.known_hosts,
                            &hop.host,
                            hop.port,
                            &key,
                        ) {
                            Ok(()) => attempt.talk.log(
                                LogLevel::Info,
                                format!(
                                    "Saved the host key of {} in ~/.ssh/known_hosts.",
                                    hop.label
                                ),
                            ),
                            Err(message) => {
                                attempt.talk.log(LogLevel::Warning, message);
                                trust_here(attempt, hop, key);
                            }
                        }
                    }
                    PromptAnswer::TrustHostKey { save: false } => {
                        attempt.talk.log(
                            LogLevel::Info,
                            format!("Trusted the host key of {} for this window.", hop.label),
                        );
                        trust_here(attempt, hop, key);
                    }
                    _ => {
                        attempt.talk.log(
                            LogLevel::Warning,
                            format!("The host key of {} was not trusted.", hop.label),
                        );
                        return Err(Failure::needs_user("Host key not trusted."));
                    }
                }
            }
            Some(KeyCheck::Changed { saved, new }) => {
                attempt.talk.log(
                    LogLevel::Warning,
                    format!("The host key of {} has changed.", hop.label),
                );
                let answer = attempt
                    .talk
                    .ask(Prompt::HostKeyChanged {
                        hop: hop.label.clone(),
                        host: host_text.clone(),
                        key_type: crate::agent::keys::algorithm_label(&new),
                        saved_fingerprint: host_keys::fingerprint(&saved),
                        fingerprint: host_keys::fingerprint(&new),
                    })
                    .await;
                if !matches!(answer, PromptAnswer::ReplaceHostKey) {
                    return Err(Failure::needs_user("The server's key has changed."));
                }
                host_keys::replace(&attempt.settings.known_hosts, &hop.host, hop.port, &new)
                    .map_err(Failure::needs_user)?;
                attempt.talk.log(
                    LogLevel::Info,
                    format!(
                        "Replaced the host key of {} in ~/.ssh/known_hosts.",
                        hop.label
                    ),
                );
            }
            Some(KeyCheck::Unreadable(message)) => return Err(Failure::needs_user(message)),
            _ => return Err(Failure::network(errors::ssh_text(&error))),
        }
    }
}

/// Trusts a host key for this window only.
///
/// @param attempt the attempt.
/// @param hop the hop.
/// @param key the key.
fn trust_here(attempt: &Attempt<'_>, hop: &Hop, key: PublicKey) {
    lock_answers(attempt.answers)
        .trusted_keys
        .push((hop.host.clone(), hop.port, key));
}

/// Opens the TCP connection (or the tunnel through the previous hop) and runs the SSH handshake.
///
/// @param hop the hop.
/// @param via the previous hop's session, or None.
/// @param client the handler.
/// @return the session, or the SSH error.
async fn open(
    hop: &Hop,
    via: Option<&Handle<Client>>,
    client: Client,
) -> Result<Handle<Client>, russh::Error> {
    let config = Arc::new(client::Config {
        keepalive_interval: Some(hop.keepalive_interval),
        keepalive_max: hop.keepalive_max,
        nodelay: true,
        window_size: CHANNEL_WINDOW,
        ..client::Config::default()
    });
    match via {
        None => {
            let socket = tokio::net::TcpStream::connect((hop.host.as_str(), hop.port)).await?;
            // Without it small SFTP requests wait for Nagle's algorithm.
            let _ = socket.set_nodelay(true);
            client::connect_stream(config, socket, client).await
        }
        Some(previous) => {
            let channel = previous
                .channel_open_direct_tcpip(hop.host.clone(), u32::from(hop.port), "127.0.0.1", 0)
                .await?;
            client::connect_stream(config, channel.into_stream(), client).await
        }
    }
}

/// Opens the `sftp` subsystem on the destination.
///
/// @param handle the destination's session.
/// @return the SFTP session.
async fn open_sftp(handle: &Handle<Client>) -> Result<SftpSession, Failure> {
    let channel = handle
        .channel_open_session()
        .await
        .map_err(|error| Failure::network(errors::ssh_text(&error)))?;
    channel
        .request_subsystem(true, "sftp")
        .await
        .map_err(|error| Failure::network(errors::ssh_text(&error)))?;
    SftpSession::new_with_config(
        channel.into_stream(),
        crate::transfer::pipelined::session_config(),
    )
    .await
    .map_err(|error| {
        Failure::needs_user(format!(
            "The server did not start SFTP: {}",
            errors::sftp_text(&error)
        ))
    })
}

/// Opens the listing session: one more `sftp` subsystem on the destination, used through
/// `RawSftpSession` so the entries' long names are kept (docs/spec.md, Milestone 9).
///
/// @param handle the destination's session.
/// @return the started session, or None when the server refused the channel or SFTP on it.
pub async fn open_listing(handle: &Handle<Client>) -> Option<RawSftpSession> {
    let channel = handle.channel_open_session().await.ok()?;
    channel.request_subsystem(true, "sftp").await.ok()?;
    let session = RawSftpSession::new_with_config(
        channel.into_stream(),
        crate::transfer::pipelined::session_config(),
    );
    session.init().await.ok()?;
    Some(session)
}
