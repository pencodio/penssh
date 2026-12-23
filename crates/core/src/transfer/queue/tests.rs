//! Unit tests of this module.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use crate::transfer::tar_stream::{StreamEnd, StreamFile, TarReport};

use super::{
    AllButton, FileJob, FileOutcome, Queue, QueueRow, RowButton, RowLabel, RowRequest, RowState,
    TarJob, TarOutcome, Work, all_button, busy_counts, buttons_for, format_duration, format_size,
    format_speed, format_time_left, fraction, summarize,
};
use crate::sftp::Folder;
use crate::ssh::LogLevel;
use crate::transfer::Direction;
use crate::transfer::conflict::{
    ClashAnswer, DestEntry, Planned, PlannedFile, PlannedFolder, plan,
};
use crate::transfer::resume::PartFile;
use crate::transfer::walk::{WalkEntry, WalkKind};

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

fn planned_file(relative: &[&str], size: u64, existing: Option<DestEntry>) -> PlannedFile {
    PlannedFile {
        relative: relative.iter().map(|part| (*part).to_owned()).collect(),
        source: format!("D:\\Photos\\{}", relative.join("\\")),
        size,
        modified: Some(1_000),
        existing,
        failed: None,
    }
}

fn folder_plan(name: &str, files: usize, size: u64) -> Planned {
    let mut taken = HashMap::new();
    taken.insert(Vec::new(), HashSet::new());
    Planned {
        files: (0..files)
            .map(|index| planned_file(&[name, &format!("f{index}")], size, None))
            .collect(),
        folders: vec![PlannedFolder {
            relative: vec![name.to_owned()],
            modified: Some(500),
            create: true,
        }],
        taken,
    }
}

fn files(work: &[Work]) -> Vec<FileJob> {
    work.iter()
        .filter_map(|work| match work {
            Work::File(job) => Some(job.clone()),
            _ => None,
        })
        .collect()
}

/// Runs a queue's folder jobs by hand and gives back the file jobs it starts.
fn start(queue: &mut Queue, now: Instant) -> Vec<FileJob> {
    let mut started = Vec::new();
    let mut work = queue.next_work(now);
    while !work.is_empty() {
        let mut handled_jobs = false;
        for item in work {
            match item {
                Work::Folders { job, .. } => {
                    queue.folders_made(job, Vec::new(), now);
                    handled_jobs = true;
                }
                Work::File(job) => started.push(job),
                Work::FolderTimes { job, .. } => {
                    queue.times_set(job, now);
                    handled_jobs = true;
                }
                Work::Check { .. } | Work::Tar(_) | Work::TarCleanup { .. } => {}
            }
        }
        if !handled_jobs {
            break;
        }
        work = queue.next_work(now);
    }
    started
}

fn check_row(queue: &mut Queue, planned: Planned, now: Instant) -> u64 {
    let work = queue.next_work(now);
    let row = work
        .iter()
        .find_map(|work| match work {
            Work::Check { row, .. } => Some(*row),
            _ => None,
        })
        .expect("a check starts");
    queue.checked(row, planned, Vec::new(), Some(true), now);
    row
}

fn row_of(queue: &Queue, now: Instant, index: usize) -> QueueRow {
    queue.rows(now)[index].clone()
}

#[test]
fn sizes_speeds_and_times_are_written_out() {
    assert_eq!(format_size(512), "512 B");
    assert_eq!(format_size(5_347_738), "5.1 MB");
    assert_eq!(format_size(641_728_512), "612 MB");
    assert_eq!(format_size(186_368), "182 KB");
    assert_eq!(format_size(222_717_542), "212.4 MB");
    assert_eq!(format_speed(11_534_336), "11 MB/s");
    // Sizes from a server near u64::MAX (a sparse file) do not overflow.
    assert_eq!(format_size(u64::MAX), "16777216 TB");
    let near = u64::MAX - 1;
    assert!((fraction(near, u64::MAX, false) - 0.999).abs() < f32::EPSILON);
    assert_eq!(format_speed(11_953_766), "11.4 MB/s");
    assert_eq!(format_time_left(0), "1 s");
    assert_eq!(format_time_left(37), "37 s");
    assert_eq!(format_time_left(61), "2 min");
    assert_eq!(format_time_left(120), "2 min");
    assert_eq!(format_time_left(3_900), "1 h 5 min");
    assert_eq!(format_time_left(3_600), "1 h");
    assert_eq!(format_duration(Duration::from_millis(300)), "1 s");
    assert_eq!(format_duration(Duration::from_secs(54)), "54 s");
    assert_eq!(format_duration(Duration::from_secs(125)), "2 min 5 s");
}

#[test]
fn rows_are_counted_one_at_a_time_before_any_file_and_then_go_in_row_order() {
    let now = Instant::now();
    let mut queue = Queue::new(2);
    queue.set_online(true);
    queue.add(request("Holiday", true));
    queue.add(request("Other", true));
    // Only one row is checked at a time.
    let first = queue.next_work(now);
    let checks = first
        .iter()
        .filter(|work| matches!(work, Work::Check { .. }))
        .count();
    assert_eq!(checks, 1);
    assert_eq!(row_of(&queue, now, 0).state, RowState::Checking);
    assert_eq!(row_of(&queue, now, 0).status, "Counting…");
    assert_eq!(row_of(&queue, now, 1).state, RowState::Waiting);
    let Work::Check { row: holiday, .. } = first[0].clone() else {
        panic!("a check");
    };
    queue.checked(
        holiday,
        folder_plan("Holiday", 5, 100),
        Vec::new(),
        Some(true),
        now,
    );
    assert_eq!(row_of(&queue, now, 0).name, "Holiday/ (5 files)");
    // The counted row waits until the other one is counted too.
    let work = queue.next_work(now);
    assert!(matches!(work.as_slice(), [Work::Check { .. }]), "{work:?}");
    assert_eq!(row_of(&queue, now, 0).state, RowState::Waiting);
    assert_eq!(row_of(&queue, now, 1).state, RowState::Checking);
    let other = row_of(&queue, now, 1).id;
    queue.checked(
        other,
        folder_plan("Other", 2, 100),
        Vec::new(),
        Some(true),
        now,
    );
    // One row may use every slot; its folder job runs first.
    let mut running = start(&mut queue, now);
    assert_eq!(running.len(), 2);
    assert!(running.iter().all(|job| job.row == holiday));
    assert_eq!(queue.running_jobs(), 2);
    assert_eq!(row_of(&queue, now, 0).state, RowState::Running);
    assert_eq!(row_of(&queue, now, 1).state, RowState::Waiting);
    // Finishing one file starts the next file of the first row, not the second row.
    let done = running.remove(0);
    done.progress.store(100, Ordering::Relaxed);
    let later = now + Duration::from_secs(1);
    queue.file_finished(done.job, FileOutcome::Done, later);
    let next = files(&queue.next_work(later));
    assert_eq!(next.len(), 1);
    assert_eq!(next[0].row, holiday);
    assert_eq!(queue.running_jobs(), 2);
}

#[test]
fn row_state_speed_and_summary_follow_the_files() {
    let start_time = Instant::now();
    let mut queue = Queue::new(4);
    queue.set_online(true);
    queue.add(request("Holiday", true));
    check_row(&mut queue, folder_plan("Holiday", 2, 1_000_000), start_time);
    let jobs = start(&mut queue, start_time);
    assert_eq!(jobs.len(), 2);
    // Samples over 3 s with a fake clock: 500 000 bytes a second in all.
    for second in 0..=3_u64 {
        let now = start_time + Duration::from_secs(second);
        jobs[0].progress.store(second * 125_000, Ordering::Relaxed);
        jobs[1].progress.store(second * 125_000, Ordering::Relaxed);
        queue.sample(now);
    }
    let now = start_time + Duration::from_secs(3);
    let row = row_of(&queue, now, 0);
    assert_eq!(row.state, RowState::Running);
    assert_eq!(row.speed_bytes, 250_000);
    assert_eq!(row.speed, "244.1 KB/s");
    // 1 250 000 bytes left at 250 000 B/s.
    assert_eq!(row.status, "5 s");
    assert_eq!(row.buttons, vec![RowButton::Pause, RowButton::Cancel]);
    let summary = summarize(&queue.rows(now), false).expect("a summary");
    assert_eq!(summary.counts, "0 of 2 files");
    assert_eq!(summary.rate, "37 % · 244.1 KB/s");
    assert_eq!(
        summarize(&queue.rows(now), true).expect("a summary").rate,
        "37 % · paused"
    );
    for job in &jobs {
        job.progress.store(1_000_000, Ordering::Relaxed);
        queue.file_finished(job.job, FileOutcome::Done, now);
    }
    // The folder gets its time, then the row is done and logged.
    let work = queue.next_work(now);
    let Some(Work::FolderTimes { job, times, .. }) = work.first().cloned() else {
        panic!("folder times");
    };
    assert_eq!(times, vec![("/srv/Holiday".to_owned(), 500)]);
    queue.times_set(job, now);
    let row = row_of(&queue, now, 0);
    assert_eq!(
        (row.state, row.status.as_str(), row.buttons.clone()),
        (RowState::Done, "Done", Vec::new())
    );
    assert!((row.progress - 1.0).abs() < f32::EPSILON);
    let logs = queue.take_logs();
    assert_eq!(
        logs.last().map(|(_, line)| line.as_str()),
        Some("Done Holiday/ in 3 s (651 KB/s)")
    );
    let summary = summarize(&queue.rows(now), false).expect("a summary");
    assert_eq!(
        (summary.counts.as_str(), summary.rate.as_str()),
        ("2 files uploaded", "100 %")
    );
    queue.clear_finished();
    assert!(queue.is_empty());
    assert_eq!(summarize(&queue.rows(now), false), None);
}

