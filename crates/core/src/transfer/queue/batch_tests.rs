//! Tests of batches and the summary by file count (docs/spec.md, "Batches and the summary"):
//! every row of a batch is counted before its files go, the percent never drops, a new batch
//! after an idle queue starts from 0, work added to a running batch is counted again, skipped
//! and failed files count as done, and a counting failure fails only its row.

use std::collections::HashSet;
use std::sync::atomic::Ordering;
use std::time::Instant;

use super::{
    FileJob, FileOutcome, Queue, QueueSummary, RowLabel, RowRequest, RowState, Work, summarize,
};
use crate::sftp::Folder;
use crate::transfer::Direction;
use crate::transfer::conflict::{ClashAnswer, DestEntry, Planned, PlannedFile, PlannedFolder};

/// An upload of one picked folder or file.
fn request(name: &str, folder: bool) -> RowRequest {
    RowRequest {
        direction: Direction::Upload,
        sources: vec![format!("D:\\Photos\\{name}")],
        destination: Folder::remote(vec!["srv".to_owned()]),
        label: RowLabel::One {
            name: name.to_owned(),
            folder,
        },
        remove_sources: false,
    }
}

/// A checked folder of `files` files of `size` bytes, none of them in the destination.
fn folder_plan(name: &str, files: usize, size: u64) -> Planned {
    let mut planned = Planned {
        files: (0..files)
            .map(|index| planned_file(name, &format!("f{index}"), size))
            .collect(),
        folders: vec![PlannedFolder {
            relative: vec![name.to_owned()],
            modified: Some(500),
            create: true,
        }],
        ..Planned::default()
    };
    planned.taken.insert(Vec::new(), HashSet::new());
    planned
}

/// A file of a checked folder.
fn planned_file(folder: &str, name: &str, size: u64) -> PlannedFile {
    PlannedFile {
        relative: vec![folder.to_owned(), name.to_owned()],
        source: format!("D:\\Photos\\{folder}\\{name}"),
        size,
        modified: Some(1_000),
        existing: None,
        failed: None,
    }
}

/// The summary of the queue now.
fn summary(queue: &Queue, now: Instant) -> QueueSummary {
    summarize(&queue.rows(now), false).expect("a summary")
}

/// The percent of a summary that has one.
fn percent(summary: &QueueSummary) -> Option<u64> {
    if summary.counting {
        return None;
    }
    summary.rate.split(" %").next()?.parse().ok()
}

/// Runs the queue's work by hand: checks with the plans by name, folder and time steps at
/// once, and files started (they are given back to finish later).
fn pump(queue: &mut Queue, now: Instant, plans: &[(&str, usize)], files: &mut Vec<FileJob>) {
    for work in queue.next_work(now) {
        match work {
            Work::Check { row, request, .. } => {
                let name = match &request.label {
                    RowLabel::One { name, .. } => name.clone(),
                    RowLabel::Files(_) => String::new(),
                };
                let count = plans
                    .iter()
                    .find(|(plan, _)| *plan == name)
                    .map_or(0, |(_, count)| *count);
                queue.checked(row, folder_plan(&name, count, 100), Vec::new(), None, now);
            }
            Work::Folders { job, .. } => queue.folders_made(job, Vec::new(), now),
            Work::FolderTimes { job, .. } => queue.times_set(job, now),
            Work::File(job) => files.push(job),
            Work::Tar(_) | Work::TarCleanup { .. } => {}
        }
    }
}

/// Pumps until the checks, folder steps and time steps that can run now have run.
fn pump_a_few_times(
    queue: &mut Queue,
    now: Instant,
    plans: &[(&str, usize)],
    files: &mut Vec<FileJob>,
) {
    for _ in 0..4 {
        pump(queue, now, plans, files);
    }
}

