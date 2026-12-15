//! Unit tests of the sources of a pasted cut: removed only when the row ended Done with no file
//! failed or skipped, with their notes and Log lines, and kept by the journal.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use super::{FileJob, FileOutcome, Queue, QueueRow, RowLabel, RowRequest, RowState, Work};
use crate::sftp::Folder;
use crate::ssh::LogLevel;
use crate::transfer::Direction;
use crate::transfer::conflict::{ClashAnswer, DestEntry, Planned, PlannedFile, PlannedFolder};

/// An upload of `D:\Photos\Holiday` with two files, `a.jpg` and `b.jpg`.
fn cut_row(queue: &mut Queue) -> u64 {
    queue.add(RowRequest {
        direction: Direction::Upload,
        sources: vec!["D:\\Photos\\Holiday".to_owned()],
        destination: Folder::remote(vec!["srv".to_owned()]),
        label: RowLabel::One {
            name: "Holiday".to_owned(),
            folder: true,
        },
        remove_sources: true,
    })
}

/// The plan of the row: two files, `b.jpg` existing on the server when `clash` is set.
fn planned(clash: bool) -> Planned {
    let file = |name: &str, existing: Option<DestEntry>| PlannedFile {
        relative: vec!["Holiday".to_owned(), name.to_owned()],
        source: format!("D:\\Photos\\Holiday\\{name}"),
        size: 10,
        modified: Some(1_000),
        existing,
        failed: None,
    };
    let there = clash.then(|| DestEntry {
        name: "b.jpg".to_owned(),
        folder: false,
        size: 1,
        modified: Some(2_000),
        permissions: None,
    });
    let mut taken = HashMap::new();
    taken.insert(Vec::new(), HashSet::new());
    Planned {
        files: vec![file("a.jpg", None), file("b.jpg", there)],
        folders: vec![PlannedFolder {
            relative: vec!["Holiday".to_owned()],
            modified: Some(500),
            create: !clash,
        }],
        taken,
    }
}

/// Checks the row and runs its folder steps; gives back the file jobs it starts.
fn check_and_start(queue: &mut Queue, plan: Planned, skipped: Vec<String>) -> Vec<FileJob> {
    let now = Instant::now();
    let row = queue
        .next_work(now)
        .iter()
        .find_map(|work| match work {
            Work::Check { row, .. } => Some(*row),
            _ => None,
        })
        .expect("a check starts");
    queue.checked(row, plan, skipped, Some(true), now);
    run(queue)
}

/// Runs the folder and time steps by hand; gives back the file jobs started.
fn run(queue: &mut Queue) -> Vec<FileJob> {
    let now = Instant::now();
    let mut started = Vec::new();
    loop {
        let work = queue.next_work(now);
        let mut stepped = false;
        for item in work {
            match item {
                Work::Folders { job, .. } => {
                    queue.folders_made(job, Vec::new(), now);
                    stepped = true;
                }
                Work::FolderTimes { job, .. } => {
                    queue.times_set(job, now);
                    stepped = true;
                }
                Work::File(job) => started.push(job),
                _ => {}
            }
        }
        if !stepped {
            return started;
        }
    }
}

fn row(queue: &Queue) -> QueueRow {
    queue.rows(Instant::now()).pop().expect("the row")
}

fn finish(queue: &mut Queue, jobs: &[FileJob], outcomes: Vec<FileOutcome>) {
    for (job, outcome) in jobs.iter().zip(outcomes) {
        queue.file_finished(job.job, outcome, Instant::now());
    }
    let _ = run(queue);
}

#[test]
fn a_cut_that_arrived_whole_hands_its_sources_and_says_when_they_went() {
    let mut queue = Queue::new(4);
    queue.set_online(true);
    let id = cut_row(&mut queue);
    let jobs = check_and_start(&mut queue, planned(false), Vec::new());
    assert_eq!(row(&queue).note, "moved: removed from this PC when done");
    assert!(
        queue.take_removals().is_empty(),
        "nothing goes while it runs"
    );
    finish(
        &mut queue,
        &jobs,
        vec![FileOutcome::Done, FileOutcome::Done],
    );
    let removals = queue.take_removals();
    assert_eq!(removals.len(), 1);
    assert_eq!(removals[0].row, id);
    assert_eq!(removals[0].sources, vec!["D:\\Photos\\Holiday".to_owned()]);
    assert_eq!(row(&queue).state, RowState::Done);
    let _ = queue.take_logs();
    queue.sources_removed(id, Ok(()));
    assert_eq!(row(&queue).note, "");
    assert_eq!(
        queue.take_logs(),
        vec![(LogLevel::Info, "Removed Holiday/ from this PC".to_owned())]
    );
    assert!(queue.journal_rows().is_empty());
}