#[test]
fn a_failed_file_fails_its_row_and_retry_sends_only_the_rest() {
    let now = Instant::now();
    let mut queue = Queue::new(4);
    queue.set_online(true);
    queue.add(request("Holiday", true));
    let row = check_row(&mut queue, folder_plan("Holiday", 3, 10), now);
    let jobs = start(&mut queue, now);
    assert_eq!(jobs.len(), 3);
    queue.file_finished(jobs[0].job, FileOutcome::Done, now);
    queue.file_finished(
        jobs[1].job,
        FileOutcome::Failed("Permission denied.".to_owned()),
        now,
    );
    queue.file_finished(jobs[2].job, FileOutcome::Done, now);
    let _ = start(&mut queue, now);
    let failed = row_of(&queue, now, 0);
    assert_eq!(failed.state, RowState::Failed);
    assert_eq!(failed.note, "1 of 3 files failed: Permission denied");
    assert_eq!(failed.buttons, vec![RowButton::Retry]);
    let logs = queue.take_logs();
    assert!(logs.contains(&(
        LogLevel::Error,
        "D:\\Photos\\Holiday\\f1: Permission denied.".to_owned()
    )));
    assert_eq!(busy_counts(&queue.rows(now)).transfers(), 0);
    // Retry checks the row again: the finished files stay done, and a destination file
    // with the same size and time counts as done without asking.
    queue.retry_failed();
    assert_eq!(row_of(&queue, now, 0).state, RowState::Waiting);
    let mut plan = folder_plan("Holiday", 3, 10);
    plan.files[1].existing = Some(DestEntry {
        name: "f1".to_owned(),
        folder: false,
        size: 10,
        modified: Some(1_000),
        permissions: None,
    });
    plan.folders[0].create = false;
    let again = check_row(&mut queue, plan, now);
    assert_eq!(again, row);
    assert!(start(&mut queue, now).is_empty());
    let _ = start(&mut queue, now);
    assert_eq!(row_of(&queue, now, 0).state, RowState::Done);
    assert!(queue.question().is_none());
}

#[test]
fn a_disconnect_pauses_and_the_reconnect_goes_on_from_the_part_files() {
    let now = Instant::now();
    let mut queue = Queue::new(2);
    queue.set_online(true);
    queue.add(request("Holiday", true));
    check_row(&mut queue, folder_plan("Holiday", 3, 100), now);
    let jobs = start(&mut queue, now);
    assert_eq!(jobs.len(), 2);
    jobs[0].progress.store(60, Ordering::Relaxed);
    let part = PartFile {
        path: "/srv/Holiday/.f0.penssh-part".to_owned(),
        size: 100,
        modified: Some(500),
    };
    jobs[0].track.set_part(part.clone());
    // A row added while the first one runs is checked next to its files.
    queue.add(request("Later", true));
    assert!(matches!(
        queue.next_work(now).as_slice(),
        [Work::Check { .. }]
    ));
    assert_eq!(queue.rows(now)[1].state, RowState::Checking);
    let (stopped, stop_check) = queue.set_online(false);
    assert_eq!(stopped.len(), 2);
    assert!(stop_check);
    let rows = queue.rows(now);
    assert_eq!(rows[0].state, RowState::Paused);
    assert_eq!(rows[0].status, "Paused");
    assert_eq!(rows[1].state, RowState::Paused);
    assert_eq!(busy_counts(&rows).waiting, 2);
    assert!(queue.next_work(now).is_empty());
    // Reports of the stopped jobs change nothing.
    queue.file_finished(jobs[0].job, FileOutcome::Cancelled, now);
    assert_eq!(queue.rows(now)[0].state, RowState::Paused);
    // Back online: the files look at the destination first; the one that wrote a part
    // file goes on from it, the other starts at 0.
    queue.set_online(true);
    let work = queue.next_work(now);
    assert!(work.iter().any(|work| matches!(work, Work::Check { .. })));
    let restarted = files(&work);
    assert_eq!(restarted.len(), 2);
    assert!(restarted.iter().all(|job| job.recheck));
    assert!(
        restarted
            .iter()
            .all(|job| job.progress.load(Ordering::Relaxed) == 0)
    );
    assert_eq!(restarted[0].source, jobs[0].source);
    assert_eq!(restarted[0].resume, Some(part));
    assert_eq!(restarted[1].resume, None);
    assert_eq!(queue.rows(now)[0].state, RowState::Running);
}

#[test]
fn the_dialog_asks_one_clash_at_a_time_and_do_the_same_answers_the_rest() {
    let now = Instant::now();
    let mut queue = Queue::new(4);
    queue.set_online(true);
    queue.add(request("Holiday", true));
    let there = |name: &str, modified: i64| {
        Some(DestEntry {
            name: name.to_owned(),
            folder: false,
            size: 1,
            modified: Some(modified),
            permissions: None,
        })
    };
    let mut plan = folder_plan("Holiday", 0, 0);
    plan.folders[0].create = false;
    plan.files = vec![
        planned_file(&["Holiday", "a.jpg"], 5, there("a.jpg", 900)),
        planned_file(&["Holiday", "b.jpg"], 5, None),
        planned_file(&["Holiday", "c.jpg"], 5, there("c.jpg", 1_000)),
        planned_file(&["Holiday", "d.jpg"], 5, there("d.jpg", 900)),
    ];
    plan.taken.insert(
        vec!["Holiday".to_owned()],
        HashSet::from([
            "a.jpg".to_owned(),
            "a (1).jpg".to_owned(),
            "c.jpg".to_owned(),
            "d.jpg".to_owned(),
        ]),
    );
    check_row(&mut queue, plan, now);
    // The file without a clash goes while the dialog waits.
    let started = start(&mut queue, now);
    assert_eq!(started.len(), 1);
    assert_eq!(started[0].name, "b.jpg");
    assert_eq!(row_of(&queue, now, 0).state, RowState::Running);
    let question = queue.question().expect("a question");
    assert_eq!(question.name, "a.jpg");
    assert_eq!(question.folder, "/srv/Holiday");
    assert_eq!(question.others, 2);
    assert_eq!(question.free_name, "a (2).jpg");
    assert!(question.incoming_newer);
    assert_eq!(question.suggested, ClashAnswer::OverwriteIfNewer);
    // A stale answer is ignored.
    queue.answer(question.serial + 1, ClashAnswer::Skip, true);
    assert!(queue.question().is_some());
    // Keep both for this one only.
    queue.answer(question.serial, ClashAnswer::KeepBoth, false);
    let kept = files(&queue.next_work(now));
    assert_eq!(kept.len(), 1);
    assert_eq!(
        (kept[0].name.as_str(), kept[0].overwrite),
        ("a (2).jpg", false)
    );
    let second = queue.question().expect("the next question");
    assert_eq!((second.name.as_str(), second.others), ("c.jpg", 1));
    assert_eq!(second.suggested, ClashAnswer::KeepBoth);
    // Overwrite if newer for the rest: c.jpg is not newer (skipped), d.jpg is.
    queue.answer(second.serial, ClashAnswer::OverwriteIfNewer, true);
    let rest = files(&queue.next_work(now));
    assert_eq!(rest.len(), 1);
    assert_eq!((rest[0].name.as_str(), rest[0].overwrite), ("d.jpg", true));
    assert!(queue.question().is_none());
    let logs = queue.take_logs();
    assert!(logs.contains(&(
        LogLevel::Info,
        "Skipped c.jpg: not newer than the copy on the server".to_owned()
    )));
}

#[test]
fn keep_both_never_picks_a_name_the_row_itself_creates() {
    let now = Instant::now();
    let mut queue = Queue::new(4);
    queue.set_online(true);
    queue.add(request("Holiday", true));
    let file = |name: &str| WalkEntry {
        relative: vec!["Holiday".to_owned(), name.to_owned()],
        kind: WalkKind::File {
            source: format!("D:\\Photos\\Holiday\\{name}"),
            size: 5,
            modified: Some(2_000),
        },
    };
    let entries = vec![
        WalkEntry {
            relative: vec!["Holiday".to_owned()],
            kind: WalkKind::Folder { modified: None },
        },
        file("a.jpg"),
        file("a (1).jpg"),
    ];
    let mut listings = HashMap::new();
    listings.insert(
        Vec::new(),
        vec![DestEntry {
            name: "Holiday".to_owned(),
            folder: true,
            size: 0,
            modified: None,
            permissions: None,
        }],
    );
    listings.insert(
        vec!["Holiday".to_owned()],
        vec![DestEntry {
            name: "a.jpg".to_owned(),
            folder: false,
            size: 1,
            modified: Some(1_000),
            permissions: None,
        }],
    );
    let planned = plan(&entries, &listings, Direction::Upload);
    check_row(&mut queue, planned, now);
    let started = start(&mut queue, now);
    assert_eq!(started.len(), 1);
    assert_eq!(started[0].name, "a (1).jpg");
    let question = queue.question().expect("a question");
    assert_eq!(question.free_name, "a (2).jpg");
    queue.answer(question.serial, ClashAnswer::KeepBoth, false);
    let kept = files(&queue.next_work(now));
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].name, "a (2).jpg");
}

#[test]
fn asking_and_waiting_rows_show_their_texts() {
    let now = Instant::now();
    let mut queue = Queue::new(4);
    queue.set_online(true);
    queue.add(request("Holiday", true));
    let waiting = row_of(&queue, now, 0);
    assert_eq!(waiting.state, RowState::Waiting);
    assert_eq!(waiting.name, "Holiday/");
    assert!(!waiting.files_known);
    let mut plan = folder_plan("Holiday", 1, 10);
    plan.files[0].existing = Some(existing("f0", 3, None));
    check_row(&mut queue, plan, now);
    assert!(start(&mut queue, now).is_empty());
    let asking = row_of(&queue, now, 0);
    assert_eq!(asking.state, RowState::Asking);
    assert_eq!(asking.name, "Holiday/ (0 of 1 file)");
    // Waiting for a free slot keeps the plain name.
    let mut queue = Queue::new(1);
    queue.set_online(true);
    queue.add(request("Big", true));
    check_row(&mut queue, folder_plan("Big", 3, 10), now);
    let _ = start(&mut queue, now);
    queue.add(request("Next", true));
    check_row(&mut queue, folder_plan("Next", 2, 10), now);
    let _ = start(&mut queue, now);
    let next = row_of(&queue, now, 1);
    assert_eq!(next.state, RowState::Waiting);
    assert_eq!(next.name, "Next/ (2 files)");
}

#[test]
fn row_texts_group_thousands_and_a_retry_hides_the_old_count() {
    let (mut queue, now) = tar_queue(2100, 1_000);
    let jobs = tar_jobs(&queue.next_work(now));
    assert_eq!(
        row_of(&queue, now, 0).name,
        "Holiday/ (0 of 2,100 files, tar stream)"
    );
    queue.tar_finished(
        jobs[0].job,
        outcome(StreamEnd::Finished, Vec::new(), Vec::new(), None),
        now,
    );
    assert_eq!(
        row_of(&queue, now, 0).name,
        "Holiday/ (1,000 of 2,100 files, tar stream)"
    );
    queue.tar_finished(
        jobs[1].job,
        outcome(
            StreamEnd::Failed("tar: broken".to_owned()),
            Vec::new(),
            Vec::new(),
            Some(HashSet::new()),
        ),
        now,
    );
    queue.tar_finished(
        jobs[2].job,
        outcome(
            StreamEnd::Failed("tar: broken".to_owned()),
            Vec::new(),
            Vec::new(),
            Some(HashSet::new()),
        ),
        now,
    );
    let _ = start(&mut queue, now);
    let failed = row_of(&queue, now, 0);
    assert_eq!(failed.state, RowState::Failed);
    assert_eq!(failed.files_done, 1000);

    // Retry checks the row again: no file count is reported until it is known.
    queue.retry(failed.id);
    let rechecking = row_of(&queue, now, 0);
    assert!(!rechecking.files_known);
    assert_eq!((rechecking.files_done, rechecking.files_total), (0, 0));
    let summary = summarize(&queue.rows(now), false).expect("a summary");
    assert_eq!(summary.counts, "Counting files…");
    assert!(summary.counting);
}

