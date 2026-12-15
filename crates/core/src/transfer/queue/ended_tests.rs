//! Unit tests of the rows the queue notes for the window when they end (docs/spec.md,
//! Milestone 15, "Rows that end"): once per row, Done or Failed, a whole folder once, and a
//! cancelled row only after it started sending.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use super::{
    EndedRow, FileJob, FileOutcome, Queue, RowLabel, RowRequest, RowState, TarOutcome, Work,
};
use crate::sftp::Folder;
use crate::transfer::Direction;
use crate::transfer::conflict::{Planned, PlannedFile, PlannedFolder};
use crate::transfer::tar_stream::StreamEnd;

/// The destination of the test rows.
fn srv() -> Folder {
    Folder::remote(vec!["srv".to_owned()])
}

/// An upload of `D:\Photos\<name>` to `/srv`.
fn upload(name: &str, folder: bool) -> RowRequest {
    RowRequest {
        direction: Direction::Upload,
        sources: vec![format!("D:\\Photos\\{name}")],
        destination: srv(),
        label: RowLabel::One {
            name: name.to_owned(),
            folder,
        },
        remove_sources: false,
    }
}

/// The plan of a row: `count` small files, in a new folder `Holiday` when `folder` is set.
fn plan(count: usize, folder: bool) -> Planned {
    let mut taken = HashMap::new();
    taken.insert(Vec::new(), HashSet::new());
    let relative = |index: usize| {
        if folder {
            vec!["Holiday".to_owned(), format!("f{index}")]
        } else {
            vec!["IMG_1.jpg".to_owned()]
        }
    };
    Planned {
        files: (0..count)
            .map(|index| PlannedFile {
                relative: relative(index),
                source: format!("D:\\Photos\\{}", relative(index).join("\\")),
                size: 1_000,
                modified: Some(1_000),
                existing: None,
                failed: None,
            })
            .collect(),
        folders: if folder {
            vec![PlannedFolder {
                relative: vec!["Holiday".to_owned()],
                modified: Some(500),
                create: true,
            }]
        } else {
            Vec::new()
        },
        taken,
    }
}

/// Checks the first row that waits for its check.
fn check(queue: &mut Queue, planned: Planned, now: Instant) {
    let row = queue
        .next_work(now)
        .iter()
        .find_map(|work| match work {
            Work::Check { row, .. } => Some(*row),
            _ => None,
        })
        .expect("a check starts");
    queue.checked(row, planned, Vec::new(), Some(true), now);
}

/// Runs the queue's folder and time steps by hand and gives back the work it starts besides.
fn run(queue: &mut Queue, now: Instant) -> Vec<Work> {
    let mut started = Vec::new();
    loop {
        let mut stepped = false;
        for work in queue.next_work(now) {
            match work {
                Work::Folders { job, .. } => {
                    queue.folders_made(job, Vec::new(), now);
                    stepped = true;
                }
                Work::FolderTimes { job, .. } => {
                    queue.times_set(job, now);
                    stepped = true;
                }
                other => started.push(other),
            }
        }
        if !stepped {
            return started;
        }
    }
}

/// The file jobs of some work.
fn files(work: &[Work]) -> Vec<FileJob> {
    work.iter()
        .filter_map(|work| match work {
            Work::File(job) => Some(job.clone()),
            _ => None,
        })
        .collect()
}

/// An ended upload to `/srv`.
fn ended_upload() -> EndedRow {
    EndedRow {
        direction: Direction::Upload,
        destination: srv(),
    }
}

/// A queue with the server ready.
fn online_queue() -> Queue {
    let mut queue = Queue::new(4);
    queue.set_online(true);
    queue
}

