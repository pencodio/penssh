//! Unit tests of the delete rows: names, statuses, bars and notes for each way of deleting,
//! Failed and Cancelled, no Retry, Clear finished and a lost connection.

use std::time::{Duration, Instant};

use super::super::{JobList, JobRequest};
use crate::delete::DeleteDone;
use crate::jobs::progress::DeleteWay;
use crate::sftp::{Folder, Side};
use crate::ssh::LogLevel;
use crate::transfer::queue::{QueueRow, RowButton, RowIcon, RowState};

fn delete(names: &[&str], what: &str) -> JobRequest {
    JobRequest::Delete {
        folder: Folder::from_remote_path("/var/www/shop"),
        names: names.iter().map(|name| (*name).to_owned()).collect(),
        what: what.to_owned(),
    }
}

fn view(jobs: &JobList) -> QueueRow {
    jobs.views(Instant::now()).pop().expect("the row is there")
}

fn texts(jobs: &mut JobList) -> Vec<(LogLevel, String)> {
    jobs.take_logs()
}

/// A delete row of `logs/` that started.
fn started(names: &[&str], what: &str) -> (JobList, crate::jobs::JobStart) {
    let mut jobs = JobList::new();
    jobs.add(1, Side::Remote, delete(names, what));
    let job = jobs.start(Instant::now()).pop().expect("the delete starts");
    (jobs, job)
}

#[test]
fn a_counted_delete_shows_its_count_against_the_total_and_ends_done() {
    let start = Instant::now();
    let (mut jobs, job) = started(&["logs"], "logs/");
    let checking = view(&jobs);
    assert_eq!(checking.icon, RowIcon::Delete);
    assert_eq!(checking.state, RowState::Checking);
    assert_eq!(checking.status, "Checking…");
    assert_eq!(checking.name, "Delete logs/ in /var/www/shop");
    assert_eq!(checking.note, "on the server");
    assert_eq!(checking.buttons, vec![RowButton::Cancel]);
    job.progress.set_files_total(10_312);
    job.progress.set_delete_way(DeleteWay::Rm { counted: true });
    for _ in 0..4_210 {
        job.progress.add_file();
    }
    let running = view(&jobs);
    assert_eq!(running.state, RowState::Running);
    assert_eq!(running.status, "Deleting…");
    assert_eq!(
        running.name,
        "Delete logs/ in /var/www/shop (4 210 of 10 312 items)"
    );
    assert!(!running.hatched);
    assert!((running.progress - 4_210.0 / 10_312.0).abs() < 1e-3);
    assert!(running.size.is_empty() && running.speed.is_empty());
    let done = DeleteDone {
        deleted: Some(10_312),
        failures: Vec::new(),
    };
    jobs.deleted(1, &done, start + Duration::from_secs(12));
    let ended = view(&jobs);
    assert_eq!(ended.state, RowState::Done);
    assert_eq!(ended.name, "Delete logs/ in /var/www/shop (10 312 items)");
    assert!(ended.buttons.is_empty());
    assert!(ended.size.is_empty());
    let lines = texts(&mut jobs);
    assert_eq!(lines.len(), 1);
    assert!(
        lines[0]
            .1
            .starts_with("Done deleting logs/ in /var/www/shop in "),
        "{lines:?}"
    );
    assert!(lines[0].1.ends_with(" (10 312 items)"), "{lines:?}");
}

#[test]
fn over_sftp_the_bar_is_hatched_and_the_name_counts_what_is_gone() {
    let (jobs, job) = started(&["cache"], "cache/");
    job.progress.set_delete_way(DeleteWay::Sftp);
    for _ in 0..1_980 {
        job.progress.add_file();
    }
    let running = view(&jobs);
    assert_eq!(
        running.name,
        "Delete cache/ in /var/www/shop (1 980 items deleted)"
    );
    assert!(running.hatched);
    assert_eq!(running.note, "on the server · over SFTP");
}

#[test]
fn rm_without_a_count_shows_the_items_that_ended() {
    let (jobs, job) = started(&["a", "b", "c"], "3 items");
    job.progress
        .set_delete_way(DeleteWay::Rm { counted: false });
    job.progress.add_item();
    let running = view(&jobs);
    assert_eq!(
        running.name,
        "Delete 3 items in /var/www/shop (1 of 3 items)"
    );
    assert!(running.hatched);
    let (one, job) = started(&["logs"], "logs/");
    job.progress
        .set_delete_way(DeleteWay::Rm { counted: false });
    assert_eq!(view(&one).name, "Delete logs/ in /var/www/shop");
}

