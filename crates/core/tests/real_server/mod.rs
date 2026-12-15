//! Helpers shared by the real tests of jobs on the server (`archive_real.rs`, `paste_real.rs`):
//! a whole SFTP window's task on `cayhost-buondua`, its folder `~/tmp/penssh-test-<random>`
//! (made and removed with `ssh.exe`), and waiting for its snapshots.

use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use penssh_core::agent::{AgentCommand, KeyAgent, LockAfter};
use penssh_core::engine::Engine;
use penssh_core::places::{Places, PlacesData};
use penssh_core::sftp::{Folder, SftpCommand, SftpHandle, SftpSnapshot};
use penssh_core::ssh::plan::{self, LoginPlan, Plan};
use penssh_core::ssh::{Prompt, PromptAnswer, Settings};
use penssh_core::transfer::queue::{QueueRow, RowState};

/// The server the tests work on.
const HOST: &str = "cayhost-buondua";

/// A connected test window, its engine and agent, and its folder on the server. The handle is
/// dropped before the engine, as in the app.
pub struct Window {
    pub handle: SftpHandle,
    _agent: KeyAgent,
    _engine: Engine,
    /// `~/tmp/penssh-test-<random>` on the server.
    pub remote: Folder,
    /// A temporary local folder.
    pub local: PathBuf,
    pub known_hosts: PathBuf,
}

impl Drop for Window {
    fn drop(&mut self) {
        let name = self.remote.parts.last().cloned().unwrap_or_default();
        if name.starts_with("penssh-test-") {
            let _ = Command::new("ssh.exe")
                .args([
                    "-o",
                    "BatchMode=yes",
                    HOST,
                    &format!("rm -rf -- ~/tmp/{name}"),
                ])
                .output();
        }
        let _ = std::fs::remove_dir_all(&self.local);
        let _ = std::fs::remove_file(&self.known_hosts);
    }
}

/// Builds the plan for `cayhost-buondua`, logging in with the unlocked key only.
///
/// @return the plan.
fn test_plan() -> Plan {
    let ssh_dir = penssh_core::paths::ssh_dir().unwrap();
    let home = penssh_core::paths::home_dir().unwrap();
    let config = penssh_core::profiles::ssh_config::SshConfig::load(
        &ssh_dir.join("config"),
        &ssh_dir,
        Some(&home),
    );
    let user = plan::windows_user();
    let mut test_plan = plan::for_config_host(HOST, &config.hosts, &user).unwrap();
    for hop in &mut test_plan.hops {
        hop.login = LoginPlan::Config {
            identity_files: Vec::new(),
        };
        hop.password_target = None;
    }
    test_plan
}

