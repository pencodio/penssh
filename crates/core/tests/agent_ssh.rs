//! A real login through the built-in agent (docs/spec.md, Milestone 5, Tests).
//!
//! The second test asks for a terminal's key (Milestone 10) and logs in with `-i <public key
//! file> -o IdentitiesOnly=yes`, as a terminal does.
//!
//! Run with `cargo test -p penssh-core --test agent_ssh -- --ignored`. It starts the agent on a
//! test pipe, unlocks `~/.ssh/servers_rsa` and runs `ssh ... true` against `cayhost-buondua` from
//! `~/.ssh/config`. `-F none` keeps ssh from falling back to the key file; nothing changes on the
//! server.

use std::sync::Arc;
use std::time::{Duration, Instant};

use penssh_core::agent::pipe::identity_agent_value;
use penssh_core::agent::{AgentCommand, KeyAgent, LockAfter, TerminalOutcome, TerminalRequest};
use penssh_core::engine::Engine;
use penssh_core::profiles::ssh_config::SshConfig;

#[test]
#[ignore = "needs ~/.ssh/servers_rsa and the cayhost-buondua server"]
fn ssh_logs_in_through_the_agent_pipe() {
    let home = penssh_core::paths::home_dir().unwrap();
    let ssh_dir = penssh_core::paths::ssh_dir().unwrap();
    let config = SshConfig::load(&ssh_dir.join("config"), &ssh_dir, Some(&home));
    let host = config
        .hosts
        .iter()
        .find(|host| host.name == "cayhost-buondua")
        .expect("cayhost-buondua in ~/.ssh/config");
    let address = host.host_name.clone().unwrap_or_else(|| host.name.clone());
    let user = host.user.clone().expect("a User for cayhost-buondua");

    let engine = Engine::start().unwrap();
    let pipe = format!(
        r"\\.\pipe\penssh-test-agent-{}",
        penssh_core::profiles::new_id(&[])
    );
    let mut agent =
        KeyAgent::start_with_pipe(&engine, LockAfter::default(), &pipe, None, Arc::new(|| {}));
    agent.send(AgentCommand::AddAndUnlock(ssh_dir.join("servers_rsa")));

    let deadline = Instant::now() + Duration::from_secs(20);
    // The pipe given to the agent is the one for other programs, which asks access control
    // (none here); PenSSH's own terminals use the terminals' pipe.
    let terminal_pipe = loop {
        let snapshot = agent.snapshot();
        if snapshot.unlocked_count() == 1
            && let Some(terminal_pipe) = snapshot.terminal_pipe()
        {
            break terminal_pipe.to_owned();
        }
        assert!(
            Instant::now() < deadline,
            "the key did not unlock: {snapshot:?}"
        );
        std::thread::sleep(Duration::from_millis(100));
    };

    let output = std::process::Command::new("ssh")
        .args([
            "-F",
            "none",
            "-o",
            "BatchMode=yes",
            "-o",
            &format!("IdentityAgent={}", identity_agent_value(&terminal_pipe)),
            &format!("{user}@{address}"),
            "true",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "ssh failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    // Locked keys are no longer offered: the same login fails.
    agent.send(AgentCommand::LockAll);
    std::thread::sleep(Duration::from_millis(300));
    let locked = std::process::Command::new("ssh")
        .args([
            "-F",
            "none",
            "-o",
            "BatchMode=yes",
            "-o",
            &format!("IdentityAgent={}", identity_agent_value(&terminal_pipe)),
            &format!("{user}@{address}"),
            "true",
        ])
        .output()
        .unwrap();
    assert!(!locked.status.success());
}

#[test]
#[ignore = "needs ~/.ssh/servers_rsa and the cayhost-buondua server"]
fn ssh_logs_in_with_the_public_key_file_of_a_terminal_request() {
    let home = penssh_core::paths::home_dir().unwrap();
    let ssh_dir = penssh_core::paths::ssh_dir().unwrap();
    let config = SshConfig::load(&ssh_dir.join("config"), &ssh_dir, Some(&home));
    let host = config
        .hosts
        .iter()
        .find(|host| host.name == "cayhost-buondua")
        .expect("cayhost-buondua in ~/.ssh/config");
    let address = host.host_name.clone().unwrap_or_else(|| host.name.clone());
    let user = host.user.clone().expect("a User for cayhost-buondua");

    let engine = Engine::start().unwrap();
    let test_id = penssh_core::profiles::new_id(&[]);
    let pipe = format!(r"\\.\pipe\penssh-test-agent-{test_id}");
    let public_dir = std::env::temp_dir().join(format!("penssh-test-public-{test_id}"));
    let mut agent = KeyAgent::start_with_pipe(
        &engine,
        LockAfter::default(),
        &pipe,
        Some(public_dir.clone()),
        Arc::new(|| {}),
    );
    agent.send(AgentCommand::UnlockForTerminal(TerminalRequest {
        id: 1,
        key_file: ssh_dir.join("servers_rsa"),
        profile: "cayhost-buondua".to_owned(),
    }));

    let deadline = Instant::now() + Duration::from_secs(20);
    let public_file = loop {
        if let Some((id, outcome)) = agent.take_terminal_outcomes().into_iter().next() {
            assert_eq!(id, 1);
            match outcome {
                TerminalOutcome::Ready {
                    identity_file: public_file,
                } => break public_file,
                other => panic!("the key was not made ready: {other:?}"),
            }
        }
        assert!(
            Instant::now() < deadline,
            "no outcome: {:?}",
            agent.snapshot()
        );
        std::thread::sleep(Duration::from_millis(100));
    };
    assert!(public_file.starts_with(&public_dir));
    let terminal_pipe = agent
        .snapshot()
        .terminal_pipe()
        .map(str::to_owned)
        .expect("the terminals' pipe runs");
    let line = std::fs::read_to_string(&public_file).unwrap();
    assert!(line.starts_with("ssh-rsa "), "{line}");
    assert!(line.trim_end().ends_with(" servers_rsa"), "{line}");

    let output = std::process::Command::new("ssh")
        .args([
            "-F",
            "none",
            "-o",
            "BatchMode=yes",
            "-o",
            &format!("IdentityAgent={}", identity_agent_value(&terminal_pipe)),
            "-i",
            &public_file.display().to_string(),
            "-o",
            "IdentitiesOnly=yes",
            &format!("{user}@{address}"),
            "true",
        ])
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&public_dir);
    assert!(
        output.status.success(),
        "ssh failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}
