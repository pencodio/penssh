//! Unit tests of the archive jobs in a window's task: local jobs run and end, a pane is asked
//! to list again, Cancel, one job per side, and the transfer buttons leave archive rows alone.

use std::path::PathBuf;
use std::time::Instant;

use tokio::sync::mpsc;

use super::super::{TransferDone, Transfers};
use super::{JobDone, PaneRefresh, extract_destination, selection_text};
use crate::archive::{ArchiveTools, ToolSet};
use crate::sftp::{Folder, SftpSnapshot, Side};
use crate::transfer::Direction;
use crate::transfer::queue::{QueueRow, RowButton, RowIcon, RowLabel, RowRequest, RowState};

/// A temporary folder removed when dropped.
struct TempFolder(PathBuf);

impl Drop for TempFolder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A temporary pane folder with `Holiday\a.txt` and `Holiday\b.txt`.
///
/// @return the folder and the pane's folder.
fn pane_with_holiday() -> (TempFolder, Folder) {
    let path = std::env::temp_dir().join(format!(
        "penssh-archive-task-test-{}",
        crate::profiles::new_id(&[])
    ));
    let holiday = path.join("Holiday");
    std::fs::create_dir_all(&holiday).unwrap();
    std::fs::write(holiday.join("a.txt"), "a".repeat(3000)).unwrap();
    std::fs::write(holiday.join("b.txt"), "b").unwrap();
    let folder = Folder::from_local_path(&path).unwrap();
    (TempFolder(path), folder)
}

/// A runtime for the task's jobs.
///
/// @return the runtime.
fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

/// An empty snapshot to fill.
///
/// @return the snapshot.
fn snapshot() -> SftpSnapshot {
    crate::sftp::fake::empty_snapshot("web-01", "")
}

/// Hands the jobs' reports to the transfers until no archive job runs.
///
/// @param transfers the transfers.
/// @param reports where the jobs report.
async fn run_jobs(transfers: &mut Transfers, reports: &mut mpsc::UnboundedReceiver<TransferDone>) {
    while transfers.job_list.running() {
        let report = reports.recv().await.unwrap();
        transfers.finished(report);
    }
}

/// The published rows, the new Log lines and the snapshot after a fill.
///
/// @param transfers the transfers.
/// @return the rows, the lines and the snapshot.
fn published(transfers: &mut Transfers) -> (Vec<QueueRow>, Vec<String>, SftpSnapshot) {
    let mut snapshot = snapshot();
    transfers.fill(&mut snapshot, true, Instant::now());
    let lines = snapshot.log.iter().map(|line| line.text.clone()).collect();
    ((*snapshot.queue).clone(), lines, snapshot)
}

