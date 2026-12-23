//! Real transfers (docs/spec.md, Milestones 7 and 9, Tests) through a whole SFTP window's task,
//! the way the app drives it: commands in, snapshots out.
//!
//! Run with `cargo test -p penssh-core --features test-hooks --test transfer_real -- --ignored
//! --test-threads=1 --nocapture`. The tests unlock `~/.ssh/servers_rsa` in the built-in agent and
//! connect to `cayhost-buondua` from `~/.ssh/config`. They work only in
//! `~/tmp/penssh-test-<random>` on
//! the server and in a temporary local folder, which they create and remove, and they use a
//! temporary `known_hosts` file and no Credential Manager.

#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "the helpers of a test stop it on the first failure"
)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, UNIX_EPOCH};

use penssh_core::agent::{AgentCommand, KeyAgent, LockAfter};
use penssh_core::engine::{Engine, QUIT_WAIT};
use penssh_core::entry::Entry;
use penssh_core::places::{Places, PlacesData};
use penssh_core::sftp::permissions::boxes_of_mode;
use penssh_core::sftp::remote;
use penssh_core::sftp::{
    Folder, ListKind, ModeChange, Scope, SftpCommand, SftpHandle, SftpSnapshot, Side,
};
use penssh_core::ssh::connect::{self, Attempt, Live};
use penssh_core::ssh::plan::{self, LoginPlan, Plan};
use penssh_core::ssh::{Answers, LogLevel, Prompt, PromptAnswer, Settings, SharedAnswers, Talk};
use penssh_core::transfer::conflict::ClashAnswer;
use penssh_core::transfer::pipelined;
use penssh_core::transfer::queue::RowState;
use penssh_core::transfer::tar_stream::{self, SentFile, StreamFile, TarReport};
use penssh_core::transfer::walk::{self, WalkKind};

/// The server the tests work on.
const HOST: &str = "cayhost-buondua";
/// The size of the speed test file.
const BIG: usize = 64 * 1024 * 1024;
/// A modified time the test files get: 2021-03-04 05:06:07 UTC.
const OLD_TIME: u64 = 1_614_834_367;
/// The same time as a listing gives it.
const OLD_SIGNED: i64 = 1_614_834_367;

/// A connected test window, its engine and agent, and its folders. The handle is dropped
/// before the engine, as in the app: the engine waits for the window's clean-up.
struct Window {
    handle: SftpHandle,
    agent: KeyAgent,
    _engine: Engine,
    /// `~/tmp/penssh-test-<random>` on the server.
    remote: Folder,
    /// A temporary local folder.
    local: PathBuf,
    known_hosts: PathBuf,
}

