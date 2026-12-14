//! Unit tests of the archive rows: names, notes, states, buttons, one job per side, the Log
//! lines, and how the summary and the busy counts take archive rows.

use std::time::{Duration, Instant};

use super::{ArchiveJobs, JobRequest, ON_THE_SERVER, archive_buttons_for};
use crate::archive::{CompressDone, ExtractDone, MemberFailure};
use crate::sftp::{Folder, Side};
use crate::ssh::LogLevel;
use crate::transfer::queue::{self, QueueRow, RowButton, RowIcon, RowState};

const MB: u64 = 1024 * 1024;

/// The pane folder of the tests.
///
/// @return `D:\Photos\2026`.
fn photos() -> Folder {
    Folder::local("D:", vec!["Photos".to_owned(), "2026".to_owned()])
}

/// A compress of `Holiday` in the pane folder.
///
/// @param archive the new archive's name.
/// @return the request.
fn compress(archive: &str) -> JobRequest {
    JobRequest::Compress {
        folder: photos(),
        names: vec!["Holiday".to_owned()],
        archive: archive.to_owned(),
    }
}

/// An extract of an archive of the pane folder into that folder.
///
/// @param archive the archive's name.
/// @param size its size from the listing.
/// @return the request.
fn extract(archive: &str, size: Option<u64>) -> JobRequest {
    JobRequest::Extract {
        folder: photos(),
        archive: archive.to_owned(),
        into: photos(),
        size,
    }
}

/// One row as the Queue tab shows it.
///
/// @param jobs the rows.
/// @param id the row.
/// @param now the time.
/// @return the row.
fn view(jobs: &ArchiveJobs, id: u64, now: Instant) -> QueueRow {
    jobs.views(now)
        .into_iter()
        .find(|row| row.id == id)
        .expect("the row is there")
}

/// Takes the Log lines without their levels.
///
/// @param jobs the rows.
/// @return the lines.
fn lines(jobs: &mut ArchiveJobs) -> Vec<String> {
    jobs.take_logs().into_iter().map(|(_, line)| line).collect()
}

#[test]
fn one_job_runs_per_side_and_the_others_wait() {
    let now = Instant::now();
    let mut jobs = ArchiveJobs::new();
    jobs.add(1, Side::Local, compress("Holiday.zip"));
    jobs.add(2, Side::Local, extract("site.zip", None));
    jobs.add(3, Side::Remote, extract("backup.tar.gz", None));
    jobs.add(4, Side::Remote, compress("logs.tar.gz"));
    let started: Vec<u64> = jobs.start(now).iter().map(|job| job.row).collect();
    assert_eq!(started, vec![1, 3]);
    assert_eq!(view(&jobs, 1, now).state, RowState::Checking);
    assert_eq!(view(&jobs, 2, now).state, RowState::Waiting);
    assert_eq!(view(&jobs, 3, now).state, RowState::Running);
    assert_eq!(view(&jobs, 4, now).state, RowState::Waiting);
    // Nothing more starts while both sides are busy.
    assert!(jobs.start(now).is_empty());
    // A compress still holds its side after Checking.
    jobs.checked(1, Ok((128, 612 * MB, Vec::new())), now);
    assert!(jobs.start(now).is_empty());
    jobs.failed(
        1,
        "D:\\Photos\\2026\\Holiday\\a.jpg: Access is denied.",
        now,
    );
    let started: Vec<u64> = jobs.start(now).iter().map(|job| job.row).collect();
    assert_eq!(
        started,
        vec![2],
        "the next local row starts; the remote side is busy"
    );
    assert!(jobs.running());
}