#[test]
fn a_local_compress_and_two_extracts_run_and_ask_for_the_pane_again() {
    let (temp, folder) = pane_with_holiday();
    runtime().block_on(async {
        let (done, mut reports) = mpsc::unbounded_channel();
        let mut transfers = Transfers::new(4, true, done);
        transfers.compress(
            Side::Local,
            folder.clone(),
            vec!["Holiday".to_owned()],
            "Holiday.zip".to_owned(),
            "Holiday/",
        );
        let (rows, lines, snapshot) = published(&mut transfers);
        assert_eq!(rows[0].icon, RowIcon::Archive);
        assert_eq!(snapshot.busy.archives, 1);
        assert!(snapshot.busy.any());
        assert_eq!(
            lines,
            vec![format!(
                "Compress Holiday/ in {} to Holiday.zip",
                folder.text()
            )]
        );
        run_jobs(&mut transfers, &mut reports).await;
        assert!(temp.0.join("Holiday.zip").is_file());
        assert_eq!(
            transfers.take_refreshes(),
            vec![PaneRefresh {
                side: Side::Local,
                folders: vec![folder.clone()],
                select: Some("Holiday.zip".to_owned()),
                quiet: false,
                gone: Vec::new(),
            }]
        );
        let (rows, lines, snapshot) = published(&mut transfers);
        assert_eq!(rows[0].state, RowState::Done);
        assert_eq!(rows[0].name, "Compress to Holiday.zip (2 files)");
        assert_eq!(snapshot.busy.archives, 0);
        assert!(
            lines
                .last()
                .is_some_and(|line| line.starts_with("Done Holiday.zip in ")
                    && line.ends_with(" (2 files, 2.9 KB)")),
            "{lines:?}"
        );

        // Extract to… a new folder, twice: the second run keeps both files.
        let mut out = folder.clone();
        out.parts.push("out".to_owned());
        for _ in 0..2 {
            transfers.extract(
                Side::Local,
                &folder,
                vec![("Holiday.zip".to_owned(), Some(10))],
                Some(&out),
            );
            run_jobs(&mut transfers, &mut reports).await;
        }
        assert_eq!(
            std::fs::read_to_string(temp.0.join("out").join("Holiday").join("b.txt")).unwrap(),
            "b"
        );
        let refreshes = transfers.take_refreshes();
        assert_eq!(refreshes.len(), 2);
        assert_eq!(refreshes[0].folders.first(), Some(&out));
        assert!(refreshes[0].folders.contains(&folder));
        assert_eq!(refreshes[0].select, None);
        let (rows, lines, _) = published(&mut transfers);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[1].name, "Extract Holiday.zip (2 files)");
        assert_eq!(rows[1].note, "");
        assert_eq!(rows[2].note, "kept 2 files that already existed");
        assert!(lines.contains(&format!("Extract Holiday.zip to {}", out.text())));
        assert!(
            lines
                .iter()
                .any(|line| line.starts_with("Done extracting Holiday.zip in ")
                    && line.ends_with(" (2 files, kept 2)")),
            "{lines:?}"
        );
        // Clear finished removes the Done archive rows.
        transfers.clear_finished();
        assert!(published(&mut transfers).0.is_empty());

        // Several archives into a new subfolder: the job makes `many` in the pane's folder,
        // so a pane that shows that folder is listed again.
        std::fs::copy(temp.0.join("Holiday.zip"), temp.0.join("Second.zip")).unwrap();
        let mut many = folder.clone();
        many.parts.push("many".to_owned());
        transfers.extract(
            Side::Local,
            &folder,
            vec![
                ("Holiday.zip".to_owned(), Some(10)),
                ("Second.zip".to_owned(), Some(10)),
            ],
            Some(&many),
        );
        run_jobs(&mut transfers, &mut reports).await;
        assert!(temp.0.join("many").join("Second").join("Holiday").is_dir());
        let refreshes = transfers.take_refreshes();
        assert_eq!(refreshes.len(), 2);
        for refresh in &refreshes {
            assert!(refresh.folders.contains(&many), "{refresh:?}");
            assert!(refresh.folders.contains(&folder), "{refresh:?}");
        }
    });
}

#[test]
fn an_extract_lists_again_every_folder_above_its_destination() {
    let deep = Folder::from_remote_path("/srv/www/new/site");
    let refresh = PaneRefresh::after(
        Side::Remote,
        &crate::jobs::JobRequest::Extract {
            folder: Folder::from_remote_path("/srv/www"),
            archive: "site.tar.gz".to_owned(),
            into: deep.clone(),
            size: None,
        },
    );
    assert_eq!(
        refresh.folders,
        vec![
            deep,
            Folder::from_remote_path("/srv/www/new"),
            Folder::from_remote_path("/srv/www"),
            Folder::from_remote_path("/srv"),
            Folder::from_remote_path("/"),
        ]
    );
}

#[test]
fn cancel_stops_a_local_compress_and_leaves_no_archive() {
    let (temp, folder) = pane_with_holiday();
    runtime().block_on(async {
        let (done, mut reports) = mpsc::unbounded_channel();
        let mut transfers = Transfers::new(4, true, done);
        transfers.compress(
            Side::Local,
            folder.clone(),
            vec!["Holiday".to_owned()],
            "Holiday.zip".to_owned(),
            "Holiday/",
        );
        let row = published(&mut transfers).0[0].id;
        transfers.cancel(row);
        let (rows, lines, _) = published(&mut transfers);
        assert!(rows.is_empty());
        assert!(lines.contains(&"Cancelled Compress to Holiday.zip".to_owned()));
        // The stopped job still reports; nothing comes back and nothing is left.
        let mut stopping = std::mem::take(&mut transfers.stopping);
        for task in stopping.drain(..) {
            task.await.unwrap();
        }
        while let Ok(report) = reports.try_recv() {
            transfers.finished(report);
        }
        assert!(published(&mut transfers).0.is_empty());
        assert!(transfers.take_refreshes().is_empty());
        let names: Vec<String> = std::fs::read_dir(&temp.0)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["Holiday".to_owned()]);
    });
}