#[test]
fn a_done_delete_without_a_count_names_its_items() {
    let (mut jobs, job) = started(&["a", "b", "c"], "3 items");
    job.progress
        .set_delete_way(DeleteWay::Rm { counted: false });
    let done = DeleteDone {
        deleted: None,
        failures: Vec::new(),
    };
    jobs.deleted(1, &done, Instant::now());
    assert_eq!(
        view(&jobs).name,
        "Delete 3 items in /var/www/shop (3 items)"
    );
}

#[test]
fn a_failed_item_fails_the_row_with_its_path_and_has_no_retry() {
    let (mut jobs, job) = started(&["uploads"], "uploads/");
    job.progress.set_files_total(10_340);
    job.progress.set_delete_way(DeleteWay::Rm { counted: true });
    for _ in 0..6_402 {
        job.progress.add_file();
    }
    let done = DeleteDone {
        deleted: Some(6_402),
        failures: vec![(
            "/var/www/shop/uploads".to_owned(),
            "uploads/2026/a.jpg: Permission denied".to_owned(),
        )],
    };
    jobs.deleted(1, &done, Instant::now());
    let failed = view(&jobs);
    assert_eq!(failed.state, RowState::Failed);
    assert_eq!(failed.status, "Failed");
    assert_eq!(
        failed.name,
        "Delete uploads/ in /var/www/shop (6 402 of 10 340 items)"
    );
    assert_eq!(
        failed.note,
        "on the server · uploads/2026/a.jpg: Permission denied"
    );
    assert!(failed.buttons.is_empty());
    assert!((failed.progress - 6_402.0 / 10_340.0).abs() < 1e-3);
    assert_eq!(
        texts(&mut jobs),
        vec![
            (
                LogLevel::Error,
                "/var/www/shop/uploads: uploads/2026/a.jpg: Permission denied".to_owned()
            ),
            (
                LogLevel::Warning,
                "Failed Delete uploads/ in /var/www/shop: uploads/2026/a.jpg: Permission denied"
                    .to_owned()
            ),
        ]
    );
    jobs.retry(1);
    jobs.retry_failed();
    assert_eq!(view(&jobs).state, RowState::Failed);
    assert!(jobs.start(Instant::now()).is_empty());
    jobs.clear_finished();
    assert!(jobs.rows().is_empty());
}

#[test]
fn several_failed_items_say_how_many_and_log_at_most_twenty() {
    let names: Vec<String> = (0..30).map(|index| format!("f{index}")).collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let (mut jobs, job) = started(&refs, "30 items");
    job.progress.set_delete_way(DeleteWay::Sftp);
    let failures: Vec<(String, String)> = names
        .iter()
        .take(25)
        .map(|name| {
            (
                format!("/var/www/shop/{name}"),
                format!("{name}: Permission denied."),
            )
        })
        .collect();
    let done = DeleteDone {
        deleted: Some(5),
        failures,
    };
    jobs.deleted(1, &done, Instant::now());
    assert_eq!(
        view(&jobs).note,
        "on the server · over SFTP · 25 of 30 items failed: f0: Permission denied"
    );
    let lines = texts(&mut jobs);
    assert_eq!(lines.len(), 22);
    assert_eq!(
        lines[20],
        (LogLevel::Error, "… and 5 more errors".to_owned())
    );
}