impl Drop for Window {
    fn drop(&mut self) {
        let parent = Folder::from_remote_path(&parent_of(&self.remote.text()));
        let name = self.remote.parts.last().cloned().unwrap_or_default();
        if !name.is_empty() {
            self.handle.send(SftpCommand::Delete {
                side: Side::Remote,
                folder: parent.clone(),
                names: vec![name.clone()],
            });
            // The delete lists the parent again when it ends.
            let deadline = Instant::now() + Duration::from_secs(60);
            while Instant::now() < deadline {
                let snapshot = self.handle.snapshot();
                let gone = snapshot.remote.listing.as_ref().is_some_and(|listing| {
                    listing.folder == parent
                        && !snapshot.remote.busy
                        && listing.entries.iter().all(|entry| entry.name != name)
                });
                if gone {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        let _ = std::fs::remove_dir_all(&self.local);
        let _ = std::fs::remove_file(&self.known_hosts);
    }
}

/// The folder part of a remote path.
///
/// @param path the path.
/// @return its folder.
fn parent_of(path: &str) -> String {
    match path.rfind('/') {
        Some(0) | None => "/".to_owned(),
        Some(slash) => path[..slash].to_owned(),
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
fn wait_for(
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
                "timed out waiting for {what}; {}; rows {:?}; log {log:#?}",
                failures(&snapshot),
                snapshot.queue
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Says why rows failed, for a panic message: each failed row with its status and note, then
/// the window's warnings and errors.
///
/// @param snapshot the window's snapshot.
/// @return the text.
fn failures(snapshot: &SftpSnapshot) -> String {
    let rows: Vec<String> = snapshot
        .queue
        .iter()
        .filter(|row| row.state == RowState::Failed)
        .map(|row| format!("{}: {} ({})", row.name, row.status, row.note))
        .collect();
    let problems: Vec<&str> = snapshot
        .log
        .iter()
        .filter(|line| line.level != LogLevel::Info)
        .map(|line| line.text.as_str())
        .collect();
    format!("failed rows {rows:#?}; warnings and errors {problems:#?}")
}

/// Waits until every queue row of a window is Done; panics with the reasons as soon as a row
/// fails.
///
/// @param handle the window.
/// @param seconds how long to wait.
/// @return the snapshot.
fn wait_all_done(handle: &SftpHandle, seconds: u64) -> SftpSnapshot {
    wait_for(handle, seconds, "all rows done", |snapshot| {
        assert!(
            snapshot
                .queue
                .iter()
                .all(|row| row.state != RowState::Failed),
            "a row failed: {}; rows {:?}",
            failures(snapshot),
            snapshot.queue
        );
        !snapshot.queue.is_empty() && snapshot.queue.iter().all(|row| row.state == RowState::Done)
    })
}

/// The settings of a test window.
///
/// @param known_hosts the temporary `known_hosts` file.
/// @param settings_file a `settings.toml` for the window, or None for the defaults.
/// @param tar_stream use the tar stream when the server has tar.
/// @param edit_temp the folder of opened files' copies; the queue journals go next to it, in
///   `queue`.
/// @return the settings; opened copies are never started in an app.
fn test_settings(
    known_hosts: &Path,
    settings_file: Option<PathBuf>,
    tar_stream: bool,
    edit_temp: PathBuf,
) -> Settings {
    Settings {
        known_hosts: known_hosts.to_path_buf(),
        credentials: false,
        home: penssh_core::paths::home_dir(),
        settings_file,
        tar_stream,
        journal: edit_temp.parent().map(|local| local.join("queue")),
        edit_temp: Some(edit_temp),
        open_copies: false,
        places: Places::in_memory(PlacesData::default()),
    }
}

/// Starts a window's task on an engine and waits until it is connected (trusting a new host
/// key).
///
/// @param engine the engine.
/// @param agent the agent with the unlocked key.
/// @param settings the settings.
/// @return the handle and the folder of its first listing.
fn start_handle(engine: &Engine, agent: &KeyAgent, settings: Settings) -> (SftpHandle, Folder) {
    let mut handle =
        SftpHandle::start(engine, test_plan(), agent.keys(), settings, Arc::new(|| {}));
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
    let folder = listed.remote.listing.unwrap().folder;
    (handle, folder)
}

/// Opens a window on the test server, makes the remote test folder and a local temp folder.
///
/// @param settings_file a `settings.toml` for the window, or None for the defaults.
/// @param tar_stream use the tar stream when the server has tar.
/// @return the window.
fn open_window(settings_file: Option<PathBuf>, tar_stream: bool) -> Window {
    let ssh_dir = penssh_core::paths::ssh_dir().unwrap();
    let engine = Engine::start().unwrap();
    let id = penssh_core::profiles::new_id(&[]);
    let pipe = format!(r"\\.\pipe\penssh-test-transfer-{id}");
    let mut agent =
        KeyAgent::start_with_pipe(&engine, LockAfter::default(), &pipe, None, Arc::new(|| {}));
    agent.send(AgentCommand::AddAndUnlock(ssh_dir.join("servers_rsa")));
    let deadline = Instant::now() + Duration::from_secs(20);
    while agent.snapshot().unlocked_count() != 1 {
        assert!(Instant::now() < deadline, "servers_rsa did not unlock");
        std::thread::sleep(Duration::from_millis(100));
    }
    let known_hosts = std::env::temp_dir().join(format!("penssh-test-known-hosts-{id}"));
    let local = std::env::temp_dir().join(format!("penssh-test-transfer-{id}"));
    let settings = test_settings(
        &known_hosts,
        settings_file,
        tar_stream,
        local.join("opened"),
    );
    let (mut handle, home) = start_handle(&engine, &agent, settings);
    let mut tmp = home;
    tmp.parts.push("tmp".to_owned());
    let name = format!("penssh-test-{id}");
    handle.send(SftpCommand::NewFolder {
        side: Side::Remote,
        folder: tmp.clone(),
        name: name.clone(),
    });
    let mut remote = tmp;
    remote.parts.push(name);
    std::fs::create_dir_all(&local).unwrap();
    let mut window = Window {
        handle,
        agent,
        _engine: engine,
        remote,
        local,
        known_hosts,
    };
    let remote = window.remote.clone();
    list_remote(&mut window, &remote);
    window
}

/// Lists a remote folder through the window and waits for the listing.
///
/// @param window the window.
/// @param folder the folder.
/// @return its entries.
fn list_remote(window: &mut Window, folder: &Folder) -> Vec<Entry> {
    let before = window
        .handle
        .snapshot()
        .remote
        .listing
        .map_or(0, |listing| listing.serial);
    window.handle.send(SftpCommand::List {
        side: Side::Remote,
        folder: folder.clone(),
        kind: ListKind::Refresh,
    });
    let snapshot = wait_for(&window.handle, 30, "a remote listing", |snapshot| {
        snapshot.remote.listing.as_ref().is_some_and(|listing| {
            listing.serial > before && listing.folder == *folder && !snapshot.remote.loading
        })
    });
    snapshot.remote.listing.unwrap().entries.as_ref().clone()
}

/// Writes a local file of a size with pseudo-random bytes and an old modified time.
///
/// @param path the file.
/// @param size its size.
/// @param modified its modified time (seconds since 1970).
fn write_file(path: &Path, size: usize, modified: u64) {
    let mut state: u64 = 0x2545_f491_4f6c_dd1d ^ size as u64;
    let bytes: Vec<u8> = (0..size)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state.to_le_bytes()[0]
        })
        .collect();
    std::fs::write(path, bytes).unwrap();
    set_time(path, modified);
}

/// Sets a local file's modified time.
///
/// @param path the file.
/// @param modified seconds since 1970.
fn set_time(path: &Path, modified: u64) {
    let file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
    file.set_modified(UNIX_EPOCH + Duration::from_secs(modified))
        .unwrap();
}

/// A local file's size and modified time in whole seconds.
///
/// @param path the file.
/// @return (size, seconds since 1970).
fn local_facts(path: &Path) -> (u64, u64) {
    let metadata = std::fs::metadata(path).unwrap();
    let modified = metadata
        .modified()
        .unwrap()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    (metadata.len(), modified)
}

/// Finds an entry of a listing.
///
/// @param entries the listing.
/// @param name the name.
/// @return the entry.
fn entry<'a>(entries: &'a [Entry], name: &str) -> &'a Entry {
    entries
        .iter()
        .find(|entry| entry.name == name)
        .unwrap_or_else(|| panic!("{name} is not in {entries:?}"))
}

/// Sends a command to the window.
///
/// @param window the window.
/// @param command the command.
fn send(window: &mut Window, command: SftpCommand) {
    window.handle.send(command);
}

/// Clears the finished rows and waits until the queue is empty, so a later wait does not see
/// the old rows.
///
/// @param window the window.
fn clear_finished(window: &mut Window) {
    window.handle.send(SftpCommand::ClearFinished);
    wait_for(&window.handle, 10, "an empty queue", |snapshot| {
        snapshot.queue.is_empty()
    });
}

/// Waits until every queue row is Done (fails on a Failed row).
///
/// @param window the window.
/// @param seconds how long to wait.
/// @return the snapshot.
fn wait_done(window: &Window, seconds: u64) -> SftpSnapshot {
    wait_all_done(&window.handle, seconds)
}

/// The local test tree: `one.bin` and a folder with a non-ASCII name, a subfolder and an empty
/// folder, all with old times.
///
/// @param root where to make it.
/// @return (the file, the folder).
fn make_tree(root: &Path) -> (PathBuf, PathBuf) {
    let file = root.join("one.bin");
    write_file(&file, 300_000, OLD_TIME);
    let folder = root.join("Ảnh chụp");
    std::fs::create_dir_all(folder.join("sub")).unwrap();
    std::fs::create_dir_all(folder.join("empty")).unwrap();
    write_file(&folder.join("a.txt"), 1_000, OLD_TIME + 1);
    write_file(&folder.join("sub").join("b.txt"), 70_000, OLD_TIME + 2);
    (file, folder)
}

#[test]
#[ignore = "needs ~/.ssh/servers_rsa and the cayhost-buondua server"]
fn uploads_and_downloads_keep_sizes_and_times() {
    let mut window = open_window(None, true);
    let up = window.local.join("up");
    std::fs::create_dir_all(&up).unwrap();
    let (file, folder) = make_tree(&up);
    let remote = window.remote.clone();
    send(
        &mut window,
        SftpCommand::Upload {
            paths: vec![file, folder],
            to: remote.clone(),
            remove_sources: false,
        },
    );
    let done = wait_done(&window, 120);
    let names: Vec<&str> = done.queue.iter().map(|row| row.name.as_str()).collect();
    assert_eq!(names, ["one.bin", "Ảnh chụp/ (2 files)"]);

    let top = list_remote(&mut window, &remote);
    assert_eq!(entry(&top, "one.bin").size, 300_000);
    assert_eq!(entry(&top, "one.bin").modified, Some(OLD_SIGNED));
    assert!(
        top.iter()
            .all(|entry| !entry.name.ends_with(".penssh-part"))
    );
    let mut tree = remote.clone();
    tree.parts.push("Ảnh chụp".to_owned());
    let inside = list_remote(&mut window, &tree);
    assert_eq!(entry(&inside, "a.txt").size, 1_000);
    assert_eq!(entry(&inside, "a.txt").modified, Some(OLD_SIGNED + 1));
    assert!(entry(&inside, "empty").opens_as_folder());
    let mut sub = tree.clone();
    sub.parts.push("sub".to_owned());
    let deeper = list_remote(&mut window, &sub);
    assert_eq!(entry(&deeper, "b.txt").size, 70_000);
    assert_eq!(entry(&deeper, "b.txt").modified, Some(OLD_SIGNED + 2));
    // Folders get their time after their content.
    let top = list_remote(&mut window, &remote);
    assert_eq!(
        entry(&top, "Ảnh chụp").modified,
        local_facts(&up.join("Ảnh chụp")).1.try_into().ok()
    );

    clear_finished(&mut window);
    let down = window.local.join("down");
    std::fs::create_dir_all(&down).unwrap();
    let to = Folder::from_local_path(&down).unwrap();
    send(
        &mut window,
        SftpCommand::Download {
            from: remote.clone(),
            names: vec!["one.bin".to_owned(), "Ảnh chụp".to_owned()],
            to,
            remove_sources: false,
        },
    );
    wait_done(&window, 120);
    assert_eq!(local_facts(&down.join("one.bin")), (300_000, OLD_TIME));
    assert_eq!(
        local_facts(&down.join("Ảnh chụp").join("a.txt")),
        (1_000, OLD_TIME + 1)
    );
    assert_eq!(
        local_facts(&down.join("Ảnh chụp").join("sub").join("b.txt")),
        (70_000, OLD_TIME + 2)
    );
    assert!(down.join("Ảnh chụp").join("empty").is_dir());
    assert_eq!(
        std::fs::read(down.join("one.bin")).unwrap(),
        std::fs::read(up.join("one.bin")).unwrap()
    );
    let leftovers: Vec<_> = std::fs::read_dir(&down)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|item| item.file_name().to_string_lossy().ends_with(".penssh-part"))
        .collect();
    assert!(leftovers.is_empty());
    // The downloaded file is not hidden.
    assert!(
        !std::fs::read_dir(&down)
            .unwrap()
            .filter_map(Result::ok)
            .any(|item| {
                use std::os::windows::fs::MetadataExt;
                item.metadata().unwrap().file_attributes() & 2 != 0
            })
    );
}

/// Uploads `one.bin` again and answers the file-exists question.
///
/// @param window the window.
/// @param file the local file.
/// @param answer the answer.
fn upload_and_answer(window: &mut Window, file: &Path, answer: ClashAnswer) {
    clear_finished(window);
    let remote = window.remote.clone();
    send(
        window,
        SftpCommand::Upload {
            paths: vec![file.to_path_buf()],
            to: remote,
            remove_sources: false,
        },
    );
    let asked = wait_for(&window.handle, 60, "the file-exists question", |snapshot| {
        snapshot.file_exists.is_some()
    });
    let question = asked.file_exists.unwrap();
    assert_eq!(question.name, "one.bin");
    assert_eq!(question.folder, window.remote.text());
    assert_eq!(question.others, 0);
    assert_eq!(asked.queue[0].state, RowState::Asking);
    send(
        window,
        SftpCommand::AnswerFileExists {
            serial: question.serial,
            answer,
            same_for_others: false,
        },
    );
    wait_done(window, 60);
}

#[test]
#[ignore = "needs ~/.ssh/servers_rsa and the cayhost-buondua server"]
fn a_clash_is_answered_with_each_choice() {
    let mut window = open_window(None, true);
    let file = window.local.join("one.bin");
    write_file(&file, 10_000, OLD_TIME);
    let remote = window.remote.clone();
    send(
        &mut window,
        SftpCommand::Upload {
            paths: vec![file.clone()],
            to: remote.clone(),
            remove_sources: false,
        },
    );
    wait_done(&window, 60);

    // Skip leaves the server's file.
    write_file(&file, 20_000, OLD_TIME - 100);
    upload_and_answer(&mut window, &file, ClashAnswer::Skip);
    assert_eq!(
        entry(&list_remote(&mut window, &remote), "one.bin").size,
        10_000
    );

    // Overwrite if newer with an older file skips it, with a Log line.
    upload_and_answer(&mut window, &file, ClashAnswer::OverwriteIfNewer);
    assert_eq!(
        entry(&list_remote(&mut window, &remote), "one.bin").size,
        10_000
    );
    let log = window.handle.snapshot().log;
    assert!(
        log.iter()
            .any(|line| line.text == "Skipped one.bin: not newer than the copy on the server")
    );

    // Overwrite replaces it and keeps the permission bits.
    let remote_file = format!("{}/one.bin", remote.text());
    remote_shell(&format!("chmod 600 '{remote_file}'"));
    upload_and_answer(&mut window, &file, ClashAnswer::Overwrite);
    let listed = list_remote(&mut window, &remote);
    assert_eq!(entry(&listed, "one.bin").size, 20_000);
    assert_eq!(entry(&listed, "one.bin").modified, Some(OLD_SIGNED - 100));
    assert_eq!(remote_shell(&format!("stat -c %a '{remote_file}'")), "600");

    // Overwrite if newer with a newer file replaces it.
    write_file(&file, 30_000, OLD_TIME + 500);
    upload_and_answer(&mut window, &file, ClashAnswer::OverwriteIfNewer);
    assert_eq!(
        entry(&list_remote(&mut window, &remote), "one.bin").size,
        30_000
    );

    // Keep both uploads under the first free name.
    write_file(&file, 40_000, OLD_TIME + 600);
    upload_and_answer(&mut window, &file, ClashAnswer::KeepBoth);
    let listed = list_remote(&mut window, &remote);
    assert_eq!(entry(&listed, "one.bin").size, 30_000);
    assert_eq!(entry(&listed, "one (1).bin").size, 40_000);
    assert!(
        listed
            .iter()
            .all(|entry| !entry.name.ends_with(".penssh-part"))
    );
}

#[test]
#[ignore = "needs ~/.ssh/servers_rsa and the cayhost-buondua server"]
fn a_cancelled_upload_leaves_no_part_file() {
    let mut window = open_window(None, true);
    let before = temp_leftovers();
    let big = window.local.join("big.bin");
    write_file(&big, BIG, OLD_TIME);
    let remote = window.remote.clone();
    send(
        &mut window,
        SftpCommand::Upload {
            paths: vec![big],
            to: remote.clone(),
            remove_sources: false,
        },
    );
    let running = wait_for(&window.handle, 60, "the upload to move", |snapshot| {
        snapshot
            .queue
            .first()
            .is_some_and(|row| row.state == RowState::Running && row.bytes_done > 1_000_000)
    });
    send(
        &mut window,
        SftpCommand::CancelRow {
            row: running.queue[0].id,
        },
    );
    wait_for(&window.handle, 10, "the row to go", |snapshot| {
        snapshot.queue.is_empty()
    });
    std::thread::sleep(Duration::from_secs(2));
    let listed = list_remote(&mut window, &remote);
    assert!(listed.is_empty(), "{listed:?}");
    assert_eq!(temp_leftovers(), before, "no part file in ~/.penssh-tmp/");
    assert!(
        window
            .handle
            .snapshot()
            .log
            .iter()
            .any(|line| line.text == "Cancelled big.bin")
    );
}

/// Runs a command on the test server with `ssh.exe` and gives its output, trimmed.
///
/// @param command the command.
/// @return its output.
fn remote_shell(command: &str) -> String {
    let output = Command::new("ssh.exe")
        .args(["-o", "BatchMode=yes", HOST, command])
        .output()
        .unwrap();
    assert!(output.status.success(), "ssh {command} failed");
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

/// Runs `scp.exe` with the test server's config and gives the seconds it took.
///
/// @param from the source.
/// @param to the destination.
/// @return the seconds.
fn scp_seconds(from: &str, to: &str) -> f64 {
    let started = Instant::now();
    let status = Command::new("scp.exe")
        .args(["-q", "-o", "BatchMode=yes", from, to])
        .status()
        .unwrap();
    assert!(status.success(), "scp {from} {to} failed");
    started.elapsed().as_secs_f64()
}

/// MB/s of a 64 MiB transfer.
///
/// @param seconds the time it took.
/// @return the speed.
fn speed(seconds: f64) -> f64 {
    BIG as f64 / 1_048_576.0 / seconds
}

#[test]
#[ignore = "needs ~/.ssh/servers_rsa, scp.exe and the cayhost-buondua server"]
fn prints_the_speed_of_64_mib_next_to_scp() {
    let mut window = open_window(None, true);
    let big = window.local.join("big.bin");
    write_file(&big, BIG, OLD_TIME);
    let remote = window.remote.clone();
    let started = Instant::now();
    send(
        &mut window,
        SftpCommand::Upload {
            paths: vec![big.clone()],
            to: remote.clone(),
            remove_sources: false,
        },
    );
    wait_done(&window, 600);
    let up = started.elapsed().as_secs_f64();
    clear_finished(&mut window);

    let down_folder = window.local.join("down");
    std::fs::create_dir_all(&down_folder).unwrap();
    let started = Instant::now();
    send(
        &mut window,
        SftpCommand::Download {
            from: remote.clone(),
            names: vec!["big.bin".to_owned()],
            to: Folder::from_local_path(&down_folder).unwrap(),
            remove_sources: false,
        },
    );
    wait_done(&window, 600);
    let down = started.elapsed().as_secs_f64();
    assert_eq!(
        local_facts(&down_folder.join("big.bin")),
        (BIG as u64, OLD_TIME)
    );

    let remote_scp = format!("{HOST}:{}/scp.bin", remote.text());
    let scp_up = scp_seconds(&big.display().to_string(), &remote_scp);
    let scp_target = window.local.join("scp.bin");
    let scp_down = scp_seconds(&remote_scp, &scp_target.display().to_string());
    println!(
        "64 MiB  PenSSH up {up:.1} s ({:.1} MB/s), down {down:.1} s ({:.1} MB/s)",
        speed(up),
        speed(down)
    );
    println!(
        "64 MiB  scp.exe up {scp_up:.1} s ({:.1} MB/s), down {scp_down:.1} s ({:.1} MB/s)",
        speed(scp_up),
        speed(scp_down)
    );
}

/// Makes a local folder of small files with old times, one second apart.
///
/// @param root where to make it.
/// @param name the folder's name.
/// @param count how many files.
/// @param size the size of each.
/// @return the folder.
fn make_many(root: &Path, name: &str, count: usize, size: usize) -> PathBuf {
    let folder = root.join(name);
    std::fs::create_dir_all(&folder).unwrap();
    for index in 0..count {
        write_file(
            &folder.join(format!("f{index:03}.bin")),
            size,
            OLD_TIME + index as u64,
        );
    }
    set_time_of_folder(&folder, OLD_TIME - 1_000);
    folder
}

/// Sets a local folder's modified time.
///
/// @param folder the folder.
/// @param modified seconds since 1970.
fn set_time_of_folder(folder: &Path, modified: u64) {
    penssh_core::local::set_folder_time(folder, UNIX_EPOCH + Duration::from_secs(modified))
        .unwrap();
}

/// Uploads a folder through a window and gives the seconds until its row is done.
///
/// @param window the window.
/// @param folder the local folder.
/// @return the seconds.
fn upload_folder_seconds(window: &mut Window, folder: &Path) -> f64 {
    let remote = window.remote.clone();
    let started = Instant::now();
    send(
        window,
        SftpCommand::Upload {
            paths: vec![folder.to_path_buf()],
            to: remote,
            remove_sources: false,
        },
    );
    wait_done(window, 3_600);
    started.elapsed().as_secs_f64()
}

#[test]
#[ignore = "needs ~/.ssh/servers_rsa and the cayhost-buondua server"]
fn a_folder_of_500_small_files_goes_as_a_tar_stream_faster_than_one_by_one() {
    let mut window = open_window(None, true);
    let folder = make_many(&window.local, "many", 500, 20 * 1024);
    let tar_seconds = upload_folder_seconds(&mut window, &folder);
    let snapshot = window.handle.snapshot();
    assert_eq!(snapshot.queue[0].name, "many/ (500 files, tar stream)");
    let log: Vec<&str> = snapshot.log.iter().map(|line| line.text.as_str()).collect();
    assert!(log.contains(&"tar found on the server"), "{log:#?}");
    assert!(
        log.contains(&"Upload many/ in 1 tar batch (500 files, 9.8 MB)"),
        "{log:#?}"
    );
    assert!(
        log.iter().any(|line| line.starts_with("Done many/ in ")),
        "{log:#?}"
    );
    let mut many = window.remote.clone();
    many.parts.push("many".to_owned());
    let listed = list_remote(&mut window, &many);
    assert_eq!(listed.len(), 500);
    for index in 0..500_i64 {
        let found = entry(&listed, &format!("f{index:03}.bin"));
        assert_eq!(found.size, 20 * 1024);
        assert_eq!(found.modified, Some(OLD_SIGNED + index));
    }
    let remote = window.remote.clone();
    let top = list_remote(&mut window, &remote);
    assert_eq!(
        entry(&top, "many").modified,
        Some(OLD_SIGNED - 1_000),
        "the folder keeps its time"
    );

    // The same folder with one slot and without tar takes longer.
    let settings = window.local.join("settings.toml");
    std::fs::write(&settings, "[transfers]\nparallel = 1\n").unwrap();
    let mut slow = open_window(Some(settings), false);
    let folder = make_many(&slow.local, "many", 500, 20 * 1024);
    let one_by_one_seconds = upload_folder_seconds(&mut slow, &folder);
    let snapshot = slow.handle.snapshot();
    assert_eq!(snapshot.queue[0].name, "many/ (500 files)");
    assert!(
        snapshot
            .log
            .iter()
            .all(|line| !line.text.contains("tar batch"))
    );
    println!(
        "500 x 20 KiB  tar batch {tar_seconds:.1} s, one by one with parallel = 1 \
         {one_by_one_seconds:.1} s"
    );
    assert!(tar_seconds < one_by_one_seconds);
}

/// Connects to the test server outside a window, with the window's agent and `known_hosts`.
///
/// @param window the window.
/// @param runtime the runtime to run on.
/// @return the connection.
fn connect_live(window: &Window, runtime: &tokio::runtime::Runtime) -> Live {
    let settings = test_settings(&window.known_hosts, None, true, window.local.join("opened"));
    let answers: SharedAnswers = Arc::new(Mutex::new(Answers::default()));
    let (sender, _events) = tokio::sync::mpsc::unbounded_channel();
    let talk = Talk::new(sender, 1);
    let keys = window.agent.keys();
    let plan = test_plan();
    let attempt = Attempt {
        plan: &plan,
        settings: &settings,
        agent: &keys,
        answers: &answers,
        talk: &talk,
    };
    match runtime.block_on(connect::connect(&attempt)) {
        Ok(live) => live,
        Err(failure) => panic!("could not connect: {}", failure.reason),
    }
}

#[test]
#[ignore = "needs ~/.ssh/servers_rsa and the cayhost-buondua server"]
fn tar_keeps_a_file_that_is_already_there() {
    let mut window = open_window(None, true);
    let old = window.local.join("keep.txt");
    std::fs::write(&old, b"old").unwrap();
    let remote = window.remote.clone();
    send(
        &mut window,
        SftpCommand::Upload {
            paths: vec![old],
            to: remote.clone(),
            remove_sources: false,
        },
    );
    wait_done(&window, 60);

    // A newer keep.txt and a new other.txt, straight into a batch.
    let newer = window.local.join("newer");
    std::fs::create_dir_all(&newer).unwrap();
    std::fs::write(newer.join("keep.txt"), b"new content").unwrap();
    std::fs::write(newer.join("other.txt"), b"other").unwrap();
    // A name tar prints with escapes in the C locale.
    let odd = "-Ảnh 'one' #2.txt";
    std::fs::write(newer.join(odd), b"four").unwrap();
    let files = vec![
        StreamFile {
            relative: vec!["keep.txt".to_owned()],
            source: newer.join("keep.txt").display().to_string(),
            size: 11,
            modified: Some(OLD_SIGNED),
            mode: None,
        },
        StreamFile {
            relative: vec!["other.txt".to_owned()],
            source: newer.join("other.txt").display().to_string(),
            size: 5,
            modified: Some(OLD_SIGNED),
            mode: None,
        },
        StreamFile {
            relative: vec![odd.to_owned()],
            source: newer.join(odd).display().to_string(),
            size: 4,
            modified: Some(OLD_SIGNED),
            mode: None,
        },
    ];
    let destination = remote.text();
    let sent: Vec<SentFile> = files
        .iter()
        .map(|file| SentFile {
            path: format!("{destination}/{}", tar_stream::archive_path(&file.relative)),
            size: file.size,
            modified: file.modified,
            original: None,
        })
        .collect();
    let relatives: Vec<String> = files
        .iter()
        .map(|file| tar_stream::archive_path(&file.relative))
        .collect();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let live = connect_live(&window, &runtime);
    let handle = live.handles.last().unwrap().clone();
    let (result, written, whole) = runtime.block_on(async {
        let sftp = pipelined::open_session(&handle).await.unwrap();
        let temp = tar_stream::prepare_temp_folder(&sftp).await.unwrap();
        let archive = tar_stream::archive_path_on_server(Some(&temp), &destination);
        tar_stream::upload_archive(
            &sftp,
            &archive,
            Vec::new(),
            files,
            Arc::new(AtomicU64::new(0)),
        )
        .await
        .unwrap();
        let command = tar_stream::unpack_command(&destination, &archive, false);
        let report = Mutex::new(TarReport::default());
        let result = tar_stream::unpack(&handle, &command, &report).await;
        let _ = sftp.remove_file(archive.as_str()).await;
        // The clean-up after the failed batch looks only at the files tar wrote.
        let written = tar_stream::written_names(&report);
        let touched: Vec<SentFile> = sent
            .iter()
            .zip(&relatives)
            .filter(|(_, relative)| written.contains(*relative))
            .map(|(file, _)| file.clone())
            .collect();
        let whole = tar_stream::clean_up(&sftp, &touched).await.unwrap();
        (result, written, whole)
    });
    drop(handle);
    drop(live);
    drop(runtime);
    let Err(reason) = result else {
        panic!("tar must fail on the kept file");
    };
    println!("tar said: {reason}");
    assert!(reason.contains("keep.txt"), "{reason}");
    let mut names: Vec<&String> = written.iter().collect();
    names.sort();
    assert_eq!(names, [odd, "other.txt"], "tar refused keep.txt");
    assert!(whole.contains(&format!("{destination}/other.txt")));
    assert!(whole.contains(&format!("{destination}/{odd}")));
    assert!(!whole.contains(&format!("{destination}/keep.txt")));
    let listed = list_remote(&mut window, &remote);
    assert_eq!(
        entry(&listed, "keep.txt").size,
        3,
        "the clean-up leaves the old file alone"
    );
    assert_eq!(entry(&listed, "other.txt").size, 5);
    assert_eq!(entry(&listed, "other.txt").modified, Some(OLD_SIGNED));
    assert_eq!(entry(&listed, odd).size, 4);
}

/// The names in the server temp folder `~/.penssh-tmp/` that a transfer leaves when it goes
/// wrong: tar archives and part files.
///
/// @return the names.
fn temp_leftovers() -> Vec<String> {
    let listed = remote_shell("ls -1A ~/.penssh-tmp 2>/dev/null || true");
    listed
        .lines()
        .filter(|name| name.ends_with(".tar") || name.ends_with(".penssh-part"))
        .map(str::to_owned)
        .collect()
}

/// Writes `count` files of `size` bytes with old times into a local folder (made if missing).
///
/// @param folder the folder.
/// @param prefix the start of the file names.
/// @param count how many files.
/// @param size the size of each.
fn fill_folder(folder: &Path, prefix: &str, count: usize, size: usize) {
    std::fs::create_dir_all(folder).unwrap();
    for index in 0..count {
        write_file(
            &folder.join(format!("{prefix}{index:04}.bin")),
            size,
            OLD_TIME + index as u64,
        );
    }
}

#[test]
#[ignore = "needs ~/.ssh/servers_rsa and the cayhost-buondua server"]
fn a_nested_folder_of_2500_small_files_goes_in_parallel_batches() {
    let mut window = open_window(None, true);
    let before = temp_leftovers();
    // nest/c (300), nest/b (700), nest/a (1200) and nest/a/deep (300): the walk takes c, b, a,
    // then deep, so a is cut between two batches. nest/empty has no file.
    let nest = window.local.join("nest");
    fill_folder(&nest.join("a"), "a", 1_200, 10 * 1024);
    fill_folder(&nest.join("a").join("deep"), "d", 300, 10 * 1024);
    fill_folder(&nest.join("b"), "b", 700, 10 * 1024);
    fill_folder(&nest.join("c"), "c", 300, 10 * 1024);
    std::fs::create_dir_all(nest.join("empty")).unwrap();
    for (folder, time) in [
        (nest.join("a").join("deep"), OLD_TIME - 4_000),
        (nest.join("a"), OLD_TIME - 3_000),
        (nest.join("c"), OLD_TIME - 2_000),
        (nest.join("empty"), OLD_TIME - 1_000),
    ] {
        set_time_of_folder(&folder, time);
    }
    // The destination already has nest/ and nest/b/.
    let remote = window.remote.clone();
    remote_shell(&format!("mkdir -p '{}/nest/b'", remote.text()));

    // While it runs, count the archives in the server temp folder now and then.
    let running = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let watcher = {
        let running = running.clone();
        let before = before.clone();
        std::thread::spawn(move || {
            let mut most = 0;
            while running.load(std::sync::atomic::Ordering::Relaxed) {
                let archives = temp_leftovers()
                    .iter()
                    .filter(|name| name.ends_with(".tar") && !before.contains(name))
                    .count();
                most = most.max(archives);
            }
            most
        })
    };
    let seconds = upload_folder_seconds(&mut window, &nest);
    running.store(false, std::sync::atomic::Ordering::Relaxed);
    let most_at_once = watcher.join().unwrap();
    println!(
        "2500 x 10 KiB in nested folders: {seconds:.1} s, at most {most_at_once} archives at once"
    );
    assert!(most_at_once >= 2, "the batches run in parallel");

    let snapshot = window.handle.snapshot();
    assert_eq!(snapshot.queue[0].name, "nest/ (2,500 files, tar stream)");
    let log: Vec<&str> = snapshot.log.iter().map(|line| line.text.as_str()).collect();
    assert!(
        log.contains(&"Upload nest/ in 3 tar batches (2,500 files, 24.4 MB)"),
        "{log:#?}"
    );
    assert!(
        log.iter().all(|line| !line.starts_with("Failed")),
        "{log:#?}"
    );

    let mut checked = 0;
    for (parts, prefix, count) in [
        (vec!["nest", "a"], "a", 1_200),
        (vec!["nest", "a", "deep"], "d", 300),
        (vec!["nest", "b"], "b", 700),
        (vec!["nest", "c"], "c", 300),
    ] {
        let mut folder = remote.clone();
        folder
            .parts
            .extend(parts.iter().map(|part| (*part).to_owned()));
        let listed = list_remote(&mut window, &folder);
        for index in 0..count {
            let found = entry(&listed, &format!("{prefix}{index:04}.bin"));
            assert_eq!(found.size, 10 * 1024);
            assert_eq!(found.modified, Some(OLD_SIGNED + i64::from(index)));
            checked += 1;
        }
    }
    assert_eq!(checked, 2_500);
    // The new folders keep their times, set after the last batch.
    let mut nest_folder = remote;
    nest_folder.parts.push("nest".to_owned());
    let listed = list_remote(&mut window, &nest_folder);
    assert_eq!(entry(&listed, "a").modified, Some(OLD_SIGNED - 3_000));
    assert_eq!(entry(&listed, "c").modified, Some(OLD_SIGNED - 2_000));
    assert_eq!(entry(&listed, "empty").modified, Some(OLD_SIGNED - 1_000));
    let mut a_folder = nest_folder.clone();
    a_folder.parts.push("a".to_owned());
    let listed = list_remote(&mut window, &a_folder);
    assert_eq!(entry(&listed, "deep").modified, Some(OLD_SIGNED - 4_000));
    assert_eq!(
        temp_leftovers(),
        before,
        "nothing is left in ~/.penssh-tmp/"
    );
}

#[test]
#[ignore = "needs ~/.ssh/servers_rsa and the cayhost-buondua server"]
fn cancel_during_a_batch_upload_leaves_the_destination_unchanged() {
    let mut window = open_window(None, true);
    let before = temp_leftovers();
    // 300 files of 200 KiB: one batch of about 59 MB.
    let folder = window.local.join("cut");
    fill_folder(&folder, "f", 300, 200 * 1024);
    let remote = window.remote.clone();
    send(
        &mut window,
        SftpCommand::Upload {
            paths: vec![folder],
            to: remote.clone(),
            remove_sources: false,
        },
    );
    let running = wait_for(&window.handle, 120, "the batch to move", |snapshot| {
        snapshot
            .queue
            .first()
            .is_some_and(|row| row.state == RowState::Running && row.bytes_done > 2_000_000)
    });
    assert_eq!(running.queue[0].name, "cut/ (0 of 300 files, tar stream)");
    send(
        &mut window,
        SftpCommand::CancelRow {
            row: running.queue[0].id,
        },
    );
    wait_for(&window.handle, 30, "the row to go", |snapshot| {
        snapshot.queue.is_empty()
    });
    std::thread::sleep(Duration::from_secs(3));
    let listed = list_remote(&mut window, &remote);
    assert!(listed.is_empty(), "{listed:?}");
    assert_eq!(temp_leftovers(), before, "the archive is deleted");
}

#[test]
#[ignore = "needs ~/.ssh/servers_rsa and the cayhost-buondua server"]
fn overwrite_for_all_sends_an_overwrite_batch_that_keeps_permission_bits() {
    let mut window = open_window(None, true);
    let folder = window.local.join("ow");
    fill_folder(&folder, "f", 60, 1_024);
    let remote = window.remote.clone();
    send(
        &mut window,
        SftpCommand::Upload {
            paths: vec![folder.clone()],
            to: remote.clone(),
            remove_sources: false,
        },
    );
    wait_done(&window, 120);
    clear_finished(&mut window);
    let remote_folder = format!("{}/ow", remote.text());
    remote_shell(&format!("chmod 600 '{remote_folder}'/*"));

    // New content, newer times.
    for index in 0..60_u64 {
        write_file(
            &folder.join(format!("f{index:04}.bin")),
            2_048,
            OLD_TIME + 10_000 + index,
        );
    }
    send(
        &mut window,
        SftpCommand::Upload {
            paths: vec![folder],
            to: remote.clone(),
            remove_sources: false,
        },
    );
    let asked = wait_for(&window.handle, 60, "the file-exists question", |snapshot| {
        snapshot.file_exists.is_some()
    });
    let question = asked.file_exists.unwrap();
    assert_eq!(question.others, 59);
    send(
        &mut window,
        SftpCommand::AnswerFileExists {
            serial: question.serial,
            answer: ClashAnswer::Overwrite,
            same_for_others: true,
        },
    );
    let done = wait_done(&window, 120);
    let log: Vec<&str> = done.log.iter().map(|line| line.text.as_str()).collect();
    assert!(
        log.contains(&"Overwrite 59 files of ow/ in 1 tar batch (118 KB)"),
        "{log:#?}"
    );
    let mut ow = remote;
    ow.parts.push("ow".to_owned());
    let listed = list_remote(&mut window, &ow);
    assert_eq!(listed.len(), 60);
    for index in 0..60_i64 {
        let found = entry(&listed, &format!("f{index:04}.bin"));
        assert_eq!(found.size, 2_048);
        assert_eq!(found.modified, Some(OLD_SIGNED + 10_000 + index));
    }
    assert_eq!(
        remote_shell(&format!("stat -c %a '{remote_folder}'/* | sort -u")),
        "600"
    );
}

#[test]
#[ignore = "needs ~/.ssh/servers_rsa and the cayhost-buondua server"]
fn connecting_removes_temp_entries_older_than_an_hour_and_part_files_older_than_7_days() {
    let id = penssh_core::profiles::new_id(&[]);
    let old = format!("penssh-test-old-{id}");
    let fresh = format!("penssh-test-fresh-{id}");
    let old_part = format!("penssh-test-old-{id}.penssh-part");
    let kept_part = format!("penssh-test-kept-{id}.penssh-part");
    remote_shell(&format!(
        "mkdir -p ~/.penssh-tmp && chmod 700 ~/.penssh-tmp && touch -d '2 hours ago' \
         ~/.penssh-tmp/{old} && touch ~/.penssh-tmp/{fresh} && touch -d '8 days ago' \
         ~/.penssh-tmp/{old_part} && touch -d '6 days ago' ~/.penssh-tmp/{kept_part}"
    ));
    let mut window = open_window(None, true);
    // Transfers wait for the clean-up, so a finished upload means it ran.
    let file = window.local.join("one.txt");
    std::fs::write(&file, b"one").unwrap();
    let remote = window.remote.clone();
    send(
        &mut window,
        SftpCommand::Upload {
            paths: vec![file],
            to: remote,
            remove_sources: false,
        },
    );
    wait_done(&window, 60);
    let listed = remote_shell("ls -1A ~/.penssh-tmp");
    remote_shell(&format!(
        "rm -f ~/.penssh-tmp/{fresh} ~/.penssh-tmp/{old} ~/.penssh-tmp/{old_part} \
         ~/.penssh-tmp/{kept_part}"
    ));
    assert!(!listed.lines().any(|name| name == old), "{listed}");
    assert!(listed.lines().any(|name| name == fresh), "{listed}");
    assert!(!listed.lines().any(|name| name == old_part), "{listed}");
    assert!(listed.lines().any(|name| name == kept_part), "{listed}");
    assert_eq!(
        remote_shell("stat -c %a ~/.penssh-tmp"),
        "700",
        "the temp folder is private"
    );
}

#[test]
#[ignore = "needs ~/.ssh/servers_rsa and the cayhost-buondua server"]
fn quitting_during_transfers_pauses_and_keeps_the_part_files() {
    let mut window = open_window(None, true);
    let before = temp_leftovers();
    let remote = window.remote.clone();
    let big = window.local.join("big.bin");
    write_file(&big, BIG, OLD_TIME);
    send(
        &mut window,
        SftpCommand::Upload {
            paths: vec![big],
            to: remote.clone(),
            remove_sources: false,
        },
    );
    wait_done(&window, 600);

    // The app quits: a window of its own engine is dropped, then the engine, while an upload
    // and a download run.
    let engine = Engine::start().unwrap();
    let (mut handle, _) = start_handle(
        &engine,
        &window.agent,
        test_settings(&window.known_hosts, None, true, window.local.join("opened")),
    );
    let second = window.local.join("second.bin");
    write_file(&second, BIG, OLD_TIME);
    let down = window.local.join("down");
    std::fs::create_dir_all(&down).unwrap();
    handle.send(SftpCommand::Upload {
        paths: vec![second],
        to: remote.clone(),
        remove_sources: false,
    });
    handle.send(SftpCommand::Download {
        from: remote.clone(),
        names: vec!["big.bin".to_owned()],
        to: Folder::from_local_path(&down).unwrap(),
        remove_sources: false,
    });
    wait_for(
        &handle,
        120,
        "the upload and the download to move",
        |snapshot| {
            snapshot.queue.len() == 2
                && snapshot
                    .queue
                    .iter()
                    .all(|row| row.state == RowState::Running && row.bytes_done > 1_000_000)
        },
    );
    assert!(down.join("big.bin.penssh-part").exists());
    let started = Instant::now();
    drop(handle);
    drop(engine);
    let waited = started.elapsed();
    println!("quitting waited {waited:?}");
    assert!(waited < QUIT_WAIT + Duration::from_secs(2));

    let local_left: Vec<String> = std::fs::read_dir(&down)
        .unwrap()
        .filter_map(Result::ok)
        .map(|item| item.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        local_left,
        ["big.bin.penssh-part"],
        "quitting pauses: the part stays"
    );
    let parts = upload_parts(&window, &before, "second.bin");
    assert_eq!(parts.len(), 1, "the upload's part stays: {parts:?}");
    let listed = list_remote(&mut window, &remote);
    let names: Vec<&str> = listed
        .iter()
        .map(|entry| entry.name.as_str())
        .filter(|name| !name.ends_with(pipelined::PART_ENDING))
        .collect();
    assert_eq!(names, ["big.bin"]);
    remote_shell(&format!("rm -f {}", parts.join(" ")));
}

/// Finds the copy of an opened file under the window's temp folder for opened files.
///
/// @param window the window.
/// @param name the file name.
/// @return the copy's path, once there is one.
fn opened_copy(window: &Window, name: &str) -> Option<PathBuf> {
    let folders = std::fs::read_dir(window.local.join("opened")).ok()?;
    folders
        .filter_map(Result::ok)
        .map(|folder| folder.path().join(name))
        .find(|path| path.is_file())
}

/// Saves the copy the way an editor does: new text and a new modified time.
///
/// @param copy the copy.
/// @param text the new text.
/// @param modified its new modified time (seconds since 1970).
fn save_copy(copy: &Path, text: &str, modified: u64) {
    std::fs::write(copy, text).unwrap();
    set_time(copy, modified);
}

/// Tells whether the Log has a line.
///
/// @param snapshot the snapshot.
/// @param text the line.
/// @return true when it is there.
fn logged(snapshot: &SftpSnapshot, text: &str) -> bool {
    snapshot.log.iter().any(|line| line.text == text)
}

#[test]
#[ignore = "needs ~/.ssh/servers_rsa and the cayhost-buondua server"]
fn an_opened_file_uploads_its_saves_and_asks_when_the_server_changed_it() {
    let mut window = open_window(None, true);
    let remote = window.remote.clone();
    let folder = remote.text();
    let path = format!("{folder}/config.php");
    remote_shell(&format!(
        "printf one > '{path}' && touch -d @{OLD_TIME} '{path}'"
    ));
    list_remote(&mut window, &remote);

    // Open: the copy comes down with the server's time and the row watches it.
    send(
        &mut window,
        SftpCommand::OpenRemote {
            folder: remote.clone(),
            name: "config.php".to_owned(),
        },
    );
    let opened = wait_for(&window.handle, 30, "the opened row", |snapshot| {
        snapshot
            .queue
            .iter()
            .any(|row| row.state == RowState::Editing && row.status == "Watching")
    });
    assert!(logged(&opened, &format!("Opened {path} for editing")));
    let row = opened.queue[0].id;
    let copy = opened_copy(&window, "config.php").expect("the copy is there");
    assert_eq!(std::fs::read_to_string(&copy).unwrap(), "one");
    assert_eq!(local_facts(&copy), (3, OLD_TIME));

    // A save of the fake app goes up once the copy is stable.
    save_copy(&copy, "two two", OLD_TIME + 60);
    let uploaded = wait_for(&window.handle, 30, "the save to go up", |snapshot| {
        logged(snapshot, &format!("Uploaded {path} after a save"))
    });
    assert!(uploaded.edit_changed.is_none());
    wait_for(&window.handle, 10, "the Saved status", |snapshot| {
        snapshot
            .queue
            .iter()
            .any(|row| row.status.starts_with("Saved "))
    });
    assert_eq!(remote_shell(&format!("cat '{path}'")), "two two");
    assert_eq!(
        remote_shell(&format!("stat -c %Y '{path}'")),
        (OLD_TIME + 60).to_string(),
        "the upload keeps the copy's time"
    );

    // The server's file changes, then the next save asks.
    remote_shell(&format!(
        "printf server > '{path}' && touch -d @{} '{path}'",
        OLD_TIME + 120
    ));
    save_copy(&copy, "three", OLD_TIME + 180);
    let asked = wait_for(&window.handle, 30, "the changed question", |snapshot| {
        snapshot.edit_changed.is_some()
    });
    let question = asked.edit_changed.unwrap();
    assert_eq!(question.name, "config.php");
    assert_eq!(question.free_name, "config (1).php");
    let server = question.server.expect("the file is still on the server");
    assert_eq!(server.size, 6);
    assert_eq!(question.copy_size, 5);
    send(
        &mut window,
        SftpCommand::AnswerEditChanged {
            serial: question.serial,
            answer: penssh_core::transfer::edit::EditAnswer::KeepBoth,
        },
    );
    wait_for(&window.handle, 30, "the kept copy to go up", |snapshot| {
        logged(
            snapshot,
            &format!("Uploaded {folder}/config (1).php after a save"),
        )
    });
    assert_eq!(remote_shell(&format!("cat '{path}'")), "server");
    assert_eq!(
        remote_shell(&format!("cat '{folder}/config (1).php'")),
        "three"
    );

    // Stop ends the watch, removes the row and deletes the copy.
    send(&mut window, SftpCommand::StopEditing { row });
    wait_for(&window.handle, 10, "the row to go", |snapshot| {
        snapshot
            .queue
            .iter()
            .all(|row| row.state != RowState::Editing)
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    while copy.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(!copy.exists(), "the copy is deleted");
}

/// The part files of an upload on the server that were not there before: new entries of
/// `~/.penssh-tmp/` and `.<name>.penssh-part` in the destination folder.
///
/// @param window the window.
/// @param before the temp folder's leftovers before the upload.
/// @param name the uploaded file's name.
/// @return the part files' remote paths (`~` for the home folder).
fn upload_parts(window: &Window, before: &[String], name: &str) -> Vec<String> {
    let mut parts: Vec<String> = temp_leftovers()
        .into_iter()
        .filter(|left| !before.contains(left) && left.ends_with(pipelined::PART_ENDING))
        .map(|left| format!("~/.penssh-tmp/{left}"))
        .collect();
    let hidden = format!(
        "{}/{}",
        window.remote.text(),
        pipelined::upload_part_name(name)
    );
    if remote_shell(&format!("test -e '{hidden}' && echo yes || true")) == "yes" {
        parts.push(hidden);
    }
    parts
}

/// Waits until the first row runs and has moved past some bytes.
///
/// @param window the window.
/// @param bytes how many bytes.
/// @return the snapshot.
fn wait_running_past(window: &Window, bytes: u64) -> SftpSnapshot {
    wait_for(&window.handle, 120, "the row to move", |snapshot| {
        snapshot
            .queue
            .first()
            .is_some_and(|row| row.state == RowState::Running && row.bytes_done > bytes)
    })
}

/// The log lines of the window that contain a text.
///
/// @param window the window.
/// @param text the text.
/// @return the lines.
fn log_lines_with(window: &Window, text: &str) -> Vec<String> {
    window
        .handle
        .snapshot()
        .log
        .iter()
        .filter(|line| line.text.contains(text))
        .map(|line| line.text.clone())
        .collect()
}

#[test]
#[ignore = "needs ~/.ssh/servers_rsa and the cayhost-buondua server"]
fn a_dropped_connection_goes_on_from_the_part_files() {
    let mut window = open_window(None, true);
    let big = window.local.join("big.bin");
    write_file(&big, BIG, OLD_TIME);
    let remote = window.remote.clone();

    // Upload, cut off a third of the way.
    let started = Instant::now();
    send(
        &mut window,
        SftpCommand::Upload {
            paths: vec![big.clone()],
            to: remote.clone(),
            remove_sources: false,
        },
    );
    wait_running_past(&window, BIG as u64 / 3);
    let cut = started.elapsed();
    send(&mut window, SftpCommand::DropConnectionForTests);
    wait_for(&window.handle, 30, "the row to pause", |snapshot| {
        snapshot
            .queue
            .first()
            .is_some_and(|row| row.state == RowState::Paused)
    });
    let paused = Instant::now();
    wait_for(&window.handle, 120, "the resumed upload", |snapshot| {
        snapshot
            .queue
            .first()
            .is_some_and(|row| row.state == RowState::Running && row.note.starts_with("resumed at"))
    });
    let back = paused.elapsed();
    wait_done(&window, 600);
    let up = started.elapsed();
    let done = log_lines_with(&window, "Done big.bin");
    assert!(
        done.iter().any(|line| line.contains("(resumed at")),
        "{done:?}"
    );
    assert!(log_lines_with(&window, "does not match").is_empty());
    let listed = list_remote(&mut window, &remote);
    let uploaded = entry(&listed, "big.bin");
    assert_eq!(
        (uploaded.size, uploaded.modified),
        (BIG as u64, Some(OLD_SIGNED))
    );
    assert_eq!(listed.len(), 1, "no part file left: {listed:?}");
    println!(
        "upload: cut after {cut:?}, going again {back:?} after the cut, done in {up:?} ({})",
        done.join(" | ")
    );
    clear_finished(&mut window);

    // Download, cut off a third of the way; the bytes must match the original.
    let down = window.local.join("down");
    std::fs::create_dir_all(&down).unwrap();
    let started = Instant::now();
    send(
        &mut window,
        SftpCommand::Download {
            from: remote.clone(),
            names: vec!["big.bin".to_owned()],
            to: Folder::from_local_path(&down).unwrap(),
            remove_sources: false,
        },
    );
    wait_running_past(&window, BIG as u64 / 3);
    let cut = started.elapsed();
    send(&mut window, SftpCommand::DropConnectionForTests);
    wait_for(&window.handle, 30, "the row to pause", |snapshot| {
        snapshot
            .queue
            .first()
            .is_some_and(|row| row.state == RowState::Paused)
    });
    assert!(down.join("big.bin.penssh-part").exists(), "the part stays");
    wait_done(&window, 600);
    let took = started.elapsed();
    let done = log_lines_with(&window, "Done big.bin");
    assert!(
        done.iter().any(|line| line.contains("(resumed at")),
        "{done:?}"
    );
    assert_eq!(local_facts(&down.join("big.bin")), (BIG as u64, OLD_TIME));
    assert!(
        std::fs::read(down.join("big.bin")).unwrap() == std::fs::read(&big).unwrap(),
        "the resumed download has the same bytes"
    );
    assert!(!down.join("big.bin.penssh-part").exists());
    println!(
        "download: cut after {cut:?}, done in {took:?} ({})",
        done.join(" | ")
    );
}

#[test]
#[ignore = "needs ~/.ssh/servers_rsa and the cayhost-buondua server"]
fn pause_resume_a_changed_part_and_cancel_of_a_paused_row() {
    let mut window = open_window(None, true);
    let before = temp_leftovers();
    let big = window.local.join("big.bin");
    write_file(&big, BIG, OLD_TIME);
    let remote = window.remote.clone();
    send(
        &mut window,
        SftpCommand::Upload {
            paths: vec![big.clone()],
            to: remote.clone(),
            remove_sources: false,
        },
    );
    let running = wait_running_past(&window, BIG as u64 / 3);
    let row = running.queue[0].id;
    let pressed = Instant::now();
    send(&mut window, SftpCommand::PauseRow { row });
    wait_for(&window.handle, 10, "the row to pause", |snapshot| {
        snapshot
            .queue
            .first()
            .is_some_and(|row| row.state == RowState::Paused)
    });
    println!("pause took {:?}", pressed.elapsed());
    // Let the stopped job finish its last writes, then spoil the end of the part file.
    std::thread::sleep(Duration::from_secs(2));
    let parts = upload_parts(&window, &before, "big.bin");
    assert_eq!(parts.len(), 1, "one part file: {parts:?}");
    let part = &parts[0];
    let size: u64 = remote_shell(&format!("stat -c %s {part}")).parse().unwrap();
    assert!(size > 0 && size < BIG as u64, "part of {size} bytes");
    remote_shell(&format!(
        "printf 'penssh-mismatch!' | dd of={part} bs=1 seek={} conv=notrunc 2>/dev/null",
        size - 100
    ));
    send(&mut window, SftpCommand::ResumeRow { row });
    wait_done(&window, 600);
    let mismatch = log_lines_with(&window, "does not match");
    assert_eq!(
        mismatch,
        vec![
            "big.bin: the part sent before does not match any more; sending it again from the \
             beginning."
                .to_owned()
        ]
    );
    let done = log_lines_with(&window, "Done big.bin");
    assert!(
        done.iter().all(|line| !line.contains("resumed at")),
        "{done:?}"
    );
    assert!(upload_parts(&window, &before, "big.bin").is_empty());
    clear_finished(&mut window);
    // The upload sent everything again: the bytes are the original ones.
    let down = window.local.join("down");
    std::fs::create_dir_all(&down).unwrap();
    send(
        &mut window,
        SftpCommand::Download {
            from: remote.clone(),
            names: vec!["big.bin".to_owned()],
            to: Folder::from_local_path(&down).unwrap(),
            remove_sources: false,
        },
    );
    wait_done(&window, 600);
    assert!(
        std::fs::read(down.join("big.bin")).unwrap() == std::fs::read(&big).unwrap(),
        "the upload has the original bytes"
    );
    clear_finished(&mut window);

    // Cancel of a paused row deletes its part file.
    let second = window.local.join("second.bin");
    write_file(&second, BIG, OLD_TIME);
    send(
        &mut window,
        SftpCommand::Upload {
            paths: vec![second],
            to: remote.clone(),
            remove_sources: false,
        },
    );
    let running = wait_running_past(&window, BIG as u64 / 4);
    let row = running.queue[0].id;
    send(&mut window, SftpCommand::PauseRow { row });
    wait_for(&window.handle, 10, "the row to pause", |snapshot| {
        snapshot
            .queue
            .first()
            .is_some_and(|row| row.state == RowState::Paused)
    });
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(upload_parts(&window, &before, "second.bin").len(), 1);
    send(&mut window, SftpCommand::CancelRow { row });
    wait_for(&window.handle, 10, "the row to go", |snapshot| {
        snapshot.queue.is_empty()
    });
    std::thread::sleep(Duration::from_secs(2));
    assert!(upload_parts(&window, &before, "second.bin").is_empty());
    let listed = list_remote(&mut window, &remote);
    let names: Vec<&str> = listed.iter().map(|entry| entry.name.as_str()).collect();
    assert_eq!(names, ["big.bin"]);
}

#[test]
#[ignore = "needs ~/.ssh/servers_rsa and the cayhost-buondua server"]
fn an_overwrite_of_a_read_only_file_goes_on_after_a_pause() {
    let mut window = open_window(None, true);
    let before = temp_leftovers();
    let big = window.local.join("big.bin");
    write_file(&big, BIG, OLD_TIME);
    let remote = window.remote.clone();
    send(
        &mut window,
        SftpCommand::Upload {
            paths: vec![big.clone()],
            to: remote.clone(),
            remove_sources: false,
        },
    );
    wait_done(&window, 600);
    clear_finished(&mut window);
    let target = format!("{}/big.bin", remote.text());
    remote_shell(&format!("chmod 444 '{target}'"));
    set_time(&big, OLD_TIME + 10);

    send(
        &mut window,
        SftpCommand::Upload {
            paths: vec![big],
            to: remote.clone(),
            remove_sources: false,
        },
    );
    let asked = wait_for(&window.handle, 60, "the file-exists question", |snapshot| {
        snapshot.file_exists.is_some()
    });
    let question = asked.file_exists.unwrap();
    send(
        &mut window,
        SftpCommand::AnswerFileExists {
            serial: question.serial,
            answer: ClashAnswer::Overwrite,
            same_for_others: false,
        },
    );
    let running = wait_running_past(&window, BIG as u64 / 3);
    let row = running.queue[0].id;
    send(&mut window, SftpCommand::PauseRow { row });
    wait_for(&window.handle, 10, "the row to pause", |snapshot| {
        snapshot
            .queue
            .first()
            .is_some_and(|row| row.state == RowState::Paused)
    });
    std::thread::sleep(Duration::from_secs(2));
    send(&mut window, SftpCommand::ResumeRow { row });
    wait_done(&window, 600);
    let done = log_lines_with(&window, "Done big.bin");
    assert!(
        done.iter().any(|line| line.contains("(resumed at")),
        "the part file opened again for writing: {done:?}"
    );
    assert!(
        window.handle.snapshot().file_exists.is_none(),
        "the agreed overwrite is not asked again"
    );
    assert_eq!(remote_shell(&format!("stat -c %a '{target}'")), "444");
    let listed = list_remote(&mut window, &remote);
    let uploaded = entry(&listed, "big.bin");
    assert_eq!(
        (uploaded.size, uploaded.modified),
        (BIG as u64, Some(OLD_SIGNED + 10))
    );
    assert!(upload_parts(&window, &before, "big.bin").is_empty());
}

#[test]
#[ignore = "needs ~/.ssh/servers_rsa and the cayhost-buondua server"]
fn a_restart_takes_the_journal_back_and_goes_on_from_the_part_files() {
    let mut window = open_window(None, true);
    let remote = window.remote.clone();
    let seed = window.local.join("seed.bin");
    write_file(&seed, BIG, OLD_TIME);
    send(
        &mut window,
        SftpCommand::Upload {
            paths: vec![seed.clone()],
            to: remote.clone(),
            remove_sources: false,
        },
    );
    wait_done(&window, 600);
    clear_finished(&mut window);
    let big = window.local.join("big.bin");
    write_file(&big, BIG / 2, OLD_TIME + 5);
    let down = window.local.join("down");
    std::fs::create_dir_all(&down).unwrap();
    let queue_folder = window.local.join("queue");

    // The first PenSSH: an upload and a download run, then it quits.
    let first_engine = Engine::start().unwrap();
    let (mut first, _) = start_handle(
        &first_engine,
        &window.agent,
        test_settings(
            &window.known_hosts,
            None,
            true,
            window.local.join("opened-a"),
        ),
    );
    first.send(SftpCommand::Upload {
        paths: vec![big.clone()],
        to: remote.clone(),
        remove_sources: false,
    });
    first.send(SftpCommand::Download {
        from: remote.clone(),
        names: vec!["seed.bin".to_owned()],
        to: Folder::from_local_path(&down).unwrap(),
        remove_sources: false,
    });
    wait_for(&first, 120, "both rows to move", |snapshot| {
        snapshot.queue.len() == 2
            && snapshot
                .queue
                .iter()
                .all(|row| row.state == RowState::Running && row.bytes_done > 4_000_000)
    });
    drop(first);
    drop(first_engine);
    let journals: Vec<String> = std::fs::read_dir(&queue_folder)
        .unwrap()
        .filter_map(Result::ok)
        .map(|item| item.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(journals.len(), 1, "{journals:?}");
    assert!(down.join("seed.bin.penssh-part").exists());

    // The next PenSSH: its window of the host takes the rows back, paused.
    let second_engine = Engine::start().unwrap();
    let (mut second, _) = start_handle(
        &second_engine,
        &window.agent,
        test_settings(
            &window.known_hosts,
            None,
            true,
            window.local.join("opened-b"),
        ),
    );
    let restored = wait_for(&second, 30, "the rows taken back", |snapshot| {
        snapshot.restored == 2
    });
    assert!(
        restored
            .queue
            .iter()
            .all(|row| row.state == RowState::Paused && row.note.starts_with("interrupted, ")),
        "{:?}",
        restored.queue
    );
    std::thread::sleep(Duration::from_secs(1));
    assert!(
        second
            .snapshot()
            .queue
            .iter()
            .all(|row| row.state == RowState::Paused),
        "nothing starts by itself"
    );
    let started = Instant::now();
    second.send(SftpCommand::ResumeAll);
    let finished = wait_all_done(&second, 600);
    let resumed: Vec<&str> = finished
        .log
        .iter()
        .map(|line| line.text.as_str())
        .filter(|line| line.starts_with("Done") && line.contains("(resumed at"))
        .collect();
    assert_eq!(resumed.len(), 2, "{:#?}", finished.log);
    println!(
        "after the restart: done in {:?} ({resumed:?})",
        started.elapsed()
    );
    assert_eq!(local_facts(&down.join("seed.bin")), (BIG as u64, OLD_TIME));
    assert!(std::fs::read(down.join("seed.bin")).unwrap() == std::fs::read(&seed).unwrap());
    assert!(!down.join("seed.bin.penssh-part").exists());
    let left: Vec<_> = std::fs::read_dir(&queue_folder)
        .unwrap()
        .filter_map(Result::ok)
        .collect();
    assert!(left.is_empty(), "the journal goes when no row is left");
    drop(second);
    drop(second_engine);

    // The upload has the source's bytes and time.
    let listed = list_remote(&mut window, &remote);
    let uploaded = entry(&listed, "big.bin");
    assert_eq!(
        (uploaded.size, uploaded.modified),
        ((BIG / 2) as u64, Some(OLD_SIGNED + 5))
    );
    let back = window.local.join("back");
    std::fs::create_dir_all(&back).unwrap();
    send(
        &mut window,
        SftpCommand::Download {
            from: remote,
            names: vec!["big.bin".to_owned()],
            to: Folder::from_local_path(&back).unwrap(),
            remove_sources: false,
        },
    );
    wait_done(&window, 600);
    assert!(std::fs::read(back.join("big.bin")).unwrap() == std::fs::read(&big).unwrap());
}

#[test]
#[ignore = "needs ~/.ssh/servers_rsa and the cayhost-buondua server"]
fn a_read_only_part_goes_on_and_keeps_its_mode() {
    let mut window = open_window(None, true);
    let before = temp_leftovers();
    let big = window.local.join("big.bin");
    write_file(&big, BIG, OLD_TIME);
    let remote = window.remote.clone();
    send(
        &mut window,
        SftpCommand::Upload {
            paths: vec![big],
            to: remote.clone(),
            remove_sources: false,
        },
    );
    let running = wait_running_past(&window, BIG as u64 / 3);
    let row = running.queue[0].id;
    send(&mut window, SftpCommand::PauseRow { row });
    wait_for(&window.handle, 10, "the row to pause", |snapshot| {
        snapshot
            .queue
            .first()
            .is_some_and(|row| row.state == RowState::Paused)
    });
    std::thread::sleep(Duration::from_secs(2));
    let parts = upload_parts(&window, &before, "big.bin");
    assert_eq!(parts.len(), 1, "{parts:?}");
    // As if the part got read-only bits before the stop.
    remote_shell(&format!("chmod 444 {}", parts[0]));
    send(&mut window, SftpCommand::ResumeRow { row });
    wait_done(&window, 600);
    let done = log_lines_with(&window, "Done big.bin");
    assert!(
        done.iter().any(|line| line.contains("(resumed at")),
        "{done:?}"
    );
    let target = format!("{}/big.bin", remote.text());
    assert_eq!(
        remote_shell(&format!("stat -c %a '{target}'")),
        "444",
        "the mode it had, not the writable one"
    );
    let listed = list_remote(&mut window, &remote);
    assert_eq!(entry(&listed, "big.bin").size, BIG as u64);
}

#[test]
#[ignore = "needs ~/.ssh/servers_rsa and the cayhost-buondua server"]
fn a_window_idle_longer_than_the_keepalive_still_transfers() {
    let mut window = open_window(None, true);
    let remote = window.remote.clone();
    let first = window.local.join("first.bin");
    write_file(&first, 300_000, OLD_TIME);
    send(
        &mut window,
        SftpCommand::Upload {
            paths: vec![first],
            to: remote.clone(),
            remove_sources: false,
        },
    );
    wait_done(&window, 120);
    clear_finished(&mut window);

    // Longer than four keepalive intervals: the connection and the idle transfer sessions
    // sit unused.
    std::thread::sleep(Duration::from_secs(65));

    let second = window.local.join("second.bin");
    write_file(&second, 3_000_000, OLD_TIME + 1);
    send(
        &mut window,
        SftpCommand::Upload {
            paths: vec![second.clone()],
            to: remote.clone(),
            remove_sources: false,
        },
    );
    let back = window.local.join("back");
    std::fs::create_dir_all(&back).unwrap();
    wait_done(&window, 120);
    clear_finished(&mut window);
    send(
        &mut window,
        SftpCommand::Download {
            from: remote,
            names: vec!["first.bin".to_owned(), "second.bin".to_owned()],
            to: Folder::from_local_path(&back).unwrap(),
            remove_sources: false,
        },
    );
    wait_done(&window, 120);
    assert!(std::fs::read(back.join("second.bin")).unwrap() == std::fs::read(&second).unwrap());
    let lost = log_lines_with(&window, "onnection");
    println!("connection lines after the idle minute: {lost:#?}");
}

/// Waits until the window's permissions change has ended and its folder was listed again.
///
/// @param window the window.
/// @param line the Log line the change ends with.
/// @return the snapshot.
fn wait_permissions_changed(window: &Window, line: &str) -> SftpSnapshot {
    wait_for(&window.handle, 180, line, |snapshot| {
        assert!(
            snapshot.error.is_none(),
            "the change failed: {:?}",
            snapshot.error
        );
        snapshot.permissions.is_none() && !snapshot.remote.loading && logged(snapshot, line)
    })
}

#[test]
#[ignore = "needs ~/.ssh/servers_rsa, ssh.exe and the cayhost-buondua server"]
fn the_remote_pane_shows_owners_and_changes_permissions() {
    let mut window = open_window(None, true);
    let remote = window.remote.clone();
    let root = remote.text();
    // One file, a tree of 300 files in three folders with a link to a folder outside it.
    remote_shell(&format!(
        "cd '{root}' && touch one.txt && chmod 600 one.txt && mkdir -p tree/a/b outside && \
         chmod 755 tree tree/a tree/a/b && chmod 700 outside && touch outside/keep.txt && \
         chmod 600 outside/keep.txt && for i in $(seq 1 100); do \
         touch tree/f-$i tree/a/f-$i tree/a/b/f-$i; done && \
         chmod 600 tree/f-* tree/a/f-* tree/a/b/f-* && ln -s ../outside tree/to-outside"
    ));
    // Deleting 300 files one by one through the window takes longer than it waits.
    let _clean_up = CleanUp {
        command: format!("rm -rf '{root}/tree' '{root}/outside'"),
    };

    // The listing session gives the login user's name as the owner, and the modes.
    let user = test_plan().destination().unwrap().user.clone();
    let entries = list_remote(&mut window, &remote);
    let one = entry(&entries, "one.txt");
    assert_eq!(one.owner.as_deref(), Some(user.as_str()));
    assert!(one.group.is_some() && one.uid.is_some() && one.gid.is_some());
    assert_eq!(one.permissions, Some(0o600));
    assert_eq!(one.permissions_text(), "rw-------");
    let tree = entry(&entries, "tree");
    assert_eq!(tree.owner.as_deref(), Some(user.as_str()));
    assert_eq!(tree.permissions, Some(0o755));

    // One file to 0640, read back with stat.
    send(
        &mut window,
        SftpCommand::ChangePermissions {
            folder: remote.clone(),
            names: vec!["one.txt".to_owned()],
            change: ModeChange::from_boxes(&boxes_of_mode(0o640)),
            recursive: None,
        },
    );
    let snapshot =
        wait_permissions_changed(&window, "Changed the permissions of one.txt to rw-r-----.");
    assert_eq!(remote_shell(&format!("stat -c %a '{root}/one.txt'")), "640");
    let listed = snapshot.remote.listing.unwrap();
    assert_eq!(
        entry(&listed.entries, "one.txt").permissions,
        Some(0o640),
        "the folder is listed again"
    );

    // Only files, inside the tree: every file changes; the folders, the link's target folder
    // and the file in it stay as they were.
    let started = Instant::now();
    send(
        &mut window,
        SftpCommand::ChangePermissions {
            folder: remote.clone(),
            names: vec!["tree".to_owned()],
            change: ModeChange::from_boxes(&boxes_of_mode(0o640)),
            recursive: Some(Scope::OnlyFiles),
        },
    );
    let line = format!("Changed the permissions of 300 items in {root}.");
    wait_permissions_changed(&window, &line);
    println!("changed 300 files in {:?}", started.elapsed());
    let changed = remote_shell(&format!(
        "find '{root}/tree' -type f -perm 640 | wc -l; find '{root}/tree' -type f ! -perm 640 | wc -l"
    ));
    assert_eq!(changed.split_whitespace().collect::<Vec<_>>(), ["300", "0"]);
    let unchanged = remote_shell(&format!(
        "cd '{root}' && stat -c %a tree tree/a tree/a/b outside outside/keep.txt"
    ));
    assert_eq!(
        unchanged.split_whitespace().collect::<Vec<_>>(),
        ["755", "755", "755", "700", "600"]
    );
}

/// Runs a shell command on the test server when a test ends, also after a failure: it gives
/// back rights or removes big trees, so the window deletes its test folder in time.
struct CleanUp {
    command: String,
}

impl Drop for CleanUp {
    fn drop(&mut self) {
        let _ = Command::new("ssh.exe")
            .args(["-o", "BatchMode=yes", HOST, self.command.as_str()])
            .output();
    }
}

#[test]
#[ignore = "needs ~/.ssh/servers_rsa, ssh.exe and the cayhost-buondua server"]
fn a_recursive_change_keeps_every_folder_readable() {
    let mut window = open_window(None, true);
    let remote = window.remote.clone();
    let root = remote.text();
    remote_shell(&format!(
        "cd '{root}' && mkdir -p site/sub/deeper && touch site/a site/sub/b site/sub/deeper/c && \
         chmod 755 site site/sub site/sub/deeper && chmod 644 site/a site/sub/b site/sub/deeper/c"
    ));
    let _clean_up = CleanUp {
        command: format!("chmod -R u+rwx '{root}/site'"),
    };
    list_remote(&mut window, &remote);
    let line = format!("Changed the permissions of 6 items in {root}.");

    // 0644 on files and folders: the folders lose their execute bit only after everything
    // inside was read and changed.
    send(
        &mut window,
        SftpCommand::ChangePermissions {
            folder: remote.clone(),
            names: vec!["site".to_owned()],
            change: ModeChange::from_boxes(&boxes_of_mode(0o644)),
            recursive: Some(Scope::FilesAndFolders),
        },
    );
    let snapshot = wait_permissions_changed(&window, &line);
    assert_eq!(remote_shell(&format!("stat -c %a '{root}/site'")), "644");
    let listed = snapshot.remote.listing.unwrap();
    assert_eq!(entry(&listed.entries, "site").permissions, Some(0o644));

    // The classic fix of a `chmod -R 644`: 0755 again; each folder gets its bits back before
    // it is read.
    send(
        &mut window,
        SftpCommand::ChangePermissions {
            folder: remote.clone(),
            names: vec!["site".to_owned()],
            change: ModeChange::from_boxes(&boxes_of_mode(0o755)),
            recursive: Some(Scope::FilesAndFolders),
        },
    );
    wait_for(&window.handle, 180, "the second change", |snapshot| {
        assert!(snapshot.error.is_none(), "{:?}", snapshot.error);
        snapshot.permissions.is_none()
            && !snapshot.remote.loading
            && snapshot
                .log
                .iter()
                .filter(|logged| logged.text == line)
                .count()
                == 2
    });
    let modes = remote_shell(&format!(
        "cd '{root}' && stat -c %a site site/a site/sub site/sub/b site/sub/deeper site/sub/deeper/c"
    ));
    assert_eq!(
        modes.split_whitespace().collect::<Vec<_>>(),
        ["755", "755", "755", "755", "755", "755"]
    );
}

#[test]
#[ignore = "needs ~/.ssh/servers_rsa, ssh.exe and the cayhost-buondua server"]
fn a_folder_the_owner_cannot_enter_is_reported_not_skipped() {
    let mut window = open_window(None, true);
    let remote = window.remote.clone();
    let root = remote.text();
    remote_shell(&format!(
        "cd '{root}' && mkdir -p site/closed && touch site/closed/inside.txt && \
         chmod 600 site/closed/inside.txt && chmod 755 site && chmod 600 site/closed"
    ));
    let _clean_up = CleanUp {
        command: format!("chmod -R u+rwx '{root}/site'"),
    };
    list_remote(&mut window, &remote);
    send(
        &mut window,
        SftpCommand::ChangePermissions {
            folder: remote.clone(),
            names: vec!["site".to_owned()],
            change: ModeChange {
                set: 0o002,
                clear: 0,
            },
            recursive: Some(Scope::FilesAndFolders),
        },
    );
    let snapshot = wait_for(&window.handle, 120, "the change's error", |snapshot| {
        snapshot.permissions.is_none() && snapshot.error.is_some()
    });
    let banner = snapshot.error.clone().unwrap();
    assert_eq!(
        banner.title,
        "Could not change the permissions of 1 of 2 items."
    );
    assert_eq!(banner.reason, "Permission denied.");
    let closed = format!("{root}/site/closed");
    assert!(logged(&snapshot, &format!("{closed}: Permission denied.")));
    assert_eq!(
        remote_shell(&format!(
            "chmod u+x '{closed}' && stat -c %a '{closed}/inside.txt'"
        )),
        "600"
    );
}

/// Starts another window of the test host on the window's engine and agent, with a places
/// store of its own (the host key is already in the window's `known_hosts`).
///
/// @param window the first test window.
/// @param places the store.
/// @param name a name for its folder of opened files' copies.
/// @return the handle, once its remote pane listed.
fn start_with_places(window: &Window, places: Places, name: &str) -> SftpHandle {
    let mut settings = test_settings(&window.known_hosts, None, true, window.local.join(name));
    settings.places = places;
    start_handle(&window._engine, &window.agent, settings).0
}

#[test]
#[ignore = "needs ~/.ssh/servers_rsa and the cayhost-buondua server"]
fn a_window_opens_at_the_last_folders_and_saves_them_when_it_closes() {
    let mut window = open_window(None, true);
    let remote = window.remote.clone();
    send(
        &mut window,
        SftpCommand::NewFolder {
            side: Side::Remote,
            folder: remote.clone(),
            name: "sub".to_owned(),
        },
    );
    list_remote(&mut window, &remote);
    std::fs::create_dir_all(window.local.join("sub")).unwrap();
    let host = penssh_core::places::host_key(&test_plan().target);
    let file = window.local.join("places.toml");
    let local_text = Folder::from_local_path(&window.local).unwrap().text();

    // The last folders of the host open instead of the login folder.
    let places = Places::open(Some(file.clone()));
    places
        .save_last_folders(&host, Some(&remote.text()), Some(&local_text))
        .unwrap();
    let mut second = start_with_places(&window, places, "second");
    let opened = wait_for(&second, 30, "both start folders", |snapshot| {
        snapshot
            .remote
            .listing
            .as_ref()
            .map(|listing| listing.folder.text())
            == Some(remote.text())
            && snapshot.local.listing.as_ref().is_some_and(|listing| {
                listing.folder.text().to_lowercase() == local_text.to_lowercase()
            })
    });
    assert!(opened.error.is_none(), "{:?}", opened.error);

    // The window goes to the sub folders; closing it saves them.
    let mut sub = remote.clone();
    sub.parts.push("sub".to_owned());
    second.send(SftpCommand::List {
        side: Side::Remote,
        folder: sub.clone(),
        kind: ListKind::Open,
    });
    let local_sub = Folder::from_local_path(&window.local.join("sub")).unwrap();
    second.send(SftpCommand::List {
        side: Side::Local,
        folder: local_sub.clone(),
        kind: ListKind::Open,
    });
    wait_for(&second, 30, "both sub folders", |snapshot| {
        snapshot
            .remote
            .listing
            .as_ref()
            .map(|listing| listing.folder.text())
            == Some(sub.text())
            && snapshot.local.listing.as_ref().is_some_and(|listing| {
                listing.folder.text().to_lowercase() == local_sub.text().to_lowercase()
            })
    });
    drop(second);
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let saved = Places::open(Some(file.clone())).last_folders(&host);
        if saved.remote.as_deref() == Some(sub.text().as_str()) {
            assert_eq!(
                saved.local.map(|path| path.to_lowercase()),
                Some(local_sub.text().to_lowercase())
            );
            break;
        }
        assert!(Instant::now() < deadline, "the last folders were not saved");
        std::thread::sleep(Duration::from_millis(100));
    }

    // A last folder that is gone: a Log line, no banner, and the login folder opens.
    let gone = format!("{}/gone", remote.text());
    let places = Places::open(Some(file));
    places.save_last_folders(&host, Some(&gone), None).unwrap();
    let third = start_with_places(&window, places, "third");
    let snapshot = wait_for(
        &third,
        30,
        "the Log line and the login folder",
        |snapshot| {
            snapshot.remote.listing.is_some()
                && snapshot
                    .log
                    .iter()
                    .any(|line| line.text.starts_with("Could not open the last folder"))
        },
    );
    let line = snapshot
        .log
        .iter()
        .find(|line| line.text.starts_with("Could not open the last folder"))
        .unwrap();
    assert_eq!(
        line.text,
        format!("Could not open the last folder {gone}: No such file or folder.")
    );
    let folder = snapshot.remote.listing.unwrap().folder;
    assert_eq!(folder.text(), parent_of(&parent_of(&remote.text())));
    assert!(snapshot.error.is_none(), "{:?}", snapshot.error);
    drop(third);
}

/// Gives the seconds since a start.
///
/// @param started the start.
/// @return the seconds.
fn seconds_since(started: Instant) -> f64 {
    started.elapsed().as_secs_f64()
}

#[test]
#[ignore = "needs ~/.ssh/servers_rsa and the cayhost-buondua server"]
fn prints_the_time_of_walking_listing_and_making_a_tree_of_200_folders() {
    let window = open_window(None, true);
    let root = window.remote.text();
    // tree/: 10 folders of 20 folders, a small file in each of those; links/: 40 links to one
    // file.
    remote_shell(&format!(
        "cd '{root}' && mkdir -p tree links && for a in $(seq 1 10); do for b in $(seq 1 20); do \
         mkdir -p tree/a$a/b$b && echo x > tree/a$a/b$b/f.txt; done; done && echo x > \
         links/target.txt && for c in $(seq 1 40); do ln -s target.txt links/l$c; done"
    ));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let live = connect_live(&window, &runtime);
    let handle = live.handles.last().unwrap().clone();
    runtime.block_on(async {
        let sftp = Arc::new(pipelined::open_session(&handle).await.unwrap());

        let started = Instant::now();
        let walked = walk::walk_remote(&sftp, &format!("{root}/tree")).await;
        let walk_seconds = seconds_since(started);
        let folders: Vec<Vec<String>> = walked
            .entries
            .iter()
            .filter(|entry| matches!(entry.kind, WalkKind::Folder { .. }))
            .map(|entry| entry.relative.clone())
            .collect();
        assert_eq!(folders.len(), 211, "tree, 10 and 200 folders");
        assert_eq!(walked.totals(), (200, 400));
        for (index, entry) in walked.entries.iter().enumerate() {
            if let Some((_, parent)) = entry.relative.split_last()
                && !parent.is_empty()
            {
                assert!(
                    walked.entries[..index]
                        .iter()
                        .any(|before| before.relative.as_slice() == parent),
                    "{:?} comes after its folder",
                    entry.relative
                );
            }
        }

        let started = Instant::now();
        let listed = remote::list(&sftp, &format!("{root}/links")).await.unwrap();
        let list_seconds = seconds_since(started);
        assert_eq!(listed.len(), 41);
        for entry in listed.iter().filter(|entry| entry.name != "target.txt") {
            assert_eq!(entry.link_target.as_deref(), Some("target.txt"));
            assert!(!entry.link_to_folder);
        }

        // The same folders again under made/.
        let made: Vec<(Vec<String>, String)> = folders
            .iter()
            .map(|relative| {
                let mut path = format!("{root}/made");
                for part in &relative[1..] {
                    path.push('/');
                    path.push_str(part);
                }
                (relative.clone(), path)
            })
            .collect();
        let started = Instant::now();
        let failed = pipelined::make_remote_folders(&sftp, &made).await;
        let make_seconds = seconds_since(started);
        assert!(failed.is_empty(), "{failed:?}");
        let times: Vec<(String, i64)> = made
            .iter()
            .rev()
            .map(|(_, path)| (path.clone(), OLD_SIGNED))
            .collect();
        let started = Instant::now();
        pipelined::set_remote_folder_times(&sftp, &times).await;
        let times_seconds = seconds_since(started);
        for (_, path) in [&made[0], &made[made.len() - 1]] {
            let attributes = sftp.metadata(path.as_str()).await.unwrap();
            assert_eq!(attributes.mtime.map(u64::from), Some(OLD_TIME), "{path}");
        }
        println!(
            "211 folders: walk {walk_seconds:.2} s, make {make_seconds:.2} s, times \
             {times_seconds:.2} s; a folder of 40 links listed in {list_seconds:.2} s"
        );
    });
    drop(handle);
    drop(live);
    drop(runtime);
    remote_shell(&format!(
        "rm -rf '{root}/tree' '{root}/made' '{root}/links'"
    ));
}
