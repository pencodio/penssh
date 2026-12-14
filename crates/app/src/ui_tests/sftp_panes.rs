// Design screens: 2.1, 2.1d, 2.1e, 2.3, 2.4, 2.6, 2.6d, 2.7, 2.8, 2.9 (the SFTP window as a user drives it).

//! UI tests of the two panes of the SFTP window: selecting, deleting and renaming rows, the
//! transfer buttons, dragging rows between the panes, and the connection banners.

use super::main_window::sftp_screen;
use super::permissions::row_y;
use super::*;

#[test]
fn delete_from_the_local_pane_removes_the_selection_after_confirming() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    let before = harness.state().pane_state(Side::Local).row_count();
    click_local_delete(&mut harness);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), Some(SftpDialog::Delete));

    // The two pane buttons and the dialog button share the label; the dialog's is drawn last.
    let buttons = harness.get_all_by_label("Delete").count();
    assert_eq!(buttons, 3);
    if let Some(button) = harness.get_all_by_label("Delete").last() {
        button.click();
    }
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    assert_eq!(
        harness.state().pane_state(Side::Local).row_count(),
        before - 3
    );
}

#[test]
fn escape_closes_the_delete_dialog_without_deleting() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    let before = harness.state().pane_state(Side::Local).row_count();
    click_local_delete(&mut harness);
    harness.run_steps(STEPS);
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    assert_eq!(harness.state().pane_state(Side::Local).row_count(), before);
}

#[test]
fn arrow_keys_move_the_selection() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    harness.key_press(Key::ArrowDown);
    harness.run_steps(STEPS);
    harness.key_press(Key::ArrowDown);
    harness.run_steps(STEPS);
    assert_eq!(
        selected(harness.state(), Side::Local),
        vec!["Screenshots".to_owned()]
    );
    harness.key_press_modifiers(Modifiers::SHIFT, Key::ArrowDown);
    harness.run_steps(STEPS);
    assert_eq!(selected(harness.state(), Side::Local).len(), 2);
}

#[test]
fn f2_renames_the_row_under_the_cursor() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    harness.key_press(Key::Home);
    harness.run_steps(STEPS);
    harness.key_press(Key::F2);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), Some(SftpDialog::Name));
    // The whole folder name starts selected, so typing replaces it.
    harness.event(Event::Text("Trips".to_owned()));
    harness.run_steps(STEPS);
    harness.key_press(Key::Enter);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    let names: Vec<&str> = harness
        .state()
        .pane_state(Side::Local)
        .rows()
        .map(|row| row.name.as_str())
        .collect();
    assert!(names.contains(&"Trips"));
    assert!(!names.contains(&"Holiday"));
}

#[test]
fn right_click_opens_a_menu_that_escape_closes() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    // The fourth local row (a selected photo) on screen 2.1.
    click_at(
        &mut harness,
        Pos2::new(150.0, row_y(4)),
        PointerButton::Secondary,
    );
    assert!(harness.state().menu_open());
    assert_eq!(selected(harness.state(), Side::Local).len(), 3);
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
    assert!(!harness.state().menu_open());
}

#[test]
fn a_click_selects_one_row_and_ctrl_click_adds_one() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    click_at(
        &mut harness,
        Pos2::new(150.0, row_y(0)),
        PointerButton::Primary,
    );
    assert_eq!(
        selected(harness.state(), Side::Local),
        vec!["Holiday".to_owned()]
    );
    // Ctrl held down while clicking the second row.
    harness.event(Event::ModifiersChanged(Modifiers::COMMAND));
    click_at(
        &mut harness,
        Pos2::new(150.0, row_y(1)),
        PointerButton::Primary,
    );
    harness.event(Event::ModifiersChanged(Modifiers::NONE));
    assert_eq!(selected(harness.state(), Side::Local).len(), 2);
}

/// Tells whether a button or menu line is off.
///
/// @param harness the SFTP window.
/// @param label the text of the button or line.
/// @return true when it is greyed out.
pub(super) fn is_off(harness: &Harness<'_, SftpWindow>, label: &str) -> bool {
    harness.get_by_label(label).accesskit_node().is_disabled()
}

/// The ids of the Queue tab's rows.
///
/// @param window the SFTP window.
/// @return the ids in queue order.
pub(super) fn queue_ids(window: &SftpWindow) -> Vec<u64> {
    window.snapshot().queue.iter().map(|row| row.id).collect()
}

/// The names of the Queue tab's rows.
///
/// @param window the SFTP window.
/// @return the names in queue order.
pub(super) fn queue_names(window: &SftpWindow) -> Vec<String> {
    window
        .snapshot()
        .queue
        .iter()
        .map(|row| row.name.clone())
        .collect()
}

