// Design screens: 2.7, 2.7b, 2.22 (Delete on the server: the folder line, the Queue tab and the delete rows).

//! UI tests of milestone 16: the folder line of the Delete dialog, the Queue tab shown for a
//! delete that runs as a job, and the Cancel button and tooltip of a delete row.

use super::archives::{painted, painted_contains};
use super::main_window::sftp_screen;
use super::permissions::row_y;
use super::sftp_panes::is_off;
use super::*;

use penssh_core::delete::{DELETE_TOOLTIP, FOLDERS_LINE};
use penssh_core::transfer::queue::RowIcon;

/// Clicks a row of a pane by name, which selects only it.
///
/// @param harness the window.
/// @param side the pane.
/// @param name the row's name.
fn select_row(harness: &mut Harness<'_, SftpWindow>, side: Side, name: &str) {
    let index = harness
        .state()
        .pane_state(side)
        .rows()
        .position(|row| row.name == name)
        .unwrap();
    let x = if side.is_local() { 150.0 } else { 700.0 };
    click_at(
        harness,
        Pos2::new(x, row_y(u16::try_from(index).unwrap())),
        PointerButton::Primary,
    );
}

/// Opens the Delete dialog of a pane with its button (the local pane's comes first).
///
/// @param harness the window.
/// @param side the pane.
fn open_delete(harness: &mut Harness<'_, SftpWindow>, side: Side) {
    let skip = usize::from(!side.is_local());
    if let Some(button) = harness.get_all_by_label("Delete").nth(skip) {
        button.click();
    }
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), Some(SftpDialog::Delete));
}

/// Clicks the dialog's Delete button, the last one drawn.
///
/// @param harness the window.
fn confirm_delete(harness: &mut Harness<'_, SftpWindow>) {
    if let Some(button) = harness.get_all_by_label("Delete").last() {
        button.click();
    }
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
}

#[test]
fn the_folder_line_shows_for_a_folder_on_the_server() {
    let harness = sftp_screen("2.7b");
    assert!(painted(&harness, FOLDERS_LINE));
}

#[test]
fn the_folder_line_stays_off_for_files_links_and_the_local_pane() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    // A file on the server.
    select_row(&mut harness, Side::Remote, "composer.json");
    open_delete(&mut harness, Side::Remote);
    assert!(!painted(&harness, FOLDERS_LINE));
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
    // A link on the server is deleted as a link, not as a folder.
    select_row(&mut harness, Side::Remote, "current");
    open_delete(&mut harness, Side::Remote);
    assert!(!painted(&harness, FOLDERS_LINE));
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
    // A folder in the local pane goes to the Recycle Bin.
    select_row(&mut harness, Side::Local, "Holiday");
    open_delete(&mut harness, Side::Local);
    assert!(!painted(&harness, FOLDERS_LINE));
}

#[test]
fn deleting_a_folder_on_the_server_shows_the_queue_tab() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    harness.state_mut().bottom_tab = BottomTab::Log;
    select_row(&mut harness, Side::Remote, "logs");
    open_delete(&mut harness, Side::Remote);
    confirm_delete(&mut harness);
    assert_eq!(harness.state().bottom_tab, BottomTab::Queue);
    assert!(
        harness
            .state()
            .snapshot()
            .queue
            .iter()
            .any(|row| row.icon == RowIcon::Delete)
    );
}

#[test]
fn deleting_only_a_file_on_the_server_leaves_the_tab_alone() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    harness.state_mut().bottom_tab = BottomTab::Log;
    select_row(&mut harness, Side::Remote, "composer.json");
    open_delete(&mut harness, Side::Remote);
    confirm_delete(&mut harness);
    assert_eq!(harness.state().bottom_tab, BottomTab::Log);
}

#[test]
fn delete_rows_have_cancel_with_its_tooltip_and_no_other_button() {
    let mut harness = sftp_screen("2.22");
    // Running, running over SFTP and checking have Cancel; Failed, Cancelled and Done have
    // nothing, not even Retry.
    assert_eq!(harness.get_all_by_label("Cancel").count(), 3);
    assert!(harness.query_by_label("Retry").is_none());
    assert!(harness.query_by_label("Pause").is_none());
    harness.get_all_by_label("Cancel").next().unwrap().hover();
    harness.run_steps(STEPS * 4);
    assert!(painted_contains(&harness, DELETE_TOOLTIP));
}

#[test]
fn cancel_on_a_delete_row_sends_cancel_row_for_that_row() {
    let mut harness = sftp_screen("2.22");
    let first = harness.state().snapshot().queue.first().unwrap().id;
    harness.get_all_by_label("Cancel").next().unwrap().click();
    harness.run_steps(STEPS);
    // The fixture window does not run the row, so it drops it; the one that was clicked is
    // the one that went.
    let ids: Vec<_> = harness
        .state()
        .snapshot()
        .queue
        .iter()
        .map(|row| row.id)
        .collect();
    assert_eq!(ids.len(), 5);
    assert!(!ids.contains(&first));
}

#[test]
fn clear_finished_is_on_for_delete_rows_and_retry_failed_is_gone() {
    let mut harness = sftp_screen("2.22");
    assert!(!is_off(&harness, "Clear finished"));
    // A queue of only delete rows has no Retry failed at all (screen 2.22).
    assert!(harness.query_by_label("Retry failed").is_none());
    harness.get_by_label("Clear finished").click();
    harness.run_steps(STEPS);
    // Done, Cancelled and Failed delete rows go; three rows that run or check stay.
    assert_eq!(harness.state().snapshot().queue.len(), 3);
}