#[test]
fn a_row_waiting_for_the_dialog_is_asking() {
    let now = Instant::now();
    let mut queue = Queue::new(4);
    queue.set_online(true);
    queue.add(request("IMG_1.jpg", false));
    let mut plan = Planned::default();
    plan.taken
        .insert(Vec::new(), HashSet::from(["IMG_1.jpg".to_owned()]));
    plan.files = vec![planned_file(
        &["IMG_1.jpg"],
        10,
        Some(DestEntry {
            name: "IMG_1.jpg".to_owned(),
            folder: false,
            size: 3,
            modified: None,
            permissions: None,
        }),
    )];
    check_row(&mut queue, plan, now);
    assert!(start(&mut queue, now).is_empty());
    let row = row_of(&queue, now, 0);
    assert_eq!(
        (row.state, row.status.as_str()),
        (RowState::Asking, "Asking…")
    );
    let question = queue.question().expect("a question");
    assert_eq!(question.others, 0);
    assert_eq!(question.others_text(), None);
    queue.answer(question.serial, ClashAnswer::Skip, false);
    let _ = start(&mut queue, now);
    // Skip leaves the file; it counts as done.
    assert_eq!(row_of(&queue, now, 0).state, RowState::Done);
}

#[test]
fn cancel_removes_the_row_and_stops_its_work() {
    let now = Instant::now();
    let mut queue = Queue::new(4);
    queue.set_online(true);
    queue.add(request("IMG_1.jpg", false));
    let first = queue.next_work(now);
    let Some(Work::Check { row, .. }) = first.first().cloned() else {
        panic!("a check");
    };
    let mut plan = Planned::default();
    plan.taken.insert(Vec::new(), HashSet::new());
    plan.files = vec![planned_file(&["IMG_1.jpg"], 10, None)];
    queue.checked(row, plan, Vec::new(), Some(false), now);
    let work = queue.next_work(now);
    let jobs = files(&work);
    assert_eq!(jobs.len(), 1);
    assert_eq!(row_of(&queue, now, 0).name, "IMG_1.jpg");
    queue.add(request("Holiday", true));
    assert!(matches!(
        queue.next_work(now).as_slice(),
        [Work::Check { .. }]
    ));
    let (stopped, stop_check) = queue.cancel(row).expect("the row");
    assert_eq!(stopped, vec![jobs[0].job]);
    assert!(!stop_check);
    assert_eq!(queue.len(), 1);
    assert_eq!(
        queue.take_logs().last(),
        Some(&(LogLevel::Info, "Cancelled IMG_1.jpg".to_owned()))
    );
    // The second row is being checked: cancelling it stops the check.
    let second = queue.rows(now)[0].id;
    assert_eq!(queue.cancel(second).map(|(_, check)| check), Some(true));
    assert!(queue.is_empty());
    assert!(queue.cancel(second).is_none());
}

#[test]
fn a_single_failed_file_shows_its_reason() {
    let now = Instant::now();
    let mut queue = Queue::new(4);
    queue.set_online(true);
    queue.add(request("IMG_1.jpg", false));
    let mut plan = Planned::default();
    plan.taken.insert(Vec::new(), HashSet::new());
    let mut file = planned_file(&["IMG_1.jpg"], 10, None);
    file.failed = Some("Permission denied.".to_owned());
    plan.files = vec![file];
    let work = queue.next_work(now);
    let Some(Work::Check { row, .. }) = work.first().cloned() else {
        panic!("a check");
    };
    queue.checked(row, plan, Vec::new(), Some(false), now);
    let _ = start(&mut queue, now);
    let failed = row_of(&queue, now, 0);
    assert_eq!(failed.state, RowState::Failed);
    assert_eq!(failed.note, "Permission denied");
    let summary = summarize(&queue.rows(now), false).expect("a summary");
    assert_eq!(
        (summary.counts.as_str(), summary.rate.as_str()),
        ("0 files uploaded · 1 failed", "100 %")
    );
}

#[test]
fn a_failure_found_by_the_check_of_a_retry_is_logged() {
    let now = Instant::now();
    let mut queue = Queue::new(4);
    queue.set_online(true);
    queue.add(request("Holiday", true));
    check_row(&mut queue, folder_plan("Holiday", 1, 10), now);
    let jobs = start(&mut queue, now);
    queue.file_finished(
        jobs[0].job,
        FileOutcome::Failed("Connection lost.".to_owned()),
        now,
    );
    let _ = start(&mut queue, now);
    let _ = queue.take_logs();
    queue.retry_failed();
    let mut plan = folder_plan("Holiday", 1, 10);
    plan.files[0].failed = Some("The file is gone.".to_owned());
    check_row(&mut queue, plan, now);
    let _ = start(&mut queue, now);
    let _ = start(&mut queue, now);
    assert_eq!(row_of(&queue, now, 0).state, RowState::Failed);
    assert!(queue.take_logs().contains(&(
        LogLevel::Error,
        "D:\\Photos\\Holiday\\f0: The file is gone.".to_owned()
    )));
}

#[test]
fn the_summary_of_huge_rows_does_not_overflow() {
    let (mut rows, _) = crate::fixtures::queue_2_1b(false);
    for row in &mut rows {
        row.bytes_total = u64::MAX;
        row.bytes_done = u64::MAX / 2;
        row.speed_bytes = u64::MAX;
        row.files_total = usize::MAX;
        row.files_done = usize::MAX;
        row.files_progress = u64::MAX;
    }
    let summary = summarize(&rows, false).expect("a summary");
    assert!(summary.rate.starts_with("100 % · "), "{}", summary.rate);
}

#[test]
fn busy_counts_split_running_from_waiting() {
    let (rows, _) = crate::fixtures::queue_2_1b(false);
    let busy = busy_counts(&rows);
    assert_eq!((busy.running, busy.waiting), (2, 1));
    assert!(busy.any());
    let (edit_rows, _) = crate::fixtures::queue_2_1f();
    let busy = busy_counts(&edit_rows);
    assert_eq!(busy.editing, vec!["config.php".to_owned()]);
    assert_eq!((busy.running, busy.waiting), (2, 1));
}

/// The tar batches of some work.
fn tar_jobs(work: &[Work]) -> Vec<TarJob> {
    work.iter()
        .filter_map(|work| match work {
            Work::Tar(job) => Some(job.clone()),
            _ => None,
        })
        .collect()
}

/// The first tar batch of some work.
fn tar_job(work: &[Work]) -> Option<TarJob> {
    tar_jobs(work).into_iter().next()
}

/// A queue with tar found and one checked folder row.
fn tar_queue_of(planned: Planned) -> (Queue, Instant) {
    let now = Instant::now();
    let mut queue = Queue::new(4);
    queue.set_online(true);
    queue.set_tar_found(Some(true));
    queue.add(request("Holiday", true));
    check_row(&mut queue, planned, now);
    (queue, now)
}

/// A queue with tar found and one checked folder row of `count` files of `size` bytes.
fn tar_queue(count: usize, size: u64) -> (Queue, Instant) {
    tar_queue_of(folder_plan("Holiday", count, size))
}

/// A tar outcome.
fn outcome(
    end: StreamEnd,
    clashes: Vec<(usize, DestEntry)>,
    unreadable: Vec<(usize, String)>,
    whole: Option<HashSet<usize>>,
) -> TarOutcome {
    TarOutcome {
        end,
        clashes,
        already: Vec::new(),
        unreadable,
        whole,
    }
}

/// A file of the destination.
fn existing(name: &str, size: u64, modified: Option<i64>) -> DestEntry {
    DestEntry {
        name: name.to_owned(),
        folder: false,
        size,
        modified,
        permissions: Some(0o640),
    }
}

/// A planned folder.
fn planned_folder(relative: &[&str], create: bool) -> PlannedFolder {
    PlannedFolder {
        relative: relative.iter().map(|part| (*part).to_owned()).collect(),
        modified: Some(500),
        create,
    }
}

#[test]
fn the_tar_choice_needs_fifty_small_files_without_a_clash() {
    let (mut queue, now) = tar_queue(49, 20_000);
    assert_eq!(start(&mut queue, now).len(), 4, "one by one, four at once");
    assert!(!row_of(&queue, now, 0).name.contains("tar stream"));

    let (mut queue, now) = tar_queue(50, 20_000);
    let work = queue.next_work(now);
    let job = tar_job(&work).expect("a tar batch");
    assert_eq!(job.files.len(), 50);
    assert_eq!(job.destination, "/srv");
    assert!(!job.overwrite);
    assert_eq!(job.folders.len(), 1, "the batch makes the new folder");
    assert!(
        job.existing_folders.is_empty(),
        "a new folder needs no listing"
    );
    assert_eq!(work.len(), 1, "no folder job: the batch makes the folders");
    assert_eq!(queue.running_jobs(), 1, "the batch takes one slot");
    let row = row_of(&queue, now, 0);
    assert_eq!(row.name, "Holiday/ (0 of 50 files, tar stream)");
    assert_eq!(row.state, RowState::Running);
    assert!(queue.take_logs().contains(&(
        LogLevel::Info,
        "Upload Holiday/ in 1 tar batch (50 files, 976.6 KB)".to_owned()
    )));

    // A file of exactly 1 MiB is small; one byte more is not, whatever the average.
    let (mut queue, now) = tar_queue(50, 1024 * 1024);
    assert!(tar_job(&queue.next_work(now)).is_some());
    let mut plan = folder_plan("Holiday", 50, 1_000);
    plan.files[0].size = 1024 * 1024 + 1;
    let (mut queue, now) = tar_queue_of(plan);
    assert!(tar_job(&queue.next_work(now)).is_none());
}

#[test]
fn big_files_go_one_by_one_next_to_the_batches() {
    let mut plan = folder_plan("Holiday", 53, 1_000);
    for file in plan.files.iter_mut().take(3) {
        file.size = 5 * 1024 * 1024;
    }
    let (mut queue, now) = tar_queue_of(plan);
    let work = queue.next_work(now);
    let job = tar_job(&work).expect("a tar batch");
    assert_eq!(job.files.len(), 50);
    // The big files need their folder first: the folder step runs next to the batch.
    let Some(Work::Folders { job: folders, .. }) = work.get(1).cloned() else {
        panic!("the folder step: {work:?}");
    };
    queue.folders_made(folders, Vec::new(), now);
    let big = files(&queue.next_work(now));
    assert_eq!(
        big.len(),
        3,
        "the batch and three big files take the four slots"
    );
    assert!(big.iter().all(|file| file.size == 5 * 1024 * 1024));
}

