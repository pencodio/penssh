// Based on e-sh (https://github.com/Nexetry/e-sh), Copyright (c) 2026 Nexetry, MIT License.

//! Logging in on one hop (docs/spec.md, Milestone 6, "Login"), stopping at the first method that
//! works:
//! 1. keys unlocked in the built-in agent, used in memory;
//! 2. key files that are not unlocked: a passphrase saved in Credential Manager first, else the
//!    window asks; the key then goes to the agent, unlocked, for terminals and other windows;
//! 3. a password (or keyboard-interactive with one hidden prompt): the one typed earlier in this
//!    window, else the saved one, else the window asks.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use russh::MethodKind;
use russh::client::{AuthResult, Handle, KeyboardInteractiveAuthResponse};
use russh::keys::PrivateKeyWithHashAlg;
use russh::keys::ssh_key::{HashAlg, PrivateKey};
use zeroize::Zeroizing;

use super::connect::{Attempt, Client, Failure};
use super::plan::{Hop, LoginPlan};
use super::{LogLevel, Prompt, PromptAnswer, lock_answers};
use crate::agent::keys::{self, UnlockError};
use crate::errors;
use crate::secrets::{self, Secret};

/// How many times the Password dialog may ask on one hop.
const PASSWORD_PROMPTS: usize = 3;

/// Logs in on a hop.
///
/// @param handle the hop's session.
/// @param hop the hop.
/// @param attempt the connection attempt (agent, answers, prompts).
/// @return the method that worked, for the Log ("the key servers_rsa"), or why none did.
pub async fn login(
    handle: &mut Handle<Client>,
    hop: &Hop,
    attempt: &Attempt<'_>,
) -> Result<String, Failure> {
    let user = hop.user.clone();
    let methods = match handle.authenticate_none(user.clone()).await {
        Ok(AuthResult::Success) => return Ok("no password".to_owned()),
        Ok(AuthResult::Failure {
            remaining_methods, ..
        }) => remaining_methods,
        Err(error) => return Err(Failure::network(errors::ssh_text(&error))),
    };
    let offers = |kind: MethodKind| methods.contains(&kind);
    let mut tried: Vec<String> = Vec::new();
    let mut tried_keys: HashSet<String> = HashSet::new();

    // 1. Keys unlocked in the agent, and keys this window unlocked before.
    let wanted = match &hop.login {
        LoginPlan::KeyFile(file) => Some(file_fingerprint(file, attempt).await),
        _ => None,
    };
    let uses_unlocked = matches!(hop.login, LoginPlan::KeyFile(_) | LoginPlan::Config { .. });
    if uses_unlocked && offers(MethodKind::PublicKey) {
        for (name, key) in unlocked_keys(attempt) {
            let fingerprint = key.public_key().fingerprint(HashAlg::Sha256).to_string();
            if tried_keys.contains(&fingerprint) {
                continue;
            }
            if let Some(wanted) = wanted.as_ref()
                && wanted.as_deref() != Some(fingerprint.as_str())
            {
                continue;
            }
            tried_keys.insert(fingerprint);
            if try_key(handle, &user, key).await? {
                return Ok(format!("the key {name}"));
            }
            tried.push(format!("the key {name}"));
        }
    }

    // 2. Key files that are not unlocked.
    let files = match &hop.login {
        LoginPlan::KeyFile(file) => vec![file.clone()],
        LoginPlan::Config { identity_files } => identity_files.clone(),
        LoginPlan::Password => Vec::new(),
    };
    if offers(MethodKind::PublicKey) {
        for file in files.iter().filter(|file| !file.trim().is_empty()) {
            let Some((name, key)) = unlock_for_login(file, attempt, &mut tried_keys).await else {
                continue;
            };
            if try_key(handle, &user, key).await? {
                return Ok(format!("the key {name}"));
            }
            tried.push(format!("the key {name}"));
        }
    }

    // 3. A password.
    let offers_password = offers(MethodKind::Password);
    let offers_keyboard = offers(MethodKind::KeyboardInteractive);
    let uses_password = match hop.login {
        LoginPlan::Password => true,
        LoginPlan::Config { .. } => offers_password || offers_keyboard,
        LoginPlan::KeyFile(_) => false,
    };
    if uses_password {
        if password_login(handle, hop, attempt, offers_password, offers_keyboard).await? {
            return Ok("a password".to_owned());
        }
        tried.push("the password".to_owned());
    }
    Err(Failure::needs_user(rejected_text(&tried)))
}

