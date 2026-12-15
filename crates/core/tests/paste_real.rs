//! Real pastes on the server (docs/spec.md, Milestone 13, "Tests"), through a whole SFTP
//! window's task, the way the app drives it: commands in, snapshots out.
//!
//! Run with `cargo test -p penssh-core --test paste_real -- --ignored --test-threads=1
//! --nocapture`. The tests unlock `~/.ssh/servers_rsa` in the built-in agent and connect to
//! `cayhost-buondua` from `~/.ssh/config`. They work only in `~/tmp/penssh-test-<random>` on the
//! server, which they create and remove (with `ssh.exe`), and they use a temporary
//! `known_hosts` file and no Credential Manager.

#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "the helpers of a test stop it on the first failure"
)]

use std::time::{Duration, Instant};

use penssh_core::archive::{ArchiveTools, ToolSet};
use penssh_core::paste::{ClashChoice, PasteItems};
use penssh_core::sftp::{Folder, ListKind, SftpCommand, SftpSnapshot, Side};
use penssh_core::transfer::conflict::ClashAnswer;
use penssh_core::transfer::queue::RowState;

mod real_server;

use real_server::{
    Window, below, open_window, quoted, remote_shell, run_done, wait_finished, wait_for,
};

/// A modified time the test files get: 2021-03-04 05:06:07 UTC.
const OLD_TIME: u64 = 1_614_834_367;
/// The plain files of the test folder.
const PLAIN_FILES: usize = 300;

/// Opens a window and waits until the server's tools are known.
///
/// @return the window and the tools.
fn ready_window() -> (Window, ToolSet) {
    let window = open_window("paste");
    let snapshot = wait_for(&window.handle, 30, "the tools probe", |snapshot| {
        snapshot.archive_tools != ArchiveTools::Unknown
    });
    let ArchiveTools::Found(tools) = snapshot.archive_tools else {
        panic!("the server runs no commands");
    };
    assert!(tools.cp && tools.mv, "the test server has cp and mv");
    (window, tools)
}

/// A paste of server items of the test folder into a folder of the server.
///
/// @param window the window.
/// @param names the items' names in the test folder.
/// @param to the destination.
/// @param cut the items were cut.
/// @return the command.
fn server_paste(window: &Window, names: &[&str], to: Folder, cut: bool) -> SftpCommand {
    SftpCommand::Paste {
        side: Side::Remote,
        to,
        items: PasteItems::Remote {
            folder: window.remote.clone(),
            names: names.iter().map(|name| (*name).to_owned()).collect(),
        },
        cut,
        clash: ClashChoice::KeepBoth,
    }
}

/// The Log of a snapshot.
///
/// @param snapshot the snapshot.
/// @return its lines.
fn log_of(snapshot: &SftpSnapshot) -> Vec<String> {
    snapshot.log.iter().map(|line| line.text.clone()).collect()
}

/// Waits until a shell command on the server prints what a check wants.
///
/// @param command the command.
/// @param what what is waited for, for the failure message.
/// @param check the check on the output.
fn wait_server(command: &str, what: &str, check: impl Fn(&str) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let printed = remote_shell(command);
        if check(&printed) {
            return;
        }
        assert!(Instant::now() < deadline, "{what}: {printed}");
        std::thread::sleep(Duration::from_millis(200));
    }
}

#[test]
#[ignore = "needs ~/.ssh/servers_rsa and the cayhost-buondua server"]
fn copy_a_folder_with_links_and_odd_names_into_a_folder_and_beside_itself() {
    let (mut window, _) = ready_window();
    let root = quoted(&window);
    // 300 small files, a link and a subfolder in site; odd names beside it; modes and an old time.
    remote_shell(&format!(
        "cd {root} && mkdir -p site/sub dest && cd site && i=1; while [ $i -le {PLAIN_FILES} ]; \
         do printf 'file %s\\n' $i > f$i.txt; i=$((i+1)); done && printf o > sub/old.txt && ln -s \
         f1.txt link && chmod 600 f2.txt && chmod 750 sub && cd .. && printf q > \"it's.txt\" && \
         printf x > ./-x && printf b > 'back\\slash.txt' && printf a > \
         \"$(printf '\\341\\272\\242nh.txt')\" && chmod 640 ./-x && touch -h -d @{OLD_TIME} -- \
         site/* site/sub/old.txt site/sub site \"it's.txt\" ./-x"
    ));
    let names = ["site", "it's.txt", "-x", "back\\slash.txt", "Ảnh.txt"];
    let dest = below(&window, "dest");
    let command = server_paste(&window, &names, dest.clone(), false);
    let row = run_done(&mut window, command, 120);
    assert_eq!(
        row.name,
        format!("Copy 5 items to {} (5 items)", dest.text())
    );
    assert_eq!(row.note, "on the server");
    let place = format!("'{}'", dest.text());
    let stat = "stat -c '%Y %a' site/sub/old.txt site/f1.txt site/sub ./-x site/f2.txt site";
    let source = remote_shell(&format!("cd {root} && {stat}"));
    let copied = remote_shell(&format!("cd {place} && {stat}"));
    assert_eq!(copied, source, "modes and times are kept");
    assert!(
        copied
            .lines()
            .all(|line| line.starts_with(&OLD_TIME.to_string())),
        "{copied}"
    );
    let facts = remote_shell(&format!(
        "cd {place} && readlink site/link && cat \"it's.txt\" ./-x 'back\\slash.txt' && echo \
         && find site -type f | wc -l"
    ));
    let lines: Vec<&str> = facts.lines().collect();
    assert_eq!(
        lines,
        vec!["f1.txt", "qxb", (PLAIN_FILES + 1).to_string().as_str()],
        "the link and the odd names are kept"
    );
    assert!(
        remote_shell(&format!("ls -A {place}")).contains("Ảnh.txt"),
        "the non-ASCII name arrived"
    );

    // Pasted into the folder they came from, the copies take free names.
    let remote = window.remote.clone();
    let command = server_paste(&window, &names, remote, false);
    let row = run_done(&mut window, command, 120);
    assert_eq!(row.note, "on the server · 5 pasted under new names");
    let listed = remote_shell(&format!("ls -A {root}"));
    for name in [
        "site (1)",
        "it's (1).txt",
        "-x (1)",
        "back\\slash (1).txt",
        "Ảnh (1).txt",
    ] {
        assert!(
            listed.lines().any(|line| line == name),
            "{name} is there: {listed}"
        );
    }
    assert_eq!(
        remote_shell(&format!("cd {root} && find 'site (1)' -type f | wc -l")),
        (PLAIN_FILES + 1).to_string()
    );
}