#[test]
fn the_percent_never_drops_while_a_batch_of_folders_is_counted_then_sent() {
    let now = Instant::now();
    let mut queue = Queue::new(2);
    queue.set_online(true);
    let plans = [("A", 3), ("B", 2), ("C", 4)];
    for (name, _) in plans {
        queue.add(request(name, true));
    }
    let mut files: Vec<FileJob> = Vec::new();
    let mut last = 0;
    let mut counted = false;
    for _ in 0..100 {
        pump(&mut queue, now, &plans, &mut files);
        let rows = queue.rows(now);
        let all_counted = rows.iter().all(|row| row.files_known);
        assert!(
            files.is_empty() || all_counted,
            "a file started before the batch was counted"
        );
        let summary = summary(&queue, now);
        match percent(&summary) {
            Some(value) => {
                counted = true;
                assert!(value >= last, "{value} % after {last} %");
                last = value;
            }
            None => assert!(!counted, "counting again after the batch was counted"),
        }
        // Half of a file, then the whole file: the percent moves in small steps.
        let Some(job) = files.first() else {
            if !queue.active() {
                break;
            }
            continue;
        };
        if job.progress.load(Ordering::Relaxed) == 0 {
            job.progress.store(50, Ordering::Relaxed);
            continue;
        }
        let job = files.remove(0);
        job.progress.store(100, Ordering::Relaxed);
        queue.file_finished(job.job, FileOutcome::Done, now);
    }
    assert!(!queue.active());
    let summary = summary(&queue, now);
    assert_eq!(
        (summary.counts.as_str(), summary.rate.as_str()),
        ("9 files uploaded", "100 %")
    );
}

#[test]
fn a_new_batch_after_an_idle_queue_starts_from_zero() {
    let now = Instant::now();
    let mut queue = Queue::new(4);
    queue.set_online(true);
    queue.add(request("A", true));
    let mut files = Vec::new();
    let plans = [("A", 2), ("B", 3)];
    pump_a_few_times(&mut queue, now, &plans, &mut files);
    for job in files.drain(..) {
        queue.file_finished(job.job, FileOutcome::Done, now);
    }
    pump_a_few_times(&mut queue, now, &plans, &mut files);
    assert!(!queue.active());
    assert_eq!(summary(&queue, now).counts, "2 files uploaded");

    // The queue was idle: B starts a batch of its own and A leaves the summary.
    queue.add(request("B", true));
    let rows = queue.rows(now);
    assert_eq!(
        rows.iter().map(|row| row.in_batch).collect::<Vec<_>>(),
        [false, true]
    );
    assert!(summary(&queue, now).counting);
    pump(&mut queue, now, &plans, &mut files);
    assert!(files.is_empty());
    let summary = summary(&queue, now);
    assert_eq!(
        (summary.counts.as_str(), summary.rate.as_str()),
        ("0 of 3 files", "0 %")
    );
    assert!(summary.progress.abs() < f32::EPSILON);
}

#[test]
fn a_retry_after_the_batch_ended_starts_a_batch_of_its_own() {
    let now = Instant::now();
    let mut queue = Queue::new(4);
    queue.set_online(true);
    queue.add(request("A", true));
    queue.add(request("B", true));
    let mut files = Vec::new();
    let plans = [("A", 1), ("B", 1)];
    pump_a_few_times(&mut queue, now, &plans, &mut files);
    let failed = files.remove(0);
    queue.file_finished(
        failed.job,
        FileOutcome::Failed("Permission denied.".to_owned()),
        now,
    );
    for job in files.drain(..) {
        queue.file_finished(job.job, FileOutcome::Done, now);
    }
    pump_a_few_times(&mut queue, now, &plans, &mut files);
    assert_eq!(summary(&queue, now).counts, "1 file uploaded · 1 failed");
    queue.retry_failed();
    let rows = queue.rows(now);
    assert_eq!(
        rows.iter().map(|row| row.in_batch).collect::<Vec<_>>(),
        [true, false]
    );
}

#[test]
fn skipped_and_failed_files_count_toward_a_full_percent() {
    let now = Instant::now();
    let mut queue = Queue::new(4);
    queue.set_online(true);
    queue.add(request("A", true));
    let mut plan = folder_plan("A", 3, 100);
    plan.folders[0].create = false;
    plan.files[0].existing = Some(DestEntry {
        name: "f0".to_owned(),
        folder: false,
        size: 1,
        modified: Some(900),
        permissions: None,
    });
    let work = queue.next_work(now);
    let Some(Work::Check { row, .. }) = work.first().cloned() else {
        panic!("a check");
    };
    queue.checked(row, plan, Vec::new(), Some(true), now);
    let jobs: Vec<FileJob> = queue
        .next_work(now)
        .into_iter()
        .filter_map(|work| match work {
            Work::File(job) => Some(job),
            _ => None,
        })
        .collect();
    assert_eq!(jobs.len(), 2);
    let question = queue.question().expect("the clash asks");
    queue.answer(question.serial, ClashAnswer::Skip, false);
    queue.file_finished(jobs[0].job, FileOutcome::Done, now);
    queue.file_finished(
        jobs[1].job,
        FileOutcome::Failed("Permission denied.".to_owned()),
        now,
    );
    let _ = queue.next_work(now);
    let summary = summary(&queue, now);
    assert_eq!(
        (summary.counts.as_str(), summary.rate.as_str()),
        ("1 file uploaded · 1 skipped · 1 failed", "100 %")
    );
    assert!((summary.progress - 1.0).abs() < f32::EPSILON);
}