/// The banner text when every method was rejected.
///
/// @param tried what was tried: "the key servers_rsa", "the password".
/// @return "Login failed: the server did not accept the key servers_rsa or the password."
pub fn rejected_text(tried: &[String]) -> String {
    match tried.split_last() {
        None => {
            "Login failed: PenSSH had no unlocked key, key file or password to offer.".to_owned()
        }
        Some((last, [])) => format!("Login failed: the server did not accept {last}."),
        Some((last, rest)) => format!(
            "Login failed: the server did not accept {} or {last}.",
            rest.join(", ")
        ),
    }
}

/// Unlocks a key file for a login (asking for its passphrase when needed) and hands the key to
/// the agent. Only the agent keeps it, so it locks with the agent's other keys and a later
/// reconnect asks again (docs/spec.md, "Connection states").
///
/// @param file the key file as written.
/// @param attempt the attempt.
/// @param tried_keys the fingerprints tried so far; the key's is added.
/// @return the key's file name and the key, or None when it was skipped or unreadable.
async fn unlock_for_login(
    file: &str,
    attempt: &Attempt<'_>,
    tried_keys: &mut HashSet<String>,
) -> Option<(String, Arc<PrivateKey>)> {
    let (name, path, key) = unlock_file(file, attempt, tried_keys).await?;
    tried_keys.insert(key.public_key().fingerprint(HashAlg::Sha256).to_string());
    attempt.agent.add_unlocked(path, key.clone());
    Some((name, key))
}

/// The keys unlocked in the agent, with their names. A window keeps no decrypted key of its own
/// (docs/spec.md, "Connection states").
///
/// @param attempt the attempt.
/// @return name and key.
fn unlocked_keys(attempt: &Attempt<'_>) -> Vec<(String, Arc<PrivateKey>)> {
    attempt
        .agent
        .unlocked()
        .into_iter()
        .map(|served| (served.comment, served.key))
        .collect()
}

/// The fingerprint of a key file, read without its passphrase.
///
/// @param file the path as written.
/// @param attempt the attempt (for `~`).
/// @return the fingerprint, or None when the file or its public part cannot be read.
async fn file_fingerprint(file: &str, attempt: &Attempt<'_>) -> Option<String> {
    let path = crate::paths::expand_tilde(file, attempt.settings.home.as_deref());
    blocking(move || {
        let text = keys::read_key_text(&path).ok()?;
        keys::inspect(&path, &text).ok()?.fingerprint()
    })
    .await
    .flatten()
}

/// Runs file or Credential Manager work on a blocking thread: the engine thread also runs the
/// agent and every other window's transfers.
///
/// @param work the work.
/// @return its result, or None when it panicked.
async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    tokio::task::spawn_blocking(work).await.ok()
}

/// Why a key file could not be used before its passphrase.
enum FileProblem {
    /// It could not be read.
    Unreadable(String),
    /// It is not a key PenSSH can read.
    NotAKey(String),
}

/// Reads a key file and its public part, off the engine thread.
///
/// @param path the key file.
/// @return the file's text and what it tells, or why not.
async fn read_key_file(
    path: PathBuf,
) -> Result<(Arc<Zeroizing<String>>, keys::KeyFileInfo), FileProblem> {
    blocking(move || {
        let text = keys::read_key_text(&path).map_err(FileProblem::Unreadable)?;
        let info = keys::inspect(&path, &text).map_err(FileProblem::NotAKey)?;
        Ok((Arc::new(text), info))
    })
    .await
    .unwrap_or_else(|| {
        Err(FileProblem::Unreadable(
            "The key could not be read".to_owned(),
        ))
    })
}