#[test]
fn batches_keep_the_files_of_a_folder_together_and_run_in_parallel() {
    let mut taken = HashMap::new();
    taken.insert(Vec::new(), HashSet::new());
    let mut files_planned = Vec::new();
    // Three folders of 834, 833 and 833 files, listed mixed up.
    for index in 0..2500 {
        let folder = ["a", "b", "c"][index % 3];
        files_planned.push(planned_file(
            &["Holiday", folder, &format!("f{index}")],
            1_000,
            None,
        ));
    }
    let planned = Planned {
        files: files_planned,
        folders: vec![
            planned_folder(&["Holiday"], true),
            planned_folder(&["Holiday", "a"], true),
            planned_folder(&["Holiday", "b"], true),
            planned_folder(&["Holiday", "c"], true),
            planned_folder(&["Holiday", "empty"], true),
        ],
        taken,
    };
    let (mut queue, now) = tar_queue_of(planned);
    let work = queue.next_work(now);
    let jobs = tar_jobs(&work);
    assert_eq!(jobs.len(), 3, "three batches run at once");
    assert_eq!(
        jobs.iter().map(|job| job.files.len()).collect::<Vec<_>>(),
        [1000, 1000, 500]
    );
    let folder_of = |file: &StreamFile| file.relative[1].clone();
    // The first batch: all of "a", then the start of "b".
    assert!(
        jobs[0].files[..834]
            .iter()
            .all(|file| folder_of(file) == "a")
    );
    assert!(
        jobs[0].files[834..]
            .iter()
            .all(|file| folder_of(file) == "b")
    );
    let names = |job: &TarJob| -> Vec<String> {
        job.folders
            .iter()
            .map(|folder| folder.relative.join("/"))
            .collect()
    };
    assert_eq!(
        names(&jobs[0]),
        ["Holiday", "Holiday/a", "Holiday/b", "Holiday/empty"],
        "the first batch also makes the empty folder"
    );
    assert_eq!(names(&jobs[1]), ["Holiday", "Holiday/b", "Holiday/c"]);
    assert_eq!(names(&jobs[2]), ["Holiday", "Holiday/c"]);
    assert!(queue.take_logs().contains(&(
        LogLevel::Info,
        "Upload Holiday/ in 3 tar batches (2,500 files, 2.4 MB)".to_owned()
    )));
    jobs[1].progress.store(30_000, Ordering::Relaxed);
    jobs[2].progress.store(20_000, Ordering::Relaxed);
    assert_eq!(row_of(&queue, now, 0).bytes_done, 50_000);

    // Folder times come after the last batch, deepest first.
    for job in &jobs[..2] {
        queue.tar_finished(
            job.job,
            outcome(StreamEnd::Finished, Vec::new(), Vec::new(), None),
            now,
        );
    }
    assert!(queue.next_work(now).is_empty(), "the third batch runs");
    queue.tar_finished(
        jobs[2].job,
        outcome(StreamEnd::Finished, Vec::new(), Vec::new(), None),
        now,
    );
    let Some(Work::FolderTimes { job, times, .. }) = queue.next_work(now).first().cloned() else {
        panic!("the folder times");
    };
    assert_eq!(
        times.last().map(|(path, _)| path.as_str()),
        Some("/srv/Holiday")
    );
    assert_eq!(times.len(), 5);
    queue.times_set(job, now);
    assert_eq!(row_of(&queue, now, 0).state, RowState::Done);
}

#[test]
fn clashing_files_ask_and_do_the_same_overwrite_makes_an_overwrite_batch() {
    let mut plan = folder_plan("Holiday", 120, 1_000);
    plan.folders[0].create = false;
    for file in plan.files.iter_mut().take(55) {
        file.existing = Some(existing(&file.relative[1], 7, Some(1)));
    }
    let (mut queue, now) = tar_queue_of(plan);
    let job = tar_job(&queue.next_work(now)).expect("a plain batch");
    assert_eq!(job.files.len(), 65, "the clashing files are left out");
    assert_eq!(job.existing_folders, vec!["/srv/Holiday".to_owned()]);
    let _ = queue.next_work(now);
    let question = queue.question().expect("the clashes ask meanwhile");
    assert_eq!(question.others, 54);
    queue.answer(question.serial, ClashAnswer::Overwrite, true);
    assert!(queue.take_logs().contains(&(
        LogLevel::Info,
        "Overwrite 54 files of Holiday/ in 1 tar batch (52.7 KB)".to_owned()
    )));
    let work = queue.next_work(now);
    let overwrite = tar_job(&work).expect("an overwrite batch");
    assert!(overwrite.overwrite);
    assert_eq!(overwrite.files.len(), 54);
    assert!(overwrite.folders.is_empty());
    assert!(overwrite.existing_folders.is_empty());
    assert!(
        overwrite.files.iter().all(|file| file.mode == Some(0o640)),
        "the headers keep the replaced files' permission bits"
    );
    assert_eq!(overwrite.sent[0].original, Some((7, Some(1))));
    let asked = files(&work);
    assert_eq!(asked.len(), 1, "the asked file goes one by one");
    assert!(asked[0].overwrite);
    let asked = files(&work);
    assert_eq!(asked.len(), 1, "the asked file goes one by one");
    assert!(asked[0].overwrite); // tar fails after 10 files: those are done; the 44 originals it did not reach fail, so
    // Retry sends them again.
    let reason = "tar: f20: Cannot write: No space left on device";
    queue.tar_finished(
        overwrite.job,
        outcome(
            StreamEnd::Failed(reason.to_owned()),
            Vec::new(),
            Vec::new(),
            Some((0..10).collect()),
        ),
        now,
    );
    queue.tar_finished(
        job.job,
        outcome(StreamEnd::Finished, Vec::new(), Vec::new(), None),
        now,
    );
    queue.file_finished(asked[0].job, FileOutcome::Done, now);
    let _ = start(&mut queue, now);
    let row = row_of(&queue, now, 0);
    assert_eq!(row.state, RowState::Failed);
    assert_eq!(row.note, format!("44 of 120 files failed: {reason}"));
}

#[test]
fn few_overwritten_files_go_one_by_one() {
    let mut plan = folder_plan("Holiday", 60, 1_000);
    plan.folders[0].create = false;
    for file in plan.files.iter_mut().take(10) {
        file.existing = Some(existing(&file.relative[1], 7, Some(1)));
    }
    let (mut queue, now) = tar_queue_of(plan);
    let _ = queue.next_work(now);
    let question = queue.question().expect("a clash asks");
    queue.answer(question.serial, ClashAnswer::Overwrite, true);
    let work = queue.next_work(now);
    assert!(tar_job(&work).is_none());
    assert_eq!(files(&work).len(), 3, "one by one in the free slots");
}

#[test]
fn a_file_that_appeared_before_the_batch_asks_instead() {
    let (mut queue, now) = tar_queue(50, 1_000);
    let job = tar_job(&queue.next_work(now)).expect("a tar batch");
    let appeared = DestEntry {
        name: "f7".to_owned(),
        folder: false,
        size: 3,
        modified: Some(1),
        permissions: None,
    };
    queue.tar_finished(
        job.job,
        outcome(
            StreamEnd::Finished,
            vec![(7, appeared)],
            vec![(8, "Permission denied.".to_owned())],
            None,
        ),
        now,
    );
    let _ = queue.next_work(now);
    let question = queue.question().expect("the new clash asks");
    assert_eq!(question.name, "f7");
    assert!(queue.take_logs().contains(&(
        LogLevel::Error,
        "D:\\Photos\\Holiday\\f8: Permission denied.".to_owned()
    )));
}

#[test]
fn no_tar_without_the_probe_and_never_for_downloads() {
    // The probe has not answered: the row waits.
    let now = Instant::now();
    let mut queue = Queue::new(4);
    queue.set_online(true);
    queue.add(request("Holiday", true));
    check_row(&mut queue, folder_plan("Holiday", 60, 1_000), now);
    assert!(queue.next_work(now).is_empty());
    assert_eq!(row_of(&queue, now, 0).state, RowState::Waiting);
    // No tar on the server: one by one.
    queue.set_tar_found(Some(false));
    let work = queue.next_work(now);
    assert!(tar_job(&work).is_none());
    assert!(!work.is_empty());
    assert!(!row_of(&queue, now, 0).name.contains("tar stream"));

    let mut queue = Queue::new(4);
    queue.set_online(true);
    queue.set_tar_found(Some(true));
    let mut download = request("Holiday", true);
    download.direction = Direction::Download;
    download.destination = Folder::local("D:", vec!["Photos".to_owned()]);
    queue.add(download);
    check_row(&mut queue, folder_plan("Holiday", 60, 1_000), now);
    assert!(tar_job(&queue.next_work(now)).is_none());
}

#[test]
fn transfers_wait_until_the_server_is_ready() {
    let now = Instant::now();
    let mut queue = Queue::new(4);
    queue.set_online(true);
    queue.set_tar_found(Some(true));
    queue.set_ready(false);
    queue.add(request("Holiday", true));
    check_row(&mut queue, folder_plan("Holiday", 60, 1_000), now);
    assert!(queue.next_work(now).is_empty(), "only Checking runs");
    queue.set_ready(true);
    assert!(tar_job(&queue.next_work(now)).is_some());
}

#[test]
fn tar_batch_files_count_when_their_batch_unpacks_and_a_stop_counts_again() {
    let (mut queue, now) = tar_queue(1200, 1_000);
    let jobs = tar_jobs(&queue.next_work(now));
    assert_eq!(jobs.len(), 2, "batches of 1000 and 200 files");
    let row = row_of(&queue, now, 0);
    assert_eq!(row.name, "Holiday/ (0 of 1,200 files, tar stream)");
    assert_eq!((row.files_done, row.files_total), (0, 1200));
    // Uploaded bytes alone count no file.
    jobs[0].progress.store(500_000, Ordering::Relaxed);
    assert_eq!(row_of(&queue, now, 0).files_done, 0);

    queue.tar_finished(
        jobs[0].job,
        outcome(StreamEnd::Finished, Vec::new(), Vec::new(), None),
        now,
    );
    let row = row_of(&queue, now, 0);
    assert_eq!(row.name, "Holiday/ (1,000 of 1,200 files, tar stream)");
    assert_eq!(row.files_done, 1000);

    // The second batch fails after tar unpacked 150 of its files: the count is taken again
    // from the files that are whole, and a Failed row keeps its plain name.
    queue.tar_finished(
        jobs[1].job,
        outcome(
            StreamEnd::Failed("tar: No space left on device".to_owned()),
            Vec::new(),
            Vec::new(),
            Some((0..150).collect()),
        ),
        now,
    );
    let _ = start(&mut queue, now);
    let row = row_of(&queue, now, 0);
    assert_eq!(row.state, RowState::Failed);
    assert_eq!(row.name, "Holiday/ (1,200 files, tar stream)");
    assert_eq!(row.files_done, 1150);
}