/// Waits until the window's snapshot passes a check.
///
/// @param handle the window.
/// @param seconds how long to wait.
/// @param what what is waited for, for the failure message.
/// @param check the check.
/// @return the snapshot that passed.
pub fn wait_for(
    handle: &SftpHandle,
    seconds: u64,
    what: &str,
    check: impl Fn(&SftpSnapshot) -> bool,
) -> SftpSnapshot {
    let deadline = Instant::now() + Duration::from_secs(seconds);
    loop {
        let snapshot = handle.snapshot();
        if check(&snapshot) {
            return snapshot;
        }
        if Instant::now() > deadline {
            let log: Vec<&str> = snapshot.log.iter().map(|line| line.text.as_str()).collect();
            panic!(
                "timed out waiting for {what}; rows {:?}; log {log:#?}",
                snapshot.queue
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Opens a window on the test server and makes the remote test folder.
///
/// @param label the test file's name for its agent pipe and temporary folder ("archive").
/// @return the window.
pub fn open_window(label: &str) -> Window {
    let ssh_dir = penssh_core::paths::ssh_dir().unwrap();
    let engine = Engine::start().unwrap();
    let id = penssh_core::profiles::new_id(&[]);
    let pipe = format!(r"\\.\pipe\penssh-test-{label}-{id}");
    let mut agent =
        KeyAgent::start_with_pipe(&engine, LockAfter::default(), &pipe, None, Arc::new(|| {}));
    agent.send(AgentCommand::AddAndUnlock(ssh_dir.join("servers_rsa")));
    let deadline = Instant::now() + Duration::from_secs(20);
    while agent.snapshot().unlocked_count() != 1 {
        assert!(Instant::now() < deadline, "servers_rsa did not unlock");
        std::thread::sleep(Duration::from_millis(100));
    }
    let known_hosts = std::env::temp_dir().join(format!("penssh-test-known-hosts-{id}"));
    let local = std::env::temp_dir().join(format!("penssh-test-{label}-{id}"));
    std::fs::create_dir_all(&local).unwrap();
    let settings = Settings {
        known_hosts: known_hosts.clone(),
        credentials: false,
        home: penssh_core::paths::home_dir(),
        settings_file: None,
        tar_stream: true,
        journal: None,
        edit_temp: Some(local.join("opened")),
        open_copies: false,
        places: Places::in_memory(PlacesData::default()),
    };
    let mut handle = SftpHandle::start(
        &engine,
        test_plan(),
        agent.keys(),
        settings,
        Arc::new(|| {}),
    );
    let asked = wait_for(
        &handle,
        30,
        "the host key prompt or a listing",
        |snapshot| snapshot.prompt.is_some() || snapshot.remote.listing.is_some(),
    );
    if let Some(prompt) = asked.prompt {
        assert!(matches!(prompt.prompt, Prompt::HostKeyNew { .. }));
        handle.send(SftpCommand::Answer {
            serial: prompt.serial,
            answer: PromptAnswer::TrustHostKey { save: true },
        });
    }
    let listed = wait_for(&handle, 30, "the start folder", |snapshot| {
        snapshot.remote.listing.is_some()
    });
    let mut remote = listed.remote.home.unwrap();
    let name = format!("penssh-test-{id}");
    remote_shell(&format!("mkdir -p -- ~/tmp/{name}"));
    remote.parts.push("tmp".to_owned());
    remote.parts.push(name);
    Window {
        handle,
        _agent: agent,
        _engine: engine,
        remote,
        local,
        known_hosts,
    }
}

/// Runs a command on the test server with `ssh.exe` and gives its output, trimmed.
///
/// @param command the command.
/// @return its output.
pub fn remote_shell(command: &str) -> String {
    let output = Command::new("ssh.exe")
        .args(["-o", "BatchMode=yes", HOST, command])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "ssh {command} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

/// Waits until no job row runs or waits and gives the rows.
///
/// @param window the window.
/// @param seconds how long to wait.
/// @return the snapshot.
pub fn wait_finished(window: &Window, seconds: u64) -> SftpSnapshot {
    wait_for(&window.handle, seconds, "the job rows to end", |snapshot| {
        !snapshot.queue.is_empty()
            && snapshot
                .queue
                .iter()
                .all(|row| matches!(row.state, RowState::Done | RowState::Failed))
    })
}

/// Sends a command, waits until its row is Done and clears it.
///
/// @param window the window.
/// @param command a Compress, Extract or Paste command.
/// @param seconds how long to wait.
/// @return the row.
pub fn run_done(window: &mut Window, command: SftpCommand, seconds: u64) -> QueueRow {
    window.handle.send(command);
    let snapshot = wait_finished(window, seconds);
    let row = snapshot.queue.first().cloned().unwrap();
    let log: Vec<&str> = snapshot.log.iter().map(|line| line.text.as_str()).collect();
    assert_eq!(row.state, RowState::Done, "{row:?}; log {log:#?}");
    window.handle.send(SftpCommand::ClearFinished);
    wait_for(&window.handle, 10, "an empty queue", |snapshot| {
        snapshot.queue.is_empty()
    });
    row
}

/// The remote test folder as a quoted shell path.
///
/// @param window the window.
/// @return `'/home/…/tmp/penssh-test-…'`.
pub fn quoted(window: &Window) -> String {
    format!("'{}'", window.remote.text())
}

/// A folder below the remote test folder.
///
/// @param window the window.
/// @param name the folder's name.
/// @return the folder.
pub fn below(window: &Window, name: &str) -> Folder {
    let mut folder = window.remote.clone();
    folder.parts.push(name.to_owned());
    folder
}
