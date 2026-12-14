//! `SftpCommand::AddLog` in the real SFTP task (docs/spec.md, Milestone 14, "Core API"). The
//! window connects to a port nothing listens on, so no server is needed: the task still runs,
//! takes the command and publishes the Log line.

use std::sync::Arc;
use std::time::{Duration, Instant};

use penssh_core::agent::{KeyAgent, LockAfter};
use penssh_core::engine::Engine;
use penssh_core::places::Places;
use penssh_core::sftp::{SftpCommand, SftpHandle};
use penssh_core::ssh::plan::{Hop, HostRef, LoginPlan, Plan};
use penssh_core::ssh::{LogLevel, Settings};

/// A plan for a server that refuses at once: nothing listens on port 1 of this PC.
///
/// @return the plan.
fn refused_plan() -> Plan {
    Plan {
        title: "nowhere".to_owned(),
        target: HostRef::ConfigHost("nowhere".to_owned()),
        hops: vec![Hop {
            label: "test@127.0.0.1:1".to_owned(),
            host: "127.0.0.1".to_owned(),
            port: 1,
            user: "test".to_owned(),
            login: LoginPlan::Config {
                identity_files: Vec::new(),
            },
            password_target: None,
            keepalive_interval: Duration::from_secs(15),
            keepalive_max: 3,
            connect_timeout: Duration::from_secs(2),
        }],
        remote_folder: String::new(),
    }
}

#[test]
fn the_task_adds_the_line_of_an_add_log_command_to_the_log() {
    let engine = Engine::start().unwrap();
    let pipe = format!(
        r"\\.\pipe\penssh-test-log-{}",
        penssh_core::profiles::new_id(&[])
    );
    let agent =
        KeyAgent::start_with_pipe(&engine, LockAfter::default(), &pipe, None, Arc::new(|| {}));
    let settings = Settings {
        known_hosts: std::env::temp_dir().join(format!(
            "penssh-test-known-hosts-{}",
            penssh_core::profiles::new_id(&[])
        )),
        credentials: false,
        home: None,
        settings_file: None,
        tar_stream: false,
        edit_temp: None,
        journal: None,
        open_copies: false,
        places: Places::open(None),
    };
    let mut handle = SftpHandle::start(
        &engine,
        refused_plan(),
        agent.keys(),
        settings,
        Arc::new(|| {}),
    );
    let text = "Opened an SSH terminal in /var/www/shop";
    handle.send(SftpCommand::AddLog {
        level: LogLevel::Info,
        text: text.to_owned(),
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let snapshot = handle.snapshot();
        if let Some(line) = snapshot.log.iter().find(|line| line.text == text) {
            assert_eq!(line.level, LogLevel::Info);
            break;
        }
        assert!(Instant::now() < deadline, "the Log line did not appear");
        std::thread::sleep(Duration::from_millis(20));
    }
}
