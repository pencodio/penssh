// Design screens: 2.11, 2.12, 2.12b, 2.12c (the Permissions and Owner columns and the dialog).

//! UI tests of the Permissions and Owner columns and the Permissions dialog.

use super::drag_out::last_log;
use super::main_window::sftp_screen;
use super::sftp_panes::{LOCAL_SELECTED_ROW, REMOTE_FILE_ROW, is_off};
use super::*;

// ---------------------------------------------------------------- permissions (2.11, 2.12, 2.12b, 2.12c)

/// The head of the Permissions column on screen 2.1 (remote pane).
pub(super) const PERMISSIONS_HEAD: Pos2 = Pos2::new(960.0, 105.0);
/// The head of the Owner column on screen 2.1 (remote pane).
pub(super) const OWNER_HEAD: Pos2 = Pos2::new(1030.0, 105.0);
/// The Octal field of screen 2.12.
pub(super) const OCTAL_FIELD: Pos2 = Pos2::new(410.0, 392.0);

/// The centre of a pane row on screen 2.1, in either pane; on the remote side row 0 is html
/// and row 6 is index.php. Rows are 22 points high with a 1-point line on top.
///
/// @param row the row index.
/// @return the y position.
pub(super) const fn row_y(row: u16) -> f32 {
    133.0 + 23.0 * row as f32
}

/// The names of the remote rows in the order shown.
///
/// @param window the SFTP window.
/// @return the names.
pub(super) fn remote_names(window: &SftpWindow) -> Vec<String> {
    window
        .pane_state(Side::Remote)
        .rows()
        .map(|row| row.name.clone())
        .collect()
}

/// The Permissions text of a remote row.
///
/// @param window the SFTP window.
/// @param name the row's name.
/// @return the text, or None when there is no such row.
pub(super) fn remote_mode(window: &SftpWindow, name: &str) -> Option<String> {
    window
        .pane_state(Side::Remote)
        .rows()
        .find(|row| row.name == name)
        .map(|row| row.permissions.clone())
}

/// Replaces the text of the Octal field of the open Permissions dialog.
///
/// @param harness the window.
/// @param field where the field is on screen.
/// @param text what to type.
pub(super) fn type_octal(harness: &mut Harness<'_, SftpWindow>, field: Pos2, text: &str) {
    click_at(harness, field, PointerButton::Primary);
    harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
    harness.run_steps(STEPS);
    harness.event(Event::Text(text.to_owned()));
    harness.run_steps(STEPS);
}

/// The tooltip of the index.php row's Permissions and Owner cells.
pub(super) const RIGHTS_TOOLTIP: &str = "Owner deploy (1000) · group www-data (33) · 0644";

/// Tells whether a tooltip with this text is showing (a tooltip is a node and its label).
///
/// @param harness the window.
/// @param text the tooltip text.
/// @return true when it is.
pub(super) fn has_tooltip(harness: &Harness<'_, SftpWindow>, text: &str) -> bool {
    harness.query_all_by_label(text).count() > 0
}

#[test]
fn only_the_remote_pane_has_permissions_and_owner_texts_and_both_columns_sort() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    let remote = harness.state().pane_state(Side::Remote);
    let index = remote.rows().find(|row| row.name == "index.php");
    assert_eq!(index.map(|row| row.permissions.as_str()), Some("rw-r--r--"));
    assert_eq!(index.map(|row| row.owner.as_str()), Some("deploy"));
    // Every local row has neither.
    assert!(
        harness
            .state()
            .pane_state(Side::Local)
            .rows()
            .all(|row| row.permissions.is_empty() && row.owner.is_empty())
    );

    // A click on the Permissions head sorts by the mode number: folders first, 750 before 755.
    click_at(&mut harness, PERMISSIONS_HEAD, PointerButton::Primary);
    assert_eq!(
        harness.state().pane_state(Side::Remote).sort,
        penssh_core::entry::SortColumn::Permissions
    );
    assert_eq!(
        remote_names(harness.state())[..4],
        ["logs", "html", "uploads", "current"]
    );
    // The same head again flips the direction; the Owner head sorts by owner.
    click_at(&mut harness, OWNER_HEAD, PointerButton::Primary);
    click_at(&mut harness, OWNER_HEAD, PointerButton::Primary);
    let pane = harness.state().pane_state(Side::Remote);
    assert_eq!(pane.sort, penssh_core::entry::SortColumn::Owner);
    assert!(pane.descending);
    // www-data is the greatest owner of the folders, root of the files.
    assert_eq!(pane.row(0).unwrap().name, "uploads");
    assert_eq!(pane.row(4).unwrap().name, "robots.txt");
}