#[test]
#[ignore = "needs ~/.ssh/servers_rsa and the cayhost-buondua server"]
fn a_cut_across_folders_is_one_rename_without_a_row() {
    let (mut window, _) = ready_window();
    let root = quoted(&window);
    remote_shell(&format!(
        "cd {root} && mkdir -p 'odd folder/in' b && printf m > \"m'.txt\""
    ));
    let into = below(&window, "b");
    window.handle.send(server_paste(
        &window,
        &["odd folder", "m'.txt"],
        into.clone(),
        true,
    ));
    let line = format!("Moved 2 items to {}", into.text());
    let snapshot = wait_for(&window.handle, 30, "the move", |snapshot| {
        log_of(snapshot).contains(&line)
    });
    assert!(snapshot.queue.is_empty(), "a rename has no row");
    assert_eq!(
        remote_shell(&format!("cd {root} && ls -A && echo -- && ls -A b")),
        "b\n--\nm'.txt\nodd folder"
    );
}

#[test]
#[ignore = "needs ~/.ssh/servers_rsa and the cayhost-buondua server"]
fn cancel_of_a_copy_stops_cp_and_leaves_no_target() {
    let (mut window, _) = ready_window();
    let root = quoted(&window);
    remote_shell(&format!(
        "cd {root} && mkdir c && head -c 1073741824 /dev/urandom > big.bin"
    ));
    let into = below(&window, "c");
    window
        .handle
        .send(server_paste(&window, &["big.bin"], into, false));
    // Cancel as soon as the row runs. The test server copies 200 MiB in half a second, less than
    // a Cancel takes to reach it over the network, so the file is 1 GiB.
    let running = wait_for(&window.handle, 30, "the copy to run", |snapshot| {
        snapshot
            .queue
            .first()
            .is_some_and(|row| row.state == RowState::Running)
    });
    let row = running.queue[0].id;
    window.handle.send(SftpCommand::CancelRow { row });
    let snapshot = wait_for(&window.handle, 10, "the row to go", |snapshot| {
        snapshot.queue.is_empty()
    });
    assert!(
        log_of(&snapshot)
            .iter()
            .any(|line| line.starts_with("Cancelled Copy big.bin")),
        "the Log says so"
    );
    let name = window.remote.parts.last().cloned().unwrap();
    wait_server(
        &format!("ls -A {root}/c; pgrep -f '^cp -RPp -- .*{name}/big.bi[n]' || true"),
        "no target and no cp left",
        str::is_empty,
    );
}