#[test]
fn a_paused_row_keeps_its_count_and_a_done_row_shows_the_plain_name() {
    let (mut queue, now) = tar_queue(50, 1_000);
    let job = tar_job(&queue.next_work(now)).expect("a tar batch");
    queue.set_online(false);
    let row = row_of(&queue, now, 0);
    assert_eq!(row.state, RowState::Paused);
    assert_eq!(row.name, "Holiday/ (0 of 50 files, tar stream)");
    queue.set_online(true);
    let job = tar_job(&queue.next_work(now)).unwrap_or(job);
    queue.tar_finished(
        job.job,
        outcome(StreamEnd::Finished, Vec::new(), Vec::new(), None),
        now,
    );
    let _ = start(&mut queue, now);
    let row = row_of(&queue, now, 0);
    assert_eq!(row.state, RowState::Done);
    assert_eq!(row.name, "Holiday/ (50 files, tar stream)");
    assert_eq!(row.files_done, 50);
}

#[test]
fn work_added_to_a_running_batch_is_counted_while_the_started_rows_go_on() {
    let (mut queue, now) = tar_queue(2100, 1_000);
    let jobs = tar_jobs(&queue.next_work(now));
    queue.tar_finished(
        jobs[0].job,
        outcome(StreamEnd::Finished, Vec::new(), Vec::new(), None),
        now,
    );
    let summary = summarize(&queue.rows(now), false).expect("a summary");
    assert_eq!(
        (summary.counts.as_str(), summary.rate.as_str()),
        ("1,000 of 2,100 files", "47 %")
    );
    let running = queue.running_jobs();

    // A row added while the batch runs joins it: the summary counts files again.
    queue.add(request("Other", true));
    let work = queue.next_work(now);
    assert!(matches!(work.as_slice(), [Work::Check { .. }]), "{work:?}");
    let rows = queue.rows(now);
    assert!(rows.iter().all(|row| row.in_batch));
    let summary = summarize(&rows, false).expect("a summary");
    assert!(summary.counting);
    assert_eq!(summary.counts, "Counting files… · 2,100 files found");
    assert_eq!(queue.running_jobs(), running, "the started batches go on");

    // Counted, the percent is taken on the new total and the new row's files start.
    let other = rows[1].id;
    queue.checked(
        other,
        folder_plan("Other", 2, 10),
        Vec::new(),
        Some(true),
        now,
    );
    let summary = summarize(&queue.rows(now), false).expect("a summary");
    assert!(!summary.counting);
    assert_eq!(
        (summary.counts.as_str(), summary.rate.as_str()),
        ("1,000 of 2,102 files", "47 %")
    );
    let started = start(&mut queue, now);
    assert!(started.iter().all(|job| job.row == other));
    assert_eq!(started.len(), 2);
}

#[test]
fn a_folder_row_while_running_shows_its_files_done_of_all() {
    let start_time = Instant::now();
    let mut queue = Queue::new(4);
    queue.set_online(true);
    queue.add(request("Holiday", true));
    check_row(&mut queue, folder_plan("Holiday", 3, 1_000), start_time);
    let jobs = start(&mut queue, start_time);
    assert_eq!(
        row_of(&queue, start_time, 0).name,
        "Holiday/ (0 of 3 files)"
    );
    queue.file_finished(jobs[0].job, FileOutcome::Done, start_time);
    let row = row_of(&queue, start_time, 0);
    assert_eq!(row.name, "Holiday/ (1 of 3 files)");
    assert_eq!((row.files_done, row.files_total), (1, 3));
}

#[test]
fn a_failed_batch_keeps_the_whole_files_and_retry_sends_the_rest_as_a_batch() {
    let (mut queue, now) = tar_queue(50, 1_000);
    let job = tar_job(&queue.next_work(now)).expect("a tar batch");
    let reason = "tar: f30: Cannot write: No space left on device";
    queue.tar_finished(
        job.job,
        outcome(
            StreamEnd::Failed(reason.to_owned()),
            Vec::new(),
            Vec::new(),
            Some((0..30).collect()),
        ),
        now,
    );
    let _ = start(&mut queue, now);
    let row = row_of(&queue, now, 0);
    assert_eq!(row.state, RowState::Failed);
    assert_eq!(row.note, format!("20 of 50 files failed: {reason}"));
    assert!(queue.take_logs().contains(&(
        LogLevel::Error,
        format!("Failed a tar batch of Holiday/: {reason}")
    )));

    queue.retry(row.id);
    let mut again = folder_plan("Holiday", 50, 1_000);
    again.folders[0].create = false;
    for file in again.files.iter_mut().take(30) {
        file.existing = Some(existing(&file.relative[1], 1_000, Some(1_000)));
    }
    check_row(&mut queue, again, now);
    let work = queue.next_work(now);
    let job = tar_job(&work).expect("the rest goes as a batch again");
    assert_eq!(job.files.len(), 20);
    assert_eq!(job.files[0].relative[1], "f30");
    assert_eq!(row_of(&queue, now, 0).bytes_done, 30_000);
}

#[test]
fn an_upload_that_fails_changes_nothing_and_fails_the_batch() {
    let (mut queue, now) = tar_queue(50, 1_000);
    let job = tar_job(&queue.next_work(now)).expect("a tar batch");
    let reason = "The tar batch stopped: connection reset by the server.";
    queue.tar_finished(
        job.job,
        outcome(
            StreamEnd::Failed(reason.to_owned()),
            Vec::new(),
            Vec::new(),
            Some(HashSet::new()),
        ),
        now,
    );
    let _ = start(&mut queue, now);
    let row = row_of(&queue, now, 0);
    assert_eq!(row.state, RowState::Failed);
    assert_eq!(
        row.note,
        "50 of 50 files failed: The tar batch stopped: connection reset by the server"
    );
}

#[test]
fn a_disconnect_during_the_upload_sends_the_batch_again() {
    let (mut queue, now) = tar_queue(50, 1_000);
    let job = tar_job(&queue.next_work(now)).expect("a tar batch");
    let (stopped, _) = queue.set_online(false);
    assert_eq!(stopped, vec![job.job]);
    assert_eq!(row_of(&queue, now, 0).state, RowState::Paused);
    // The stopped batch's late answer changes nothing.
    assert!(!queue.tar_finished(
        job.job,
        outcome(StreamEnd::Stopped, Vec::new(), Vec::new(), None),
        now,
    ));
    queue.set_online(true);
    let work = queue.next_work(now);
    let again = tar_job(&work).expect("no clean-up: the batch goes again");
    assert_eq!(again.files.len(), 50);
    assert!(again.recheck);
    assert_eq!(
        again.existing_folders,
        vec!["/srv/Holiday".to_owned()],
        "a restart lists the new folder too"
    );
    assert_eq!(again.folders.len(), 1);
}

#[test]
fn a_disconnect_during_the_unpack_cleans_up_first_then_sends_the_batch_again() {
    let (mut queue, now) = tar_queue(50, 1_000);
    let job = tar_job(&queue.next_work(now)).expect("a tar batch");
    job.unpacking.store(true, Ordering::Relaxed);
    tar_said(&job, &holiday_names(0..50), "");
    let _ = queue.set_online(false);
    queue.set_online(true);
    let work = queue.next_work(now);
    let Some(Work::TarCleanup {
        job: cleanup,
        files,
        ..
    }) = work.first().cloned()
    else {
        panic!("the clean-up goes first: {work:?}");
    };
    assert_eq!(files.len(), 50);
    assert_eq!(files[0].path, "/srv/Holiday/f0");
    assert_eq!(files[0].size, 1_000);
    assert_eq!(work.len(), 1);
    assert!(
        queue.next_work(now).is_empty(),
        "the row waits for its clean-up"
    );
    // The server could not be reached: it runs again.
    queue.tar_cleaned(cleanup, false, now);
    let Some(Work::TarCleanup { job: cleanup, .. }) = queue.next_work(now).first().cloned() else {
        panic!("the clean-up runs again");
    };
    queue.tar_cleaned(cleanup, true, now);
    let again = tar_job(&queue.next_work(now)).expect("the batch goes again");
    assert!(again.recheck);
    assert_eq!(
        row_of(&queue, now, 0).name,
        "Holiday/ (0 of 50 files, tar stream)"
    );
    // Files already there whole are done.
    queue.tar_finished(
        again.job,
        TarOutcome {
            end: StreamEnd::Finished,
            clashes: Vec::new(),
            already: (0..10).collect(),
            unreadable: Vec::new(),
            whole: None,
        },
        now,
    );
    let _ = start(&mut queue, now);
    assert_eq!(row_of(&queue, now, 0).state, RowState::Done);
}

/// Fills a batch's report as if tar had printed these names and errors.
fn tar_said(job: &TarJob, names: &[String], errors: &str) {
    let mut printed = String::new();
    for name in names {
        printed.push_str(name);
        printed.push('\n');
    }
    *job.report.lock().unwrap() = TarReport::new(printed.as_bytes(), errors.as_bytes());
}

/// The archive names of files f<first>..f<end> of the Holiday folder, after the folder.
fn holiday_names(files: std::ops::Range<usize>) -> Vec<String> {
    let mut names = vec!["Holiday/".to_owned()];
    names.extend(files.map(|index| format!("Holiday/f{index}")));
    names
}

#[test]
fn a_file_that_appeared_before_the_unpack_fails_and_is_not_cleaned_up() {
    // f7 appeared in the destination after the batch listed it: tar -k refused it, so the
    // clean-up never looked at it and it is not whole.
    let (mut queue, now) = tar_queue(50, 1_000);
    let job = tar_job(&queue.next_work(now)).expect("a tar batch");
    let reason = "tar: Holiday/f7: Cannot open: File exists";
    tar_said(
        &job,
        &holiday_names(0..50),
        "tar: Holiday/f7: Cannot open: File exists\ntar: Exiting with failure status due to previous errors\n",
    );
    queue.tar_finished(
        job.job,
        outcome(
            StreamEnd::Failed(reason.to_owned()),
            Vec::new(),
            Vec::new(),
            Some((0..50).filter(|index| *index != 7).collect()),
        ),
        now,
    );
    let _ = start(&mut queue, now);
    let row = row_of(&queue, now, 0);
    assert_eq!(row.state, RowState::Failed);
    assert_eq!(row.note, format!("1 of 50 files failed: {reason}"));
    assert!(queue.next_work(now).is_empty(), "no clean-up is left");
}