#[test]
fn one_job_per_side_and_pause_all_leaves_archive_rows_alone() {
    let (_temp, folder) = pane_with_holiday();
    runtime().block_on(async {
        let (done, _reports) = mpsc::unbounded_channel();
        let mut transfers = Transfers::new(4, true, done);
        for archive in ["One.zip", "Two.zip"] {
            transfers.compress(
                Side::Local,
                folder.clone(),
                vec!["Holiday".to_owned()],
                archive.to_owned(),
                "Holiday/",
            );
        }
        // A transfer that can be paused, next to them.
        transfers.queue.add(RowRequest {
            direction: Direction::Upload,
            sources: vec![r"D:\Photos\IMG_1.jpg".to_owned()],
            destination: Folder::remote(vec!["srv".to_owned()]),
            label: RowLabel::One {
                name: "IMG_1.jpg".to_owned(),
                folder: false,
            },
            remove_sources: false,
        });
        let rows = published(&mut transfers).0;
        assert_eq!(rows[0].state, RowState::Checking);
        assert_eq!(rows[1].state, RowState::Waiting, "one local job at a time");
        transfers.pause_all();
        transfers.pause(rows[0].id);
        let (rows, _, snapshot) = published(&mut transfers);
        assert_eq!(rows[0].state, RowState::Checking);
        assert_eq!(rows[1].state, RowState::Waiting);
        assert_eq!(rows[2].state, RowState::Paused, "the transfer is paused");
        assert_eq!(rows[0].buttons, vec![RowButton::Cancel]);
        assert_eq!(snapshot.busy.archives, 2);
        assert_eq!(snapshot.busy.transfers(), 1);
        // Resume all does not touch them either.
        transfers.resume_all();
        let rows = published(&mut transfers).0;
        assert_eq!(rows[1].state, RowState::Waiting);
    });
}

#[test]
fn a_remote_row_waits_until_the_window_is_connected() {
    runtime().block_on(async {
        let (done, _reports) = mpsc::unbounded_channel();
        let mut transfers = Transfers::new(4, true, done);
        transfers.extract(
            Side::Remote,
            &Folder::from_remote_path("/var/www"),
            vec![("site.zip".to_owned(), Some(100))],
            None,
        );
        let (rows, _, snapshot) = published(&mut transfers);
        assert_eq!(rows[0].state, RowState::Waiting);
        assert_eq!(rows[0].note, "on the server");
        assert_eq!(rows[0].buttons, vec![RowButton::Cancel]);
        assert!(transfers.archive_tasks.is_empty(), "no job started");
        assert_eq!(snapshot.archive_tools, ArchiveTools::Unknown);
        // A lost connection leaves a waiting row waiting.
        transfers.disconnected();
        assert_eq!(published(&mut transfers).0[0].state, RowState::Waiting);
    });
}

#[test]
fn the_probe_answer_of_the_current_connection_reaches_the_snapshot_and_the_log() {
    let (done, _reports) = mpsc::unbounded_channel();
    let mut transfers = Transfers::new(4, true, done);
    let tools = ArchiveTools::Found(ToolSet {
        tar: true,
        gzip: true,
        ..ToolSet::default()
    });
    // An answer of an older connection is ignored.
    transfers.finished(TransferDone::Job(JobDone::Tools {
        generation: 7,
        tools,
    }));
    let (_, lines, snapshot) = published(&mut transfers);
    assert_eq!(snapshot.archive_tools, ArchiveTools::Unknown);
    assert!(lines.is_empty());
    transfers.finished(TransferDone::Job(JobDone::Tools {
        generation: 0,
        tools,
    }));
    let (_, lines, snapshot) = published(&mut transfers);
    assert_eq!(snapshot.archive_tools, tools);
    assert_eq!(
        lines,
        vec![
            "Archive tools on the server: tar, gzip (zip and unzip not found)".to_owned(),
            "Copy tools on the server: none (cp and mv not found)".to_owned(),
            "Delete on the server uses SFTP (rm was not found).".to_owned()
        ]
    );
    // tar's message of a compress that ended with 1 goes to the Log as a warning.
    transfers.finished(TransferDone::Job(JobDone::Messages {
        lines: vec!["tar: ./a.log: file changed as we read it".to_owned()],
    }));
    let mut snapshot = snapshot;
    transfers.fill(&mut snapshot, true, Instant::now());
    let last = snapshot.log.last().unwrap();
    assert_eq!(last.text, "tar: ./a.log: file changed as we read it");
    assert_eq!(last.level, crate::ssh::LogLevel::Warning);
    // A lost connection makes the tools unknown again.
    transfers.disconnected();
    assert_eq!(
        published(&mut transfers).2.archive_tools,
        ArchiveTools::Unknown
    );
}