#[test]
fn a_counting_failure_fails_only_its_row_and_the_others_start() {
    let now = Instant::now();
    let mut queue = Queue::new(4);
    queue.set_online(true);
    let broken = queue.add(request("Private", true));
    let unreadable = queue.add(request("Locked", true));
    queue.add(request("A", true));
    let work = queue.next_work(now);
    assert!(matches!(work.as_slice(), [Work::Check { .. }]));
    queue.check_failed(broken, "The destination folder could not be read.", now);
    // A picked folder that cannot be read is one failed entry: the same failure.
    let work = queue.next_work(now);
    assert!(matches!(work.as_slice(), [Work::Check { .. }]));
    let locked = Planned {
        files: vec![PlannedFile {
            relative: vec!["Locked".to_owned()],
            source: "D:\\Photos\\Locked".to_owned(),
            size: 0,
            modified: None,
            existing: None,
            failed: Some("Permission denied.".to_owned()),
        }],
        ..Planned::default()
    };
    queue.checked(unreadable, locked, Vec::new(), Some(true), now);
    let rows = queue.rows(now);
    for (row, note) in [
        (
            &rows[0],
            "can't read folder: The destination folder could not be read",
        ),
        (&rows[1], "can't read folder: Permission denied"),
    ] {
        assert_eq!((row.state, row.note.as_str()), (RowState::Failed, note));
        assert_eq!(row.files_total, 0);
    }
    assert_eq!(rows[0].name, "Private/");
    let mut files = Vec::new();
    pump_a_few_times(&mut queue, now, &[("A", 2)], &mut files);
    assert_eq!(files.len(), 2, "the other row starts");
    assert_eq!(summary(&queue, now).counts, "0 of 2 files · 2 failed");
}

#[test]
fn a_row_paused_before_its_count_does_not_hold_the_others() {
    let now = Instant::now();
    let mut queue = Queue::new(4);
    queue.set_online(true);
    let paused = queue.add(request("A", true));
    queue.add(request("B", true));
    let work = queue.next_work(now);
    assert!(matches!(work.as_slice(), [Work::Check { .. }]));
    let (_, stop_check) = queue.pause(paused).expect("the row pauses");
    assert!(stop_check);
    let mut files = Vec::new();
    pump_a_few_times(&mut queue, now, &[("B", 2)], &mut files);
    assert_eq!(files.len(), 2);
    assert_eq!(summary(&queue, now).counts, "0 of 2 files · 1 paused");
}

#[test]
fn a_counting_row_shows_the_files_found_so_far() {
    let now = Instant::now();
    let mut queue = Queue::new(4);
    queue.set_online(true);
    queue.add(request("A", true));
    let work = queue.next_work(now);
    let Some(Work::Check { found, .. }) = work.first().cloned() else {
        panic!("a check");
    };
    let row = queue.rows(now)[0].clone();
    assert_eq!((row.status.as_str(), row.files_found), ("Counting…", 0));
    assert_eq!(summary(&queue, now).counts, "Counting files…");
    found.store(1_240, Ordering::Relaxed);
    let row = queue.rows(now)[0].clone();
    assert_eq!(
        (row.status.as_str(), row.files_found),
        ("1,240 found", 1_240)
    );
    assert_eq!(
        summary(&queue, now).counts,
        "Counting files… · 1,240 files found"
    );
}

#[test]
fn the_percent_does_not_drop_while_a_stopped_file_looks_at_its_part_file_again() {
    let now = Instant::now();
    let mut queue = Queue::new(4);
    queue.set_online(true);
    queue.add(request("A", true));
    let mut files = Vec::new();
    let plans = [("A", 2)];
    pump_a_few_times(&mut queue, now, &plans, &mut files);
    assert_eq!(files.len(), 2);
    for job in &files {
        job.progress.store(90, Ordering::Relaxed);
    }
    assert_eq!(percent(&summary(&queue, now)), Some(90));
    let _ = queue.set_online(false);
    assert_eq!(percent(&summary(&queue, now)), Some(90));
    queue.set_online(true);
    let mut again = Vec::new();
    pump_a_few_times(&mut queue, now, &plans, &mut again);
    assert_eq!(again.len(), 2, "both files start again");
    // The new tries have not read their part files yet: nothing moved, nothing resumed.
    assert_eq!(percent(&summary(&queue, now)), Some(90));
    // One goes on from its part file, the other's did not match: it starts from 0 again.
    again[0].track.set_resumed_at(90);
    again[0].track.note_started();
    again[1].track.note_started();
    assert_eq!(percent(&summary(&queue, now)), Some(45));
}