#[test]
fn a_failed_unpack_that_could_not_clean_up_keeps_only_the_named_files_for_later() {
    let (mut queue, now) = tar_queue(50, 1_000);
    let job = tar_job(&queue.next_work(now)).expect("a tar batch");
    // tar wrote f0 and f1, refused f2 and never got further; then the server went away.
    tar_said(
        &job,
        &holiday_names(0..3),
        "tar: Holiday/f2: Cannot open: File exists\n",
    );
    queue.tar_finished(
        job.job,
        outcome(
            StreamEnd::Failed("The tar batch stopped: the server closed the channel.".to_owned()),
            Vec::new(),
            Vec::new(),
            None,
        ),
        now,
    );
    let work = queue.next_work(now);
    let Some(Work::TarCleanup { files, .. }) = work.first().cloned() else {
        panic!("the clean-up goes first: {work:?}");
    };
    assert_eq!(
        files
            .iter()
            .map(|file| file.path.as_str())
            .collect::<Vec<_>>(),
        ["/srv/Holiday/f0", "/srv/Holiday/f1"]
    );
}

#[test]
fn a_disconnect_during_the_unpack_cleans_up_only_the_files_tar_named() {
    let (mut queue, now) = tar_queue(50, 1_000);
    let job = tar_job(&queue.next_work(now)).expect("a tar batch");
    job.unpacking.store(true, Ordering::Relaxed);
    // The last line was cut by the lost connection: it names no file.
    *job.report.lock().unwrap() = TarReport::new(
        b"Holiday/\nHoliday/f0\nHoliday/f1\nHoliday/f2\nHoliday/f",
        b"tar: Holiday/f1: Cannot open: File exists\n",
    );
    let _ = queue.set_online(false);
    queue.set_online(true);
    let work = queue.next_work(now);
    let Some(Work::TarCleanup { files, .. }) = work.first().cloned() else {
        panic!("the clean-up goes first: {work:?}");
    };
    assert_eq!(
        files
            .iter()
            .map(|file| file.path.as_str())
            .collect::<Vec<_>>(),
        ["/srv/Holiday/f0", "/srv/Holiday/f2"]
    );

    // tar named nothing yet: there is nothing to clean up, the batch goes again.
    let (mut queue, now) = tar_queue(50, 1_000);
    let job = tar_job(&queue.next_work(now)).expect("a tar batch");
    job.unpacking.store(true, Ordering::Relaxed);
    let _ = queue.set_online(false);
    queue.set_online(true);
    let again = tar_job(&queue.next_work(now)).expect("the batch goes again");
    assert!(again.recheck);
}

#[test]
fn cancel_hands_a_pending_clean_up_to_the_window() {
    let (mut queue, now) = tar_queue(50, 1_000);
    let job = tar_job(&queue.next_work(now)).expect("a tar batch");
    let row = row_of(&queue, now, 0).id;
    // Cancel while the batch runs: the batch cleans up itself.
    let (stopped, _) = queue.cancel(row).expect("the row");
    assert_eq!(stopped, vec![job.job]);
    assert!(queue.take_cleanups().is_empty());

    let (mut queue, now) = tar_queue(50, 1_000);
    let job = tar_job(&queue.next_work(now)).expect("a tar batch");
    job.unpacking.store(true, Ordering::Relaxed);
    tar_said(&job, &holiday_names(0..50), "");
    let row = row_of(&queue, now, 0).id;
    let _ = queue.set_online(false);
    let _ = queue.cancel(row).expect("the row");
    let cleanups = queue.take_cleanups();
    assert_eq!(cleanups.len(), 1);
    assert_eq!(cleanups[0].len(), 50);
}

/// A part file record for a test.
///
/// @param path the part file.
/// @param size the source size it was made for.
/// @return the record.
fn part(path: &str, size: u64) -> PartFile {
    PartFile {
        path: path.to_owned(),
        size,
        modified: Some(1_000),
    }
}

#[test]
fn rows_get_pause_resume_and_cancel_buttons_and_the_header_follows() {
    assert_eq!(
        buttons_for(RowState::Running),
        vec![RowButton::Pause, RowButton::Cancel]
    );
    for state in [RowState::Checking, RowState::Waiting, RowState::Asking] {
        assert_eq!(
            buttons_for(state),
            vec![RowButton::Pause, RowButton::Cancel]
        );
    }
    assert_eq!(
        buttons_for(RowState::Paused),
        vec![RowButton::Resume, RowButton::Cancel]
    );
    assert_eq!(buttons_for(RowState::Failed), vec![RowButton::Retry]);
    assert_eq!(buttons_for(RowState::Editing), vec![RowButton::Stop]);
    assert!(buttons_for(RowState::Done).is_empty());

    let now = Instant::now();
    let mut queue = Queue::new(1);
    queue.set_online(true);
    let first = queue.add(request("Holiday", true));
    check_row(&mut queue, folder_plan("Holiday", 2, 100), now);
    let jobs = start(&mut queue, now);
    assert_eq!(jobs.len(), 1);
    let second = queue.add(request("Later", true));
    assert!(matches!(
        queue.next_work(now).as_slice(),
        [Work::Check { .. }]
    ));
    assert_eq!(all_button(&queue.rows(now)), Some(AllButton::PauseAll));

    // Pause on the running row: its file stops and the slot goes to the next row.
    let (stopped, stop_check) = queue.pause(first).expect("the row pauses");
    assert_eq!(stopped, vec![jobs[0].job]);
    assert!(!stop_check);
    assert!(queue.pause(first).is_none(), "paused already");
    let row = row_of(&queue, now, 0);
    assert_eq!(
        (row.state, row.status.as_str()),
        (RowState::Paused, "Paused")
    );
    assert_eq!(row.buttons, vec![RowButton::Resume, RowButton::Cancel]);
    // The second row's check runs; once it ends, its file takes the freed slot.
    assert_eq!(row_of(&queue, now, 1).state, RowState::Checking);
    queue.checked(
        second,
        folder_plan("Later", 1, 100),
        Vec::new(),
        Some(true),
        now,
    );
    let later = start(&mut queue, now);
    assert_eq!(later.len(), 1);
    assert_eq!(later[0].row, second, "the slot goes to the next row");
    assert_eq!(all_button(&queue.rows(now)), Some(AllButton::PauseAll));

    // Pause all, then Resume all.
    let (stopped, _) = queue.pause_all();
    assert_eq!(stopped, vec![later[0].job]);
    let rows = queue.rows(now);
    assert!(rows.iter().all(|row| row.state == RowState::Paused));
    assert_eq!(all_button(&rows), Some(AllButton::ResumeAll));
    assert!(queue.next_work(now).is_empty());
    queue.resume_all();
    let rows = queue.rows(now);
    assert!(rows.iter().all(|row| row.state == RowState::Waiting));
    let restarted = files(&queue.next_work(now));
    assert_eq!(restarted.len(), 1);
    assert_eq!(
        restarted[0].source, jobs[0].source,
        "the rows keep their places"
    );
    assert!(restarted[0].recheck);
    let logs: Vec<String> = queue
        .take_logs()
        .into_iter()
        .map(|(_, line)| line)
        .collect();
    assert!(logs.contains(&"Paused Holiday/".to_owned()), "{logs:?}");
    assert!(logs.contains(&"Paused Later/".to_owned()), "{logs:?}");
    assert!(logs.contains(&"Resumed Holiday/".to_owned()), "{logs:?}");
    assert!(logs.contains(&"Resumed Later/".to_owned()), "{logs:?}");

    // Nothing to pause or resume.
    assert_eq!(all_button(&[]), None);
}

#[test]
fn a_user_pause_survives_a_reconnect_and_a_lost_connection_pause_does_not() {
    let now = Instant::now();
    let mut queue = Queue::new(4);
    queue.set_online(true);
    let paused = queue.add(request("Holiday", true));
    check_row(&mut queue, folder_plan("Holiday", 1, 100), now);
    let first = start(&mut queue, now);
    let later_row = queue.add(request("Later", true));
    assert_eq!(
        check_row(&mut queue, folder_plan("Later", 1, 100), now),
        later_row
    );
    let second = start(&mut queue, now);
    assert_eq!((first.len(), second.len()), (1, 1));
    queue.pause(paused);
    queue.set_online(false);
    let rows = queue.rows(now);
    assert!(rows.iter().all(|row| row.state == RowState::Paused));
    assert!(
        !rows[0].waiting_for_connection,
        "the user's pause can be resumed"
    );
    assert!(
        rows[1].waiting_for_connection,
        "Resume is off until the connection is back"
    );
    // While the connection is lost the summary says "paused" instead of a count.
    let summary = summarize(&rows, true).expect("a summary");
    assert!(!summary.counts.contains("paused"), "{}", summary.counts);
    assert!(summary.rate.ends_with("· paused"), "{}", summary.rate);
    queue.set_online(true);
    let rows = queue.rows(now);
    assert_eq!(rows[0].state, RowState::Paused, "paused by the user");
    assert_eq!(rows[1].state, RowState::Waiting, "goes on by itself");
    let restarted = files(&queue.next_work(now));
    assert_eq!(restarted.len(), 1);
    assert_eq!(restarted[0].source, second[0].source);
    // A Resume of a row the user did not pause changes nothing.
    assert!(!queue.resume(restarted[0].row));
}

#[test]
fn pause_closes_the_question_and_resume_asks_it_again() {
    let now = Instant::now();
    let mut queue = Queue::new(4);
    queue.set_online(true);
    let row = queue.add(request("Holiday", true));
    let mut plan = folder_plan("Holiday", 0, 0);
    plan.folders[0].create = false;
    plan.files = vec![planned_file(
        &["Holiday", "a.jpg"],
        5,
        Some(existing("a.jpg", 1, Some(900))),
    )];
    check_row(&mut queue, plan, now);
    queue.next_work(now);
    let question = queue.question().expect("a question");
    assert_eq!(row_of(&queue, now, 0).state, RowState::Asking);
    queue.pause(row);
    assert!(queue.question().is_none(), "the question closes");
    queue.next_work(now);
    assert!(queue.question().is_none(), "and stays closed while paused");
    queue.answer(question.serial, ClashAnswer::Overwrite, false);
    queue.resume(row);
    queue.next_work(now);
    let again = queue.question().expect("the question comes back");
    assert_eq!(again.name, "a.jpg");
    assert_ne!(again.serial, question.serial);
}