#[test]
fn a_compress_row_from_checking_to_done() {
    let start = Instant::now();
    let mut jobs = ArchiveJobs::new();
    jobs.add(1, Side::Local, compress("Holiday.zip"));
    let job = jobs.start(start).pop().expect("the compress starts");

    let checking = view(&jobs, 1, start);
    assert_eq!(checking.icon, RowIcon::Archive);
    assert_eq!(checking.name, "Compress to Holiday.zip");
    assert_eq!(checking.status, "Checking…");
    assert_eq!(checking.buttons, vec![RowButton::Cancel]);
    assert_eq!(checking.note, "");
    assert_eq!(checking.size, "");

    jobs.checked(
        1,
        Ok((128, 612 * MB, vec!["Skipped the link D:\\x: …".to_owned()])),
        start,
    );
    assert_eq!(
        lines(&mut jobs),
        vec!["Skipped the link D:\\x: …".to_owned()]
    );
    // The job sets its counters as it packs; 37 files and 192 MB so far, 42 MB/s.
    job.progress.set_files_total(128);
    job.progress.set_bytes_total(612 * MB);
    jobs.sample(start);
    for _ in 0..37 {
        job.progress.add_file();
    }
    job.progress.add_bytes(192 * MB);
    let later = start + Duration::from_millis(4571);
    jobs.sample(later);
    let running = view(&jobs, 1, later);
    assert_eq!(running.state, RowState::Running);
    assert_eq!(running.name, "Compress to Holiday.zip (37 of 128 files)");
    assert_eq!(running.size, "612 MB");
    assert_eq!(running.speed, "42 MB/s");
    assert_eq!(running.status, "10 s");
    assert!(!running.hatched);
    assert_eq!(running.buttons, vec![RowButton::Cancel]);
    assert!((running.progress - 0.313).abs() < 0.001);

    let done_at = start + Duration::from_secs(12);
    jobs.compressed(
        1,
        &CompressDone {
            archive: photos().local_path().join("Holiday.zip"),
            files: 128,
            bytes: 612 * MB,
        },
        done_at,
    );
    let done = view(&jobs, 1, done_at);
    assert_eq!(done.state, RowState::Done);
    assert_eq!(done.name, "Compress to Holiday.zip (128 files)");
    assert_eq!(done.status, "Done");
    assert!(done.buttons.is_empty());
    assert!((done.progress - 1.0).abs() < f32::EPSILON);
    assert_eq!(done.speed, "");
    assert_eq!(
        lines(&mut jobs),
        vec!["Done Holiday.zip in 12 s (128 files, 612 MB)".to_owned()]
    );
    assert!(!jobs.running());
}

#[test]
fn a_running_row_without_a_speed_says_what_it_does() {
    let now = Instant::now();
    let mut jobs = ArchiveJobs::new();
    jobs.add(1, Side::Local, extract("site.zip", Some(3 * MB)));
    jobs.start(now);
    let row = view(&jobs, 1, now);
    assert_eq!(row.status, "Extracting…");
    assert_eq!(row.name, "Extract site.zip");
    // The size comes from the listing before the job reads the archive.
    assert_eq!(row.size, "3 MB");
    jobs.add(2, Side::Remote, compress("logs.tar.gz"));
    jobs.start(now);
    jobs.checked(2, Ok((10, MB, Vec::new())), now);
    assert_eq!(view(&jobs, 2, now).status, "Compressing…");
    assert_eq!(
        view(&jobs, 2, now).name,
        "Compress to logs.tar.gz (0 of 10 files)"
    );
}

#[test]
fn an_extract_without_a_known_count_names_the_files_so_far() {
    let now = Instant::now();
    let mut jobs = ArchiveJobs::new();
    jobs.add(1, Side::Local, extract("backup.tar.gz", None));
    let job = jobs.start(now).pop().expect("the extract starts");
    assert_eq!(view(&jobs, 1, now).name, "Extract backup.tar.gz");
    for _ in 0..1204 {
        job.progress.add_file();
    }
    let row = view(&jobs, 1, now);
    assert_eq!(row.name, "Extract backup.tar.gz (1 204 files)");
    assert!(!row.files_known);
}

#[test]
fn a_remote_extract_has_a_hatched_bar_and_no_speed() {
    let start = Instant::now();
    let mut jobs = ArchiveJobs::new();
    jobs.add(
        1,
        Side::Remote,
        extract("backup-2026-12-08.tar.gz", Some(48 * MB)),
    );
    let job = jobs.start(start).pop().expect("the extract starts");
    jobs.sample(start);
    for _ in 0..1204 {
        job.progress.add_file();
    }
    job.progress.add_bytes(10 * MB);
    let later = start + Duration::from_secs(1);
    jobs.sample(later);
    let row = view(&jobs, 1, later);
    assert!(row.hatched);
    assert_eq!(row.speed, "");
    assert_eq!(row.status, "Extracting…");
    assert_eq!(row.note, ON_THE_SERVER);
    assert_eq!(row.size, "48 MB");
    assert_eq!(row.name, "Extract backup-2026-12-08.tar.gz (1 204 files)");
    // A local extract of the same is not hatched.
    jobs.add(2, Side::Local, extract("backup.tar.gz", Some(MB)));
    jobs.start(later);
    assert!(!view(&jobs, 2, later).hatched);
}

