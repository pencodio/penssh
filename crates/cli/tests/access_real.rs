//! Access control and host keys against a real server (docs/spec.md, Milestone 11, Tests,
//! "Real"): this test process plays PenSSH (its agent pipe for other programs, control pipe and
//! generated config, all with a test pipe suffix) and its user, who answers the prompts.
//! - `ssh -F <temp config> -o BatchMode=yes <alias> true`: with an empty temp `known_hosts`, the
//!   host key dialog's Cancel stops ssh and Trust lets it go on and writes the line; the access
//!   card's Deny makes it fail at once and Allow lets it log in.
//! - `penssh ssh <alias> true` returns 0, `penssh ssh <alias> false` returns 1, and with Deny it
//!   returns 9 without hanging.
//!
//! Run with `cargo test -p penssh-cli --test access_real -- --ignored`. It needs the OpenSSH
//! Client of Windows (8.5 or later), `~/.ssh/servers_rsa` (without a passphrase) and
//! `cayhost-buondua` in `~/.ssh/config`. The remote commands are `true` and `false`: nothing
//! changes on the server. Every file PenSSH writes goes to a temporary folder.

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use penssh_core::agent::KeyAgent;
use penssh_core::engine::Engine;
use penssh_core::other_programs::access::{AccessCommand, AccessTimes, AllowScope};
use penssh_core::other_programs::{OtherPrograms, OtherProgramsSetup, alias, system_ssh};
use penssh_core::profiles::ssh_config::SshConfig;
use penssh_core::profiles::{Login, Profile};
use penssh_core::settings::LockAfter;

/// The `penssh` command.
const PENSSH: &str = env!("CARGO_BIN_EXE_penssh-cli");

/// A temporary folder, deleted at the end.
struct Folder(PathBuf);

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// How the test answers a prompt.
#[derive(Debug, Clone, Copy)]
enum Answer {
    Allow(AllowScope),
    Deny,
    Trust,
    Cancel,
}

