//! Unit tests of the copy and move rows of a paste: names, notes, icons, states and Log lines.

use std::time::{Duration, Instant};

use super::progress::{EarlierTry, RunningScript};
use super::{JobList, JobRequest};
use crate::paste::{PasteDone, PasteEntry, PasteKind};
use crate::sftp::{Folder, Side};
use crate::ssh::LogLevel;
use crate::transfer::queue::{QueueRow, RowButton, RowIcon, RowState};

const MB: u64 = 1024 * 1024;

fn entry(name: &str, folder: bool) -> PasteEntry {
    PasteEntry {
        source: format!("D:\\Photos\\{name}"),
        original: name.to_owned(),
        name: name.to_owned(),
        folder,
        here: false,
    }
}

fn paste(kind: PasteKind, entries: Vec<PasteEntry>, what: &str) -> JobRequest {
    JobRequest::Paste {
        kind,
        entries,
        to: Folder::local("E:", vec!["Backup".to_owned()]),
        what: what.to_owned(),
        named: false,
    }
}

fn view(jobs: &JobList, now: Instant) -> QueueRow {
    jobs.views(now).pop().expect("the row is there")
}

#[test]
fn a_move_row_counts_its_files_and_notes_a_source_that_stayed() {
    let start = Instant::now();
    let mut jobs = JobList::new();
    jobs.add(
        1,
        Side::Local,
        paste(PasteKind::Move, vec![entry("Holiday", true)], "Holiday/"),
    );
    let job = jobs.start(start).pop().expect("the move starts");
    let checking = view(&jobs, start);
    assert_eq!(checking.icon, RowIcon::Move);
    assert_eq!(checking.state, RowState::Checking);
    assert_eq!(checking.name, "Move Holiday/ to E:\\Backup");
    jobs.checked(1, Ok((128, 612 * MB, Vec::new())), start);
    job.progress.set_files_total(128);
    job.progress.set_bytes_total(612 * MB);
    for _ in 0..37 {
        job.progress.add_file();
    }
    let running = view(&jobs, start);
    assert_eq!(
        running.name,
        "Move Holiday/ to E:\\Backup (37 of 128 files)"
    );
    assert_eq!(running.status, "Moving…");
    assert_eq!(running.buttons, vec![RowButton::Cancel]);
    let done = PasteDone {
        files: 128,
        bytes: 612 * MB,
        failures: Vec::new(),
        not_removed: vec![("Holiday/".to_owned(), "Access is denied.".to_owned())],
        removed: Vec::new(),
        items: false,
    };
    jobs.pasted(1, &done, start + Duration::from_secs(3));
    let ended = view(&jobs, start);
    assert_eq!(ended.state, RowState::Done);
    assert_eq!(ended.name, "Move Holiday/ to E:\\Backup (128 files)");
    assert_eq!(ended.note, "Holiday/ was not removed");
    assert_eq!(
        jobs.take_logs(),
        vec![
            (
                LogLevel::Info,
                "Moved Holiday/ to E:\\Backup in 3 s (128 files, 612 MB)".to_owned()
            ),
            (
                LogLevel::Warning,
                "Holiday/ was not removed: Access is denied.".to_owned()
            ),
        ]
    );
}