#[test]
fn a_retried_single_file_is_counted_again_before_the_summary_shows_a_percent() {
    let now = Instant::now();
    let mut queue = Queue::new(4);
    queue.set_online(true);
    let row = queue.add(request("IMG_1.jpg", false));
    let mut files = Vec::new();
    pump_one_file(&mut queue, now, &mut files);
    let job = files.remove(0);
    queue.file_finished(
        job.job,
        FileOutcome::Failed("Permission denied.".to_owned()),
        now,
    );
    let _ = queue.next_work(now);
    assert_eq!(summary(&queue, now).counts, "0 files uploaded · 1 failed");
    queue.retry(row);
    let waiting = summary(&queue, now);
    assert!(waiting.counting, "{}", waiting.counts);
    assert_eq!(waiting.counts, "Counting files…");
    let _ = queue.next_work(now);
    assert!(
        summary(&queue, now).counting,
        "still counted while it is checked"
    );
}

#[test]
fn the_log_and_the_row_give_the_same_reason_when_the_destination_cannot_be_read() {
    let now = Instant::now();
    let mut queue = Queue::new(4);
    queue.set_online(true);
    let row = queue.add(request("IMG_1.jpg", false));
    let _ = queue.next_work(now);
    let _ = queue.take_logs();
    queue.check_failed(row, "No such folder.", now);
    let note = queue.rows(now)[0].note.clone();
    assert_eq!(note, "can't read folder: No such folder");
    let logs = queue.take_logs();
    assert!(
        logs.iter()
            .any(|(_, line)| line == &format!("Failed IMG_1.jpg: {note}")),
        "{logs:?}"
    );
    assert!(
        !logs
            .iter()
            .any(|(_, line)| line.starts_with("Failed IMG_1.jpg: No such")),
        "{logs:?}"
    );
}

/// Checks a single-file row and starts its file.
fn pump_one_file(queue: &mut Queue, now: Instant, files: &mut Vec<FileJob>) {
    let work = queue.next_work(now);
    let Some(Work::Check { row, request, .. }) = work.first().cloned() else {
        panic!("a check");
    };
    let RowLabel::One { name, .. } = &request.label else {
        panic!("one file");
    };
    let mut planned = Planned {
        files: vec![PlannedFile {
            relative: vec![name.clone()],
            source: format!("D:\\Photos\\{name}"),
            size: 100,
            modified: Some(1_000),
            existing: None,
            failed: None,
        }],
        ..Planned::default()
    };
    planned.taken.insert(Vec::new(), HashSet::new());
    queue.checked(row, planned, Vec::new(), Some(false), now);
    for work in queue.next_work(now) {
        if let Work::File(job) = work {
            files.push(job);
        }
    }
}

#[test]
fn restored_rows_are_not_counted_until_they_are_resumed() {
    let now = Instant::now();
    let mut queue = Queue::new(4);
    queue.set_online(true);
    queue.add(request("A", true));
    let mut files = Vec::new();
    pump_a_few_times(&mut queue, now, &[("A", 2)], &mut files);
    for job in &files {
        job.progress.store(50, Ordering::Relaxed);
    }
    let _ = queue.set_online(false);
    let mut restarted = Queue::new(4);
    restarted.set_online(true);
    assert_eq!(restarted.restore(queue.journal_rows()), 1);
    let rows = restarted.rows(now);
    assert_eq!((rows[0].files_known, rows[0].files_total), (false, 0));
    // Nothing of the batch is counted: the summary says only how many rows wait for Resume.
    let paused = summary(&restarted, now);
    assert_eq!(
        (paused.counts.as_str(), paused.rate.as_str()),
        ("1 paused", "")
    );
    // Paused by the user until Resume: the summary does not wait for its count.
    assert!(!summary(&restarted, now).counting);
    let row = rows[0].id;
    assert!(restarted.resume(row));
    assert!(summary(&restarted, now).counting);
}