/// Runs a program to its end while answering PenSSH's prompts as the user would.
///
/// @param programs PenSSH's handle.
/// @param command the program.
/// @param card how to answer an access card, or None to leave it.
/// @param host_key how to answer a host key dialog, or None to leave it.
/// @return what it printed and returned, and how long it took, or the error that kept it from
/// running.
fn run_answering(
    programs: &mut OtherPrograms,
    mut command: Command,
    card: Option<Answer>,
    host_key: Option<Answer>,
) -> std::io::Result<(Output, Duration)> {
    let started = Instant::now();
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    loop {
        if child.try_wait()?.is_some() {
            break;
        }
        assert!(
            started.elapsed() < Duration::from_secs(120),
            "the program did not end"
        );
        let view = programs.access_view();
        if let (Some(first), Some(answer)) = (view.cards.first(), card) {
            let command = match answer {
                Answer::Allow(scope) => AccessCommand::Allow {
                    card: first.id,
                    scope,
                    passphrase: None,
                    password: None,
                    remember: false,
                },
                Answer::Deny | Answer::Cancel | Answer::Trust => {
                    AccessCommand::Deny { card: first.id }
                }
            };
            programs.send_access(command);
        }
        if let (Some(first), Some(answer)) = (view.host_keys.first(), host_key) {
            let command = match answer {
                Answer::Trust | Answer::Allow(_) => AccessCommand::TrustHostKey {
                    card: first.id,
                    save: true,
                },
                Answer::Cancel | Answer::Deny => AccessCommand::CancelHostKey { card: first.id },
            };
            programs.send_access(command);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let output = child.wait_with_output()?;
    Ok((output, started.elapsed()))
}

/// The text of some output.
fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
#[ignore = "needs the OpenSSH Client of Windows 8.5+, ~/.ssh/servers_rsa and cayhost-buondua in ~/.ssh/config"]
fn other_programs_are_asked_and_host_keys_shown_on_a_real_server() {
    let ssh = system_ssh::find().expect("the OpenSSH Client of Windows");
    let version = system_ssh::version_of(&ssh).expect("ssh -V prints a version");
    assert!(version.has_known_hosts_command(), "{version:?}");
    let home = penssh_core::paths::home_dir().unwrap();
    let ssh_dir = penssh_core::paths::ssh_dir().unwrap();
    let config = SshConfig::load(&ssh_dir.join("config"), &ssh_dir, Some(&home));
    let host = config
        .hosts
        .iter()
        .find(|host| host.name == "cayhost-buondua")
        .expect("cayhost-buondua in ~/.ssh/config");

    let test_id = penssh_core::profiles::new_id(&[]);
    let suffix = format!("t{}", &test_id[..8]);
    let folder = Folder(std::env::temp_dir().join(format!("penssh-test-access-{test_id}")));
    let temp_home = folder.0.join("home");
    std::fs::create_dir_all(temp_home.join(".ssh")).unwrap();
    std::fs::create_dir_all(folder.0.join("roaming").join("penssh")).unwrap();
    std::fs::create_dir_all(folder.0.join("local").join("penssh")).unwrap();
    let known_hosts = temp_home.join(".ssh").join("known_hosts");
    std::fs::write(&known_hosts, "").unwrap();

    let profile = Profile {
        id: test_id.clone(),
        name: format!("PenSSH access {test_id}"),
        host: host.host_name.clone().unwrap_or_else(|| host.name.clone()),
        port: host.port.unwrap_or(22),
        user: host.user.clone().expect("a User for cayhost-buondua"),
        login: Login::Key,
        key_file: home.join(".ssh").join("servers_rsa").display().to_string(),
        proxy_jump: String::new(),
        terminal: None,
        remote_folder: String::new(),
    };
    let host_alias = alias::aliases(std::slice::from_ref(&profile))[0].clone();

    // PenSSH: the agent with its two pipes, the control pipe and the generated config.
    let user = penssh_core::pipe_names::current_user();
    let agent_pipe = penssh_core::pipe_names::agent_pipe_for(&user, Some(&suffix));
    let engine = Engine::start().unwrap();
    let agent = KeyAgent::start_with_pipe(
        &engine,
        LockAfter::Hour1,
        &agent_pipe,
        Some(folder.0.join("public")),
        Arc::new(|| {}),
    );
    let config_file = folder.0.join("ssh_config");
    let setup = OtherProgramsSetup {
        control_pipe: penssh_core::pipe_names::control_pipe_for(&user, Some(&suffix)),
        agent_pipe,
        config_file: Some(config_file.clone()),
        public_dir: Some(folder.0.join("public")),
        home: Some(temp_home),
        system_ssh: Some(ssh.clone()),
        // The test process is the program that asks, so it is not PenSSH's own.
        own_pid: 0,
        known_hosts_command: Some(PathBuf::from(PENSSH)),
        copy_folder: None,
        toast_icon: None,
        access_times: AccessTimes {
            deny_hold: Duration::from_secs(2),
            ..AccessTimes::default()
        },
        secrets: Arc::new(penssh_core::secrets::MemorySecrets::default()),
    };
    let mut programs = OtherPrograms::start(&engine, agent.link(), setup, Arc::new(|| {}));
    programs.set_profiles(std::slice::from_ref(&profile));
    let deadline = Instant::now() + Duration::from_secs(20);
    while programs.config_writes_handled() < 1 {
        assert!(Instant::now() < deadline, "the config was not written");
        std::thread::sleep(Duration::from_millis(20));
    }
    let written = std::fs::read_to_string(&config_file).unwrap();
    assert!(written.contains("KnownHostsCommand "), "{written}");

    let plain_ssh = |command: &str| {
        let mut ssh_command = Command::new(&ssh);
        ssh_command
            .arg("-F")
            .arg(&config_file)
            .args(["-o", "BatchMode=yes", &host_alias, command])
            .env(penssh_core::pipe_names::TEST_PIPE_SUFFIX_VARIABLE, &suffix);
        ssh_command
    };

    // An unknown host key: Cancel stops ssh and saves nothing.
    let (output, _) =
        run_answering(&mut programs, plain_ssh("true"), None, Some(Answer::Cancel)).unwrap();
    assert_eq!(output.status.code(), Some(255), "{}", text(&output.stderr));
    assert_eq!(std::fs::read_to_string(&known_hosts).unwrap(), "");
    assert_eq!(programs.access_log()[0].result, "cancelled");

    // Trust saves the line and ssh goes on; the access card's Deny makes it fail at once.
    let (output, took) = run_answering(
        &mut programs,
        plain_ssh("true"),
        Some(Answer::Deny),
        Some(Answer::Trust),
    )
    .unwrap();
    assert_ne!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert!(took < Duration::from_secs(30), "{took:?}");
    let saved = std::fs::read_to_string(&known_hosts).unwrap();
    assert!(saved.contains(&profile.host), "{saved}");
    let log = programs.access_log();
    assert!(log.iter().any(|line| line.result == "trusted"), "{log:?}");
    assert!(log.iter().any(|line| line.result == "denied"), "{log:?}");

    // After the Deny's hold, Allow once lets it log in.
    std::thread::sleep(Duration::from_millis(2500));
    let (output, _) = run_answering(
        &mut programs,
        plain_ssh("true"),
        Some(Answer::Allow(AllowScope::Once)),
        None,
    )
    .unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert!(programs.access_view().cards.is_empty());

    // `penssh ssh`, with its own APPDATA and LOCALAPPDATA.
    let profiles_file = folder
        .0
        .join("roaming")
        .join("penssh")
        .join("profiles.toml");
    #[derive(serde::Serialize)]
    struct File<'a> {
        profile: &'a [Profile],
    }
    std::fs::write(
        &profiles_file,
        toml::to_string(&File {
            profile: std::slice::from_ref(&profile),
        })
        .unwrap(),
    )
    .unwrap();
    let penssh_ssh = |command: &str| {
        let mut penssh = Command::new(Path::new(PENSSH));
        penssh
            .args(["ssh", &host_alias, command])
            .env("APPDATA", folder.0.join("roaming"))
            .env("LOCALAPPDATA", folder.0.join("local"))
            .env(penssh_core::pipe_names::TEST_PIPE_SUFFIX_VARIABLE, &suffix);
        penssh
    };
    let (output, _) = run_answering(
        &mut programs,
        penssh_ssh("true"),
        Some(Answer::Allow(AllowScope::Hour)),
        Some(Answer::Trust),
    )
    .unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert!(
        text(&output.stderr).contains("penssh: Waiting for approval in PenSSH..."),
        "{}",
        text(&output.stderr)
    );
    let (output, _) = run_answering(&mut programs, penssh_ssh("false"), None, None).unwrap();
    assert_eq!(output.status.code(), Some(1), "{}", text(&output.stderr));
    // Lock all ends the grant; Deny then ends `penssh ssh` with 9.
    programs.send_access(AccessCommand::EndGrants);
    let (output, took) =
        run_answering(&mut programs, penssh_ssh("true"), Some(Answer::Deny), None).unwrap();
    assert_eq!(output.status.code(), Some(9), "{}", text(&output.stderr));
    assert!(took < Duration::from_secs(30), "{took:?}");
    let stderr = text(&output.stderr);
    assert!(
        stderr
            .lines()
            .last()
            .is_some_and(|line| line.starts_with("penssh: The user denied ")),
        "{stderr}"
    );
    drop(programs);
    drop(agent);
    drop(engine);
}