#[test]
fn a_done_extract_notes_the_kept_files_and_skipped_entries() {
    let start = Instant::now();
    let mut jobs = ArchiveJobs::new();
    jobs.add(1, Side::Local, extract("site.zip", Some(3_565_158)));
    jobs.start(start);
    let done_at = start + Duration::from_secs(4);
    jobs.extracted(
        1,
        &ExtractDone {
            written: 83,
            kept: 3,
            skipped: vec![
                "Skipped ../x: its path leaves the destination folder.".to_owned(),
                "Skipped the link y: links in archives are not made on this PC.".to_owned(),
            ],
            failures: Vec::new(),
        },
        done_at,
    );
    let row = view(&jobs, 1, done_at);
    assert_eq!(row.state, RowState::Done);
    assert_eq!(row.name, "Extract site.zip (86 files)");
    assert_eq!(
        row.note,
        "kept 3 files that already existed · skipped 2 entries"
    );
    assert_eq!(row.size, "3.4 MB");
    let logged = jobs.take_logs();
    assert_eq!(
        logged.last(),
        Some(&(
            LogLevel::Info,
            "Done extracting site.zip in 4 s (86 files, kept 3)".to_owned()
        ))
    );
    assert_eq!(logged.len(), 3, "each skipped entry has its line");

    // One kept file and one skipped entry read in the singular; no kept part without kept files.
    jobs.add(2, Side::Local, extract("one.zip", None));
    jobs.start(done_at);
    jobs.extracted(
        2,
        &ExtractDone {
            written: 0,
            kept: 1,
            skipped: vec!["Skipped z: not a file or folder.".to_owned()],
            failures: Vec::new(),
        },
        done_at,
    );
    assert_eq!(
        view(&jobs, 2, done_at).note,
        "kept 1 file that already existed · skipped 1 entry"
    );
    jobs.add(3, Side::Remote, extract("two.zip", None));
    jobs.start(done_at);
    jobs.extracted(
        3,
        &ExtractDone {
            written: 5,
            ..ExtractDone::default()
        },
        done_at,
    );
    assert_eq!(view(&jobs, 3, done_at).note, ON_THE_SERVER);
    assert_eq!(
        lines(&mut jobs).last().map(String::as_str),
        Some("Done extracting two.zip in 1 s (5 files)")
    );
}

#[test]
fn an_extract_with_failed_files_fails_with_the_first_reason() {
    let now = Instant::now();
    let mut jobs = ArchiveJobs::new();
    jobs.add(1, Side::Local, extract("site.zip", None));
    jobs.start(now);
    jobs.extracted(
        1,
        &ExtractDone {
            written: 2,
            kept: 0,
            skipped: Vec::new(),
            failures: vec![MemberFailure {
                member: "a/CON".to_owned(),
                reason: "This name is reserved by Windows.".to_owned(),
            }],
        },
        now,
    );
    let row = view(&jobs, 1, now);
    assert_eq!(row.state, RowState::Failed);
    assert_eq!(
        row.note,
        "1 of 3 files failed: This name is reserved by Windows"
    );
    assert_eq!(row.buttons, vec![RowButton::Retry]);
    assert_eq!(row.status, "Failed");
    let logged = jobs.take_logs();
    assert_eq!(
        logged,
        vec![
            (
                LogLevel::Error,
                "a/CON: This name is reserved by Windows.".to_owned()
            ),
            (
                LogLevel::Warning,
                "Failed Extract site.zip: 1 of 3 files failed: This name is reserved by Windows"
                    .to_owned()
            ),
        ]
    );
}

#[test]
fn a_failed_remote_compress_notes_the_server_and_the_reason_and_keeps_its_bar() {
    let now = Instant::now();
    let mut jobs = ArchiveJobs::new();
    jobs.add(1, Side::Remote, compress("logs.tar.gz"));
    let job = jobs.start(now).pop().expect("the compress starts");
    jobs.checked(1, Ok((40, 1000, Vec::new())), now);
    job.progress.add_bytes(400);
    jobs.failed(1, "No space left on device.", now);
    let row = view(&jobs, 1, now);
    assert_eq!(row.state, RowState::Failed);
    assert_eq!(row.name, "Compress to logs.tar.gz");
    assert_eq!(row.note, "on the server · No space left on device");
    assert!((row.progress - 0.4).abs() < 0.001);
    assert_eq!(
        lines(&mut jobs),
        vec!["Failed Compress to logs.tar.gz: No space left on device".to_owned()]
    );
    // Checking that fails fails the row the same way.
    jobs.add(2, Side::Local, compress("Holiday.zip"));
    jobs.start(now);
    jobs.checked(
        2,
        Err("D:\\Photos\\2026\\Holiday: Access is denied.".to_owned()),
        now,
    );
    assert_eq!(view(&jobs, 2, now).state, RowState::Failed);
    assert_eq!(
        view(&jobs, 2, now).note,
        "D:\\Photos\\2026\\Holiday: Access is denied"
    );
}

