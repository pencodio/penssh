//! `penssh ssh [ssh options...] <host> [command...]` (docs/spec.md, Milestone 11): runs the ssh
//! of Windows for a profile, by its full path, with PenSSH's options first. Key profiles log in
//! through the agent pipe for other programs with keys only (`BatchMode=yes`), so nothing waits
//! for a question in the terminal. Unknown host keys are shown in PenSSH (`KnownHostsCommand`), and
//! a failure that PenSSH caused (a denial, no answer, a locked key, a host key not trusted) ends
//! with its own exit code instead of ssh's 255.

use std::io::Write;
use std::time::Duration;

use penssh_core::other_programs::access::SshOutcome;
use penssh_core::other_programs::alias;
use penssh_core::other_programs::control::{
    ACCESS_WAIT_TIME, ANSWER_TIME, ControlAnswer, ControlError, ControlRequest, HostKeyResult,
};
use penssh_core::other_programs::system_ssh::SshVersion;
use penssh_core::profiles::{Login, Profile};

use crate::commands::{Audience, Command};
use crate::context::{Context, SshWatch};
use crate::exit::{Exit, Failure, Outcome};
use crate::running::{StartAs, ensure_running};

/// `penssh ssh`.
pub const COMMAND: Command = Command {
    name: "ssh",
    usage: "penssh ssh [ssh options...] <host> [command...]",
    description: &[
        "Runs the ssh of Windows for a profile, like ssh: options before the host,",
        "the remote command after it. Works for key and password profiles, also when",
        "~/.ssh/config does not include PenSSH's hosts. Starts PenSSH when needed.",
    ],
    audience: Audience::People,
    run: run_ssh,
};

/// The failure when the ssh of Windows is missing.
pub const NO_SSH: &str = "the ssh of Windows was not found. Install the OpenSSH Client of Windows (Settings, System, Optional features).";

/// The failure for a profile that cannot log in.
///
/// @param profile the profile.
/// @param reason why, without a full stop.
/// @return the exit 6 failure.
pub fn cannot_log_in(profile: &Profile, reason: &str) -> Failure {
    Failure::new(
        Exit::CannotLogIn,
        format!(
            "{} cannot log in: {}. Fix it in PenSSH (Edit profile).",
            profile.name,
            reason.trim_end().trim_end_matches('.')
        ),
    )
}

/// Checks that a profile can log in before ssh runs: values ssh reads safely (a hand-edited
/// `profiles.toml` may have a host that starts with `-`), and for a key profile a key file
/// PenSSH can read.
///
/// @param context the command's context.
/// @param profile the profile.
/// @return Ok, or the exit 6 failure.
pub fn check_profile(context: &Context, profile: &Profile) -> Result<(), Failure> {
    let safe = !profile.host.is_empty()
        && penssh_core::profiles::host_is_safe(&profile.host)
        && (profile.user.is_empty() || penssh_core::profiles::user_is_safe(&profile.user))
        && (profile.proxy_jump.is_empty()
            || penssh_core::profiles::proxy_jump_is_safe(&profile.proxy_jump));
    if !safe {
        return Err(cannot_log_in(
            profile,
            "its host, user or ProxyJump has characters ssh does not accept",
        ));
    }
    if profile.login == Login::Password {
        return Ok(());
    }
    let Some(file) = crate::profiles::key_file(profile, context) else {
        return Err(cannot_log_in(profile, "it has no key"));
    };
    penssh_core::agent::key_info::check_key_file(&file)
        .map(|_| ())
        .map_err(|reason| cannot_log_in(profile, &reason))
}

/// The failure when `penssh-askpass.exe` is not next to the `penssh` command.
pub const NO_ASKPASS: &str = "penssh-askpass.exe was not found next to the penssh command, so password profiles cannot log in. Ask the user to start PenSSH; it updates the penssh command.";

/// The failure when the ssh of Windows is older than 8.4: it would ask for the password on the
/// console instead of asking PenSSH.
pub const OLD_SSH_FOR_PASSWORDS: &str = "the ssh of Windows is older than 8.4, so it cannot ask PenSSH for passwords. Update the OpenSSH Client of Windows (Settings, System, Optional features), or give this profile a key.";

/// The variables ssh gets in its environment for a password profile (docs/spec.md, "`penssh
/// ssh`"): ssh asks `penssh-askpass` for the password, which asks PenSSH for it. None of them is
/// a secret; the password itself reaches ssh only through the helper's standard output.
///
/// @param context the command's context.
/// @param profile the profile.
/// @param version the version of the ssh that runs, when `ssh -V` told it.
/// @return `SSH_ASKPASS`, `SSH_ASKPASS_REQUIRE=force` and `PENSSH_PROFILE` for a password
///   profile, nothing for a key profile, or the exit 6 failure when the helper is missing or
///   the ssh is older than 8.4.
pub fn askpass_env(
    context: &Context,
    profile: &Profile,
    version: Option<SshVersion>,
) -> Result<Vec<(String, String)>, Failure> {
    if profile.login != Login::Password {
        return Ok(Vec::new());
    }
    if version.is_some_and(|version| !version.has_askpass_require()) {
        return Err(Failure::new(Exit::CannotLogIn, OLD_SSH_FOR_PASSWORDS));
    }
    let helper = context
        .places
        .askpass_exe
        .as_ref()
        .filter(|path| path.is_file());
    let Some(helper) = helper else {
        return Err(Failure::new(Exit::CannotLogIn, NO_ASKPASS));
    };
    Ok(vec![
        ("SSH_ASKPASS".to_owned(), helper.display().to_string()),
        ("SSH_ASKPASS_REQUIRE".to_owned(), "force".to_owned()),
        ("PENSSH_PROFILE".to_owned(), profile.id.clone()),
    ])
}

