//! Real deletes on the server (docs/spec.md, Milestone 16, "Tests"): through a whole SFTP
//! window's task (commands in, snapshots out) and through the delete engine on a connection of
//! its own (to force SFTP and to time each way).
//!
//! Run with `cargo test -p penssh-core --features test-hooks --test delete_real -- --ignored
//! --test-threads=1 --nocapture`. The tests unlock `~/.ssh/servers_rsa` in the built-in agent and
//! connect to `cayhost-buondua` from `~/.ssh/config`. They delete only in
//! `~/tmp/penssh-test-<random>` on the server, which they create and remove (with `ssh.exe`);
//! the safety rules against the real home folder are checked with the check functions alone,
//! never with anything that deletes.

#![expect(
    clippy::unwrap_used,
    clippy::panic,
    clippy::print_stdout,
    reason = "the helpers of a test stop it on the first failure; timings go to the output"
)]

use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use penssh_core::agent::{AgentCommand, KeyAgent, LockAfter};
use penssh_core::archive::remote::Server;
use penssh_core::archive::{ArchiveTools, ToolSet};
use penssh_core::delete::{self, DeleteDone};
use penssh_core::engine::Engine;
use penssh_core::jobs::progress::JobProgress;
use penssh_core::places::{Places, PlacesData};
use penssh_core::sftp::{Folder, ListKind, SftpCommand, SftpSnapshot, Side};
use penssh_core::ssh::connect::{self, Attempt, Live};
use penssh_core::ssh::plan::{self, LoginPlan, Plan};
use penssh_core::ssh::{Answers, Settings, SharedAnswers, Talk};
use penssh_core::transfer::queue::{QueueRow, RowIcon, RowState};

mod real_server;

use real_server::{
    Window, below, open_window, quoted, remote_shell, run_done, wait_finished, wait_for,
};

/// The server the tests work on.
const HOST: &str = "cayhost-buondua";

/// The hostile names, each deleted as an item of its own. `x; rm -rf ~` of the spec is
/// written `x; touch pwned`: a quoting bug then leaves a `pwned` file, never deletes the home
/// folder.
const HOSTILE: [&str; 11] = [
    "a'b",
    "-rf",
    "x; touch pwned",
    "$(touch pwned)",
    "`touch pwned`",
    "a\\",
    "x\\'; touch pwned; #",
    "\u{2019}; touch pwned; \u{2019}",
    "*",
    "--",
    "\u{1ea2}nh \u{fc}ber",
];

