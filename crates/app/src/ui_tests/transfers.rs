// Design screens: 2.1b, 2.1g, 2.1h, 1.1h (the Queue tab, pause and resume, restored rows).

//! UI tests of the Queue tab: cancel, retry, clear, pause and resume, and the restored rows.

use super::main_window::sftp_screen;
use super::sftp_panes::{is_off, queue_ids};
use super::*;

// ---------------------------------------------------------------- the Queue tab

#[test]
fn cancel_removes_the_row_it_belongs_to_and_logs_it() {
    let mut harness = sftp_screen("2.1b");
    assert_eq!(queue_ids(harness.state()), [1, 2, 3, 4, 5]);
    // The first Cancel belongs to the first running row (the second row).
    harness.get_all_by_label("Cancel").next().unwrap().click();
    harness.run_steps(STEPS);
    assert_eq!(queue_ids(harness.state()), [1, 3, 4, 5]);
    let logged = harness
        .state()
        .snapshot()
        .log
        .iter()
        .any(|line| line.text == "Cancelled IMG_20261124_181611.jpg");
    assert!(logged);
}

#[test]
fn retry_failed_puts_every_failed_row_back_to_waiting() {
    let mut harness = sftp_screen("2.1b");
    assert!(
        harness
            .state()
            .snapshot()
            .queue
            .iter()
            .any(|row| row.state == RowState::Failed)
    );
    harness.get_by_label("Retry failed").click();
    harness.run_steps(STEPS);
    let queue = &harness.state().snapshot().queue;
    assert!(queue.iter().all(|row| row.state != RowState::Failed));
    let retried = queue.iter().find(|row| row.id == 4).expect("row 4 stays");
    assert_eq!(retried.state, RowState::Waiting);
    assert_eq!(retried.status, "Waiting");
    assert!(retried.note.is_empty());
}

#[test]
fn the_row_retry_button_retries_only_its_row() {
    let mut harness = sftp_screen("2.1b");
    // Make a second row fail, so Retry on the first leaves it alone.
    harness.state_mut().change_snapshot(|snapshot| {
        let mut rows = (*snapshot.queue).clone();
        if let Some(row) = rows.iter_mut().find(|row| row.id == 5) {
            row.state = RowState::Failed;
            row.buttons = vec![RowButton::Retry];
            "Permission denied".clone_into(&mut row.note);
        }
        snapshot.queue = Arc::new(rows);
    });
    harness.run_steps(STEPS);
    harness.get_all_by_label("Retry").next().unwrap().click();
    harness.run_steps(STEPS);
    let queue = &harness.state().snapshot().queue;
    let first = queue.iter().find(|row| row.id == 4).expect("row 4 stays");
    let second = queue.iter().find(|row| row.id == 5).expect("row 5 stays");
    assert_eq!(first.state, RowState::Waiting);
    assert_eq!(second.state, RowState::Failed);
}

#[test]
fn clear_finished_removes_only_done_rows() {
    let mut harness = sftp_screen("2.1b");
    harness.get_by_label("Clear finished").click();
    harness.run_steps(STEPS);
    assert_eq!(queue_ids(harness.state()), [2, 3, 4, 5]);
}

#[test]
fn clear_finished_and_retry_failed_are_off_without_rows_to_act_on() {
    let mut harness = sftp_screen("2.1b");
    harness.get_by_label("Clear finished").click();
    harness.get_by_label("Retry failed").click();
    harness.run_steps(STEPS);
    assert!(is_off(&harness, "Clear finished"));
    assert!(is_off(&harness, "Retry failed"));
}

#[test]
fn stop_ends_the_row_of_an_opened_file() {
    let mut harness = sftp_screen("2.1f");
    assert_eq!(queue_ids(harness.state()), [1, 2, 3, 4, 5]);
    harness.get_by_label("Stop").click();
    harness.run_steps(STEPS);
    assert_eq!(queue_ids(harness.state()), [2, 3, 4, 5]);
}