#[test]
fn hovering_the_permissions_or_owner_cell_shows_owner_group_and_octal() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    // The Name cell has no such tooltip.
    harness.hover_at(Pos2::new(650.0, row_y(6)));
    harness.run_steps(STEPS * 4);
    assert!(!has_tooltip(&harness, RIGHTS_TOOLTIP));
    harness.hover_at(Pos2::new(1030.0, row_y(6)));
    harness.run_steps(STEPS * 4);
    assert!(has_tooltip(&harness, RIGHTS_TOOLTIP));
    // The Permissions cell shows the same text.
    harness.hover_at(Pos2::new(600.0, row_y(6)));
    harness.run_steps(STEPS);
    harness.hover_at(Pos2::new(950.0, row_y(6)));
    harness.run_steps(STEPS * 4);
    assert!(has_tooltip(&harness, RIGHTS_TOOLTIP));
}

#[test]
fn permissions_is_a_line_of_the_remote_row_menu_only() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    click_at(&mut harness, LOCAL_SELECTED_ROW, PointerButton::Secondary);
    assert!(harness.state().menu_open());
    assert!(harness.query_by_label("Permissions…").is_none());
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);

    click_at(&mut harness, REMOTE_FILE_ROW, PointerButton::Secondary);
    assert!(!is_off(&harness, "Permissions…"));
    harness.get_by_label("Permissions…").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), Some(SftpDialog::Permissions));
    let title = harness
        .state()
        .permissions_state()
        .map(|dialog| dialog.title().to_owned());
    assert_eq!(title.as_deref(), Some("Permissions of composer.json"));
    harness.get_by_label("Cancel").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
}

#[test]
fn permissions_is_off_while_disconnected_and_while_a_change_runs() {
    let mut harness = sftp_screen("2.5");
    click_at(&mut harness, REMOTE_FILE_ROW, PointerButton::Secondary);
    assert!(is_off(&harness, "Permissions…"));
    harness.get_by_label("Permissions…").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);

    let mut harness = sftp_screen("2.12c");
    click_at(&mut harness, REMOTE_FILE_ROW, PointerButton::Secondary);
    assert!(is_off(&harness, "Permissions…"));
    harness.get_by_label("Permissions…").hover();
    harness.run_steps(STEPS * 4);
    assert!(
        harness
            .query_by_label("A permissions change is running.")
            .is_some()
    );
    harness.get_by_label("Permissions…").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
}

#[test]
fn the_dialog_for_one_item_starts_on_its_bits_and_enter_with_nothing_to_change_sends_nothing() {
    let mut harness = sftp_screen("2.12");
    assert_eq!(harness.state().dialog(), Some(SftpDialog::Permissions));
    let Some(dialog) = harness.state().permissions_state() else {
        panic!("the dialog is open");
    };
    assert_eq!(dialog.title(), "Permissions of index.php");
    assert_eq!(dialog.octal(), "0644");
    assert_eq!(
        (dialog.owner(), dialog.group()),
        (Some("deploy"), Some("www-data"))
    );
    // No folder: no part below the line.
    assert!(harness.query_by_label_contains("Also change").is_none());
    assert!(!is_off(&harness, "Change"));

    let log_before = harness.state().snapshot().log.len();
    harness.key_press(Key::Enter);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    assert_eq!(harness.state().snapshot().log.len(), log_before);
    assert_eq!(
        remote_mode(harness.state(), "index.php").as_deref(),
        Some("rw-r--r--")
    );
}

