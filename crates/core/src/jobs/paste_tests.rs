//! Unit tests of the copy and move rows of a paste: names, notes, icons, states and Log lines.

use std::time::{Duration, Instant};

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
