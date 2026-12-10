//! A real login through the built-in agent (docs/spec.md, Milestone 5, Tests).
//!
//! Run with `cargo test -p penssh-core --test agent_ssh -- --ignored`. It starts the agent on a
//! test pipe, unlocks `~/.ssh/servers_rsa` and runs `ssh ... true` against `cayhost-buondua` from
//! `~/.ssh/config`. `-F none` keeps ssh from falling back to the key file; nothing changes on the
//! server.

use std::sync::Arc;
use std::time::{Duration, Instant};

use penssh_core::agent::pipe::identity_agent_value;
use penssh_core::agent::{AgentCommand, KeyAgent, LockAfter};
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
        KeyAgent::start_with_pipe(&engine, LockAfter::default(), &pipe, Arc::new(|| {}));
    agent.send(AgentCommand::AddAndUnlock(ssh_dir.join("servers_rsa")));

    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let snapshot = agent.snapshot();
        if snapshot.unlocked_count() == 1 && snapshot.serving_pipe().is_some() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the key did not unlock: {snapshot:?}"
        );
        std::thread::sleep(Duration::from_millis(100));
    }

    let output = std::process::Command::new("ssh")
        .args([
            "-F",
            "none",
            "-o",
            "BatchMode=yes",
            "-o",
            &format!("IdentityAgent={}", identity_agent_value(&pipe)),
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
            &format!("IdentityAgent={}", identity_agent_value(&pipe)),
            &format!("{user}@{address}"),
            "true",
        ])
        .output()
        .unwrap();
    assert!(!locked.status.success());
}