/// Runs ssh for a profile.
///
/// @param context the command's context.
/// @param args the words after `ssh`.
/// @return ssh's exit code, or the failure (2 to 7).
fn run_ssh(context: &mut Context, args: &[String]) -> Outcome {
    let call = crate::ssh_args::parse(args)?;
    let profiles = crate::profiles::load(context)?;
    let Some(profile) = alias::find_profile(&profiles, &call.host)
        .and_then(|index| profiles.get(index))
        .cloned()
    else {
        return Err(Failure::new(
            Exit::NoProfile,
            format!(
                "no profile called {}. Run \"penssh list\" to see them.",
                call.host
            ),
        ));
    };
    check_profile(context, &profile)?;
    let Some(ssh) = context.places.system_ssh.clone() else {
        return Err(Failure::new(Exit::NoSsh, NO_SSH));
    };
    // A running PenSSH knows the version of the ssh of Windows; `ssh -V` runs only when it does
    // not (it is not running, or it has just started and not checked yet).
    let running = crate::running::ping(context)?;
    let version = match running.as_ref().and_then(|pong| pong.ssh_version) {
        Some(version) => Some(version),
        None => context.system.ssh_version(&ssh),
    };
    let askpass = askpass_env(context, &profile, version)?;
    if running.is_none() {
        ensure_running(context, StartAs::Minimized)?;
    }
    let home = context.places.home.clone();
    let identity_file = penssh_core::other_programs::generated_config::identity_file_for(
        &profile,
        home.as_deref(),
        context.places.public_dir.as_deref(),
    );
    // OpenSSH added KnownHostsCommand in 8.5; an older ssh would refuse the option.
    let known_hosts_command = context
        .places
        .command_exe
        .clone()
        .filter(|_| version.is_some_and(|version| version.has_known_hosts_command()));
    // Without KnownHostsCommand PenSSH checks the host key before ssh starts; a key trusted
    // without saving goes to a file of its own that only this ssh reads.
    let trusted_file = if known_hosts_command.is_none() {
        check_host_key_first(context, &profile, &call.host)?
    } else {
        None
    };
    let mut ssh_args = crate::ssh_args::build(
        &profile,
        identity_file.as_deref(),
        home.as_deref(),
        &context.places.agent_pipe,
        &call,
        known_hosts_command.as_deref(),
    );
    if let Some(file) = trusted_file.as_ref() {
        ssh_args.splice(
            4..4,
            [
                "-o".to_owned(),
                crate::ssh_args::trusted_known_hosts_option(&file.0),
            ],
        );
    }
    let watch = SshWatch {
        pipe: context.places.control_pipe.clone(),
        host: call.host.clone(),
        command: (!call.command.is_empty()).then(|| call.command.join(" ")),
    };
    let _ = context.err.flush();
    let _ = context.out.flush();
    let run = context
        .system
        .run_ssh(&ssh, &ssh_args, &askpass, &watch)
        .map_err(|error| {
            Failure::new(
                Exit::NoSsh,
                format!(
                    "the ssh of Windows could not be started: {}.",
                    penssh_core::errors::io_text(&error).trim_end_matches('.')
                ),
            )
        })?;
    if run.code != SSH_FAILED {
        return Ok(run.code);
    }
    // ssh failed by itself: PenSSH tells whether one of its prompts was the reason.
    let answer = context.system.ask(
        &context.places.control_pipe,
        &ControlRequest::SshOutcome { ssh_pid: run.pid },
        ANSWER_TIME,
    );
    match answer {
        Ok(ControlAnswer::SshOutcome {
            outcome: Some(outcome),
        }) => Err(outcome_failure(&outcome)),
        _ => Ok(run.code),
    }
}

/// A `known_hosts` file with one trusted line, deleted when `penssh ssh` ends.
pub struct TrustedFile(pub std::path::PathBuf);

impl Drop for TrustedFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// A new path for the file with a trusted line. An older ssh may not expand `%` in
/// `UserKnownHostsFile` and a newer one would, so a folder with `%` (or a quote, which the option
/// cannot carry) is not used.
///
/// @param folder the temporary folder.
/// @return the path, or None for such a folder.
fn trusted_file_path(folder: &std::path::Path) -> Option<std::path::PathBuf> {
    if folder.to_string_lossy().contains(['%', '"']) {
        return None;
    }
    Some(folder.join(format!(
        "penssh-known-hosts-{}",
        penssh_core::profiles::new_id(&[])
    )))
}