#[test]
fn pause_of_a_checking_row_checks_it_again_on_resume() {
    let now = Instant::now();
    let mut queue = Queue::new(4);
    queue.set_online(true);
    let row = queue.add(request("Holiday", true));
    let work = queue.next_work(now);
    assert!(matches!(work.first(), Some(Work::Check { .. })));
    let (stopped, stop_check) = queue.pause(row).expect("the row pauses");
    assert!(stopped.is_empty());
    assert!(stop_check, "the check stops");
    // The stopped check's answer is ignored.
    queue.checked(
        row,
        folder_plan("Holiday", 1, 10),
        Vec::new(),
        Some(true),
        now,
    );
    assert_eq!(row_of(&queue, now, 0).state, RowState::Paused);
    assert!(queue.next_work(now).is_empty());
    queue.resume(row);
    let work = queue.next_work(now);
    assert!(matches!(work.first(), Some(Work::Check { .. })), "{work:?}");
}

#[test]
fn pause_stops_an_uploading_batch_and_lets_an_unpacking_one_finish() {
    let (mut queue, now) = tar_queue(2500, 1000);
    let work = queue.next_work(now);
    let batches = tar_jobs(&work);
    assert!(!batches.is_empty());
    let unpacking = &batches[0];
    unpacking.unpacking.store(true, Ordering::Relaxed);
    let (stopped, _) = queue.pause(unpacking.row).expect("the row pauses");
    assert!(!stopped.contains(&unpacking.job), "the unpack finishes");
    assert_eq!(stopped.len(), batches.len() - 1);
    assert_eq!(row_of(&queue, now, 0).state, RowState::Paused);
    // The unpack ends: its files are done, the row stays paused.
    let finished = queue.tar_finished(
        unpacking.job,
        outcome(StreamEnd::Finished, Vec::new(), Vec::new(), None),
        now,
    );
    assert!(finished);
    let row = row_of(&queue, now, 0);
    assert_eq!(row.state, RowState::Paused);
    assert_eq!(row.files_done, unpacking.files.len());
    // Resume: the stopped batches are sent again whole.
    queue.resume(unpacking.row);
    let again = tar_jobs(&queue.next_work(now));
    assert!(!again.is_empty());
    assert!(again.iter().all(|batch| batch.recheck));
}

#[test]
fn a_resumed_file_counts_the_bytes_already_there_but_not_in_its_speed() {
    let start = Instant::now();
    let mut queue = Queue::new(4);
    queue.set_online(true);
    let row = queue.add(request("VID.mp4", false));
    let mut plan = folder_plan("x", 0, 0);
    plan.folders.clear();
    plan.files = vec![planned_file(&["VID.mp4"], 4_000_000, None)];
    queue.next_work(start);
    queue.checked(row, plan, Vec::new(), Some(false), start);
    let first = start_files(&mut queue, start);
    let recorded = part("/home/a/.penssh-tmp/v.penssh-part", 4_000_000);
    first[0].track.set_part(recorded.clone());
    first[0].progress.store(1_000_000, Ordering::Relaxed);
    queue.pause(row);
    queue.resume(row);
    let second = start_files(&mut queue, start);
    assert_eq!(
        second[0].resume,
        Some(recorded),
        "the next try goes on from it"
    );
    // The job's check passed: it goes on at 1 MB.
    second[0].track.set_resumed_at(1_000_000);
    queue.sample(start);
    let later = start + Duration::from_secs(2);
    second[0].progress.store(1_000_000, Ordering::Relaxed);
    queue.sample(later);
    let row_view = row_of(&queue, later, 0);
    assert_eq!(row_view.bytes_done, 2_000_000, "1 MB there and 1 MB new");
    assert_eq!(row_view.speed_bytes, 500_000, "only new bytes count");
    assert_eq!(row_view.note, "resumed at 976.6 KB");
    second[0].progress.store(3_000_000, Ordering::Relaxed);
    queue.file_finished(second[0].job, FileOutcome::Done, later);
    queue.next_work(later);
    let row_view = row_of(&queue, later, 0);
    assert_eq!(row_view.state, RowState::Done);
    assert!(row_view.note.is_empty());
    let logs = queue.take_logs();
    assert_eq!(
        logs.last().map(|(_, line)| line.as_str()),
        Some("Done VID.mp4 in 2 s (1.4 MB/s) (resumed at 976.6 KB)")
    );
    assert!(queue.recorded_parts().is_empty(), "a done file has no part");
}

/// Starts a queue's files (no folder steps).
///
/// @param queue the queue.
/// @param now the time.
/// @return the file jobs started.
fn start_files(queue: &mut Queue, now: Instant) -> Vec<FileJob> {
    files(&queue.next_work(now))
}

#[test]
fn an_overwrite_answer_is_kept_and_asked_again_when_the_destination_changed() {
    let now = Instant::now();
    let mut queue = Queue::new(4);
    queue.set_online(true);
    let row = queue.add(request("Holiday", true));
    let mut plan = folder_plan("Holiday", 0, 0);
    plan.folders[0].create = false;
    plan.files = vec![
        planned_file(
            &["Holiday", "a.jpg"],
            5,
            Some(existing("a.jpg", 1, Some(900))),
        ),
        planned_file(
            &["Holiday", "b.jpg"],
            5,
            Some(existing("b.jpg", 1, Some(900))),
        ),
    ];
    check_row(&mut queue, plan, now);
    queue.next_work(now);
    let question = queue.question().expect("a question");
    queue.answer(question.serial, ClashAnswer::Overwrite, true);
    let first = files(&queue.next_work(now));
    assert_eq!(first.len(), 2);
    assert!(first.iter().all(|job| job.overwrite));
    assert_eq!(first[0].agreed, Some((1, Some(900))));
    // A pause, then the restart keeps the answer (no question).
    queue.pause(row);
    queue.resume(row);
    let second = files(&queue.next_work(now));
    assert_eq!(second.len(), 2);
    assert!(second.iter().all(|job| job.overwrite && job.recheck));
    assert_eq!(second[0].agreed, Some((1, Some(900))));
    assert!(queue.question().is_none());
    // a.jpg changed on the server since the answer: the job finds another file there.
    queue.file_finished(
        second[0].job,
        FileOutcome::Exists(existing("a.jpg", 7, Some(950))),
        now,
    );
    queue.next_work(now);
    let again = queue.question().expect("asked again despite do the same");
    assert_eq!(again.name, "a.jpg");
    assert_eq!(again.existing_size, 7);
}

#[test]
fn retry_keeps_the_part_file_and_the_answer_of_an_unchanged_destination() {
    let now = Instant::now();
    let mut queue = Queue::new(4);
    queue.set_online(true);
    let row = queue.add(request("Holiday", true));
    let there = existing("a.jpg", 1, Some(900));
    let plan = |there: DestEntry| {
        let mut plan = folder_plan("Holiday", 0, 0);
        plan.folders[0].create = false;
        plan.files = vec![planned_file(&["Holiday", "a.jpg"], 5, Some(there))];
        plan
    };
    check_row(&mut queue, plan(there.clone()), now);
    queue.next_work(now);
    let question = queue.question().expect("a question");
    queue.answer(question.serial, ClashAnswer::KeepBoth, false);
    let first = files(&queue.next_work(now));
    assert_eq!(first[0].name, "a (1).jpg");
    let recorded = part("/srv/Holiday/.a (1).jpg.penssh-part", 5);
    first[0].track.set_part(recorded.clone());
    queue.file_finished(
        first[0].job,
        FileOutcome::Failed("Disk full.".to_owned()),
        now,
    );
    queue.next_work(now);
    assert_eq!(row_of(&queue, now, 0).state, RowState::Failed);
    assert_eq!(
        queue.recorded_parts(),
        vec![(row, Direction::Upload, recorded.clone())]
    );
    // Retry checks again and finds the same file there: no question, the same name, and
    // the part file goes on.
    queue.retry(row);
    check_row(&mut queue, plan(there), now);
    let second = files(&queue.next_work(now));
    assert!(queue.question().is_none());
    assert_eq!(second[0].name, "a (1).jpg");
    assert_eq!(second[0].resume, Some(recorded));
    // A destination that changed since asks again, and keeps the part.
    queue.file_finished(
        second[0].job,
        FileOutcome::Failed("Disk full.".to_owned()),
        now,
    );
    queue.next_work(now);
    queue.retry(row);
    check_row(&mut queue, plan(existing("a.jpg", 2, Some(901))), now);
    queue.next_work(now);
    assert!(queue.question().is_some());
    assert_eq!(queue.recorded_parts().len(), 1);
}

#[test]
fn cancel_and_skip_hand_the_part_files_over_to_be_deleted() {
    let now = Instant::now();
    let mut queue = Queue::new(4);
    queue.set_online(true);
    let row = queue.add(request("Holiday", true));
    let mut plan = folder_plan("Holiday", 0, 0);
    plan.folders[0].create = false;
    plan.files = vec![
        planned_file(&["Holiday", "a.jpg"], 5, None),
        planned_file(&["Holiday", "b.jpg"], 5, None),
    ];
    check_row(&mut queue, plan, now);
    let first = files(&queue.next_work(now));
    let a_part = part("/srv/Holiday/.a.jpg.penssh-part", 5);
    let b_part = part("/srv/Holiday/.b.jpg.penssh-part", 5);
    first[0].track.set_part(a_part.clone());
    first[1].track.set_part(b_part.clone());
    queue.pause(row);
    assert!(queue.take_dropped_parts().is_empty(), "Pause keeps them");
    queue.resume(row);
    let second = files(&queue.next_work(now));
    // b.jpg appeared on the server meanwhile, and the answer is Skip.
    queue.file_finished(
        second[1].job,
        FileOutcome::Exists(existing("b.jpg", 9, Some(5))),
        now,
    );
    queue.next_work(now);
    let question = queue.question().expect("a question");
    queue.answer(question.serial, ClashAnswer::Skip, false);
    assert_eq!(
        queue.take_dropped_parts(),
        vec![(Direction::Upload, b_part)]
    );
    let (stopped, _) = queue.cancel(row).expect("the row");
    assert_eq!(stopped, vec![second[0].job]);
    assert_eq!(
        queue.take_dropped_parts(),
        vec![(Direction::Upload, a_part)]
    );
}