#[test]
fn the_queue_tab_counts_the_rows_and_draws_only_the_visible_ones() {
    let mut harness = sftp_screen("2.1b");
    harness.state_mut().change_snapshot(|snapshot| {
        let (mut rows, summary) = fixtures::queue_2_1b(false);
        let template = rows[4].clone();
        for id in 6..=10_000_u64 {
            let mut row = template.clone();
            row.id = id;
            rows.push(row);
        }
        snapshot.queue = Arc::new(rows);
        snapshot.queue_summary = Some(summary);
    });
    harness.run_steps(STEPS);
    let cancels = harness.get_all_by_label("Cancel").count();
    assert!(
        (1..20).contains(&cancels),
        "{cancels} Cancel buttons are drawn for 10 000 rows"
    );
}

#[test]
fn paused_rows_are_counted_for_the_disconnected_banners() {
    let (rows, _) = fixtures::queue_2_1b(true);
    assert_eq!(queue_view::paused_count(&rows), 2);
    let (rows, _) = fixtures::queue_2_1b(false);
    assert_eq!(queue_view::paused_count(&rows), 0);
}

// ---------------------------------------------------------------- pause and resume (2.1g, 2.1h, 1.1h)

/// The state of a row of the Queue tab.
///
/// @param window the SFTP window.
/// @param id the row id.
/// @return the state.
pub(super) fn row_state(window: &SftpWindow, id: u64) -> RowState {
    window
        .snapshot()
        .queue
        .iter()
        .find(|row| row.id == id)
        .map(|row| row.state)
        .expect("the row is in the queue")
}

#[test]
fn a_row_pause_button_pauses_only_its_row_and_resume_puts_it_back_to_waiting() {
    let mut harness = sftp_screen("2.1g");
    assert_eq!(row_state(harness.state(), 2), RowState::Running);
    assert_eq!(row_state(harness.state(), 3), RowState::Paused);
    // The first Pause belongs to the running row; Pause all has another label.
    harness.get_all_by_label("Pause").next().unwrap().click();
    harness.run_steps(STEPS);
    assert_eq!(row_state(harness.state(), 2), RowState::Paused);
    assert_eq!(row_state(harness.state(), 3), RowState::Paused);

    // The last visible Resume belongs to the download (row 4); the others stay paused.
    harness.get_all_by_label("Resume").last().unwrap().click();
    harness.run_steps(STEPS);
    assert_eq!(row_state(harness.state(), 4), RowState::Waiting);
    assert_eq!(row_state(harness.state(), 2), RowState::Paused);
    assert_eq!(row_state(harness.state(), 3), RowState::Paused);
}

#[test]
fn pause_all_pauses_every_row_that_can_be_paused_and_leaves_out_the_time_left() {
    let mut harness = sftp_screen("2.1b");
    assert!(
        harness
            .state()
            .snapshot()
            .queue_summary
            .as_ref()
            .is_some_and(|summary| summary.rate.contains("left"))
    );
    assert!(harness.query_by_label("Resume all").is_none());
    harness.get_by_label("Pause all").click();
    harness.run_steps(STEPS);
    let snapshot = harness.state().snapshot();
    assert!(snapshot.queue.iter().all(|row| {
        !matches!(
            row.state,
            RowState::Running | RowState::Waiting | RowState::Checking | RowState::Asking
        )
    }));
    let summary = snapshot.queue_summary.clone().expect("a summary");
    assert!(summary.counts.contains("paused"), "{}", summary.counts);
    assert!(!summary.rate.contains("left"), "{}", summary.rate);

    // Nothing can be paused now: Resume all takes the place of Pause all.
    assert!(harness.query_by_label("Pause all").is_none());
    harness.get_by_label("Resume all").click();
    harness.run_steps(STEPS);
    assert!(
        harness
            .state()
            .snapshot()
            .queue
            .iter()
            .all(|row| row.state != RowState::Paused)
    );
    assert!(harness.query_by_label("Resume all").is_none());
}