#[test]
fn an_upload_row_is_noted_once_with_its_destination_when_done_and_when_failed() {
    let now = Instant::now();
    let mut queue = online_queue();
    queue.add(upload("IMG_1.jpg", false));
    check(&mut queue, plan(1, false), now);
    let jobs = files(&run(&mut queue, now));
    assert!(queue.take_ended_rows().is_empty(), "nothing while it runs");
    queue.file_finished(jobs[0].job, FileOutcome::Done, now);
    let _ = run(&mut queue, now);
    assert_eq!(queue.rows(now)[0].state, RowState::Done);
    assert_eq!(queue.take_ended_rows(), vec![ended_upload()]);
    let _ = run(&mut queue, now);
    assert!(queue.take_ended_rows().is_empty(), "once");

    let mut queue = online_queue();
    queue.add(upload("IMG_1.jpg", false));
    check(&mut queue, plan(1, false), now);
    let jobs = files(&run(&mut queue, now));
    queue.file_finished(
        jobs[0].job,
        FileOutcome::Failed("Permission denied.".to_owned()),
        now,
    );
    let _ = run(&mut queue, now);
    assert_eq!(queue.rows(now)[0].state, RowState::Failed);
    assert_eq!(queue.take_ended_rows(), vec![ended_upload()]);
}

#[test]
fn a_download_row_is_noted_with_its_local_destination() {
    let now = Instant::now();
    let mut queue = online_queue();
    let downloads = Folder::local("D:", vec!["Downloads".to_owned()]);
    let row = queue.add(RowRequest {
        direction: Direction::Download,
        sources: vec!["/srv/IMG_1.jpg".to_owned()],
        destination: downloads.clone(),
        label: RowLabel::One {
            name: "IMG_1.jpg".to_owned(),
            folder: false,
        },
        remove_sources: false,
    });
    let _ = queue.next_work(now);
    queue.check_failed(row, "No such file or folder.", now);
    let _ = run(&mut queue, now);
    assert_eq!(queue.rows(now)[0].state, RowState::Failed);
    assert_eq!(
        queue.take_ended_rows(),
        vec![EndedRow {
            direction: Direction::Download,
            destination: downloads,
        }]
    );
}

#[test]
fn a_folder_upload_of_fifty_files_in_a_tar_batch_is_noted_once_at_its_end() {
    let now = Instant::now();
    let mut queue = online_queue();
    queue.set_tar_found(Some(true));
    queue.add(upload("Holiday", true));
    check(&mut queue, plan(50, true), now);
    let work = run(&mut queue, now);
    let batches: Vec<_> = work
        .iter()
        .filter_map(|work| match work {
            Work::Tar(job) => Some(job.job),
            _ => None,
        })
        .collect();
    assert_eq!(batches.len(), 1, "the fifty files go in one batch");
    assert!(queue.take_ended_rows().is_empty());
    let finished = TarOutcome {
        end: StreamEnd::Finished,
        clashes: Vec::new(),
        already: Vec::new(),
        unreadable: Vec::new(),
        whole: None,
    };
    queue.tar_finished(batches[0], finished, now);
    let _ = run(&mut queue, now);
    assert_eq!(queue.rows(now)[0].state, RowState::Done);
    assert_eq!(queue.take_ended_rows(), vec![ended_upload()]);
}

#[test]
fn a_cancelled_row_is_noted_only_after_it_started_sending() {
    let now = Instant::now();
    let mut queue = online_queue();
    let waiting = queue.add(upload("IMG_1.jpg", false));
    let _ = queue.cancel(waiting);
    assert!(
        queue.take_ended_rows().is_empty(),
        "a row that sent nothing"
    );

    let sending = queue.add(upload("IMG_2.jpg", false));
    check(&mut queue, plan(1, false), now);
    let jobs = files(&run(&mut queue, now));
    assert_eq!(jobs.len(), 1);
    let _ = queue.cancel(sending);
    assert_eq!(queue.take_ended_rows(), vec![ended_upload()]);

    // A row that ended already was noted then; removing it notes nothing more.
    let done = queue.add(upload("IMG_3.jpg", false));
    check(&mut queue, plan(1, false), now);
    let jobs = files(&run(&mut queue, now));
    queue.file_finished(jobs[0].job, FileOutcome::Done, now);
    let _ = run(&mut queue, now);
    assert_eq!(queue.take_ended_rows(), vec![ended_upload()]);
    let _ = queue.cancel(done);
    assert!(queue.take_ended_rows().is_empty());
}
