// Based on e-sh (https://github.com/Nexetry/e-sh), Copyright (c) 2026 Nexetry, MIT License.

//! Logging in on one hop (docs/spec.md, Milestone 6, "Login"), stopping at the first method that
//! works:
//! 1. keys unlocked in the built-in agent, used in memory;
//! 2. key files that are not unlocked: a passphrase saved in Credential Manager first, else the
//!    window asks; the key then goes to the Keys page, unlocked;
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
        LoginPlan::KeyFile(file) => Some(file_fingerprint(file, attempt)),
        _ => None,
    };
    let uses_unlocked = matches!(
        hop.login,
        LoginPlan::KeyFile(_) | LoginPlan::Agent | LoginPlan::Config { .. }
    );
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
        LoginPlan::Password | LoginPlan::Agent => Vec::new(),
    };
    if offers(MethodKind::PublicKey) {
        for file in files.iter().filter(|file| !file.trim().is_empty()) {
            let Some((name, path, key)) = unlock_file(file, attempt, &tried_keys).await else {
                continue;
            };
            tried_keys.insert(key.public_key().fingerprint(HashAlg::Sha256).to_string());
            attempt.agent.add_unlocked(path, key.clone());
            lock_answers(attempt.answers)
                .keys
                .push((name.clone(), key.clone()));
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
        LoginPlan::KeyFile(_) | LoginPlan::Agent => false,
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

/// The keys unlocked in the agent and in this window, with their names.
///
/// @param attempt the attempt.
/// @return name and key, agent keys first.
fn unlocked_keys(attempt: &Attempt<'_>) -> Vec<(String, Arc<PrivateKey>)> {
    let mut keys: Vec<(String, Arc<PrivateKey>)> = attempt
        .agent
        .unlocked()
        .into_iter()
        .map(|served| (served.comment, served.key))
        .collect();
    keys.extend(lock_answers(attempt.answers).keys.iter().cloned());
    keys
}

/// The fingerprint of a key file, read without its passphrase.
///
/// @param file the path as written.
/// @param attempt the attempt (for `~`).
/// @return the fingerprint, or None when the file or its public part cannot be read.
fn file_fingerprint(file: &str, attempt: &Attempt<'_>) -> Option<String> {
    let path = crate::paths::expand_tilde(file, attempt.settings.home.as_deref());
    let text = keys::read_key_text(&path).ok()?;
    keys::inspect(&path, &text).ok()?.fingerprint()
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
    let text = match keys::read_key_text(&path) {
        Ok(text) => Arc::new(text),
        Err(message) => {
            attempt
                .talk
                .log(LogLevel::Warning, format!("Key file {file}: {message}."));
            return None;
        }
    };
    let info = match keys::inspect(&path, &text) {
        Ok(info) => info,
        Err(message) => {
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
    if attempt.settings.credentials
        && let Some(fingerprint) = fingerprint.as_ref()
        && let Ok(Some(saved)) = secrets::read(&secrets::key_target(fingerprint))
        && let Ok(key) = decrypt(text.clone(), true, Some(saved)).await
    {
        return Some((name, path, Arc::new(key)));
    }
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
                    if let Err(error) = secrets::write(&secrets::key_target(&fingerprint), &secret)
                    {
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
    let mut next = match earlier {
        Some(secret) => Some((secret, Source::Earlier)),
        None if credentials => target
            .and_then(|target| secrets::read(target).ok().flatten())
            .map(|secret| (secret, Source::Saved)),
        None => None,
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
            let mut answers = lock_answers(attempt.answers);
            answers.passwords.retain(|(owner, _)| *owner != address);
            answers.passwords.push((address.clone(), secret.clone()));
            drop(answers);
            if remember
                && credentials
                && let Some(target) = target
                && let Err(error) = secrets::write(target, &secret)
            {
                attempt.talk.log(
                    LogLevel::Warning,
                    format!("The password could not be remembered: {error}."),
                );
            }
            return Ok(true);
        }
        match source {
            Source::Saved => {
                if let Some(target) = target {
                    // Deleting can only fail when Credential Manager is broken; it asks anyway.
                    let _ = secrets::delete(target);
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
                lock_answers(attempt.answers)
                    .passwords
                    .retain(|(owner, _)| *owner != address);
            }
            Source::Typed => {}
        }
        wrong = true;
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

#[cfg(test)]
mod tests {
    use super::rejected_text;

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
