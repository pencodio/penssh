//! SSH for the SFTP windows: the connection plan (`plan.rs`), host keys in `known_hosts`
//! (`host_keys.rs`), the ProxyJump chain with keepalive (`connect.rs`) and login (`auth.rs`).
//! See docs/spec.md, Milestone 6.
//!
//! A connection asks the user through its window: it sends a [`Prompt`] and waits for the
//! [`PromptAnswer`]. What the user answered (a trusted key, an unlocked key, a typed password)
//! stays in the window's [`Answers`], so reconnects do not ask again.

pub mod auth;
pub mod connect;
pub mod host_keys;
pub mod plan;
pub mod server_key;

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use russh::keys::ssh_key::PublicKey;
use tokio::sync::{mpsc, oneshot};

use crate::secrets::Secret;

/// A question for the user, shown as a dialog over the SFTP window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Prompt {
    /// The server's key is not in `known_hosts` (screen 2.3).
    HostKeyNew {
        /// The hop's name.
        hop: String,
        /// `host:port`.
        host: String,
        /// "ED25519", "RSA 3072".
        key_type: String,
        /// `SHA256:…`.
        fingerprint: String,
    },
    /// The server's key is not the saved one (screen 2.3b).
    HostKeyChanged {
        hop: String,
        host: String,
        key_type: String,
        saved_fingerprint: String,
        fingerprint: String,
    },
    /// A password (screen 2.4).
    Password {
        /// `user@host`, for the title.
        target: String,
        /// The last password was not accepted.
        wrong: bool,
        /// Remember can store it (the hop has a Credential Manager target).
        can_remember: bool,
    },
    /// The passphrase of a key file (screen 2.4 with the 1.3c message).
    Passphrase {
        /// The file name, for the title.
        file_name: String,
        /// The path as written.
        path: String,
        /// The last passphrase was wrong.
        wrong: bool,
    },
}

/// The user's answer to a [`Prompt`].
#[derive(Debug, Clone)]
pub enum PromptAnswer {
    /// Trust and connect (screen 2.3); `save` writes the key to `known_hosts`.
    TrustHostKey { save: bool },
    /// Replace the saved key (screen 2.3b).
    ReplaceHostKey,
    /// A password or passphrase, and whether to remember it.
    Secret { secret: Secret, remember: bool },
    /// Cancel or Escape.
    Cancel,
}

/// How serious a Log line is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    Info,
    Warning,
    Error,
}

/// What a connection tells its window while it runs.
#[derive(Debug)]
pub enum Event {
    /// Ask the user; the answer goes back through the sender.
    Ask(Prompt, oneshot::Sender<PromptAnswer>),
    /// A Log line. It never holds a password, passphrase or key.
    Log(LogLevel, String),
    /// The connection dropped after it was up; the text says why.
    Lost(String),
}

/// The way from a connection to its window: events tagged with the attempt they belong to.
#[derive(Debug, Clone)]
pub struct Talk {
    sender: mpsc::UnboundedSender<(u64, Event)>,
    attempt: u64,
}

impl Talk {
    /// Makes the way for one connection attempt.
    ///
    /// @param sender the window's event channel.
    /// @param attempt the attempt number.
    /// @return the talk.
    pub fn new(sender: mpsc::UnboundedSender<(u64, Event)>, attempt: u64) -> Talk {
        Talk { sender, attempt }
    }

    /// Asks the user and waits for the answer.
    ///
    /// @param prompt the question.
    /// @return the answer; Cancel when the window is gone or dropped the question.
    pub async fn ask(&self, prompt: Prompt) -> PromptAnswer {
        let (reply, answer) = oneshot::channel();
        if self
            .sender
            .send((self.attempt, Event::Ask(prompt, reply)))
            .is_err()
        {
            return PromptAnswer::Cancel;
        }
        answer.await.unwrap_or(PromptAnswer::Cancel)
    }

    /// Writes a Log line.
    ///
    /// @param level how serious it is.
    /// @param text the line.
    pub fn log(&self, level: LogLevel, text: impl Into<String>) {
        // A closed window no longer shows its Log.
        let _ = self
            .sender
            .send((self.attempt, Event::Log(level, text.into())));
    }

    /// Tells the window the connection dropped.
    ///
    /// @param reason why.
    pub fn lost(&self, reason: String) {
        let _ = self.sender.send((self.attempt, Event::Lost(reason)));
    }
}

/// What the user answered in one SFTP window, kept in memory for its reconnects and wiped when
/// the window closes. Decrypted keys are not kept here: a key the window unlocks goes to the
/// agent, so Lock all and the lock timer lock it for the window's reconnects too, which then ask
/// for its passphrase again.
#[derive(Default)]
pub struct Answers {
    /// Keys trusted for this window only: host, port, key.
    pub trusted_keys: Vec<(String, u16, PublicKey)>,
    /// Passwords typed in this window, by hop address.
    pub passwords: Vec<(String, Secret)>,
}

/// The answers of one window, shared by its connection attempts.
pub type SharedAnswers = Arc<Mutex<Answers>>;

/// Locks the answers, also after a panic elsewhere.
///
/// @param answers the shared answers.
/// @return the guard.
pub fn lock_answers(answers: &SharedAnswers) -> MutexGuard<'_, Answers> {
    match answers.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

/// Where a window's connections read and write outside PenSSH.
#[derive(Debug, Clone)]
pub struct Settings {
    /// `~/.ssh/known_hosts` (a temporary file in tests).
    pub known_hosts: PathBuf,
    /// Read and write passwords and passphrases in Credential Manager (off in tests).
    pub credentials: bool,
    /// The user folder, for `~` in key files.
    pub home: Option<PathBuf>,
    /// `settings.toml` (the parallel transfers), read when a window opens; None means the
    /// defaults.
    pub settings_file: Option<PathBuf>,
    /// Send many small files of an upload in tar batches when the server has tar (off only in
    /// tests that time the one-by-one way).
    pub tar_stream: bool,
    /// The folder of opened remote files' copies: this process's own folder under
    /// `%LOCALAPPDATA%\penssh\temp` (a temporary folder in tests); None when it could not be
    /// made (opening a remote file then fails).
    pub edit_temp: Option<PathBuf>,
    /// The folder of the queue journals (`%LOCALAPPDATA%\penssh\queue`, a temporary folder in
    /// tests); None keeps no journal. Journals need `edit_temp`, whose instance names them.
    pub journal: Option<PathBuf>,
    /// Open the copies of opened remote files with their Windows app (off in tests, which
    /// change the copy themselves).
    pub open_copies: bool,
    /// The last folders and bookmarks: the app's one store (a store in memory in tests).
    pub places: crate::places::Places,
}

impl Settings {
    /// The settings of the app: the user's `known_hosts` and Credential Manager.
    ///
    /// @param engine the engine, which holds this process's folder of opened files' copies.
    /// @param places the app's store of last folders and bookmarks.
    /// @return the settings.
    pub fn for_user(engine: &crate::engine::Engine, places: crate::places::Places) -> Settings {
        let home = crate::paths::home_dir();
        let known_hosts = crate::paths::ssh_dir()
            .unwrap_or_else(|| PathBuf::from(".ssh"))
            .join("known_hosts");
        Settings {
            known_hosts,
            credentials: true,
            home,
            settings_file: crate::paths::settings_file(),
            tar_stream: true,
            edit_temp: engine.edit_temp(),
            journal: crate::paths::queue_dir(),
            open_copies: true,
            places,
        }
    }
}