/// The host key check of `penssh ssh` for an ssh older than 8.5 (docs/spec.md, Milestone 11,
/// "Host keys of other programs"): PenSSH reads the profile's host key and shows its dialog
/// when the key is not in `known_hosts`.
///
/// @param context the command's context.
/// @param profile the profile.
/// @param alias the profile's alias.
/// @return the file with the trusted line when the user trusted the key, None when there is
///   nothing to add, exit 10 when the user did not trust it, or exit 11 when PenSSH is busy.
fn check_host_key_first(
    context: &mut Context,
    profile: &Profile,
    alias: &str,
) -> Result<Option<TrustedFile>, Failure> {
    let answer = context.system.ask(
        &context.places.control_pipe,
        &ControlRequest::CheckHostKey {
            host: alias.to_owned(),
        },
        ACCESS_WAIT_TIME + penssh_core::ssh::server_key::KEY_TIME,
    );
    match answer {
        Ok(ControlAnswer::HostKey {
            result: HostKeyResult::Trusted,
            line: Some(line),
        }) if !line.contains(['\r', '\n']) => {
            // Without a usable path ssh stops at the unknown key with its own message.
            let Some(path) = trusted_file_path(&std::env::temp_dir()) else {
                return Ok(None);
            };
            let file = TrustedFile(path);
            match std::fs::write(&file.0, format!("{line}\n")) {
                Ok(()) => Ok(Some(file)),
                // ssh then stops at the unknown key with its own message.
                Err(_) => Ok(None),
            }
        }
        Ok(ControlAnswer::HostKey {
            result: HostKeyResult::NotTrusted,
            ..
        }) => Err(outcome_failure(&SshOutcome::HostKeyNotTrusted {
            host: penssh_core::ssh::host_keys::host_text(profile.host.trim(), profile.port),
        })),
        Ok(ControlAnswer::HostKey {
            result: HostKeyResult::Busy,
            ..
        }) => Err(Failure::new(Exit::NoAnswer, crate::request::BUSY)),
        _ => Ok(None),
    }
}

/// The exit code ssh returns for its own failures.
pub const SSH_FAILED: i32 = 255;

/// The line printed when PenSSH opens a prompt for this command's ssh (or request).
pub const WAITING: &str = "Waiting for approval in PenSSH...";

/// The failure of `penssh ssh` (and `penssh request`) for a request PenSSH did not allow
/// (docs/spec.md, "What `penssh ssh` says").
///
/// @param outcome what happened in PenSSH.
/// @return the failure with exit 8, 9, 10 or 11.
pub fn outcome_failure(outcome: &SshOutcome) -> Failure {
    match outcome {
        SshOutcome::NoAnswer { profile } => Failure::new(
            Exit::NoAnswer,
            format!(
                "PenSSH is waiting for the user to approve access to {profile}. Ask the user to confirm in PenSSH, then retry."
            ),
        ),
        SshOutcome::Locked { key } => Failure::new(
            Exit::KeyLocked,
            format!(
                "PenSSH is waiting for the user to unlock key {key}. Ask the user to unlock it in PenSSH, then retry."
            ),
        ),
        SshOutcome::Denied { program, profile } => Failure::new(
            Exit::Denied,
            format!(
                "The user denied {program} access to {profile} in PenSSH. Ask the user before trying again."
            ),
        ),
        SshOutcome::HostKeyNotTrusted { host } => Failure::new(
            Exit::HostKeyNotTrusted,
            format!(
                "The host key of {host} was not trusted in PenSSH. Ask the user to check it in PenSSH, then retry."
            ),
        ),
        SshOutcome::NoPassword { profile } => Failure::new(
            Exit::NoAnswer,
            format!(
                "PenSSH is waiting for the user to type the password of {profile}. Ask the user to type it in PenSSH, then retry."
            ),
        ),
    }
}

/// Tells PenSSH which ssh `penssh ssh` started and prints the waiting line when PenSSH opens a
/// prompt for it. Runs on a thread of its own while ssh runs; the request stays open until a
/// prompt opens or ssh ends.
///
/// @param ask asks the control pipe (the real one, or a fake).
/// @param watch the pipe, host and command.
/// @param ssh_pid the started ssh.
/// @param err standard error.
pub fn watch(
    ask: &dyn Fn(&str, &ControlRequest, Duration) -> Result<ControlAnswer, ControlError>,
    watch: &SshWatch,
    ssh_pid: u32,
    err: &mut dyn Write,
) {
    let request = ControlRequest::SshStarted {
        ssh_pid,
        host: watch.host.clone(),
        command: watch.command.clone(),
    };
    if let Ok(ControlAnswer::SshWaiting) = ask(&watch.pipe, &request, WATCH_TIME) {
        let _ = writeln!(err, "penssh: {WAITING}");
        let _ = err.flush();
    }
}

/// How long the watch of an ssh may stay open: as long as any ssh session runs.
pub const WATCH_TIME: Duration = Duration::from_secs(7 * 24 * 3600);

#[cfg(test)]
mod tests;