#[test]
fn a_failed_removal_leaves_a_note() {
    let mut queue = Queue::new(4);
    queue.set_online(true);
    let id = cut_row(&mut queue);
    let jobs = check_and_start(&mut queue, planned(false), Vec::new());
    finish(
        &mut queue,
        &jobs,
        vec![FileOutcome::Done, FileOutcome::Done],
    );
    assert_eq!(queue.take_removals().len(), 1);
    let _ = queue.take_logs();
    queue.sources_removed(id, Err("Access is denied.".to_owned()));
    assert_eq!(row(&queue).note, "Holiday/ was not removed");
    assert_eq!(
        queue.take_logs(),
        vec![(
            LogLevel::Warning,
            "Holiday/ was not removed: Access is denied.".to_owned()
        )]
    );
}

#[test]
fn a_skipped_file_keeps_the_sources() {
    let mut queue = Queue::new(4);
    queue.set_online(true);
    cut_row(&mut queue);
    let jobs = check_and_start(&mut queue, planned(true), Vec::new());
    let question = queue.question().expect("b.jpg exists");
    queue.answer(question.serial, ClashAnswer::Skip, false);
    finish(&mut queue, &jobs, vec![FileOutcome::Done]);
    assert_eq!(row(&queue).state, RowState::Done);
    assert!(queue.take_removals().is_empty());
    assert_eq!(row(&queue).note, "Holiday/ was not removed");
    assert!(queue.take_logs().contains(&(
        LogLevel::Warning,
        "Holiday/ was not removed: 1 file was skipped.".to_owned()
    )));
}

#[test]
fn skipped_links_keep_the_sources() {
    let mut queue = Queue::new(4);
    queue.set_online(true);
    cut_row(&mut queue);
    let jobs = check_and_start(
        &mut queue,
        planned(false),
        vec!["Skipped the link D:\\Photos\\Holiday\\x: …".to_owned()],
    );
    finish(
        &mut queue,
        &jobs,
        vec![FileOutcome::Done, FileOutcome::Done],
    );
    assert!(queue.take_removals().is_empty());
    assert!(queue.take_logs().contains(&(
        LogLevel::Warning,
        "Holiday/ was not removed: Links inside it were skipped.".to_owned()
    )));
}

#[test]
fn a_failed_row_keeps_its_sources_until_a_retry_arrives_and_the_journal_keeps_the_flag() {
    let mut queue = Queue::new(4);
    queue.set_online(true);
    cut_row(&mut queue);
    let jobs = check_and_start(&mut queue, planned(false), Vec::new());
    finish(
        &mut queue,
        &jobs,
        vec![
            FileOutcome::Done,
            FileOutcome::Failed("Permission denied.".to_owned()),
        ],
    );
    let failed = row(&queue);
    assert_eq!(failed.state, RowState::Failed);
    assert_eq!(
        failed.note,
        "1 of 2 files failed: Permission denied · Holiday/ was not removed"
    );
    assert!(queue.take_removals().is_empty());
    let kept = queue.journal_rows();
    assert!(kept[0].remove_sources, "a resumed row keeps the flag");
    let mut restored = Queue::new(4);
    restored.restore(kept);
    assert!(
        restored.journal_rows()[0].remove_sources,
        "the flag comes back from the journal"
    );
    // Retry sends the failed file; once it arrives the sources go.
    queue.retry_failed();
    let mut plan = planned(false);
    plan.files[0].existing = Some(DestEntry {
        name: "a.jpg".to_owned(),
        folder: false,
        size: 10,
        modified: Some(1_000),
        permissions: None,
    });
    plan.folders[0].create = false;
    let again = check_and_start(&mut queue, plan, Vec::new());
    assert_eq!(again.len(), 1);
    finish(&mut queue, &again, vec![FileOutcome::Done]);
    assert_eq!(queue.take_removals().len(), 1);
}

#[test]
fn an_empty_folder_that_could_not_be_made_keeps_the_sources() {
    let mut queue = Queue::new(4);
    queue.set_online(true);
    cut_row(&mut queue);
    let mut plan = planned(false);
    plan.folders.push(PlannedFolder {
        relative: vec!["Holiday".to_owned(), "empty".to_owned()],
        modified: Some(500),
        create: true,
    });
    let now = Instant::now();
    let row_id = queue
        .next_work(now)
        .iter()
        .find_map(|work| match work {
            Work::Check { row, .. } => Some(*row),
            _ => None,
        })
        .expect("a check starts");
    queue.checked(row_id, plan, Vec::new(), Some(true), now);
    let folders = queue
        .next_work(now)
        .into_iter()
        .find_map(|work| match work {
            Work::Folders { job, .. } => Some(job),
            _ => None,
        })
        .expect("the folder step starts");
    queue.folders_made(
        folders,
        vec![(
            vec!["Holiday".to_owned(), "empty".to_owned()],
            "Permission denied.".to_owned(),
        )],
        now,
    );
    let jobs = run(&mut queue);
    finish(
        &mut queue,
        &jobs,
        vec![FileOutcome::Done, FileOutcome::Done],
    );
    assert_eq!(row(&queue).state, RowState::Done, "no file failed");
    assert!(queue.take_removals().is_empty());
    assert!(queue.take_logs().contains(&(
        LogLevel::Warning,
        "Holiday/ was not removed: 1 folder could not be made.".to_owned()
    )));
}