#[test]
fn a_part_that_did_not_match_is_logged_once() {
    let now = Instant::now();
    let mut queue = Queue::new(4);
    queue.set_online(true);
    queue.add(request("VID.mp4", false));
    let mut plan = folder_plan("x", 0, 0);
    plan.folders.clear();
    plan.files = vec![planned_file(&["VID.mp4"], 10, None)];
    check_row(&mut queue, plan, now);
    let jobs = files(&queue.next_work(now));
    queue.take_logs();
    jobs[0].track.note_mismatch();
    queue.sample(now);
    queue.sample(now);
    queue.file_finished(jobs[0].job, FileOutcome::Done, now);
    let lines: Vec<(LogLevel, String)> = queue
        .take_logs()
        .into_iter()
        .filter(|(_, line)| line.contains("does not match"))
        .collect();
    assert_eq!(
        lines,
        vec![(
            LogLevel::Warning,
            "VID.mp4: the part sent before does not match any more; sending it again from \
             the beginning."
                .to_owned()
        )]
    );
}

#[test]
fn the_summary_counts_paused_rows_and_keeps_what_their_part_files_hold() {
    let now = Instant::now();
    let mut queue = Queue::new(4);
    queue.set_online(true);
    let paused = queue.add(request("Holiday", true));
    let later_row = queue.add(request("Later", true));
    check_row(&mut queue, folder_plan("Holiday", 1, 100), now);
    start(&mut queue, now);
    queue.checked(
        later_row,
        folder_plan("Later", 1, 100),
        Vec::new(),
        Some(true),
        now,
    );
    let running = start(&mut queue, now);
    let later_job = running
        .iter()
        .find(|job| job.row == later_row)
        .expect("the second row's file");
    queue.pause(paused);
    queue.sample(now);
    later_job.progress.store(50, Ordering::Relaxed);
    let later = now + Duration::from_secs(1);
    queue.sample(later);
    let summary = summarize(&queue.rows(later), false).expect("a summary");
    assert_eq!(summary.counts, "0 of 2 files · 1 paused");
    assert_eq!(summary.rate, "25 % · 50 B/s");
    // The stopped file keeps its 50 bytes in its part file: the percent does not drop.
    queue.pause_all();
    let summary = summarize(&queue.rows(later), false).expect("a summary");
    assert_eq!(summary.counts, "0 of 2 files · 2 paused");
    assert_eq!(summary.rate, "25 %");
}

#[test]
fn the_journal_keeps_parts_answers_and_skips_and_gives_them_back_paused() {
    let now = Instant::now();
    let mut queue = Queue::new(4);
    queue.set_online(true);
    queue.add(request("Holiday", true));
    let mut plan = folder_plan("Holiday", 0, 0);
    plan.folders[0].create = false;
    plan.files = vec![
        planned_file(
            &["Holiday", "a.jpg"],
            5_000,
            Some(existing("a.jpg", 1, Some(900))),
        ),
        planned_file(
            &["Holiday", "b.jpg"],
            5_000,
            Some(existing("b.jpg", 1, Some(900))),
        ),
        planned_file(&["Holiday", "c.jpg"], 5_000, None),
        planned_file(
            &["Holiday", "d.jpg"],
            5_000,
            Some(existing("d.jpg", 5_000, Some(1_000))),
        ),
    ];
    check_row(&mut queue, plan.clone(), now);
    let mut running = files(&queue.next_work(now));
    let first = queue.question().expect("a question for a.jpg");
    queue.answer(first.serial, ClashAnswer::Overwrite, false);
    running.extend(files(&queue.next_work(now)));
    let second = queue.question().expect("a question for b.jpg");
    queue.answer(second.serial, ClashAnswer::Skip, false);
    running.extend(files(&queue.next_work(now)));
    let third = queue.question().expect("a question for d.jpg");
    queue.answer(third.serial, ClashAnswer::Skip, false);
    running.extend(files(&queue.next_work(now)));
    let a = running
        .iter()
        .find(|job| job.name == "a.jpg")
        .expect("a.jpg runs");
    a.track.set_part(part(
        "/home/a/.penssh-tmp/0123456789abcdef.penssh-part",
        5_000,
    ));
    a.progress.store(3_000, Ordering::Relaxed);

    let rows = queue.journal_rows();
    assert_eq!(rows.len(), 1);
    let kept = &rows[0];
    assert_eq!(
        (kept.kind.as_str(), kept.name.as_str()),
        ("folder", "Holiday")
    );
    assert_eq!(kept.folder, vec!["srv".to_owned()]);
    let names: Vec<&str> = kept
        .files
        .iter()
        .map(|file| file.destination.as_str())
        .collect();
    assert_eq!(
        names,
        [
            "/srv/Holiday/a.jpg",
            "/srv/Holiday/b.jpg",
            "/srv/Holiday/d.jpg"
        ]
    );
    let a_kept = &kept.files[0];
    assert_eq!(
        a_kept.part.as_deref(),
        Some("/home/a/.penssh-tmp/0123456789abcdef.penssh-part")
    );
    assert_eq!(a_kept.written, 3_000);
    assert!(
        a_kept
            .answer
            .as_ref()
            .is_some_and(|answer| answer.overwrite)
    );
    assert!(kept.files[1].skipped);

    // A restart: the rows come back paused, with what they had.
    let mut restarted = Queue::new(4);
    restarted.set_online(true);
    assert_eq!(restarted.restore(rows.clone()), 1);
    assert_eq!(restarted.restored_count(), 1);
    let row = row_of(&restarted, now, 0);
    assert_eq!(row.state, RowState::Paused);
    assert_eq!(row.note, "interrupted, 2.9 KB on the server");
    assert!(
        !row.waiting_for_connection,
        "Resume works on a restored row"
    );
    assert!(
        restarted.next_work(now).is_empty(),
        "nothing starts by itself"
    );
    // Not checked yet: the journal still holds the same files.
    assert_eq!(restarted.journal_rows()[0].files, kept.files);

    restarted.resume(row.id);
    assert_eq!(restarted.restored_count(), 0);
    let work = restarted.next_work(now);
    assert!(matches!(work.first(), Some(Work::Check { .. })));
    // c.jpg was done before the restart: the check finds it in place.
    plan.files[2].existing = Some(existing("c.jpg", 5_000, Some(1_000)));
    restarted.checked(row.id, plan, Vec::new(), Some(true), now);
    let again = start(&mut restarted, now);
    assert!(restarted.question().is_none(), "the answers hold");
    assert_eq!(again.len(), 1, "{again:?}");
    assert_eq!(again[0].name, "a.jpg");
    assert!(again[0].overwrite);
    assert_eq!(
        again[0].resume,
        Some(part(
            "/home/a/.penssh-tmp/0123456789abcdef.penssh-part",
            5_000
        ))
    );
}

#[test]
fn discard_removes_the_rows_taken_back_and_hands_over_their_parts() {
    let now = Instant::now();
    let mut queue = Queue::new(4);
    queue.set_online(true);
    queue.add(request("VID.mp4", false));
    let mut plan = folder_plan("x", 0, 0);
    plan.folders.clear();
    plan.files = vec![planned_file(&["VID.mp4"], 4_000, None)];
    queue.next_work(now);
    let row = queue.rows(now)[0].id;
    queue.checked(row, plan, Vec::new(), Some(false), now);
    let jobs = files(&queue.next_work(now));
    let recorded = part("/srv/.VID.mp4.penssh-part", 4_000);
    jobs[0].track.set_part(recorded.clone());
    queue.pause(row);
    let rows = queue.journal_rows();
    assert_eq!(rows[0].files[0].written, 0);

    let mut restarted = Queue::new(4);
    restarted.add(request("Other", false));
    restarted.restore(rows);
    assert_eq!(restarted.discard_restored(), 1);
    assert_eq!(restarted.rows(now).len(), 1, "other rows stay");
    assert_eq!(
        restarted.take_dropped_parts(),
        vec![(Direction::Upload, recorded)]
    );
    assert_eq!(restarted.restored_count(), 0);
    assert_eq!(restarted.discard_restored(), 0);
}

#[test]
fn done_rows_are_not_kept_and_failed_rows_are() {
    let now = Instant::now();
    let mut queue = Queue::new(4);
    queue.set_online(true);
    queue.add(request("VID.mp4", false));
    let mut plan = folder_plan("x", 0, 0);
    plan.folders.clear();
    plan.files = vec![planned_file(&["VID.mp4"], 4_000, None)];
    let row = queue.rows(now)[0].id;
    queue.next_work(now);
    queue.checked(row, plan, Vec::new(), Some(false), now);
    let jobs = files(&queue.next_work(now));
    jobs[0]
        .track
        .set_part(part("/srv/.VID.mp4.penssh-part", 4_000));
    jobs[0].progress.store(1_000, Ordering::Relaxed);
    queue.file_finished(
        jobs[0].job,
        FileOutcome::Failed("Disk full.".to_owned()),
        now,
    );
    let rows = queue.journal_rows();
    assert_eq!(rows.len(), 1, "a failed row keeps its part file known");
    assert_eq!(rows[0].files[0].written, 1_000);
    queue.next_work(now);
    queue.retry(row);
    queue.next_work(now);
    let mut plan = folder_plan("x", 0, 0);
    plan.folders.clear();
    plan.files = vec![planned_file(&["VID.mp4"], 4_000, None)];
    queue.checked(row, plan, Vec::new(), Some(false), now);
    // Retry sends the failed file again; once it is done, nothing is kept.
    let work = queue.next_work(now);
    let jobs = files(&work);
    assert!(!jobs.is_empty(), "{work:?}");
    queue.file_finished(jobs[0].job, FileOutcome::Done, now);
    queue.next_work(now);
    assert!(queue.journal_rows().is_empty());
}

#[test]
fn a_tampered_journal_row_is_left_out_and_logged() {
    let now = Instant::now();
    let mut queue = Queue::new(4);
    queue.add(request("VID.mp4", false));
    let mut plan = folder_plan("x", 0, 0);
    plan.folders.clear();
    plan.files = vec![planned_file(&["VID.mp4"], 4_000, None)];
    queue.set_online(true);
    queue.next_work(now);
    let row = queue.rows(now)[0].id;
    queue.checked(row, plan, Vec::new(), Some(false), now);
    let jobs = files(&queue.next_work(now));
    jobs[0]
        .track
        .set_part(part("/srv/.VID.mp4.penssh-part", 4_000));
    queue.pause(row);
    let good = queue.journal_rows();
    let mut tampered = good.clone();
    tampered[0].files[0].part = Some(r"C:\Users\me\Documents\thesis.docx".to_owned());

    let mut restarted = Queue::new(4);
    assert_eq!(restarted.restore(tampered), 0);
    assert!(restarted.rows(now).is_empty());
    let logs = restarted.take_logs();
    assert_eq!(
        logs,
        vec![(
            LogLevel::Warning,
            "An unfinished transfer kept from last time was left out: a part file is not \
             where PenSSH puts it."
                .to_owned()
        )]
    );
    assert!(
        restarted.take_dropped_parts().is_empty(),
        "no file is touched"
    );
    assert_eq!(restarted.restore(good), 1);
}