/// Tries one key, with the best RSA hash the server takes.
///
/// @param handle the session.
/// @param user the user name.
/// @param key the key.
/// @return true when the server accepted it.
async fn try_key(
    handle: &mut Handle<Client>,
    user: &str,
    key: Arc<PrivateKey>,
) -> Result<bool, Failure> {
    let hashes = if key.algorithm().is_rsa() {
        match handle.best_supported_rsa_hash().await {
            Ok(Some(Some(hash))) => vec![Some(hash)],
            // The server takes RSA only with SHA-1.
            Ok(Some(None)) => vec![None],
            // The server did not say: SHA-256 first, SHA-1 when that fails.
            _ => vec![Some(HashAlg::Sha256), None],
        }
    } else {
        vec![None]
    };
    for hash in hashes {
        let result = handle
            .authenticate_publickey(
                user.to_owned(),
                PrivateKeyWithHashAlg::new(key.clone(), hash),
            )
            .await
            .map_err(|error| Failure::network(errors::ssh_text(&error)))?;
        if result.success() {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Unlocks a key file: at once without a passphrase, else with the saved passphrase, else by
/// asking. Cancel skips the key.
///
/// @param file the path as written.
/// @param attempt the attempt.
/// @param tried the fingerprints already tried, which are skipped.
/// @return the file name, path and key, or None to skip it.
async fn unlock_file(
    file: &str,
    attempt: &Attempt<'_>,
    tried: &HashSet<String>,
) -> Option<(String, PathBuf, Arc<PrivateKey>)> {
    let path = crate::paths::expand_tilde(file, attempt.settings.home.as_deref());
    let name = path.file_name().map_or_else(
        || file.to_owned(),
        |name| name.to_string_lossy().into_owned(),
    );
    let (text, info) = match read_key_file(path.clone()).await {
        Ok(read) => read,
        Err(FileProblem::Unreadable(message)) => {
            attempt
                .talk
                .log(LogLevel::Warning, format!("Key file {file}: {message}."));
            return None;
        }
        Err(FileProblem::NotAKey(message)) => {
            attempt
                .talk
                .log(LogLevel::Warning, format!("Key file {file}: {message}"));
            return None;
        }
    };
    let fingerprint = info.fingerprint();
    if fingerprint
        .as_ref()
        .is_some_and(|fingerprint| tried.contains(fingerprint))
    {
        return None;
    }
    if !info.encrypted {
        return match decrypt(text, false, None).await {
            Ok(key) => Some((name, path, Arc::new(key))),
            Err(error) => {
                attempt
                    .talk
                    .log(LogLevel::Warning, format!("Key file {file}: {error}"));
                None
            }
        };
    }
    let saved = match fingerprint.as_ref() {
        Some(fingerprint) if attempt.settings.credentials => {
            read_saved(secrets::key_target(fingerprint)).await
        }
        _ => None,
    };
    if let Some(saved) = saved
        && let Ok(key) = decrypt(text.clone(), true, Some(saved)).await
    {
        return Some((name, path, Arc::new(key)));
    }
    ask_passphrase(file, name, path, text, attempt).await
}

/// Asks for a key file's passphrase until it unlocks the key or the dialog is cancelled; a
/// passphrase marked to remember is saved in Credential Manager.
///
/// @param file the path as written.
/// @param name the file name.
/// @param path the full path.
/// @param text the file's text.
/// @param attempt the attempt.
/// @return the file name, path and key, or None to skip it.
async fn ask_passphrase(
    file: &str,
    name: String,
    path: PathBuf,
    text: Arc<Zeroizing<String>>,
    attempt: &Attempt<'_>,
) -> Option<(String, PathBuf, Arc<PrivateKey>)> {
    let mut wrong = false;
    loop {
        let answer = attempt
            .talk
            .ask(Prompt::Passphrase {
                file_name: name.clone(),
                path: file.to_owned(),
                wrong,
            })
            .await;
        let PromptAnswer::Secret { secret, remember } = answer else {
            attempt
                .talk
                .log(LogLevel::Info, format!("Skipped the key {name}."));
            return None;
        };
        match decrypt(text.clone(), true, Some(secret.clone())).await {
            Ok(key) => {
                if remember && attempt.settings.credentials {
                    let fingerprint = key.public_key().fingerprint(HashAlg::Sha256).to_string();
                    let written = write_saved(secrets::key_target(&fingerprint), secret).await;
                    if let Err(error) = written {
                        attempt.talk.log(
                            LogLevel::Warning,
                            format!("The passphrase of {name} could not be remembered: {error}."),
                        );
                    }
                }
                return Some((name, path, Arc::new(key)));
            }
            Err(UnlockError::WrongPassphrase | UnlockError::NeedsPassphrase) => wrong = true,
            Err(UnlockError::Unreadable(message)) => {
                attempt
                    .talk
                    .log(LogLevel::Warning, format!("Key file {file}: {message}"));
                return None;
            }
        }
    }
}

/// Decrypts a key file off the async loop (it can take a second).
///
/// @param text the file's text.
/// @param encrypted true when it needs a passphrase.
/// @param passphrase the passphrase, or None.
/// @return the key, or why not.
async fn decrypt(
    text: Arc<Zeroizing<String>>,
    encrypted: bool,
    passphrase: Option<Secret>,
) -> Result<PrivateKey, UnlockError> {
    tokio::task::spawn_blocking(move || keys::unlock(&text, encrypted, passphrase.as_ref()))
        .await
        .unwrap_or_else(|_| {
            Err(UnlockError::Unreadable(
                "The key could not be read.".to_owned(),
            ))
        })
}

/// Where a password came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    /// Typed earlier in this window.
    Earlier,
    /// Saved in Credential Manager.
    Saved,
    /// Typed in the dialog just now.
    Typed,
}

/// Logs in with a password: the one typed earlier in this window, the saved one, then by asking
/// up to three times.
///
/// @param handle the session.
/// @param hop the hop.
/// @param attempt the attempt.
/// @param offers_password the server offers `password`.
/// @param offers_keyboard the server offers `keyboard-interactive`.
/// @return true when a password worked, false when the dialog asked three times.
async fn password_login(
    handle: &mut Handle<Client>,
    hop: &Hop,
    attempt: &Attempt<'_>,
    offers_password: bool,
    offers_keyboard: bool,
) -> Result<bool, Failure> {
    let address = hop.address();
    let target = hop.password_target.as_deref();
    let credentials = attempt.settings.credentials;
    let earlier = lock_answers(attempt.answers)
        .passwords
        .iter()
        .find(|(owner, _)| *owner == address)
        .map(|(_, secret)| secret.clone());
    let mut next = match (earlier, target) {
        (Some(secret), _) => Some((secret, Source::Earlier)),
        (None, Some(target)) if credentials => read_saved(target.to_owned())
            .await
            .map(|secret| (secret, Source::Saved)),
        (None, _) => None,
    };
    let mut wrong = false;
    let mut asked = 0;
    loop {
        let (secret, source, remember) = match next.take() {
            Some((secret, source)) => (secret, source, false),
            None => {
                if asked >= PASSWORD_PROMPTS {
                    return Ok(false);
                }
                asked += 1;
                let answer = attempt
                    .talk
                    .ask(Prompt::Password {
                        target: hop.user_at_host(),
                        wrong,
                        can_remember: credentials && target.is_some(),
                    })
                    .await;
                match answer {
                    PromptAnswer::Secret { secret, remember } => (secret, Source::Typed, remember),
                    _ => return Err(Failure::needs_user("Login cancelled.")),
                }
            }
        };
        if send_password(handle, &hop.user, &secret, offers_password, offers_keyboard).await? {
            let remember = remember && credentials;
            keep_password(hop, attempt, secret, remember).await;
            return Ok(true);
        }
        forget_refused(hop, attempt, source).await;
        wrong = true;
    }
}

/// Keeps a password that worked for the next connection of this window, and saves it in
/// Credential Manager when it was marked to remember.
///
/// @param hop the hop.
/// @param attempt the attempt.
/// @param secret the password.
/// @param remember true to save it in Credential Manager.
async fn keep_password(hop: &Hop, attempt: &Attempt<'_>, secret: Secret, remember: bool) {
    let address = hop.address();
    {
        let mut answers = lock_answers(attempt.answers);
        answers.passwords.retain(|(owner, _)| *owner != address);
        answers.passwords.push((address.clone(), secret.clone()));
    }
    let written = match hop.password_target.as_deref() {
        Some(target) if remember => write_saved(target.to_owned(), secret).await,
        _ => Ok(()),
    };
    if let Err(error) = written {
        attempt.talk.log(
            LogLevel::Warning,
            format!("The password could not be remembered: {error}."),
        );
    }
}

/// Forgets a password the server refused: a saved one is deleted from Credential Manager, one
/// typed earlier in this window is no longer offered.
///
/// @param hop the hop.
/// @param attempt the attempt.
/// @param source where the password came from.
async fn forget_refused(hop: &Hop, attempt: &Attempt<'_>, source: Source) {
    match source {
        Source::Saved => {
            if let Some(target) = hop.password_target.clone() {
                // Deleting can only fail when Credential Manager is broken; it asks anyway.
                let _ = blocking(move || secrets::delete(&target)).await;
            }
            attempt.talk.log(
                LogLevel::Warning,
                format!(
                    "The saved password for {} was not accepted and was deleted.",
                    hop.user_at_host()
                ),
            );
        }
        Source::Earlier => {
            let address = hop.address();
            lock_answers(attempt.answers)
                .passwords
                .retain(|(owner, _)| *owner != address);
        }
        Source::Typed => {}
    }
}

/// Sends a password with `password`, or with `keyboard-interactive` when the server offers only
/// that and asks one hidden question.
///
/// @param handle the session.
/// @param user the user name.
/// @param secret the password.
/// @param offers_password the server offers `password`.
/// @param offers_keyboard the server offers `keyboard-interactive`.
/// @return true when the server accepted it.
async fn send_password(
    handle: &mut Handle<Client>,
    user: &str,
    secret: &Secret,
    offers_password: bool,
    offers_keyboard: bool,
) -> Result<bool, Failure> {
    let network = |error: russh::Error| Failure::network(errors::ssh_text(&error));
    if offers_password || !offers_keyboard {
        let result = handle
            .authenticate_password(user.to_owned(), secret.expose().to_owned())
            .await
            .map_err(network)?;
        return Ok(result.success());
    }
    let mut response = handle
        .authenticate_keyboard_interactive_start(user.to_owned(), None)
        .await
        .map_err(network)?;
    let mut answered = false;
    // A server may send empty rounds; a few are enough.
    for _ in 0..5 {
        match response {
            KeyboardInteractiveAuthResponse::Success => return Ok(true),
            KeyboardInteractiveAuthResponse::Failure { .. } => return Ok(false),
            KeyboardInteractiveAuthResponse::InfoRequest { prompts, .. } => {
                let replies = match prompts.as_slice() {
                    [] => Vec::new(),
                    [only] if !only.echo && !answered => {
                        answered = true;
                        vec![secret.expose().to_owned()]
                    }
                    _ => return Ok(false),
                };
                response = handle
                    .authenticate_keyboard_interactive_respond(replies)
                    .await
                    .map_err(network)?;
            }
        }
    }
    Ok(false)
}

/// Reads a saved passphrase or password from Credential Manager, off the engine thread.
///
/// @param target the target name.
/// @return the secret, or None when there is none or Credential Manager refused.
async fn read_saved(target: String) -> Option<Secret> {
    blocking(move || secrets::read(&target).ok().flatten())
        .await
        .flatten()
}

/// Saves a passphrase or password in Credential Manager, off the engine thread.
///
/// @param target the target name.
/// @param secret the secret; wiped when the work is done.
/// @return an error when Credential Manager refused.
async fn write_saved(target: String, secret: Secret) -> Result<(), String> {
    blocking(move || secrets::write(&target, &secret).map_err(|error| error.to_string()))
        .await
        .unwrap_or_else(|| Err("Credential Manager could not be reached".to_owned()))
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use tokio::sync::mpsc;

    use super::{rejected_text, unlock_for_login, unlocked_keys};
    use crate::agent::keys::tests::ED25519_ENCRYPTED;
    use crate::agent::server::ServedKey;
    use crate::agent::{AgentCommand, AgentKeys};
    use crate::places::{Places, PlacesData};
    use crate::secrets::Secret;
    use crate::ssh::connect::Attempt;
    use crate::ssh::plan::{HostRef, Plan};
    use crate::ssh::{Answers, Event, Prompt, PromptAnswer, SharedAnswers, Talk};

    #[test]
    fn a_window_keeps_no_decrypted_key_so_a_locked_key_is_asked_for_again() {
        let folder =
            std::env::temp_dir().join(format!("penssh-auth-test-{}", crate::profiles::new_id(&[])));
        std::fs::create_dir_all(&folder).unwrap();
        let key_file = folder.join("id_test");
        std::fs::write(&key_file, ED25519_ENCRYPTED).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let (commands, mut agent_commands) = mpsc::unbounded_channel();
            let (agent, ring) = AgentKeys::with_commands(Vec::new(), commands);
            let settings = crate::ssh::Settings {
                known_hosts: folder.join("known_hosts"),
                credentials: false,
                home: Some(folder.clone()),
                settings_file: None,
                tar_stream: false,
                edit_temp: None,
                journal: None,
                open_copies: false,
                places: Places::in_memory(PlacesData::default()),
            };
            let plan = Plan {
                title: "test".to_owned(),
                target: HostRef::Profile("test".to_owned()),
                hops: Vec::new(),
                remote_folder: String::new(),
            };
            // One window's answers, shared by its first connection and its reconnect.
            let answers: SharedAnswers = Arc::new(Mutex::new(Answers::default()));
            let (events, mut window) = mpsc::unbounded_channel();
            let talk = Talk::new(events, 1);
            let attempt = Attempt {
                plan: &plan,
                settings: &settings,
                agent: &agent,
                answers: &answers,
                talk: &talk,
            };
            // The window answers every passphrase dialog and counts them.
            let asked = Arc::new(AtomicUsize::new(0));
            let counter = asked.clone();
            tokio::spawn(async move {
                while let Some((_, event)) = window.recv().await {
                    if let Event::Ask(Prompt::Passphrase { .. }, reply) = event {
                        counter.fetch_add(1, Ordering::SeqCst);
                        let _ = reply.send(PromptAnswer::Secret {
                            secret: Secret::new("correct horse".to_owned()),
                            remember: false,
                        });
                    }
                }
            });
            let file = key_file.to_string_lossy().into_owned();

            // First connection: the key is unlocked and handed to the agent.
            let first = unlock_for_login(&file, &attempt, &mut HashSet::new()).await;
            assert!(first.is_some());
            assert_eq!(asked.load(Ordering::SeqCst), 1);
            let Some(AgentCommand::AddUnlocked { key, .. }) = agent_commands.recv().await else {
                panic!("the key did not go to the agent");
            };
            ring.write()
                .unwrap()
                .push(ServedKey::new(key.0, "id_test").unwrap());
            assert_eq!(unlocked_keys(&attempt).len(), 1);

            // Lock all: the agent wipes the key, and the window has no copy of its own.
            ring.write().unwrap().clear();
            assert!(unlocked_keys(&attempt).is_empty());

            // The reconnect asks for the passphrase again.
            let again = unlock_for_login(&file, &attempt, &mut HashSet::new()).await;
            assert!(again.is_some());
            assert_eq!(asked.load(Ordering::SeqCst), 2);
        });
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn the_rejected_methods_are_listed() {
        assert_eq!(
            rejected_text(&[]),
            "Login failed: PenSSH had no unlocked key, key file or password to offer."
        );
        assert_eq!(
            rejected_text(&["the password".to_owned()]),
            "Login failed: the server did not accept the password."
        );
        assert_eq!(
            rejected_text(&[
                "the key a".to_owned(),
                "the key b".to_owned(),
                "the password".to_owned()
            ]),
            "Login failed: the server did not accept the key a, the key b or the password."
        );
    }
}