#[test]
fn cancel_keeps_a_running_delete_as_cancelled_with_its_count() {
    let (mut jobs, job) = started(&["releases"], "releases/");
    job.progress.set_files_total(10_455);
    job.progress.set_delete_way(DeleteWay::Rm { counted: true });
    for _ in 0..3_000 {
        job.progress.add_file();
    }
    assert!(jobs.cancel(1).is_some());
    assert!(job.progress.stopped());
    // The job deletes a little more before it stops; the side stays held until then.
    for _ in 0..870 {
        job.progress.add_file();
    }
    jobs.add(2, Side::Remote, delete(&["other"], "other/"));
    assert!(jobs.start(Instant::now()).is_empty());
    assert!(texts(&mut jobs).is_empty());
    jobs.stopped(1);
    let cancelled = &jobs.views(Instant::now())[0];
    assert_eq!(cancelled.state, RowState::Cancelled);
    assert_eq!(cancelled.status, "Cancelled");
    assert_eq!(
        cancelled.name,
        "Delete releases/ in /var/www/shop (3 870 of 10 455 items)"
    );
    assert_eq!(
        cancelled.note,
        "on the server · stopped after 3 870 items; what was deleted stays deleted"
    );
    assert!(cancelled.buttons.is_empty());
    assert!((cancelled.progress - 3_870.0 / 10_455.0).abs() < 1e-3);
    assert_eq!(
        texts(&mut jobs),
        vec![(
            LogLevel::Info,
            "Cancelled Delete releases/ in /var/www/shop after 3 870 items. What was deleted \
             stays deleted."
                .to_owned()
        )]
    );
    assert_eq!(jobs.start(Instant::now()).len(), 1);
    jobs.retry_failed();
    jobs.clear_finished();
    assert_eq!(jobs.rows().len(), 1);
    assert_eq!(jobs.rows()[0].id, 2);
}

#[test]
fn a_waiting_delete_that_is_cancelled_says_it_stopped_without_a_count() {
    let mut jobs = JobList::new();
    jobs.add(1, Side::Remote, delete(&["logs"], "logs/"));
    jobs.set_server_online(false);
    assert!(jobs.start(Instant::now()).is_empty());
    assert!(jobs.cancel(1).is_some());
    let cancelled = view(&jobs);
    assert_eq!(cancelled.state, RowState::Cancelled);
    assert_eq!(
        cancelled.note,
        "on the server · stopped; what was deleted stays deleted"
    );
    assert_eq!(
        texts(&mut jobs),
        vec![(
            LogLevel::Info,
            "Cancelled Delete logs/ in /var/www/shop. What was deleted stays deleted.".to_owned()
        )]
    );
}

#[test]
fn a_cancelled_delete_is_neither_busy_nor_failed_in_the_counts() {
    let (mut jobs, _job) = started(&["logs"], "logs/");
    jobs.cancel(1);
    jobs.stopped(1);
    let rows = jobs.views(Instant::now());
    assert_eq!(crate::transfer::queue::busy_counts(&rows).archives, 0);
    let summary = crate::transfer::queue::summarize(&rows, false).expect("a summary");
    assert!(!summary.counts.contains("failed"), "{}", summary.counts);
}

#[test]
fn a_lost_connection_fails_the_delete_with_what_rm_may_still_do() {
    let (mut jobs, job) = started(&["logs"], "logs/");
    job.progress.set_delete_way(DeleteWay::Rm { counted: true });
    for _ in 0..4_210 {
        job.progress.add_file();
    }
    assert_eq!(jobs.connection_lost(Instant::now()), vec![1]);
    let failed = view(&jobs);
    assert_eq!(failed.state, RowState::Failed);
    assert_eq!(
        failed.note,
        "on the server · Connection lost after 4 210 items. rm may still be running on the \
         server; delete again to finish"
    );
    assert!(failed.buttons.is_empty());

    let (mut jobs, job) = started(&["logs"], "logs/");
    job.progress.set_delete_way(DeleteWay::Sftp);
    job.progress.add_file();
    jobs.connection_lost(Instant::now());
    assert_eq!(
        view(&jobs).note,
        "on the server · over SFTP · Connection lost after 1 item"
    );
}

#[test]
fn a_cancelled_delete_whose_connection_drops_still_logs_how_far_it_got() {
    let (mut jobs, job) = started(&["logs"], "logs/");
    job.progress.set_delete_way(DeleteWay::Sftp);
    job.progress.add_file();
    jobs.cancel(1);
    assert_eq!(jobs.connection_lost(Instant::now()), vec![1]);
    assert_eq!(view(&jobs).state, RowState::Cancelled);
    assert_eq!(
        texts(&mut jobs),
        vec![(
            LogLevel::Info,
            "Cancelled Delete logs/ in /var/www/shop after 1 item. What was deleted stays \
             deleted."
                .to_owned()
        )]
    );
}