#[test]
fn a_copy_of_one_file_names_its_new_name_and_a_retry_keeps_it() {
    let start = Instant::now();
    let mut jobs = JobList::new();
    jobs.add(
        1,
        Side::Local,
        paste(
            PasteKind::Copy,
            vec![entry("IMG_1.jpg", false)],
            "IMG_1.jpg",
        ),
    );
    let _ = jobs.start(start);
    let mut settled = entry("IMG_1.jpg", false);
    settled.name = "IMG_1 (1).jpg".to_owned();
    jobs.named(1, vec![settled]);
    jobs.checked(1, Ok((1, 5 * MB, Vec::new())), start);
    let running = view(&jobs, start);
    assert_eq!(running.icon, RowIcon::Copy);
    assert_eq!(
        running.name, "Copy IMG_1.jpg to E:\\Backup",
        "one file has no count"
    );
    assert_eq!(running.note, "pasted as IMG_1 (1).jpg");
    let failed = PasteDone {
        files: 1,
        bytes: 5 * MB,
        failures: vec![(
            "D:\\Photos\\IMG_1.jpg".to_owned(),
            "There is not enough space on the disk.".to_owned(),
        )],
        not_removed: Vec::new(),
        removed: Vec::new(),
        items: false,
    };
    jobs.pasted(1, &failed, start);
    let ended = view(&jobs, start);
    assert_eq!(ended.state, RowState::Failed);
    assert_eq!(
        ended.note,
        "pasted as IMG_1 (1).jpg · 1 of 1 file failed: There is not enough space on the disk"
    );
    assert!(jobs.take_logs().contains(&(
        LogLevel::Error,
        "D:\\Photos\\IMG_1.jpg: There is not enough space on the disk.".to_owned()
    )));
    jobs.retry(1);
    let again = jobs.start(start).pop().expect("the retry starts");
    match again.request {
        JobRequest::Paste { entries, named, .. } => {
            assert!(named, "a Retry does not check the names again");
            assert_eq!(entries[0].name, "IMG_1 (1).jpg");
        }
        other => panic!("expected a paste, got {other:?}"),
    }
}

#[test]
fn a_retry_of_a_move_leaves_out_the_items_already_moved() {
    let start = Instant::now();
    let mut jobs = JobList::new();
    jobs.add(
        1,
        Side::Local,
        paste(
            PasteKind::Move,
            vec![entry("A", true), entry("B", true)],
            "2 folders",
        ),
    );
    let _ = jobs.start(start);
    jobs.checked(1, Ok((2, 2, Vec::new())), start);
    let done = PasteDone {
        files: 2,
        bytes: 2,
        failures: vec![(
            "D:\\Photos\\B\\b.txt".to_owned(),
            "Access is denied.".to_owned(),
        )],
        not_removed: vec![("B/".to_owned(), "1 file failed.".to_owned())],
        removed: vec!["D:\\Photos\\A".to_owned()],
        items: false,
    };
    jobs.pasted(1, &done, start);
    assert_eq!(view(&jobs, start).state, RowState::Failed);
    jobs.retry(1);
    let again = jobs.start(start).pop().expect("the retry starts");
    match again.request {
        JobRequest::Paste { entries, .. } => {
            let names: Vec<&str> = entries.iter().map(|entry| entry.name.as_str()).collect();
            assert_eq!(names, ["B"], "A has no source left");
        }
        other => panic!("expected a paste, got {other:?}"),
    }
}

/// A paste row on the server: three folders into /var/www/backup.
///
/// @param kind copy or move.
/// @return the request.
fn server_paste(kind: PasteKind) -> JobRequest {
    let item = |name: &str| PasteEntry {
        source: format!("/var/www/{name}"),
        original: name.to_owned(),
        name: name.to_owned(),
        folder: true,
        here: false,
    };
    JobRequest::Paste {
        kind,
        entries: vec![item("a"), item("b"), item("c")],
        to: Folder::from_remote_path("/var/www/backup"),
        what: "3 items".to_owned(),
        named: true,
    }
}