#[test]
#[ignore = "needs ~/.ssh/servers_rsa and the cayhost-buondua server"]
fn a_retry_after_a_lost_connection_stops_the_old_script_before_it_copies_again() {
    let (mut window, _) = ready_window();
    let root = quoted(&window);
    let name = window.remote.parts.last().cloned().unwrap();
    remote_shell(&format!(
        "cd {root} && mkdir c && head -c 1073741824 /dev/urandom > big.bin"
    ));
    window.handle.send(server_paste(
        &window,
        &["big.bin"],
        below(&window, "c"),
        false,
    ));
    // Freeze cp as soon as it starts, so the script outlives its connection, then end the
    // connection on the server: the sshd process above the script goes, the script and cp stay.
    let cp = format!("pgrep -f '^cp -RPp -- .*{name}/big.bi[n]'");
    let script = remote_shell(&format!(
        "i=0; until c=$({cp}); do i=$((i+1)); [ $i -gt 600 ] && exit 1; sleep 0.05; done; \
         c=$(echo \"$c\" | head -n 1); kill -STOP $c; s=$(ps -o ppid= -p $c | tr -d ' '); \
         p=$s; while [ \"$(ps -o comm= -p $p)\" != sshd ] && [ \"$p\" -gt 1 ]; do \
         p=$(ps -o ppid= -p $p | tr -d ' '); done; kill -KILL $p; echo $s"
    ));
    wait_for(&window.handle, 30, "the row to fail", |snapshot| {
        snapshot
            .queue
            .first()
            .is_some_and(|row| row.state == RowState::Failed)
    });
    assert_eq!(
        remote_shell(&format!("kill -0 {script} && echo running")),
        "running",
        "the server keeps the old script"
    );
    let row = wait_for(&window.handle, 5, "the failed row", |snapshot| {
        !snapshot.queue.is_empty()
    })
    .queue[0]
        .id;
    window.handle.send(SftpCommand::RetryRow { row });
    wait_for(&window.handle, 10, "the row to wait again", |snapshot| {
        snapshot
            .queue
            .first()
            .is_some_and(|row| row.state != RowState::Failed)
    });
    window.handle.send(SftpCommand::Reconnect);
    let snapshot = wait_finished(&window, 120);
    let log = log_of(&snapshot);
    assert_eq!(snapshot.queue[0].state, RowState::Done, "{log:#?}");
    assert_eq!(
        remote_shell(&format!(
            "kill -0 {script} 2>/dev/null || echo ended; {cp} || true; cd {root} && cmp big.bin \
             c/big.bin && ls -A c"
        )),
        "ended\nbig.bin",
        "the old script was stopped and the copy is whole, under its own name"
    );
}

#[test]
#[ignore = "needs ~/.ssh/servers_rsa and the cayhost-buondua server"]
fn a_cut_pasted_into_the_local_pane_removes_the_server_files_only_when_whole() {
    let (mut window, _) = ready_window();
    let root = quoted(&window);
    remote_shell(&format!(
        "cd {root} && mkdir -p 'cut folder' && printf 1 > 'cut folder/one.txt' && printf 2 > \
         'cut folder/two.txt' && printf k > keep.txt"
    ));
    // As in the app, the remote pane shows the folder the items are cut in.
    window.handle.send(SftpCommand::List {
        side: Side::Remote,
        folder: window.remote.clone(),
        kind: ListKind::Open,
    });
    wait_for(&window.handle, 20, "the test folder", |snapshot| {
        snapshot
            .remote
            .listing
            .as_ref()
            .is_some_and(|listing| listing.folder == window.remote && listing.entries.len() == 2)
    });
    let local = Folder::from_local_path(&window.local).unwrap();
    let cut = |names: &[&str]| SftpCommand::Paste {
        side: Side::Local,
        to: local.clone(),
        items: PasteItems::Remote {
            folder: window.remote.clone(),
            names: names.iter().map(|name| (*name).to_owned()).collect(),
        },
        cut: true,
        clash: ClashChoice::KeepBoth,
    };
    // A whole download: the source folder goes once the row is Done.
    let command = cut(&["cut folder"]);
    window.handle.send(command);
    let running = wait_for(&window.handle, 30, "the download row", |snapshot| {
        !snapshot.queue.is_empty()
    });
    assert_eq!(
        running.queue[0].note,
        "moved: removed from the server when done"
    );
    let snapshot = wait_finished(&window, 60);
    assert_eq!(snapshot.queue[0].state, RowState::Done);
    assert_eq!(
        std::fs::read_to_string(window.local.join("cut folder").join("two.txt")).unwrap(),
        "2"
    );
    wait_server(
        &format!("ls -A {root}"),
        "the cut folder is removed from the server",
        |listed| !listed.contains("cut folder"),
    );
    window.handle.send(SftpCommand::ClearFinished);

    // A download whose file was skipped keeps its source.
    std::fs::write(window.local.join("keep.txt"), "mine").unwrap();
    window.handle.send(cut(&["keep.txt"]));
    let asked = wait_for(&window.handle, 30, "the file-exists question", |snapshot| {
        snapshot.file_exists.is_some()
    });
    let question = asked.file_exists.unwrap();
    window.handle.send(SftpCommand::AnswerFileExists {
        serial: question.serial,
        answer: ClashAnswer::Skip,
        same_for_others: false,
    });
    let snapshot = wait_for(
        &window.handle,
        30,
        "the skipped download to end",
        |snapshot| {
            log_of(snapshot)
                .iter()
                .any(|line| line.starts_with("keep.txt was not removed"))
        },
    );
    println!("log: {:#?}", log_of(&snapshot));
    assert_eq!(remote_shell(&format!("cat {root}/keep.txt")), "k");
    assert_eq!(
        std::fs::read_to_string(window.local.join("keep.txt")).unwrap(),
        "mine"
    );
}