#[test]
fn a_row_paused_by_a_lost_connection_has_resume_off_with_its_tooltip() {
    let mut harness = sftp_screen("2.5");
    let paused = harness.get_all_by_label("Resume").count();
    assert!(paused > 0);
    for button in harness.get_all_by_label("Resume") {
        assert!(button.accesskit_node().is_disabled());
    }
    // Clicking a disabled Resume sends nothing.
    harness.get_all_by_label("Resume").next().unwrap().click();
    harness.run_steps(STEPS);
    assert_eq!(harness.get_all_by_label("Resume").count(), paused);
    // Pause all stays while a waiting row can be paused. Once the connection took every row,
    // Resume all takes its place and is off for the same reason.
    assert!(harness.query_by_label("Pause all").is_some());
    harness.state_mut().change_snapshot(|snapshot| {
        let mut rows = (*snapshot.queue).clone();
        for row in rows.iter_mut().filter(|row| row.state == RowState::Waiting) {
            row.state = RowState::Paused;
            row.waiting_for_connection = true;
            row.buttons = penssh_core::transfer::queue::buttons_for(RowState::Paused);
        }
        snapshot.queue = Arc::new(rows);
    });
    harness.run_steps(STEPS);
    assert!(
        harness
            .get_by_label("Resume all")
            .accesskit_node()
            .is_disabled()
    );

    harness.get_all_by_label("Resume").next().unwrap().hover();
    harness.run_steps(STEPS * 4);
    assert!(
        harness
            .query_by_label("Waiting for the connection")
            .is_some()
    );
}

#[test]
fn a_row_the_user_paused_can_be_resumed_while_connected() {
    let harness = sftp_screen("2.1g");
    for button in harness.get_all_by_label("Resume") {
        assert!(!button.accesskit_node().is_disabled());
    }
}

#[test]
fn restored_rows_show_the_banner_and_resume_all_closes_it() {
    let mut harness = sftp_screen("2.1h");
    assert_eq!(harness.state().snapshot().restored, 3);
    // The banner and the Queue header both have Resume all; Discard is only in the banner.
    assert_eq!(harness.get_all_by_label("Resume all").count(), 2);
    assert!(harness.query_by_label("Discard").is_some());
    harness
        .get_all_by_label("Resume all")
        .next()
        .unwrap()
        .click();
    harness.run_steps(STEPS);
    let snapshot = harness.state().snapshot();
    assert!(
        snapshot
            .queue
            .iter()
            .all(|row| row.state == RowState::Waiting)
    );
    assert_eq!(snapshot.restored, 0);
    assert!(harness.query_by_label("Discard").is_none());
}

#[test]
fn discard_asks_first_and_cancel_keeps_the_rows() {
    let mut harness = sftp_screen("2.1h");
    harness.get_by_label("Discard").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), Some(SftpDialog::DiscardRestored));
    // Enter is the default answer: Cancel.
    harness.key_press(Key::Enter);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    assert_eq!(harness.state().snapshot().queue.len(), 3);
    assert!(harness.query_by_label("Discard").is_some());

    harness.get_by_label("Discard").click();
    harness.run_steps(STEPS);
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    assert_eq!(harness.state().snapshot().queue.len(), 3);
}

#[test]
fn discard_in_the_question_removes_the_restored_rows_and_the_banner() {
    let mut harness = sftp_screen("2.1h");
    harness.get_by_label("Discard").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), Some(SftpDialog::DiscardRestored));
    // The banner button and the dialog button share the label; the dialog's is drawn last.
    assert_eq!(harness.get_all_by_label("Discard").count(), 2);
    harness.get_all_by_label("Discard").last().unwrap().click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    assert!(harness.state().snapshot().queue.is_empty());
    assert_eq!(harness.state().snapshot().restored, 0);
    assert!(harness.query_by_label("Discard").is_none());
}

#[test]
fn the_banner_closes_when_no_restored_row_is_left() {
    let mut harness = sftp_screen("2.1h");
    // Each row's own Resume takes it out of the count.
    for _ in 0..3 {
        harness.get_all_by_label("Resume").next().unwrap().click();
        harness.run_steps(STEPS);
    }
    assert_eq!(harness.state().snapshot().restored, 0);
    assert!(harness.query_by_label("Discard").is_none());
}