/// Presses on a row, moves the pointer to another point in ten steps and optionally presses
/// Escape, then releases the button there.
///
/// @param harness the SFTP window.
/// @param from where the press is.
/// @param to where the button is released.
/// @param escape true to press Escape just before the release.
pub(super) fn drag_rows(harness: &mut Harness<'_, SftpWindow>, from: Pos2, to: Pos2, escape: bool) {
    harness.drag_at(from);
    harness.run_steps(1);
    for step in 1..=10_u8 {
        let part = f32::from(step) / 10.0;
        harness.hover_at(Pos2::new(
            from.x + (to.x - from.x) * part,
            from.y + (to.y - from.y) * part,
        ));
        harness.run_steps(1);
    }
    if escape {
        harness.key_press(Key::Escape);
        harness.run_steps(1);
    }
    harness.drop_at(to);
    harness.run_steps(STEPS);
}

/// The screen position of the local row of a selected photo (screen 2.1).
pub(super) const LOCAL_SELECTED_ROW: Pos2 = Pos2::new(150.0, row_y(4));
/// The screen position of the remote row of composer.json (screen 2.1).
pub(super) const REMOTE_FILE_ROW: Pos2 = Pos2::new(700.0, row_y(5));

#[test]
fn upload_is_on_with_a_local_selection_and_download_waits_for_a_server_selection() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    assert!(!is_off(&harness, "Upload"));
    assert!(is_off(&harness, "Download"));
    harness.get_by_label("Download").hover();
    harness.run_steps(STEPS * 4);
    assert!(
        harness
            .query_by_label("Select files on the server first.")
            .is_some(),
        "the off Download shows why"
    );

    // Selecting a file on the server turns Download on.
    click_at(&mut harness, REMOTE_FILE_ROW, PointerButton::Primary);
    assert!(!is_off(&harness, "Download"));
}

#[test]
fn upload_sends_the_local_selection_and_shows_the_queue_tab() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    harness.state_mut().bottom_tab = BottomTab::Log;
    harness.get_by_label("Upload").click();
    harness.run_steps(STEPS);
    assert_eq!(
        queue_names(harness.state()),
        [
            "IMG_20261124_181530.jpg",
            "IMG_20261124_181611.jpg",
            "IMG_20261124_181744.jpg"
        ]
    );
    assert_eq!(harness.state().bottom_tab(), BottomTab::Queue);
    let last = harness
        .state()
        .snapshot()
        .log
        .last()
        .map(|line| line.text.clone());
    assert_eq!(last.as_deref(), Some("Upload 3 files to /var/www/shop"));
}

#[test]
fn download_sends_the_server_selection_to_the_local_folder() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    click_at(&mut harness, REMOTE_FILE_ROW, PointerButton::Primary);
    harness.state_mut().bottom_tab = BottomTab::Log;
    harness.get_by_label("Download").click();
    harness.run_steps(STEPS);
    assert_eq!(queue_names(harness.state()), ["composer.json"]);
    assert_eq!(harness.state().bottom_tab(), BottomTab::Queue);
    let last = harness
        .state()
        .snapshot()
        .log
        .last()
        .map(|line| line.text.clone());
    assert_eq!(
        last.as_deref(),
        Some("Download composer.json to D:\\Photos\\2026")
    );
}

#[test]
fn the_transfer_buttons_say_not_connected_while_disconnected() {
    let mut harness = sftp_screen("2.5");
    assert!(is_off(&harness, "Upload"));
    assert!(is_off(&harness, "Download"));
    harness.get_by_label("Upload").hover();
    harness.run_steps(STEPS * 4);
    assert!(harness.query_by_label("Not connected.").is_some());
    let before = queue_ids(harness.state());
    harness.get_by_label("Upload").click();
    harness.run_steps(STEPS);
    assert_eq!(queue_ids(harness.state()), before);
}

#[test]
fn the_local_row_menu_uploads_to_the_remote_folder() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    click_at(&mut harness, LOCAL_SELECTED_ROW, PointerButton::Secondary);
    assert!(!is_off(&harness, "Upload to /var/www/shop"));
    // Local rows have no "Download to…".
    assert!(harness.query_by_label("Download to…").is_none());
    harness.get_by_label("Upload to /var/www/shop").click();
    harness.run_steps(STEPS);
    assert_eq!(queue_names(harness.state()).len(), 3);
    assert_eq!(harness.state().bottom_tab(), BottomTab::Queue);
    assert!(!harness.state().menu_open());
}

