//! Real transfers (docs/spec.md, Milestone 7, Tests) through a whole SFTP window's task, the way
//! the app drives it: commands in, snapshots out.
//!
//! Run with `cargo test -p penssh-core --test transfer_real -- --ignored --test-threads=1
//! --nocapture`. The tests unlock `~/.ssh/servers_rsa` in the built-in agent and connect to
//! `cayhost-buondua` from `~/.ssh/config`. They work only in `~/tmp/penssh-test-<random>` on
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

use penssh_core::agent::{AgentCommand, KeyAgent};
use penssh_core::engine::{Engine, QUIT_WAIT};
use penssh_core::entry::Entry;
use penssh_core::sftp::{Folder, ListKind, SftpCommand, SftpHandle, SftpSnapshot};
use penssh_core::ssh::connect::{self, Attempt, Live};
use penssh_core::ssh::plan::{self, LoginPlan, Plan};
use penssh_core::ssh::{Answers, Prompt, PromptAnswer, Settings, SharedAnswers, Talk};
use penssh_core::transfer::conflict::ClashAnswer;
use penssh_core::transfer::queue::RowState;
use penssh_core::transfer::tar_stream::{self, StreamEnd, StreamFile};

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
                local: false,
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
                "timed out waiting for {what}; rows {:?}; log {log:#?}",
                snapshot.queue
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The settings of a test window.
///
/// @param known_hosts the temporary `known_hosts` file.
/// @param settings_file a `settings.toml` for the window, or None for the defaults.
/// @param tar_stream use the tar stream when the server has tar.
/// @return the settings.
fn test_settings(known_hosts: &Path, settings_file: Option<PathBuf>, tar_stream: bool) -> Settings {
    Settings {
        known_hosts: known_hosts.to_path_buf(),
        credentials: false,
        home: penssh_core::paths::home_dir(),
        settings_file,
        tar_stream,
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
    let mut agent = KeyAgent::start_with_pipe(&engine, None, &pipe, Arc::new(|| {}));
    agent.send(AgentCommand::AddAndUnlock(ssh_dir.join("servers_rsa")));
    let deadline = Instant::now() + Duration::from_secs(20);
    while agent.snapshot().unlocked_count() != 1 {
        assert!(Instant::now() < deadline, "servers_rsa did not unlock");
        std::thread::sleep(Duration::from_millis(100));
    }
    let known_hosts = std::env::temp_dir().join(format!("penssh-test-known-hosts-{id}"));
    let settings = test_settings(&known_hosts, settings_file, tar_stream);
    let (mut handle, home) = start_handle(&engine, &agent, settings);
    let mut tmp = home;
    tmp.parts.push("tmp".to_owned());
    let name = format!("penssh-test-{id}");
    handle.send(SftpCommand::NewFolder {
        local: false,
        folder: tmp.clone(),
        name: name.clone(),
    });
    let mut remote = tmp;
    remote.parts.push(name);
    let local = std::env::temp_dir().join(format!("penssh-test-transfer-{id}"));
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
        local: false,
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
    wait_for(&window.handle, seconds, "all rows done", |snapshot| {
        assert!(
            snapshot
                .queue
                .iter()
                .all(|row| row.state != RowState::Failed),
            "a row failed: {:?}",
            snapshot.queue
        );
        !snapshot.queue.is_empty() && snapshot.queue.iter().all(|row| row.state == RowState::Done)
    })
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
    let big = window.local.join("big.bin");
    write_file(&big, BIG, OLD_TIME);
    let remote = window.remote.clone();
    send(
        &mut window,
        SftpCommand::Upload {
            paths: vec![big],
            to: remote.clone(),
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
        log.contains(&"Upload many/ as a tar stream (500 files, 9.8 MB)"),
        "{log:#?}"
    );
    assert!(
        log.iter()
            .any(|line| line.starts_with("Done the tar stream of many/ in ")),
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
            .all(|line| !line.text.contains("tar stream"))
    );
    println!(
        "500 x 20 KiB  tar stream {tar_seconds:.1} s, one by one with parallel = 1 \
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
    let settings = test_settings(&window.known_hosts, None, true);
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
        },
    );
    wait_done(&window, 60);

    // A newer keep.txt and a new other.txt, straight into tar.
    let newer = window.local.join("newer");
    std::fs::create_dir_all(&newer).unwrap();
    std::fs::write(newer.join("keep.txt"), b"new content").unwrap();
    std::fs::write(newer.join("other.txt"), b"other").unwrap();
    let files = vec![
        StreamFile {
            relative: vec!["keep.txt".to_owned()],
            source: newer.join("keep.txt").display().to_string(),
            size: 11,
            modified: Some(OLD_SIGNED),
        },
        StreamFile {
            relative: vec!["other.txt".to_owned()],
            source: newer.join("other.txt").display().to_string(),
            size: 5,
            modified: Some(OLD_SIGNED),
        },
    ];
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let live = connect_live(&window, &runtime);
    let handle = live.handles.last().unwrap().clone();
    let result = runtime.block_on(tar_stream::send(
        &handle,
        &remote.text(),
        Vec::new(),
        files,
        Arc::new(AtomicU64::new(0)),
        std::future::pending(),
    ));
    drop(handle);
    drop(live);
    drop(runtime);
    let StreamEnd::Failed(reason) = result.end else {
        panic!("tar must fail on the kept file: {:?}", result.end);
    };
    println!("tar said: {reason}");
    assert!(reason.contains("keep.txt"), "{reason}");
    let listed = list_remote(&mut window, &remote);
    assert_eq!(entry(&listed, "keep.txt").size, 3, "the old file stays");
    assert_eq!(entry(&listed, "other.txt").size, 5);
    assert_eq!(entry(&listed, "other.txt").modified, Some(OLD_SIGNED));
}

#[test]
#[ignore = "needs ~/.ssh/servers_rsa and the cayhost-buondua server"]
fn quitting_during_transfers_leaves_no_part_file() {
    let mut window = open_window(None, true);
    let remote = window.remote.clone();
    let big = window.local.join("big.bin");
    write_file(&big, BIG, OLD_TIME);
    send(
        &mut window,
        SftpCommand::Upload {
            paths: vec![big],
            to: remote.clone(),
        },
    );
    wait_done(&window, 600);

    // The app quits: a window of its own engine is dropped, then the engine, while an upload
    // and a download run.
    let engine = Engine::start().unwrap();
    let (mut handle, _) = start_handle(
        &engine,
        &window.agent,
        test_settings(&window.known_hosts, None, true),
    );
    let second = window.local.join("second.bin");
    write_file(&second, BIG, OLD_TIME);
    let down = window.local.join("down");
    std::fs::create_dir_all(&down).unwrap();
    handle.send(SftpCommand::Upload {
        paths: vec![second],
        to: remote.clone(),
    });
    handle.send(SftpCommand::Download {
        from: remote.clone(),
        names: vec!["big.bin".to_owned()],
        to: Folder::from_local_path(&down).unwrap(),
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

    let local_left: Vec<_> = std::fs::read_dir(&down)
        .unwrap()
        .filter_map(Result::ok)
        .map(|item| item.file_name())
        .collect();
    assert!(local_left.is_empty(), "{local_left:?}");
    let listed = list_remote(&mut window, &remote);
    let names: Vec<&str> = listed.iter().map(|entry| entry.name.as_str()).collect();
    assert_eq!(names, ["big.bin"]);
}