#[test]
fn a_server_row_counts_items_without_a_speed() {
    let start = Instant::now();
    let mut jobs = JobList::new();
    jobs.add(1, Side::Remote, server_paste(PasteKind::Copy));
    let job = jobs.start(start).pop().expect("the copy starts");
    jobs.checked(1, Ok((3, 2662, Vec::new())), start);
    job.progress.set_files_total(3);
    job.progress.set_bytes_total(2662);
    job.progress.add_file();
    job.progress.add_bytes(2000);
    jobs.sample(start);
    jobs.sample(start + Duration::from_secs(1));
    let running = view(&jobs, start + Duration::from_secs(1));
    assert_eq!(
        running.name,
        "Copy 3 items to /var/www/backup (1 of 3 items)"
    );
    assert_eq!(running.note, "on the server");
    assert_eq!(running.status, "Copying…");
    assert_eq!(running.speed_bytes, 0, "no speed on the server");
    assert!(
        (running.progress - 0.333).abs() < 0.001,
        "the bar counts items"
    );
    assert_eq!(running.size, "2.6 KB");
    let done = PasteDone {
        files: 3,
        bytes: 2662,
        items: true,
        ..PasteDone::default()
    };
    jobs.pasted(1, &done, start + Duration::from_secs(2));
    assert_eq!(
        view(&jobs, start).name,
        "Copy 3 items to /var/www/backup (3 items)"
    );
    let lines: Vec<String> = jobs.take_logs().into_iter().map(|(_, line)| line).collect();
    assert!(
        lines.last().is_some_and(
            |line| line.starts_with("Copied 3 items to /var/www/backup in ")
                && line.ends_with("(3 items, 2.6 KB)")
        ),
        "{lines:?}"
    );
}

#[test]
fn a_lost_connection_keeps_the_item_being_copied_for_a_retry_without_the_arrived_ones() {
    let start = Instant::now();
    let mut jobs = JobList::new();
    jobs.add(1, Side::Remote, server_paste(PasteKind::Copy));
    let job = jobs.start(start).pop().expect("the copy starts");
    jobs.checked(1, Ok((3, 3, Vec::new())), start);
    job.progress.finish_item("/var/www/a");
    job.progress
        .set_leftover(Some("/var/www/backup/b".to_owned()));
    let script = RunningScript {
        pid: 4242,
        token: "0123abcd".to_owned(),
    };
    job.progress.set_process(Some(script.clone()));
    job.progress.add_half_copy("/var/www/backup/x".to_owned());
    assert_eq!(jobs.connection_lost(start), vec![1]);
    let failed = view(&jobs, start);
    assert_eq!(failed.state, RowState::Failed);
    assert_eq!(
        failed.note,
        "on the server · Connection lost. The command may still be running on the server"
    );
    jobs.set_server_online(true);
    jobs.retry(1);
    let again = jobs.start(start).pop().expect("the retry starts");
    assert_eq!(
        again.cleanup,
        EarlierTry {
            cut: Some("/var/www/backup/b".to_owned()),
            process: Some(script),
            half_copies: vec!["/var/www/backup/x".to_owned()],
        },
        "the retry stops the old script first, then clears what it left"
    );
    assert_eq!(
        again.progress.earlier_try(),
        EarlierTry::default(),
        "a new try starts clean"
    );
    match again.request {
        JobRequest::Paste { entries, .. } => {
            let names: Vec<&str> = entries.iter().map(|entry| entry.name.as_str()).collect();
            assert_eq!(names, ["b", "c"], "a arrived before the connection broke");
        }
        other => panic!("expected a paste, got {other:?}"),
    }
}

#[test]
fn a_failed_server_move_notes_the_source_that_stayed() {
    let start = Instant::now();
    let mut jobs = JobList::new();
    let mut request = server_paste(PasteKind::Move);
    if let JobRequest::Paste { entries, what, .. } = &mut request {
        entries.truncate(1);
        "a/".clone_into(what);
    }
    jobs.add(1, Side::Remote, request);
    let _ = jobs.start(start);
    jobs.checked(1, Ok((1, 0, Vec::new())), start);
    let reason = "mv: cannot move 'a': Permission denied";
    let done = PasteDone {
        files: 1,
        items: true,
        failures: vec![("/var/www/backup/a".to_owned(), reason.to_owned())],
        not_removed: vec![("a/".to_owned(), reason.to_owned())],
        ..PasteDone::default()
    };
    jobs.pasted(1, &done, start);
    let failed = view(&jobs, start);
    assert_eq!(failed.state, RowState::Failed);
    assert_eq!(failed.icon, RowIcon::Move);
    assert_eq!(
        failed.note,
        format!("on the server · {reason} · a/ was not removed")
    );
}