#[test]
fn several_archives_go_into_a_folder_each() {
    let folder = Folder::from_remote_path("/var/www");
    let into = Folder::from_remote_path("/srv/out");
    assert_eq!(extract_destination(&folder, "site.zip", None, true), folder);
    assert_eq!(
        extract_destination(&folder, "site.zip", Some(&into), false),
        into
    );
    assert_eq!(
        extract_destination(&folder, "site.tar.gz", Some(&into), true),
        Folder::from_remote_path("/srv/out/site")
    );
}

#[test]
fn the_log_names_a_selection_like_a_transfer() {
    let one_file = vec![("index.php".to_owned(), false)];
    let one_folder = vec![("Holiday".to_owned(), true)];
    let files = vec![("a".to_owned(), false), ("b".to_owned(), false)];
    let mixed = vec![("a".to_owned(), false), ("b".to_owned(), true)];
    assert_eq!(selection_text(&one_file), "index.php");
    assert_eq!(selection_text(&one_folder), "Holiday/");
    assert_eq!(selection_text(&files), "2 files");
    assert_eq!(selection_text(&mixed), "2 items");
}

#[test]
fn a_local_paste_copies_in_a_job_row_and_a_cut_on_one_drive_is_renamed_at_once() {
    use crate::paste::{ClashChoice, PasteKind};
    let (temp, folder) = pane_with_holiday();
    runtime().block_on(async {
        let (done, mut reports) = mpsc::unbounded_channel();
        let mut transfers = Transfers::new(4, true, done);
        let holiday = temp.0.join("Holiday");
        transfers.paste_local(
            vec![holiday.clone()],
            folder.clone(),
            PasteKind::Copy,
            ClashChoice::KeepBoth,
        );
        let prepared = reports.recv().await.unwrap();
        transfers.finished(prepared);
        run_jobs(&mut transfers, &mut reports).await;
        assert!(temp.0.join("Holiday (1)").join("a.txt").is_file());
        let (rows, lines, _) = published(&mut transfers);
        assert_eq!(rows[0].icon, RowIcon::Copy);
        assert_eq!(rows[0].state, RowState::Done);
        let to = folder.text();
        assert_eq!(rows[0].name, format!("Copy Holiday/ to {to} (2 files)"));
        assert_eq!(rows[0].note, "pasted as Holiday (1)");
        assert_eq!(lines[0], format!("Copy Holiday/ to {to}"));
        assert!(
            lines[1].starts_with(&format!("Copied Holiday/ to {to} in ")),
            "{lines:?}"
        );
        assert_eq!(
            transfers.take_refreshes(),
            vec![PaneRefresh {
                side: Side::Local,
                folders: vec![folder.clone()],
                select: Some("Holiday (1)".to_owned()),
                quiet: false,
                gone: Vec::new(),
            }]
        );

        let mut sub = folder.clone();
        sub.parts.push("Holiday (1)".to_owned());
        transfers.paste_local(
            vec![holiday.clone()],
            sub.clone(),
            PasteKind::Move,
            ClashChoice::KeepBoth,
        );
        let prepared = reports.recv().await.unwrap();
        transfers.finished(prepared);
        assert!(!transfers.job_list.running());
        assert!(!holiday.exists());
        assert!(
            temp.0
                .join("Holiday (1)")
                .join("Holiday")
                .join("b.txt")
                .is_file()
        );
        let (rows, lines, _) = published(&mut transfers);
        assert_eq!(rows.len(), 1, "a rename has no row");
        assert_eq!(lines, vec![format!("Moved Holiday/ to {}", sub.text())]);
        assert_eq!(
            transfers.take_refreshes(),
            vec![PaneRefresh {
                side: Side::Local,
                folders: vec![sub, folder],
                select: Some("Holiday".to_owned()),
                quiet: false,
                gone: Vec::new(),
            }]
        );
    });
}

#[test]
fn a_paste_on_the_server_is_refused_without_a_connection() {
    use crate::paste::{ClashChoice, PasteKind};
    runtime().block_on(async {
        let (done, _reports) = mpsc::unbounded_channel();
        let mut transfers = Transfers::new(4, true, done);
        let folder = Folder::from_remote_path("/var/www");
        let to = Folder::from_remote_path("/srv/backup");
        transfers.paste_remote(
            folder,
            vec!["site".to_owned()],
            to,
            PasteKind::Copy,
            ClashChoice::KeepBoth,
        );
        let (rows, _, snapshot) = published(&mut transfers);
        assert!(rows.is_empty());
        let banner = snapshot.error.unwrap();
        assert_eq!(banner.title, "Could not paste into /srv/backup.");
        assert_eq!(banner.reason, "Not connected.");
    });
}
