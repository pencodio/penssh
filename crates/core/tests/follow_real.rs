//! The remote pane follows uploads on a real server (docs/spec.md, Milestone 15, "Tests"),
//! through a whole SFTP window's task, the way the app drives it: commands in, snapshots out.
//!
//! Run with `cargo test -p penssh-core --test follow_real -- --ignored --test-threads=1
//! --nocapture`. The test unlocks `~/.ssh/servers_rsa` in the built-in agent and connects to
//! `cayhost-buondua` from `~/.ssh/config`. It works only in `~/tmp/penssh-test-<random>` on the
//! server and in a temporary local folder, which it creates and removes, and it uses a temporary
//! `known_hosts` file and no Credential Manager.

#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "the helpers of a test stop it on the first failure"
)]

use std::path::PathBuf;
use std::time::{Duration, Instant};

use penssh_core::sftp::{ListKind, SftpCommand, Side};
use penssh_core::transfer::queue::RowState;

mod real_server;

use real_server::{Window, below, open_window, quoted, remote_shell, run_done, wait_for};

/// The small files of the uploaded folder: enough for a tar batch.
const FOLDER_FILES: usize = 60;
/// How long the pane is watched after the rows ended: longer than the pace of its listings.
const AFTER_END: Duration = Duration::from_millis(1500);

/// A listing the remote pane showed: its number, why, and its names sorted.
type Seen = (u64, ListKind, Vec<String>);

/// Uploads paths into the folder the remote pane shows and records every listing the pane gets
/// until the rows are Done and a while after. The pane is never marked as loading meanwhile.
///
/// @param window the window.
/// @param paths the local paths.
/// @return the listings, oldest first, and the names of the rows.
fn upload_and_watch(window: &mut Window, paths: Vec<PathBuf>) -> (Vec<Seen>, Vec<String>) {
    let before = window.handle.snapshot();
    let mut last = before.remote.listing.as_ref().map(|listing| listing.serial);
    let rows_before = before.queue.len();
    let count = paths.len();
    window.handle.send(SftpCommand::Upload {
        paths,
        to: window.remote.clone(),
        remove_sources: false,
    });
    let deadline = Instant::now() + Duration::from_secs(120);
    let mut ended: Option<Instant> = None;
    let mut seen = Vec::new();
    let mut names = Vec::new();
    loop {
        let snapshot = window.handle.snapshot();
        assert!(!snapshot.remote.loading, "the pane shows no cover");
        if let Some(listing) = snapshot.remote.listing.as_ref()
            && last != Some(listing.serial)
        {
            last = Some(listing.serial);
            let mut names: Vec<String> = listing
                .entries
                .iter()
                .map(|entry| entry.name.clone())
                .collect();
            names.sort();
            seen.push((listing.serial, listing.kind, names));
        }
        let rows = snapshot.queue.get(rows_before..).unwrap_or_default();
        if ended.is_none() && rows.len() == count {
            let states: Vec<RowState> = rows.iter().map(|row| row.state).collect();
            assert!(!states.contains(&RowState::Failed), "{rows:?}");
            if states.iter().all(|state| *state == RowState::Done) {
                ended = Some(Instant::now());
                names = rows.iter().map(|row| row.name.clone()).collect();
            }
        }
        if ended.is_some_and(|ended| ended.elapsed() > AFTER_END) {
            return (seen, names);
        }
        assert!(
            Instant::now() < deadline,
            "the upload did not end: {seen:?}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
#[ignore = "needs ~/.ssh/servers_rsa and the cayhost-buondua server"]
fn uploads_list_the_remote_pane_quietly_once_per_row_at_its_end() {
    let mut window = open_window("follow");
    let site = window.local.join("site");
    std::fs::create_dir_all(&site).unwrap();
    for index in 1..=FOLDER_FILES {
        std::fs::write(
            site.join(format!("f{index:02}.txt")),
            format!("file {index}\n"),
        )
        .unwrap();
    }
    let one = window.local.join("one.txt");
    let two = window.local.join("two.txt");
    std::fs::write(&one, "one\n").unwrap();
    std::fs::write(&two, "two\n").unwrap();
    window.handle.send(SftpCommand::List {
        side: Side::Remote,
        folder: window.remote.clone(),
        kind: ListKind::Open,
    });
    wait_for(&window.handle, 20, "the empty test folder", |snapshot| {
        !snapshot.remote.loading
            && snapshot
                .remote
                .listing
                .as_ref()
                .is_some_and(|listing| listing.folder == window.remote)
    });

    // The folder row lists the pane once, at its end.
    let (seen, rows) = upload_and_watch(&mut window, vec![site]);
    assert!(rows[0].contains("tar stream"), "{rows:?}");
    assert_eq!(
        seen,
        vec![(
            seen.first().map_or(0, |listing| listing.0),
            ListKind::Changed,
            vec!["site".to_owned()]
        )],
        "one listing for the folder row"
    );

    // Two file rows: one listing each at most (rows that end within 200 ms give one; on this
    // server the second row often ends later), each quiet, the last one with all entries.
    let (more, rows) = upload_and_watch(&mut window, vec![one, two]);
    assert_eq!(rows.len(), 2, "two rows");
    assert!((1..=2).contains(&more.len()), "{more:?}");
    assert!(
        more.iter().all(|listing| listing.1 == ListKind::Changed),
        "{more:?}"
    );
    assert_eq!(
        more.last().map(|listing| listing.2.clone()),
        Some(vec![
            "one.txt".to_owned(),
            "site".to_owned(),
            "two.txt".to_owned()
        ])
    );
    assert_eq!(
        remote_shell(&format!("ls {}/site | wc -l", quoted(&window))),
        FOLDER_FILES.to_string()
    );

    // A pane that shows a folder inside the destination is listed too.
    window.handle.send(SftpCommand::ClearFinished);
    let inside = below(&window, "site");
    window.handle.send(SftpCommand::List {
        side: Side::Remote,
        folder: inside.clone(),
        kind: ListKind::Open,
    });
    let opened = wait_for(&window.handle, 20, "the site folder", |snapshot| {
        !snapshot.remote.loading
            && snapshot
                .remote
                .listing
                .as_ref()
                .is_some_and(|listing| listing.folder == inside)
    });
    let serial = opened.remote.listing.map_or(0, |listing| listing.serial);
    let three = window.local.join("three.txt");
    std::fs::write(&three, "three\n").unwrap();
    let upload = SftpCommand::Upload {
        paths: vec![three],
        to: window.remote.clone(),
        remove_sources: false,
    };
    run_done(&mut window, upload, 60);
    wait_for(&window.handle, 5, "the quiet listing of site", |snapshot| {
        snapshot.remote.listing.as_ref().is_some_and(|listing| {
            listing.folder == inside && listing.serial > serial && listing.kind == ListKind::Changed
        })
    });
    let log = window.handle.snapshot().log;
    assert!(
        !log.iter()
            .any(|line| line.text.starts_with("Could not refresh")),
        "{log:?}"
    );
}
