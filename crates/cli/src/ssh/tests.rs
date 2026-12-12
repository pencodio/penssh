//! Unit tests of this module.

use super::{NO_ASKPASS, NO_SSH, OLD_SSH_FOR_PASSWORDS};
use crate::running::{NOT_STARTED, STARTING};
use crate::test_support::{Call, TestSetup, profile};
use penssh_core::other_programs::control::ControlRequest;
use penssh_core::other_programs::system_ssh::SshVersion;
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
        args[..12],
        [
            "-o",
            "StrictHostKeyChecking=yes",
            "-o",
            "CheckHostIP=no",
            "-o",
            "PermitLocalCommand=no",
            "-o",
            "ProxyCommand=none",
            "-o",
            "PreferredAuthentications=publickey",
            "-o",
            "BatchMode=yes"
        ]
    );
    assert_eq!(args[12], "-o");
    assert_eq!(
        args[13],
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
fn a_password_profile_gets_the_askpass_helper_in_ssh_environment_only() {
    let setup = TestSetup::new("ssh-password");
    let key = setup.write_key("servers_ed25519");
    setup.write_profiles(&[
        profile("db", Login::Password, ""),
        profile("web-01", Login::Key, &key),
    ]);
    setup.system.set_running(true);
    let result = setup.run(&["ssh", "db", "uptime"]);
    assert_eq!(result.code, 0, "{}", result.err);
    let helper = setup
        .places_command_exe()
        .with_file_name("penssh-askpass.exe");
    assert_eq!(
        setup.system.ssh_env(),
        [
            ("SSH_ASKPASS".to_owned(), helper.display().to_string()),
            ("SSH_ASKPASS_REQUIRE".to_owned(), "force".to_owned()),
            ("PENSSH_PROFILE".to_owned(), "id-db".to_owned()),
        ]
    );
    let calls = setup.system.calls();
    let Some(Call::Ssh(_, args)) = calls.last() else {
        panic!("ssh did not run: {calls:?}");
    };
    // No BatchMode: ssh must run the helper. Nothing about the helper is on the command line.
    assert!(
        !args.iter().any(|arg| arg.contains("BatchMode")),
        "{args:?}"
    );
    assert!(!args.iter().any(|arg| arg.contains("askpass")), "{args:?}");
    // No LocalCommand of ~/.ssh/config may run the helper: PenSSH's value comes first.
    assert_eq!(args[4..6], ["-o", "PermitLocalCommand=no"]);
    // Nor a ProxyCommand of it: the profile has no ProxyJump.
    assert_eq!(args[6..8], ["-o", "ProxyCommand=none"]);

    // A key profile gets no variables.
    let result = setup.run(&["ssh", "web-01", "true"]);
    assert_eq!(result.code, 0, "{}", result.err);
    assert!(setup.system.ssh_env().is_empty());

    // An ssh older than 8.4 would ask on the console: exit 6, ssh does not run.
    setup
        .system
        .set_ssh_version(Some(SshVersion { major: 8, minor: 1 }));
    let before = setup.system.calls().len();
    let result = setup.run(&["ssh", "db"]);
    assert_eq!(result.code, 6);
    assert_eq!(result.err, format!("penssh: {OLD_SSH_FOR_PASSWORDS}\n"));
    assert!(result.err.is_ascii());
    assert!(
        !setup.system.calls()[before..]
            .iter()
            .any(|call| matches!(call, Call::Ssh(..)))
    );
    setup
        .system
        .set_ssh_version(Some(SshVersion { major: 9, minor: 5 }));
    let result = setup.run(&["ssh", "db"]);
    assert_eq!(result.code, 0, "{}", result.err);

    // Without the helper, a password profile cannot log in: exit 6, ssh does not run.
    std::fs::remove_file(&helper).unwrap();
    let before = setup.system.calls().len();
    let result = setup.run(&["ssh", "db"]);
    assert_eq!(result.code, 6);
    assert_eq!(result.err, format!("penssh: {NO_ASKPASS}\n"));
    assert!(
        !setup.system.calls()[before..]
            .iter()
            .any(|call| matches!(call, Call::Ssh(..)))
    );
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
    assert!(setup.system.calls().iter().all(|call| !matches!(
        call,
        Call::Ask(ControlRequest::Ping | ControlRequest::Status)
    )),);
}

#[test]
fn known_hosts_command_follows_the_fixed_options_with_an_ssh_that_knows_it() {
    let setup = TestSetup::new("ssh-khc");
    let key = setup.write_key("servers_ed25519");
    setup.write_profiles(&[profile("web-01", Login::Key, &key)]);
    setup.system.set_running(true);
    for (version, expected) in [
        (Some(SshVersion { major: 9, minor: 5 }), true),
        (Some(SshVersion { major: 8, minor: 1 }), false),
        (None, false),
    ] {
        setup.system.set_ssh_version(version);
        let result = setup.run(&["ssh", "web-01", "true"]);
        assert_eq!(result.code, 0, "{}", result.err);
        let calls = setup.system.calls();
        let Some(Call::Ssh(_, args)) = calls.last() else {
            panic!("ssh did not run: {calls:?}");
        };
        assert_eq!(
            args[..6],
            [
                "-o",
                "StrictHostKeyChecking=yes",
                "-o",
                "CheckHostIP=no",
                "-o",
                "PermitLocalCommand=no"
            ]
        );
        let option = crate::ssh_args::known_hosts_command_option(&setup.places_command_exe());
        assert_eq!(
            args.get(9) == Some(&option),
            expected,
            "{version:?}: {args:?}"
        );
        assert_eq!(args.contains(&option), expected, "{version:?}");
    }
    assert_eq!(
        setup.system.watched(),
        Some(crate::context::SshWatch {
            pipe: r"\\.\pipe\penssh-control-test".to_owned(),
            host: "web-01".to_owned(),
            command: Some("true".to_owned()),
        })
    );
}

#[test]
fn a_failure_caused_in_penssh_replaces_ssh_255_with_its_own_code() {
    use crate::test_support::FAKE_SSH_PID;
    use penssh_core::other_programs::access::SshOutcome;
    use penssh_core::other_programs::control::ControlAnswer;

    let setup = TestSetup::new("ssh-outcomes");
    let key = setup.write_key("servers_ed25519");
    setup.write_profiles(&[profile("web-01", Login::Key, &key)]);
    setup.system.set_running(true);
    // An ssh with KnownHostsCommand: PenSSH checks no host key before ssh starts.
    setup
        .system
        .set_ssh_version(Some(penssh_core::other_programs::system_ssh::SshVersion {
            major: 9,
            minor: 5,
        }));
    setup.system.set_ssh_exit(255);
    let cases = [
        (
            SshOutcome::NoAnswer {
                profile: "web-01".to_owned(),
            },
            11,
            "PenSSH is waiting for the user to approve access to web-01. Ask the user to confirm in PenSSH, then retry.",
        ),
        (
            SshOutcome::Locked {
                key: "servers_ed25519".to_owned(),
            },
            8,
            "PenSSH is waiting for the user to unlock key servers_ed25519. Ask the user to unlock it in PenSSH, then retry.",
        ),
        (
            SshOutcome::Denied {
                program: "claude.exe".to_owned(),
                profile: "web-01".to_owned(),
            },
            9,
            "The user denied claude.exe access to web-01 in PenSSH. Ask the user before trying again.",
        ),
        (
            SshOutcome::HostKeyNotTrusted {
                host: "web-01.example.com:22".to_owned(),
            },
            10,
            "The host key of web-01.example.com:22 was not trusted in PenSSH. Ask the user to check it in PenSSH, then retry.",
        ),
        (
            SshOutcome::NoPassword {
                profile: "web-01".to_owned(),
            },
            11,
            "PenSSH is waiting for the user to type the password of web-01. Ask the user to type it in PenSSH, then retry.",
        ),
    ];
    for (outcome, code, line) in cases {
        setup.system.push_answer(ControlAnswer::SshOutcome {
            outcome: Some(outcome),
        });
        let result = setup.run(&["ssh", "web-01", "true"]);
        assert_eq!(result.code, code);
        assert_eq!(result.err, format!("penssh: {line}\n"));
        assert!(result.err.is_ascii());
        assert_eq!(
            setup.system.calls().last(),
            Some(&Call::Ask(ControlRequest::SshOutcome {
                ssh_pid: FAKE_SSH_PID
            }))
        );
    }
    // Nothing went wrong in PenSSH: ssh's own 255 stands, and other codes are not asked about.
    setup
        .system
        .push_answer(ControlAnswer::SshOutcome { outcome: None });
    let result = setup.run(&["ssh", "web-01", "true"]);
    assert_eq!((result.code, result.err.as_str()), (255, ""));
    setup.system.set_ssh_exit(8);
    let result = setup.run(&["ssh", "web-01", "true"]);
    assert_eq!((result.code, result.err.as_str()), (8, ""));
    assert!(matches!(setup.system.calls().last(), Some(Call::Ssh(..))));
}

#[test]
fn the_watch_prints_the_waiting_line_only_when_a_prompt_opens() {
    use crate::context::SshWatch;
    use penssh_core::other_programs::control::{ControlAnswer, ControlError};
    use std::time::Duration;

    let watch = SshWatch {
        pipe: "pipe".to_owned(),
        host: "web-01".to_owned(),
        command: None,
    };
    for (answer, printed) in [
        (
            Ok(ControlAnswer::SshWaiting),
            "penssh: Waiting for approval in PenSSH...\n",
        ),
        (Ok(ControlAnswer::SshEnded), ""),
        (Err(ControlError::NotRunning), ""),
    ] {
        let asked = std::cell::RefCell::new(Vec::new());
        let ask = |pipe: &str, request: &ControlRequest, _time: Duration| {
            asked.borrow_mut().push((pipe.to_owned(), request.clone()));
            answer.clone()
        };
        let mut err: Vec<u8> = Vec::new();
        super::watch(&ask, &watch, 77, &mut err);
        assert_eq!(String::from_utf8(err).unwrap(), printed);
        assert_eq!(
            asked.into_inner(),
            [(
                "pipe".to_owned(),
                ControlRequest::SshStarted {
                    ssh_pid: 77,
                    host: "web-01".to_owned(),
                    command: None
                }
            )]
        );
    }
}

#[test]
fn the_trusted_file_is_never_in_a_folder_with_a_percent_or_a_quote() {
    let folder = std::path::Path::new(r"C:\Users\dev\AppData\Local\Temp");
    let path = super::trusted_file_path(folder).unwrap();
    assert_eq!(path.parent(), Some(folder));
    assert!(
        path.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("penssh-known-hosts-")
    );
    assert_ne!(super::trusted_file_path(folder), Some(path));
    assert_eq!(
        super::trusted_file_path(std::path::Path::new(r"C:\Users\100%dev\Temp")),
        None
    );
    assert_eq!(
        super::trusted_file_path(std::path::Path::new("C:\\Users\\a\"b\\Temp")),
        None
    );
    // The option carries the path as it is: no `%%`.
    assert_eq!(
        crate::ssh_args::trusted_known_hosts_option(std::path::Path::new(
            r"C:\Temp\penssh-known-hosts-1"
        )),
        "UserKnownHostsFile=\"~/.ssh/known_hosts\" \"~/.ssh/known_hosts2\" \"C:/Temp/penssh-known-hosts-1\""
    );
}

#[test]
fn an_old_ssh_has_penssh_check_the_host_key_before_it_starts() {
    use penssh_core::other_programs::control::{ControlAnswer, HostKeyResult};

    let setup = TestSetup::new("ssh-old");
    let key = setup.write_key("servers_ed25519");
    setup.write_profiles(&[profile("web-01", Login::Key, &key)]);
    setup.system.set_running(true);
    setup
        .system
        .set_ssh_version(Some(SshVersion { major: 8, minor: 1 }));
    let check = Call::Ask(ControlRequest::CheckHostKey {
        host: "web-01".to_owned(),
    });

    // Trusted: ssh gets the line in a file of its own, deleted afterwards.
    let line = "web-01.example.com ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJdD7y3aLq454yWBdwLWbieU1ebz9/cu7/QEXn9OIeZJ";
    setup.system.push_answer(ControlAnswer::HostKey {
        result: HostKeyResult::Trusted,
        line: Some(line.to_owned()),
    });
    let result = setup.run(&["ssh", "web-01", "true"]);
    assert_eq!(result.code, 0, "{}", result.err);
    let calls = setup.system.calls();
    assert!(calls.contains(&check), "{calls:?}");
    let Some(Call::Ssh(_, args)) = calls.last() else {
        panic!("ssh did not run: {calls:?}");
    };
    // CheckHostIP=no: ssh adds no address line to known_hosts for a key trusted unsaved.
    assert_eq!(
        args[..4],
        ["-o", "StrictHostKeyChecking=yes", "-o", "CheckHostIP=no"]
    );
    assert_eq!(args[4], "-o");
    assert!(
        args[5].starts_with("UserKnownHostsFile=\"~/.ssh/known_hosts\" \"~/.ssh/known_hosts2\" \""),
        "{args:?}"
    );
    assert!(!args.iter().any(|arg| arg.starts_with("KnownHostsCommand")));
    assert_eq!(setup.system.trusted_file(), Some(format!("{line}\n")));
    let file = args[5].trim_end_matches('"').rsplit('"').next().unwrap();
    assert!(!std::path::Path::new(file).exists(), "{file}");

    // Not trusted: exit 10, ssh does not run.
    setup.system.push_answer(ControlAnswer::HostKey {
        result: HostKeyResult::NotTrusted,
        line: None,
    });
    let before = setup.system.calls().len();
    let result = setup.run(&["ssh", "web-01", "true"]);
    assert_eq!(result.code, 10);
    assert_eq!(
        result.err,
        "penssh: The host key of web-01.example.com:22 was not trusted in PenSSH. Ask the user to check it in PenSSH, then retry.\n"
    );
    assert!(
        !setup.system.calls()[before..]
            .iter()
            .any(|call| matches!(call, Call::Ssh(..)))
    );

    // Too many requests waiting in PenSSH: exit 11, ssh does not run.
    setup.system.push_answer(ControlAnswer::HostKey {
        result: HostKeyResult::Busy,
        line: None,
    });
    let before = setup.system.calls().len();
    let result = setup.run(&["ssh", "web-01", "true"]);
    assert_eq!(result.code, 11);
    assert_eq!(result.err, format!("penssh: {}\n", crate::request::BUSY));
    assert!(
        !setup.system.calls()[before..]
            .iter()
            .any(|call| matches!(call, Call::Ssh(..)))
    );

    // Known, or not checked: ssh runs with PenSSH's options only.
    for result in [HostKeyResult::Known, HostKeyResult::NotChecked] {
        setup
            .system
            .push_answer(ControlAnswer::HostKey { result, line: None });
        let run = setup.run(&["ssh", "web-01", "true"]);
        assert_eq!(run.code, 0, "{}", run.err);
        let calls = setup.system.calls();
        let Some(Call::Ssh(_, args)) = calls.last() else {
            panic!("ssh did not run: {calls:?}");
        };
        assert!(
            !args.iter().any(|arg| arg.starts_with("UserKnownHostsFile")),
            "{args:?}"
        );
    }

    // An ssh with KnownHostsCommand asks nothing first.
    setup
        .system
        .set_ssh_version(Some(SshVersion { major: 9, minor: 5 }));
    let before = setup.system.calls().len();
    let result = setup.run(&["ssh", "web-01", "true"]);
    assert_eq!(result.code, 0);
    assert!(!setup.system.calls()[before..].contains(&check));
}

#[test]
fn the_ssh_version_comes_from_a_running_penssh_and_ssh_v_runs_only_without_one() {
    let setup = TestSetup::new("ssh-version-from-penssh");
    let key = setup.write_key("servers_ed25519");
    setup.write_profiles(&[
        profile("web-01", Login::Key, &key),
        profile("vault", Login::Password, ""),
    ]);
    setup.system.set_running(true);
    // `ssh -V` would say 9.5; the running PenSSH knows the ssh is 8.1, too old for passwords.
    setup
        .system
        .set_ssh_version(Some(SshVersion { major: 9, minor: 5 }));
    setup
        .system
        .set_app_ssh_version(Some(SshVersion { major: 8, minor: 1 }));
    let result = setup.run(&["ssh", "vault"]);
    assert_eq!(result.code, 6, "{}", result.err);
    assert_eq!(result.err, format!("penssh: {OLD_SSH_FOR_PASSWORDS}\n"));
    assert_eq!(
        setup.system.ssh_version_runs(),
        0,
        "PenSSH told the version"
    );

    // PenSSH runs and knows 9.5: no `ssh -V`, and it was asked only once.
    setup
        .system
        .set_app_ssh_version(Some(SshVersion { major: 9, minor: 5 }));
    let before = setup.system.calls().len();
    let result = setup.run(&["ssh", "web-01", "true"]);
    assert_eq!(result.code, 0, "{}", result.err);
    assert_eq!(setup.system.ssh_version_runs(), 0);
    let pings = setup.system.calls()[before..]
        .iter()
        .filter(|call| matches!(call, Call::Ask(ControlRequest::Ping)))
        .count();
    assert_eq!(pings, 1);

    // A PenSSH that has not checked yet: `ssh -V` runs once.
    setup.system.set_app_ssh_version(None);
    let result = setup.run(&["ssh", "web-01", "true"]);
    assert_eq!(result.code, 0, "{}", result.err);
    assert_eq!(setup.system.ssh_version_runs(), 1);
}