#[test]
fn cancel_removes_a_waiting_or_running_row_and_stops_its_job() {
    let now = Instant::now();
    let mut jobs = ArchiveJobs::new();
    jobs.add(1, Side::Local, compress("Holiday.zip"));
    jobs.add(2, Side::Local, compress("Screenshots.zip"));
    let job = jobs.start(now).pop().expect("the compress starts");
    jobs.checked(1, Ok((128, MB, Vec::new())), now);
    let stopped = jobs.cancel(1).expect("a running row can be cancelled");
    assert!(stopped.stopped());
    assert!(job.progress.stopped(), "the job sees the stop flag");
    assert!(!jobs.has(1));
    assert_eq!(
        lines(&mut jobs),
        vec!["Cancelled Compress to Holiday.zip (0 of 128 files)".to_owned()]
    );
    // A late report of the cancelled job changes nothing.
    jobs.failed(1, "Stopped.", now);
    assert!(jobs.take_logs().is_empty());
    // A waiting row goes too, and the next one starts in its place.
    jobs.add(3, Side::Local, compress("More.zip"));
    assert_eq!(jobs.start(now).first().map(|job| job.row), Some(2));
    assert!(jobs.cancel(3).is_some());
    // A done row has no Cancel.
    jobs.compressed(
        2,
        &CompressDone {
            archive: photos().local_path().join("Screenshots.zip"),
            files: 1,
            bytes: 1,
        },
        now,
    );
    assert!(jobs.cancel(2).is_none());
    assert!(jobs.has(2));
}

#[test]
fn a_cancelled_job_keeps_its_side_until_its_task_ends() {
    let now = Instant::now();
    let mut jobs = ArchiveJobs::new();
    jobs.add(1, Side::Local, compress("Holiday.zip"));
    jobs.add(2, Side::Local, compress("Holiday.zip"));
    jobs.add(3, Side::Remote, extract("site.tar.gz", None));
    jobs.add(4, Side::Local, extract("Holiday.zip", None));
    assert_eq!(jobs.start(now).len(), 2, "one job per side starts");
    assert!(jobs.cancel(1).is_some());
    assert!(!jobs.has(1), "the cancelled row leaves the queue at once");
    // Its task may still hold the part file: the next local job waits.
    assert!(jobs.start(now).is_empty());
    assert!(jobs.running(), "the remote job still runs");
    jobs.stopped(1);
    let started: Vec<u64> = jobs.start(now).iter().map(|job| job.row).collect();
    assert_eq!(started, vec![2]);
    // A cancel that came after the job ended well also frees the side when the report comes.
    assert!(jobs.cancel(2).is_some());
    assert!(jobs.start(now).is_empty());
    jobs.compressed(
        2,
        &CompressDone {
            archive: photos().local_path().join("Holiday.zip"),
            files: 1,
            bytes: 1,
        },
        now,
    );
    assert!(!jobs.has(2));
    let started: Vec<u64> = jobs.start(now).iter().map(|job| job.row).collect();
    assert_eq!(started, vec![4]);
    // A cancelled waiting row never held its side.
    jobs.add(5, Side::Local, compress("More.zip"));
    jobs.add(6, Side::Local, compress("Last.zip"));
    assert!(jobs.cancel(5).is_some());
    jobs.failed(4, "No space.", now);
    let started: Vec<u64> = jobs.start(now).iter().map(|job| job.row).collect();
    assert_eq!(started, vec![6]);
}

