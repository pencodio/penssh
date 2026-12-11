//! `penssh ssh [ssh options...] <host> [command...]` (docs/spec.md, Milestone 11): runs the ssh
//! of Windows for a profile, by its full path, with PenSSH's options first. Key profiles log in
//! through the agent pipe for other programs with keys only (`BatchMode=yes`), so nothing waits
//! for a question in the terminal. Host keys must already be in `known_hosts` until PenSSH
//! confirms them itself (step 3): ssh says so and exits with 255.

use penssh_core::other_programs::alias;
use penssh_core::profiles::{Login, Profile};

use crate::commands::{Audience, Command};
use crate::context::Context;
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
fn cannot_log_in(profile: &Profile, reason: &str) -> Failure {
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
fn check_profile(context: &Context, profile: &Profile) -> Result<(), Failure> {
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
    ensure_running(context, StartAs::Minimized)?;
    let home = context.places.home.clone();
    let identity_file = penssh_core::other_programs::generated_config::identity_file_for(
        &profile,
        home.as_deref(),
        context.places.public_dir.as_deref(),
    );
    let ssh_args = crate::ssh_args::build(
        &profile,
        identity_file.as_deref(),
        home.as_deref(),
        &context.places.agent_pipe,
        &call,
    );
    let _ = context.err.flush();
    let _ = context.out.flush();
    context.system.run_ssh(&ssh, &ssh_args).map_err(|error| {
        Failure::new(
            Exit::NoSsh,
            format!(
                "the ssh of Windows could not be started: {}.",
                penssh_core::errors::io_text(&error).trim_end_matches('.')
            ),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::NO_SSH;
    use crate::running::{NOT_STARTED, STARTING};
    use crate::test_support::{Call, TestSetup, profile};
    use penssh_core::other_programs::control::ControlRequest;
    use penssh_core::profiles::Login;

    #[test]
    fn a_key_profile_runs_the_system_ssh_through_the_agent() {
        let setup = TestSetup::new("ssh-key");
        let key = setup.write_key("servers_ed25519");
        let mut web = profile("web-01", Login::Key, &key);
        web.user = "deploy".to_owned();
        setup.write_profiles(&[web]);
        setup.system.set_running(true);
        setup.system.set_ssh_exit(42);
        let result = setup.run(&["ssh", "-T", "WEB-01", "uptime"]);
        assert_eq!(result.code, 42, "{}", result.err);
        assert_eq!(result.err, "");
        let calls = setup.system.calls();
        let Some(Call::Ssh(program, args)) = calls.last() else {
            panic!("ssh did not run: {calls:?}");
        };
        assert_eq!(program, &setup.system_ssh());
        let public = setup.public_dir();
        let identity = args
            .iter()
            .position(|arg| arg == "-i")
            .and_then(|index| args.get(index + 1))
            .unwrap();
        // The key's public file, written for ssh in the public key folder.
        assert!(
            identity.starts_with(&public.display().to_string()),
            "{identity}"
        );
        assert!(std::path::Path::new(identity).is_file());
        assert_eq!(
            args[..6],
            [
                "-o",
                "StrictHostKeyChecking=yes",
                "-o",
                "PreferredAuthentications=publickey",
                "-o",
                "BatchMode=yes"
            ]
        );
        assert_eq!(args[6], "-o");
        assert_eq!(
            args[7],
            format!(
                "IdentityAgent={}",
                penssh_core::agent::pipe::identity_agent_value(&setup.agent_pipe())
            )
        );
        assert_eq!(
            args[args.len() - 4..],
            ["-T", "deploy@web-01.example.com", "--", "uptime"]
        );
        // PenSSH ran, so it was only asked.
        assert!(!calls.iter().any(|call| matches!(call, Call::StartApp(..))));
    }

    #[test]
    fn a_closed_penssh_is_started_minimized_and_waited_for() {
        let setup = TestSetup::new("ssh-start");
        setup.write_profiles(&[profile("db", Login::Password, "")]);
        setup.system.start_makes_running(true);
        let result = setup.run(&["ssh", "db"]);
        assert_eq!(result.code, 0, "{}", result.err);
        assert_eq!(result.err, format!("penssh: {STARTING}\n"));
        let calls = setup.system.calls();
        assert!(
            calls.contains(&Call::StartApp(setup.app_exe(), true)),
            "{calls:?}"
        );
        assert!(matches!(calls.last(), Some(Call::Ssh(..))), "{calls:?}");

        // A PenSSH that never opens its pipe: exit 3, ssh does not run.
        let setup = TestSetup::new("ssh-not-started");
        setup.write_profiles(&[profile("db", Login::Password, "")]);
        let result = setup.run(&["ssh", "db"]);
        assert_eq!(result.code, 3);
        assert_eq!(
            result.err,
            format!("penssh: {STARTING}\npenssh: {NOT_STARTED}\n")
        );
        assert!(
            !setup
                .system
                .calls()
                .iter()
                .any(|call| matches!(call, Call::Ssh(..)))
        );
    }

    #[test]
    fn each_failure_has_its_exit_code_and_penssh_line() {
        let setup = TestSetup::new("ssh-failures");
        let key = setup.write_key("servers_ed25519");
        let mut evil = profile("evil", Login::Password, "");
        evil.host = "-oProxyCommand=calc".to_owned();
        setup.write_profiles(&[
            profile("web-01", Login::Key, &key),
            profile("no-key", Login::Key, ""),
            profile("gone", Login::Key, "~/.ssh/gone_key"),
            evil,
        ]);
        setup.system.set_running(true);
        let cases: [(&[&str], i32, String); 7] = [
            (
                &["ssh"],
                2,
                "name a host. Run \"penssh list\" to see them.".to_owned(),
            ),
            (
                &["ssh", "-i", "x", "web-01"],
                2,
                "-i is set by PenSSH for this profile and cannot be given.".to_owned(),
            ),
            (
                &["ssh", "nowhere"],
                4,
                "no profile called nowhere. Run \"penssh list\" to see them.".to_owned(),
            ),
            (
                &["ssh", "no-key"],
                6,
                "no-key cannot log in: it has no key. Fix it in PenSSH (Edit profile).".to_owned(),
            ),
            (
                &["ssh", "gone"],
                6,
                "gone cannot log in: gone_key could not be read: ".to_owned(),
            ),
            (
                &["ssh", "evil"],
                6,
                "evil cannot log in: its host, user or ProxyJump has characters ssh does not accept. Fix it in PenSSH (Edit profile).".to_owned(),
            ),
            (
                &["ssh", "web-01", "ls"],
                5,
                NO_SSH.to_owned(),
            ),
        ];
        for (args, code, message) in cases {
            if code == 5 {
                setup.set_places(|places| places.system_ssh = None);
            }
            let result = setup.run(args);
            assert_eq!(result.code, code, "{args:?}: {}", result.err);
            assert!(result.err.is_ascii());
            assert!(
                result.err.starts_with(&format!("penssh: {message}")),
                "{args:?}: {}",
                result.err
            );
            assert_eq!(result.err.lines().count(), 1, "{}", result.err);
            assert!(
                !setup
                    .system
                    .calls()
                    .iter()
                    .any(|call| matches!(call, Call::Ssh(..))),
                "{args:?}"
            );
        }
        // Only the profile checks ran: PenSSH was never asked or started.
        assert!(
            setup
                .system
                .calls()
                .iter()
                .all(|call| !matches!(call, Call::Ask(ControlRequest::Status))),
        );
    }
}