#[test]
fn escape_and_cancel_close_the_permissions_dialog_without_changing_anything() {
    let mut harness = sftp_screen("2.12");
    harness.get_by_label("Owner Execute").click();
    harness.run_steps(STEPS);
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    assert_eq!(
        remote_mode(harness.state(), "index.php").as_deref(),
        Some("rw-r--r--")
    );

    let mut harness = sftp_screen("2.12");
    harness.get_by_label("Owner Execute").click();
    harness.run_steps(STEPS);
    harness.get_by_label("Cancel").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    assert_eq!(
        remote_mode(harness.state(), "index.php").as_deref(),
        Some("rw-r--r--")
    );
}

#[test]
fn the_boxes_and_the_octal_field_follow_each_other_and_change_sets_the_bits() {
    let mut harness = sftp_screen("2.12");
    harness.get_by_label("Owner Execute").click();
    harness.run_steps(STEPS);
    harness.get_by_label("Set user ID").click();
    harness.run_steps(STEPS);
    let octal = harness
        .state()
        .permissions_state()
        .map(|dialog| dialog.octal().to_owned());
    assert_eq!(octal.as_deref(), Some("4744"));

    // Text that is not 3 or 4 digits from 0 to 7 turns Change off, and Enter does nothing.
    type_octal(&mut harness, OCTAL_FIELD, "9");
    assert!(is_off(&harness, "Change"));
    harness.key_press(Key::Enter);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), Some(SftpDialog::Permissions));
    harness.get_by_label("Change").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), Some(SftpDialog::Permissions));
    assert_eq!(
        remote_mode(harness.state(), "index.php").as_deref(),
        Some("rw-r--r--")
    );

    // 3 digits set every box.
    type_octal(&mut harness, OCTAL_FIELD, "640");
    assert!(!is_off(&harness, "Change"));
    let boxes = harness
        .state()
        .permissions_state()
        .map(PermissionsDialog::boxes);
    assert_eq!(
        boxes,
        Some(penssh_core::sftp::permissions::boxes_of_mode(0o640))
    );
    harness.get_by_label("Change").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    assert_eq!(
        remote_mode(harness.state(), "index.php").as_deref(),
        Some("rw-r-----")
    );
    assert_eq!(
        last_log(harness.state()).as_deref(),
        Some("Changed the permissions of index.php to rw-r-----.")
    );
}

#[test]
fn the_dialog_for_several_items_shows_dashes_and_the_folder_part() {
    let mut harness = sftp_screen("2.12b");
    let Some(dialog) = harness.state().permissions_state() else {
        panic!("the dialog is open");
    };
    assert_eq!(dialog.title(), "Permissions of 3 items");
    assert_eq!(dialog.octal(), "");
    assert_eq!((dialog.owner(), dialog.group()), (None, None));
    // Group Write (the fifth box) differs between the items.
    assert_eq!(dialog.boxes()[4], BitBox::Dash);
    assert!(dialog.has_folders());
    assert!(
        harness
            .query_by_label("Also change everything inside the 2 folders")
            .is_some()
    );
    assert!(harness.query_by_label("Only files").is_some());

    // The dash goes ticked, empty, dash again.
    for expected in [BitBox::Ticked, BitBox::Empty, BitBox::Dash] {
        harness.get_by_label("Group Write").click();
        harness.run_steps(STEPS);
        let state = harness
            .state()
            .permissions_state()
            .map(|dialog| dialog.boxes()[4]);
        assert_eq!(state, Some(expected));
    }
    // A full octal removes every dash for good.
    type_octal(&mut harness, Pos2::new(400.0, 342.0), "600");
    let state = harness.state().permissions_state();
    assert!(state.is_some_and(|dialog| !dialog.boxes().contains(&BitBox::Dash)));
}