#[test]
fn retry_waits_again_and_clear_finished_removes_done_rows() {
    let now = Instant::now();
    let mut jobs = ArchiveJobs::new();
    jobs.add(1, Side::Local, compress("Holiday.zip"));
    jobs.add(2, Side::Remote, compress("logs.tar.gz"));
    jobs.add(3, Side::Remote, extract("site.zip", None));
    jobs.start(now);
    jobs.failed(1, "Access is denied.", now);
    jobs.failed(2, "No space left on device.", now);
    jobs.start(now);
    jobs.extracted(3, &ExtractDone::default(), now);
    assert_eq!(view(&jobs, 3, now).state, RowState::Done);

    jobs.retry(1);
    let retried = view(&jobs, 1, now);
    assert_eq!(retried.state, RowState::Waiting);
    assert_eq!(retried.note, "");
    assert_eq!(retried.buttons, vec![RowButton::Cancel]);
    assert_eq!(view(&jobs, 2, now).state, RowState::Failed);
    jobs.retry_failed();
    assert_eq!(view(&jobs, 2, now).state, RowState::Waiting);
    // Retry of a row that did not fail does nothing.
    jobs.retry(3);
    assert_eq!(view(&jobs, 3, now).state, RowState::Done);

    jobs.clear_finished();
    assert!(!jobs.has(3));
    assert!(jobs.has(1) && jobs.has(2));
    let started: Vec<u64> = jobs.start(now).iter().map(|job| job.row).collect();
    assert_eq!(started, vec![1, 2], "retried rows run again");
}

#[test]
fn a_closing_window_stops_the_jobs_and_their_rows_go() {
    let now = Instant::now();
    let mut jobs = ArchiveJobs::new();
    jobs.add(1, Side::Local, compress("Holiday.zip"));
    let job = jobs.start(now).pop().expect("the compress starts");
    jobs.stop_all();
    assert!(job.progress.stopped());
    jobs.stopped(1);
    assert!(!jobs.has(1));
}

#[test]
fn archive_rows_have_cancel_or_retry_and_never_pause() {
    assert_eq!(
        archive_buttons_for(RowState::Checking),
        vec![RowButton::Cancel]
    );
    assert_eq!(
        archive_buttons_for(RowState::Waiting),
        vec![RowButton::Cancel]
    );
    assert_eq!(
        archive_buttons_for(RowState::Running),
        vec![RowButton::Cancel]
    );
    assert_eq!(
        archive_buttons_for(RowState::Failed),
        vec![RowButton::Retry]
    );
    assert!(archive_buttons_for(RowState::Done).is_empty());
    // With only archive rows, the header has no Pause all.
    let now = Instant::now();
    let mut jobs = ArchiveJobs::new();
    jobs.add(1, Side::Local, compress("Holiday.zip"));
    jobs.start(now);
    assert_eq!(queue::all_button(&jobs.views(now)), None);
}

#[test]
fn the_summary_counts_archive_rows_but_not_their_files_bytes_or_speed() {
    let start = Instant::now();
    let mut jobs = ArchiveJobs::new();
    jobs.add(1, Side::Local, compress("Holiday.zip"));
    jobs.add(2, Side::Remote, compress("logs.tar.gz"));
    let started = jobs.start(start);
    jobs.checked(1, Ok((128, 612 * MB, Vec::new())), start);
    jobs.sample(start);
    if let Some(job) = started.iter().find(|job| job.row == 1) {
        job.progress.set_files_total(128);
        job.progress.set_bytes_total(612 * MB);
        job.progress.add_bytes(100 * MB);
    }
    jobs.failed(2, "No space left on device.", start);
    let later = start + Duration::from_secs(1);
    jobs.sample(later);
    let mut rows = jobs.views(later);
    // An upload of 4.9 MB, at 64 % and 3.2 MB/s.
    let mut upload = rows[0].clone();
    upload.id = 3;
    upload.icon = RowIcon::Upload;
    upload.name = "IMG_20261124_181611.jpg".to_owned();
    upload.state = RowState::Running;
    upload.bytes_total = 5_138_022;
    upload.bytes_done = 3_288_335;
    upload.speed_bytes = 3_355_443;
    upload.files_done = 0;
    upload.files_total = 1;
    upload.files_known = true;
    rows.push(upload);
    let summary = queue::summarize(&rows, false).expect("a summary");
    assert_eq!(summary.counts, "0 of 3 done · 0 of 1 file · 1 failed");
    assert_eq!(summary.rate, "64 % · 3.2 MB/s · 1 s left");
    assert!((summary.progress - 0.64).abs() < 0.001);

    let busy = queue::busy_counts(&rows);
    assert_eq!(busy.archives, 1, "the failed archive row does not count");
    assert_eq!(busy.running, 1);
    assert_eq!(busy.transfers(), 1);
    assert!(busy.any());
}