/// Runs a command on the test server with `ssh.exe`, with text on its standard input.
///
/// @param command the command.
/// @param input the text.
/// @return its output, trimmed.
fn remote_shell_with_input(command: &str, input: &str) -> String {
    let mut child = Command::new("ssh.exe")
        .args(["-o", "BatchMode=yes", HOST, command])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "ssh {command} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

/// Makes `<test folder>/<name>` with `folders` folders of `files` empty files each.
///
/// @param window the window.
/// @param name the tree's name.
/// @param folders the folders.
/// @param files the files in each.
/// @return the entries in all, the tree itself included.
fn make_tree(window: &Window, name: &str, folders: usize, files: usize) -> u64 {
    remote_shell(&format!(
        "cd {} && mkdir {name} && cd {name} && for d in $(seq 1 {folders}); do mkdir d$d && \
         (cd d$d && touch $(seq -f f%g 1 {files})); done",
        quoted(window)
    ));
    u64::try_from(folders * (files + 1) + 1).unwrap()
}

/// Opens a window, waits until the server's tools are known and lists the test folder.
///
/// @return the window and the tools.
fn ready_window() -> (Window, ToolSet) {
    let mut window = open_window("delete");
    let snapshot = wait_for(&window.handle, 30, "the tools probe", |snapshot| {
        snapshot.archive_tools != ArchiveTools::Unknown
    });
    let ArchiveTools::Found(tools) = snapshot.archive_tools else {
        panic!("the server runs no commands");
    };
    let folder = window.remote.clone();
    list(&mut window, &folder, 0);
    (window, tools)
}

/// Lists a folder in the remote pane and waits until it shows a number of entries.
///
/// @param window the window.
/// @param folder the folder.
/// @param entries the entries it holds now.
fn list(window: &mut Window, folder: &Folder, entries: usize) {
    window.handle.send(SftpCommand::List {
        side: Side::Remote,
        folder: folder.clone(),
        kind: ListKind::Open,
    });
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let snapshot = window.handle.snapshot();
        let shown = snapshot.remote.listing.as_ref().map(|listing| {
            let names: Vec<&str> = listing
                .entries
                .iter()
                .map(|entry| entry.name.as_str())
                .collect();
            (listing.folder.text(), names)
        });
        if shown.as_ref().is_some_and(|(shown_folder, names)| {
            *shown_folder == folder.text() && names.len() == entries && !snapshot.remote.busy
        }) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "the listing of {} with {entries} entries; shown {shown:?}, busy {}",
            folder.text(),
            snapshot.remote.busy
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Sends a remote Delete of names of a folder.
///
/// @param window the window.
/// @param folder the folder.
/// @param names the names.
fn send_delete(window: &mut Window, folder: &Folder, names: &[&str]) {
    window.handle.send(SftpCommand::Delete {
        side: Side::Remote,
        folder: folder.clone(),
        names: names.iter().map(|name| (*name).to_owned()).collect(),
    });
}

/// The last delete row of a snapshot.
///
/// @param snapshot the snapshot.
/// @return the row, if any.
fn delete_row(snapshot: &SftpSnapshot) -> Option<QueueRow> {
    snapshot
        .queue
        .iter()
        .rev()
        .find(|row| row.icon == RowIcon::Delete)
        .cloned()
}

/// Waits until the last delete row ended and gives it with the snapshot.
///
/// @param window the window.
/// @param seconds how long to wait.
/// @return the row and the snapshot.
fn wait_delete_ended(window: &Window, seconds: u64) -> (QueueRow, SftpSnapshot) {
    let snapshot = wait_for(
        &window.handle,
        seconds,
        "the delete row to end",
        |snapshot| {
            delete_row(snapshot).is_some_and(|row| {
                matches!(
                    row.state,
                    RowState::Done | RowState::Failed | RowState::Cancelled
                )
            })
        },
    );
    (delete_row(&snapshot).unwrap(), snapshot)
}

/// Clears the finished rows and waits for an empty queue.
///
/// @param window the window.
fn clear(window: &mut Window) {
    window.handle.send(SftpCommand::ClearFinished);
    wait_for(&window.handle, 10, "an empty queue", |snapshot| {
        snapshot.queue.is_empty()
    });
}

/// The Log of a snapshot.
///
/// @param snapshot the snapshot.
/// @return its lines.
fn log_of(snapshot: &SftpSnapshot) -> Vec<String> {
    snapshot.log.iter().map(|line| line.text.clone()).collect()
}

/// Tells whether a path under the test folder exists on the server.
///
/// @param window the window.
/// @param relative the path under the test folder (a plain shell word).
/// @return true when it exists (also as a broken link).
fn exists(window: &Window, relative: &str) -> bool {
    remote_shell(&format!(
        "if [ -e {0}/{relative} ] || [ -L {0}/{relative} ]; then echo yes; else echo no; fi",
        quoted(window)
    )) == "yes"
}

/// The processes of a delete still running on the server: its script (`penssh-try-` in its
/// command line) and any `rm` on a path in the test folder (an orphaned `rm` has no
/// `penssh-try-` in its own command line).
///
/// @param window the window.
/// @return how many.
fn running_deletes(window: &Window) -> usize {
    remote_shell(&format!(
        "ps -eo args | grep -c -e '[p]enssh-try-' -e '[r]m .*{}' || true",
        window.remote.text()
    ))
    .parse()
    .unwrap_or(0)
}

/// Counts the entries left of a tree in the test folder twice, 3 s apart, and checks that
/// nothing deletes them any more.
///
/// @param window the window.
/// @param name the tree's name.
/// @return how many entries are left.
fn left_and_still(window: &Window, name: &str) -> usize {
    let count = || -> usize {
        remote_shell(&format!(
            "find {}/{name} 2>/dev/null | wc -l",
            quoted(window)
        ))
        .parse()
        .unwrap()
    };
    let first = count();
    std::thread::sleep(Duration::from_secs(3));
    let second = count();
    assert_eq!(first, second, "something still deletes {name}");
    second
}

/// Checks that no `pwned` file was made in the test folder or the home folder, and that the
/// canary file next to the victims is still there.
///
/// @param window the window.
fn nothing_else_touched(window: &Window) {
    assert_eq!(
        remote_shell(&format!(
            "find {} -name pwned | wc -l; ls ~/pwned 2>/dev/null | wc -l",
            quoted(window)
        )),
        "0\n0"
    );
    assert!(exists(window, "canary.txt"), "the canary is still there");
}

/// The test's own connection to the server, for the engine alone.
struct Direct {
    runtime: tokio::runtime::Runtime,
    live: Live,
    _agent: KeyAgent,
    _engine: Engine,
}

impl Direct {
    /// Connects outside the window, with the window's `known_hosts` (its host key is trusted).
    ///
    /// @param window the window.
    /// @return the connection.
    fn connect(window: &Window) -> Direct {
        let ssh_dir = penssh_core::paths::ssh_dir().unwrap();
        let engine = Engine::start().unwrap();
        let id = penssh_core::profiles::new_id(&[]);
        let pipe = format!(r"\\.\pipe\penssh-test-delete-direct-{id}");
        let mut agent =
            KeyAgent::start_with_pipe(&engine, LockAfter::default(), &pipe, None, Arc::new(|| {}));
        agent.send(AgentCommand::AddAndUnlock(ssh_dir.join("servers_rsa")));
        let deadline = Instant::now() + Duration::from_secs(20);
        while agent.snapshot().unlocked_count() != 1 {
            assert!(Instant::now() < deadline, "servers_rsa did not unlock");
            std::thread::sleep(Duration::from_millis(100));
        }
        let settings = Settings {
            known_hosts: window.known_hosts.clone(),
            credentials: false,
            home: penssh_core::paths::home_dir(),
            settings_file: None,
            tar_stream: false,
            journal: None,
            edit_temp: None,
            open_copies: false,
            places: Places::in_memory(PlacesData::default()),
        };
        let answers: SharedAnswers = Arc::new(Mutex::new(Answers::default()));
        let (sender, _events) = tokio::sync::mpsc::unbounded_channel();
        let talk = Talk::new(sender, 1);
        let keys = agent.keys();
        let plan = test_plan();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let attempt = Attempt {
            plan: &plan,
            settings: &settings,
            agent: &keys,
            answers: &answers,
            talk: &talk,
        };
        let live = match runtime.block_on(connect::connect(&attempt)) {
            Ok(live) => live,
            Err(failure) => panic!("could not connect: {}", failure.reason),
        };
        Direct {
            runtime,
            live,
            _agent: agent,
            _engine: engine,
        }
    }

    /// The connection as a job sees it, with chosen tools.
    ///
    /// @param tools the tools the engine may use.
    /// @return the server.
    fn server(&self, tools: ArchiveTools) -> Server {
        Server {
            handle: self.live.handles.last().unwrap().clone(),
            sftp: self.live.sftp.clone(),
            home: self.live.home.as_deref().map(Folder::from_remote_path),
            tools,
        }
    }

    /// Deletes paths with the engine and gives what it did and how long it took.
    ///
    /// @param tools the tools the engine may use (`NoCommands` forces SFTP).
    /// @param paths the full paths.
    /// @return the outcome, the seconds and the progress.
    fn delete(
        &self,
        tools: ArchiveTools,
        paths: &[String],
    ) -> (Result<DeleteDone, String>, f64, JobProgress) {
        let server = self.server(tools);
        let progress = JobProgress::default();
        let started = Instant::now();
        let result = self
            .runtime
            .block_on(delete::remote::delete(&server, paths, tools, &progress))
            .map_err(|error| format!("{error:?}"));
        (result, started.elapsed().as_secs_f64(), progress)
    }
}

/// The plan for `cayhost-buondua`, logging in with the unlocked key only.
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

#[test]
#[ignore = "needs ~/.ssh/servers_rsa and the cayhost-buondua server"]
fn the_probe_finds_rm_and_find_and_touches_nothing() {
    let (window, tools) = ready_window();
    println!(
        "probe: rm {} find {} rm-v {} rm-one-fs {}",
        tools.rm, tools.find, tools.rm_verbose, tools.rm_one_fs
    );
    assert!(tools.rm && tools.find && tools.rm_verbose);
    let shells =
        remote_shell("for s in fish zsh csh; do command -v $s; done; echo \"login $SHELL\"");
    println!("shells on the server: {}", shells.replace('\n', ", "));
    // The probe ran with no path: the test folder is as it was made, empty.
    assert_eq!(
        remote_shell(&format!("ls -A {} | wc -l", quoted(&window))),
        "0"
    );
}

#[test]
#[ignore = "needs ~/.ssh/servers_rsa and the cayhost-buondua server"]
fn a_big_folder_goes_with_rm_and_over_sftp() {
    let (mut window, tools) = ready_window();
    assert!(tools.rm);
    let folder = window.remote.clone();

    // With rm: a job row whose count reaches the total from find.
    let entries = make_tree(&window, "big", 100, 100);
    list(&mut window, &folder, 1);
    let started = Instant::now();
    send_delete(&mut window, &folder, &["big"]);
    let (row, snapshot) = wait_delete_ended(&window, 300);
    let rm_seconds = started.elapsed().as_secs_f64();
    assert_eq!(
        row.state,
        RowState::Done,
        "{row:?} {:#?}",
        log_of(&snapshot)
    );
    assert_eq!(row.files_total, usize::try_from(entries).unwrap());
    assert_eq!(
        row.name,
        format!("Delete big/ in {} (10 101 items)", folder.text())
    );
    assert!(!exists(&window, "big"));
    assert!(
        log_of(&snapshot)
            .iter()
            .any(|line| line.starts_with("Done deleting big/ in ")
                && line.ends_with("(10 101 items)")),
        "{:#?}",
        log_of(&snapshot)
    );
    clear(&mut window);

    // The same tree over SFTP, pipelined.
    let direct = Direct::connect(&window);
    make_tree(&window, "big", 100, 100);
    let path = below(&window, "big").text();
    let (result, sftp_seconds, _) = direct.delete(ArchiveTools::NoCommands, &[path]);
    let done = result.unwrap();
    assert!(done.failures.is_empty(), "{done:?}");
    assert_eq!(done.deleted, Some(entries));
    assert!(!exists(&window, "big"));

    // The old way, one awaited request at a time, on a tree of 1 010 entries.
    make_tree(&window, "small", 10, 100);
    let small = below(&window, "small").text();
    let one_by_one = direct.runtime.block_on(async {
        let sftp = &direct.live.sftp;
        let started = Instant::now();
        for folder in 1..=10 {
            for file in 1..=100 {
                sftp.remove_file(format!("{small}/d{folder}/f{file}"))
                    .await
                    .unwrap();
            }
            sftp.remove_dir(format!("{small}/d{folder}")).await.unwrap();
        }
        sftp.remove_dir(small.clone()).await.unwrap();
        started.elapsed().as_secs_f64()
    });
    println!(
        "10 101 entries: rm job {rm_seconds:.1} s, SFTP pipelined {sftp_seconds:.1} s; 1 011 \
         entries one request at a time {one_by_one:.1} s (about {:.0} s for 10 101)",
        one_by_one * 10_101.0 / 1_011.0
    );
    assert!(sftp_seconds < one_by_one * 10_101.0 / 1_011.0);
}

#[test]
#[ignore = "needs ~/.ssh/servers_rsa and the cayhost-buondua server"]
fn hostile_names_go_and_nothing_else_is_touched() {
    let (mut window, tools) = ready_window();
    assert_eq!(remote_shell("ls -A ~ | grep -c '^pwned$' || true"), "0");
    remote_shell(&format!(
        "cd {} && echo canary > canary.txt && mkdir rm-folders rm-files sftp-files quick",
        quoted(&window)
    ));
    // Each name as a folder (a job row with rm) and as a file (rm and SFTP by the engine, and
    // the window's quick delete); a keeper file stays in each folder.
    let mut names = HOSTILE.join("\n");
    names.push('\n');
    remote_shell_with_input(
        &format!(
            "cd {} && touch rm-folders/keep rm-files/keep sftp-files/keep quick/keep && while \
             IFS= read -r n; do mkdir -- \"rm-folders/$n\" && touch -- \"rm-folders/$n/in\" \
             \"rm-files/$n\" \"sftp-files/$n\" \"quick/$n\"; done",
            quoted(&window)
        ),
        &names,
    );
    // A name with a line break, made with printf.
    remote_shell(&format!(
        "cd {} && touch \"rm-files/$(printf 'line\\nbreak')\" \"sftp-files/$(printf \
         'line\\nbreak')\"",
        quoted(&window)
    ));
    let base = quoted(&window);
    let count = |sub: &str| {
        remote_shell(&format!("ls -A {base}/{sub} | wc -l"))
            .parse::<usize>()
            .unwrap()
    };
    assert_eq!(count("rm-folders"), HOSTILE.len() + 1);

    // Folders: a job row with the server's rm.
    let rm_folders = below(&window, "rm-folders");
    list(&mut window, &rm_folders, HOSTILE.len() + 1);
    send_delete(&mut window, &rm_folders, &HOSTILE);
    let (row, snapshot) = wait_delete_ended(&window, 120);
    assert_eq!(
        row.state,
        RowState::Done,
        "{row:?} {:#?}",
        log_of(&snapshot)
    );
    assert_eq!(count("rm-folders"), 1, "only keep is left");
    nothing_else_touched(&window);
    clear(&mut window);

    // Files with the engine and rm (the line break goes over SFTP in the same delete).
    let direct = Direct::connect(&window);
    let mut file_names: Vec<String> = HOSTILE.iter().map(|name| (*name).to_owned()).collect();
    file_names.push("line\nbreak".to_owned());
    let test = window.remote.clone();
    let paths = |sub: &str| -> Vec<String> {
        let mut folder = test.clone();
        folder.parts.push(sub.to_owned());
        file_names.iter().map(|name| folder.path_of(name)).collect()
    };
    let (result, _, _) = direct.delete(ArchiveTools::Found(tools), &paths("rm-files"));
    let done = result.unwrap();
    assert!(done.failures.is_empty(), "{done:?}");
    assert_eq!(count("rm-files"), 1);
    nothing_else_touched(&window);

    // Files over SFTP alone.
    let (result, _, _) = direct.delete(ArchiveTools::NoCommands, &paths("sftp-files"));
    assert!(result.unwrap().failures.is_empty());
    assert_eq!(count("sftp-files"), 1);
    nothing_else_touched(&window);

    // Files in the window: the quick delete (no row).
    let quick = below(&window, "quick");
    list(&mut window, &quick, HOSTILE.len() + 1);
    send_delete(&mut window, &quick, &HOSTILE);
    wait_for(&window.handle, 60, "the quick delete", |snapshot| {
        !snapshot.remote.busy
            && snapshot
                .remote
                .listing
                .as_ref()
                .is_some_and(|listing| listing.entries.len() == 1)
    });
    assert!(window.handle.snapshot().queue.is_empty(), "no row");
    assert_eq!(count("quick"), 1);
    nothing_else_touched(&window);
}

#[test]
#[ignore = "needs ~/.ssh/servers_rsa and the cayhost-buondua server"]
fn a_link_is_deleted_as_a_link_and_its_folder_keeps_its_files() {
    let (mut window, _) = ready_window();
    remote_shell(&format!(
        "cd {} && mkdir -p outside victims/inner && touch outside/a outside/b && ln -s ../outside \
         victims/to-outside && ln -s ../../outside victims/inner/to-outside && ln -s ../outside \
         victims/sftp-link",
        quoted(&window)
    ));
    let victims = below(&window, "victims");
    list(&mut window, &victims, 3);
    let delete = SftpCommand::Delete {
        side: Side::Remote,
        folder: victims.clone(),
        names: vec!["to-outside".to_owned(), "inner".to_owned()],
    };
    let row = run_done(&mut window, delete, 60);
    assert_eq!(row.icon, RowIcon::Delete);
    assert!(!exists(&window, "victims/to-outside") && !exists(&window, "victims/inner"));
    assert_eq!(
        remote_shell(&format!("ls {}/outside | wc -l", quoted(&window))),
        "2"
    );
    let direct = Direct::connect(&window);
    let (result, _, _) = direct.delete(ArchiveTools::NoCommands, &[victims.path_of("sftp-link")]);
    assert!(result.unwrap().failures.is_empty());
    assert!(!exists(&window, "victims/sftp-link"));
    assert_eq!(
        remote_shell(&format!("ls {}/outside | wc -l", quoted(&window))),
        "2"
    );
}

#[test]
#[ignore = "needs ~/.ssh/servers_rsa and the cayhost-buondua server"]
fn cancel_stops_rm_and_leaves_the_rest() {
    let (mut window, _) = ready_window();
    let folder = window.remote.clone();
    make_tree(&window, "big", 1000, 300);
    list(&mut window, &folder, 1);
    send_delete(&mut window, &folder, &["big"]);
    let running = wait_for(&window.handle, 120, "the delete to run", |snapshot| {
        delete_row(snapshot).is_some_and(|row| row.state == RowState::Running && row.files_done > 0)
    });
    let id = delete_row(&running).unwrap().id;
    window.handle.send(SftpCommand::CancelRow { row: id });
    let (row, snapshot) = wait_delete_ended(&window, 60);
    println!("cancelled row: {} · {}", row.name, row.note);
    assert_eq!(
        row.state,
        RowState::Cancelled,
        "{row:?} {:#?}",
        log_of(&snapshot)
    );
    assert!(row.note.contains("stopped after "), "{}", row.note);
    // The Log line comes once the job's task ended (rm was stopped).
    let ended = wait_for(&window.handle, 30, "the Cancelled line", |snapshot| {
        log_of(snapshot).iter().any(|line| {
            line.starts_with("Cancelled Delete big/ in ")
                && line.ends_with(" What was deleted stays deleted.")
        })
    });
    println!(
        "cancelled row after its task ended: {}",
        delete_row(&ended).unwrap().note
    );
    assert_eq!(running_deletes(&window), 0, "no rm of the delete is left");
    let left = left_and_still(&window, "big");
    println!("left after Cancel: {left} of 301 001 entries");
    assert!(left > 0, "part of the tree is left");
}

#[test]
#[ignore = "needs ~/.ssh/servers_rsa and the cayhost-buondua server"]
fn a_file_that_may_not_go_fails_the_row_and_the_rest_is_deleted() {
    let (mut window, _) = ready_window();
    let folder = window.remote.clone();
    remote_shell(&format!(
        "cd {} && mkdir -p top/ro other && touch top/ro/f.txt top/g.txt other/h.txt && chmod 555 \
         top/ro",
        quoted(&window)
    ));
    list(&mut window, &folder, 2);
    send_delete(&mut window, &folder, &["top", "other"]);
    let snapshot = wait_finished(&window, 60);
    let row = delete_row(&snapshot).unwrap();
    remote_shell(&format!("chmod 755 {}/top/ro", quoted(&window)));
    assert_eq!(row.state, RowState::Failed, "{row:?}");
    assert_eq!(
        row.note,
        "on the server · 1 of 2 items failed: top/ro/f.txt: Permission denied"
    );
    assert!(row.buttons.is_empty());
    assert!(!exists(&window, "other") && !exists(&window, "top/g.txt"));
    assert!(exists(&window, "top/ro/f.txt"));
    let log = log_of(&snapshot);
    assert!(
        log.iter()
            .any(|line| line == &format!("{}/ro/f.txt: Permission denied", folder.path_of("top"))),
        "{log:#?}"
    );
}

#[test]
#[ignore = "needs ~/.ssh/servers_rsa and the cayhost-buondua server"]
fn a_lost_connection_fails_the_row_and_says_rm_may_still_run() {
    let (mut window, _) = ready_window();
    let folder = window.remote.clone();
    make_tree(&window, "big", 1000, 300);
    list(&mut window, &folder, 1);
    send_delete(&mut window, &folder, &["big"]);
    wait_for(&window.handle, 120, "the delete to run", |snapshot| {
        delete_row(snapshot).is_some_and(|row| row.state == RowState::Running && row.files_done > 0)
    });
    window.handle.send(SftpCommand::DropConnectionForTests);
    let (row, _) = wait_delete_ended(&window, 60);
    println!("row after the drop: {} · {}", row.name, row.note);
    assert_eq!(row.state, RowState::Failed);
    assert!(
        row.note.contains("Connection lost after ")
            && row
                .note
                .ends_with("rm may still be running on the server; delete again to finish"),
        "{}",
        row.note
    );
    assert!(row.buttons.is_empty());
    // The server closes the channel at once on a clean drop, so rm stops at its next line.
    let deadline = Instant::now() + Duration::from_secs(20);
    while running_deletes(&window) > 0 {
        assert!(
            Instant::now() < deadline,
            "rm still runs 20 s after the drop"
        );
        std::thread::sleep(Duration::from_millis(500));
    }
    let left = left_and_still(&window, "big");
    println!("left after the drop: {left} of 301 001 entries");
    // After the reconnect a second delete finishes.
    wait_for(&window.handle, 60, "the reconnect", |snapshot| {
        snapshot.remote.listing.is_some() && snapshot.archive_tools != ArchiveTools::Unknown
    });
    clear(&mut window);
    if left > 0 {
        list(&mut window, &folder, 1);
        send_delete(&mut window, &folder, &["big"]);
        let (row, snapshot) = wait_delete_ended(&window, 120);
        assert_eq!(
            row.state,
            RowState::Done,
            "{row:?} {:#?}",
            log_of(&snapshot)
        );
    }
    assert!(!exists(&window, "big"));
}

#[test]
#[ignore = "needs ~/.ssh/servers_rsa and the cayhost-buondua server"]
fn the_check_functions_refuse_the_real_home_folder() {
    let (window, _) = ready_window();
    let direct = Direct::connect(&window);
    let home = Folder::from_remote_path(direct.live.home.as_deref().unwrap());
    let user = home.parts.last().unwrap().clone();
    let mut above = home.clone();
    above.parts.pop();
    // `via` leads to the folder that holds home, so `via/<user>` is home by its real path.
    remote_shell(&format!(
        "cd {} && ln -s {} via && ln -s ~ home-link",
        quoted(&window),
        above.text()
    ));
    let test = window.remote.clone();
    for names in [vec![".."], vec!["../.."], vec!["a/../.."]] {
        let names: Vec<String> = names.into_iter().map(str::to_owned).collect();
        assert!(delete::check_targets(&test, &names, Some(&home)).is_err());
    }
    assert!(delete::check_targets(&above, std::slice::from_ref(&user), Some(&home)).is_err());
    let through_link = below(&window, "via").path_of(&user);
    let refused = direct.runtime.block_on(delete::check_real_paths(
        direct.live.sftp.as_ref(),
        std::slice::from_ref(&through_link),
        Some(&home),
    ));
    assert_eq!(
        refused,
        vec![(
            user.clone(),
            format!("{user} is your home folder on the server. PenSSH does not delete it.")
        )]
    );
    // A link named anything that leads home is only a link: it may go.
    let link = test.path_of("home-link");
    let allowed = direct.runtime.block_on(delete::check_real_paths(
        direct.live.sftp.as_ref(),
        std::slice::from_ref(&link),
        Some(&home),
    ));
    assert!(allowed.is_empty(), "{allowed:?}");
    // The links go with the test folder (rm -rf removes links, never what they lead to).
    assert_eq!(remote_shell("test -d ~ && echo ok"), "ok");
}

#[test]
#[ignore = "needs ~/.ssh/servers_rsa and the cayhost-buondua server"]
fn the_sources_of_a_cut_download_go_with_the_delete_engine() {
    let (mut window, _) = ready_window();
    let folder = window.remote.clone();
    remote_shell(&format!(
        "cd {} && mkdir -p cut/inner && echo a > cut/a.txt && echo b > cut/inner/b.txt",
        quoted(&window)
    ));
    list(&mut window, &folder, 1);
    let to = Folder::from_local_path(&window.local).unwrap();
    window.handle.send(SftpCommand::Download {
        from: folder.clone(),
        names: vec!["cut".to_owned()],
        to,
        remove_sources: true,
    });
    wait_for(&window.handle, 120, "the cut source to go", |snapshot| {
        snapshot.queue.iter().all(|row| row.state == RowState::Done)
            && !snapshot.queue.is_empty()
            && log_of(snapshot).iter().any(|line| line.contains("cut"))
            && !snapshot
                .queue
                .iter()
                .any(|row| row.note.contains("was not removed"))
            && snapshot
                .remote
                .listing
                .as_ref()
                .is_some_and(|listing| listing.entries.is_empty())
    });
    assert!(!exists(&window, "cut"));
    assert!(
        window
            .local
            .join("cut")
            .join("inner")
            .join("b.txt")
            .is_file()
    );
}