#[test]
fn only_files_changes_the_selected_files_and_leaves_the_selected_folders() {
    let mut harness = sftp_screen("2.12b");
    // Owner Execute is a dash (the folders have it, index.php has not): tick it.
    harness.get_by_label("Owner Execute").click();
    harness.run_steps(STEPS);
    harness.get_by_label("Only files").click();
    harness.run_steps(STEPS);
    let scope = harness
        .state()
        .permissions_state()
        .map(PermissionsDialog::scope);
    assert_eq!(scope, Some(penssh_core::sftp::Scope::OnlyFiles));
    harness.get_by_label("Change").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    assert_eq!(
        remote_mode(harness.state(), "index.php").as_deref(),
        Some("rwxr--r--")
    );
    assert_eq!(
        remote_mode(harness.state(), "html").as_deref(),
        Some("rwxr-xr-x")
    );
    assert_eq!(
        remote_mode(harness.state(), "uploads").as_deref(),
        Some("rwxrwxr-x")
    );
}

#[test]
fn files_and_folders_changes_the_selected_folders_too() {
    let mut harness = sftp_screen("2.12b");
    // Others Write is empty on all three items; tick it, with the default scope.
    harness.get_by_label("Others Write").click();
    harness.run_steps(STEPS);
    harness.get_by_label("Change").click();
    harness.run_steps(STEPS);
    assert_eq!(
        remote_mode(harness.state(), "html").as_deref(),
        Some("rwxr-xrwx")
    );
    assert_eq!(
        remote_mode(harness.state(), "index.php").as_deref(),
        Some("rw-r--rw-")
    );
}

#[test]
fn enter_on_a_focused_box_toggles_that_box_and_does_not_send_a_change() {
    let mut harness = sftp_screen("2.12b");
    let log_before = harness.state().snapshot().log.len();
    // A box of the grid.
    harness.get_by_label("Owner Execute").focus();
    harness.run_steps(STEPS);
    harness.key_press(Key::Enter);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), Some(SftpDialog::Permissions));
    let state = harness
        .state()
        .permissions_state()
        .map(|dialog| dialog.boxes()[2]);
    assert_eq!(state, Some(BitBox::Ticked));
    assert_eq!(harness.state().snapshot().log.len(), log_before);
    assert_eq!(
        remote_mode(harness.state(), "index.php").as_deref(),
        Some("rw-r--r--")
    );

    // A box under the grid, reached by Tab like the others: Enter toggles it only.
    harness.get_by_label("Sticky").focus();
    harness.run_steps(STEPS);
    harness.key_press(Key::Enter);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), Some(SftpDialog::Permissions));
    let state = harness
        .state()
        .permissions_state()
        .map(|dialog| dialog.boxes()[11]);
    assert_eq!(state, Some(BitBox::Ticked));
    assert_eq!(harness.state().snapshot().log.len(), log_before);
    assert_eq!(
        remote_mode(harness.state(), "html").as_deref(),
        Some("rwxr-xr-x")
    );
}

#[test]
fn enter_in_the_octal_field_is_change() {
    let mut harness = sftp_screen("2.12");
    type_octal(&mut harness, OCTAL_FIELD, "640");
    harness.key_press(Key::Enter);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    assert_eq!(
        remote_mode(harness.state(), "index.php").as_deref(),
        Some("rw-r-----")
    );
}

#[test]
fn a_dash_box_is_announced_as_mixed() {
    use eframe::egui::accesskit::Toggled;
    let harness = sftp_screen("2.12b");
    let dash = harness
        .get_by_label("Owner Execute")
        .accesskit_node()
        .toggled();
    assert_eq!(dash, Some(Toggled::Mixed));
    let ticked = harness
        .get_by_label("Owner Read")
        .accesskit_node()
        .toggled();
    assert_eq!(ticked, Some(Toggled::True));
    let empty = harness
        .get_by_label("Others Write")
        .accesskit_node()
        .toggled();
    assert_eq!(empty, Some(Toggled::False));
}