#[test]
fn a_window_with_only_archive_jobs_asks_before_closing() {
    let now = Instant::now();
    let mut jobs = ArchiveJobs::new();
    jobs.add(1, Side::Local, extract("site.zip", None));
    jobs.add(2, Side::Local, extract("more.zip", None));
    jobs.start(now);
    let busy = queue::busy_counts(&jobs.views(now));
    assert_eq!(busy.archives, 2, "running and waiting archive rows count");
    assert_eq!(busy.transfers(), 0);
    assert!(busy.any());
    jobs.extracted(1, &ExtractDone::default(), now);
    jobs.start(now);
    jobs.extracted(2, &ExtractDone::default(), now);
    let busy = queue::busy_counts(&jobs.views(now));
    assert_eq!(busy.archives, 0);
    assert!(!busy.any());
}

#[test]
fn remote_rows_wait_while_the_window_is_offline() {
    let now = Instant::now();
    let mut jobs = ArchiveJobs::new();
    jobs.set_server_online(false);
    jobs.add(1, Side::Remote, extract("site.zip", Some(10)));
    jobs.add(2, Side::Local, extract("photos.zip", Some(10)));
    let started: Vec<u64> = jobs.start(now).iter().map(|job| job.row).collect();
    assert_eq!(started, vec![2], "only the local row starts");
    assert_eq!(view(&jobs, 1, now).state, RowState::Waiting);
    jobs.set_server_online(true);
    let started: Vec<u64> = jobs.start(now).iter().map(|job| job.row).collect();
    assert_eq!(started, vec![1]);
}

#[test]
fn a_lost_connection_fails_remote_rows_and_retry_deletes_what_they_left() {
    let now = Instant::now();
    let mut jobs = ArchiveJobs::new();
    jobs.add(1, Side::Remote, compress("logs.tar.gz"));
    jobs.add(2, Side::Local, compress("Holiday.zip"));
    jobs.add(3, Side::Remote, extract("site.tar.gz", Some(10)));
    let started = jobs.start(now);
    assert!(started.iter().all(|job| job.cleanup.is_none()));
    let remote = started
        .iter()
        .find(|job| job.row == 1)
        .expect("the remote compress starts");
    remote
        .progress
        .set_leftover(Some("/srv/.logs.tar.gz.penssh-part".to_owned()));
    lines(&mut jobs);
    let ended = jobs.connection_lost(now);
    assert_eq!(ended, vec![1], "the task of the running remote row stops");
    let row = view(&jobs, 1, now);
    assert_eq!(row.state, RowState::Failed);
    assert_eq!(
        row.note,
        "on the server · Connection lost. The command may still be running on the server"
    );
    assert_eq!(row.buttons, vec![RowButton::Retry]);
    assert_eq!(
        lines(&mut jobs),
        vec![
            "Failed Compress to logs.tar.gz: Connection lost. The command may still be running \
             on the server"
                .to_owned()
        ]
    );
    assert_eq!(
        view(&jobs, 2, now).state,
        RowState::Checking,
        "local rows go on"
    );
    assert_eq!(
        view(&jobs, 3, now).state,
        RowState::Waiting,
        "a waiting remote row waits for the next connection"
    );
    // Offline: nothing remote starts, not even after Retry.
    jobs.retry(1);
    assert!(jobs.start(now).is_empty());
    // Connected again: the retried row goes first and deletes the part file first.
    jobs.set_server_online(true);
    let again = jobs.start(now).pop().expect("the retried compress starts");
    assert_eq!(again.row, 1);
    assert_eq!(
        again.cleanup.as_deref(),
        Some("/srv/.logs.tar.gz.penssh-part")
    );
    assert_eq!(again.progress.leftover(), None, "a new try starts clean");
}

#[test]
fn a_cancelled_remote_job_frees_its_side_when_the_connection_drops() {
    let now = Instant::now();
    let mut jobs = ArchiveJobs::new();
    jobs.add(1, Side::Remote, extract("a.zip", None));
    jobs.add(2, Side::Remote, extract("b.zip", None));
    jobs.start(now);
    jobs.cancel(1);
    assert!(
        jobs.start(now).is_empty(),
        "the cancelled job holds the side"
    );
    assert_eq!(jobs.connection_lost(now), vec![1]);
    jobs.set_server_online(true);
    let started: Vec<u64> = jobs.start(now).iter().map(|job| job.row).collect();
    assert_eq!(started, vec![2]);
}