#[test]
fn the_remote_row_menu_has_both_download_lines() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    click_at(&mut harness, REMOTE_FILE_ROW, PointerButton::Secondary);
    assert!(!is_off(&harness, "Download to D:\\Photos\\2026"));
    assert!(!is_off(&harness, "Download to…"));
    assert!(harness.query_by_label("Upload to /var/www/shop").is_none());
    harness.get_by_label("Download to D:\\Photos\\2026").click();
    harness.run_steps(STEPS);
    assert_eq!(queue_names(harness.state()), ["composer.json"]);
}

#[test]
fn dragging_local_rows_onto_the_remote_pane_starts_an_upload() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    harness.state_mut().bottom_tab = BottomTab::Log;
    drag_rows(
        &mut harness,
        LOCAL_SELECTED_ROW,
        Pos2::new(800.0, row_y(4)),
        false,
    );
    assert_eq!(queue_names(harness.state()).len(), 3);
    assert_eq!(harness.state().bottom_tab(), BottomTab::Queue);
}

#[test]
fn dragging_server_rows_onto_the_local_pane_starts_a_download() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    click_at(&mut harness, REMOTE_FILE_ROW, PointerButton::Primary);
    drag_rows(
        &mut harness,
        REMOTE_FILE_ROW,
        Pos2::new(200.0, row_y(5)),
        false,
    );
    assert_eq!(queue_names(harness.state()), ["composer.json"]);
}

#[test]
fn dropping_on_the_pane_the_rows_came_from_starts_nothing() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    drag_rows(
        &mut harness,
        LOCAL_SELECTED_ROW,
        Pos2::new(300.0, 420.0),
        false,
    );
    assert!(harness.state().snapshot().queue.is_empty());
}

#[test]
fn escape_cancels_a_drag_and_nothing_is_dropped() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    drag_rows(
        &mut harness,
        LOCAL_SELECTED_ROW,
        Pos2::new(800.0, row_y(4)),
        true,
    );
    assert!(harness.state().snapshot().queue.is_empty());
}

#[test]
fn a_drag_while_disconnected_starts_nothing() {
    let mut harness = sftp_screen("2.5");
    let before = queue_ids(harness.state());
    drag_rows(
        &mut harness,
        Pos2::new(150.0, 380.0),
        Pos2::new(800.0, 380.0),
        false,
    );
    assert_eq!(queue_ids(harness.state()), before);
}

#[test]
fn retry_after_a_failed_first_connection() {
    let mut harness = sftp_window();
    let ctx = harness.ctx.clone();
    harness.state_mut().show_screen(&ctx, "2.1d");
    harness.run_steps(STEPS);
    assert!(harness.query_by_label("Retry").is_some());
    harness.get_by_label("Retry").click();
    harness.run_steps(STEPS);
    assert!(harness.state().snapshot().connection.is_connected());
}

#[test]
fn remote_actions_are_off_while_disconnected() {
    let mut harness = sftp_window();
    let ctx = harness.ctx.clone();
    harness.state_mut().show_screen(&ctx, "2.5");
    // A remote entry, still listed (dimmed) on screen 2.5.
    click_at(
        &mut harness,
        Pos2::new(700.0, 304.0),
        PointerButton::Secondary,
    );
    assert!(harness.state().menu_open());
    let rename = harness.get_by_label("Rename");
    assert!(rename.accesskit_node().is_disabled());
    // The transfer lines are off while disconnected.
    assert!(is_off(&harness, "Download to D:\\Photos\\2026"));
    assert!(is_off(&harness, "Download to…"));
    let copy = harness.get_by_label("Copy path");
    assert!(!copy.accesskit_node().is_disabled());
}

#[test]
fn the_operation_error_banner_closes() {
    let mut harness = sftp_window();
    let ctx = harness.ctx.clone();
    harness.state_mut().show_screen(&ctx, "2.1e");
    harness.run_steps(STEPS);
    assert!(harness.state().snapshot().error.is_some());
    let logged = harness
        .state()
        .snapshot()
        .log
        .iter()
        .any(|line| line.text == "Could not delete logs. Permission denied.");
    assert!(logged, "the Log tab gets the same line");
    harness.get_by_label("Dismiss").click();
    harness.run_steps(STEPS);
    assert!(harness.state().snapshot().error.is_none());
}

#[test]
fn the_host_key_and_password_dialogs_answer_the_prompt() {
    let mut harness = sftp_window();
    let ctx = harness.ctx.clone();
    harness.state_mut().show_screen(&ctx, "2.3");
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), Some(SftpDialog::HostKeyNew));
    harness.get_by_label("Trust and connect").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    assert!(harness.state().snapshot().prompt.is_none());

    let mut harness = sftp_window();
    harness.state_mut().show_screen(&ctx, "2.4");
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), Some(SftpDialog::Password));
    harness.get_by_label("Connect").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    assert!(harness.state().password_is_empty());
}
