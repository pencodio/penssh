// Design screens: 2.1, 2.1c (quiet listings change rows in place; no screen of their own).

//! UI tests of quiet (`Changed`) listings: they keep the selection and the cursor on their names,
//! do not scroll, and wait while the user presses on the pane or has a row menu open.

use super::permissions::row_y;
use super::*;

/// A listing of the local pane: the folder as shown, with one more entry.
///
/// @param window the SFTP window.
/// @param serial the listing's number.
/// @param kind the listing's kind.
/// @param added the name of the extra entry.
/// @return the listing.
fn listing_with(window: &SftpWindow, serial: u64, kind: ListKind, added: &str) -> Listing {
    let shown = window
        .snapshot()
        .local
        .listing
        .clone()
        .expect("the fixture lists the local folder");
    let mut entries = (*shown.entries).clone();
    let mut extra = entries[0].clone();
    extra.name = added.to_owned();
    entries.push(extra);
    Listing {
        serial,
        folder: shown.folder,
        entries: Arc::new(entries),
        kind,
        select: None,
    }
}

/// Hands core's listing to the window, as the task does, without drawing a frame.
fn take(harness: &mut Harness<'_, SftpWindow>, listing: Listing) {
    harness
        .state_mut()
        .change_snapshot(|snapshot| snapshot.local.listing = Some(listing));
}

/// Hands core's listing to the window and draws some frames.
fn deliver(harness: &mut Harness<'_, SftpWindow>, listing: Listing) {
    take(harness, listing);
    harness.run_steps(STEPS);
}

/// The number of the local pane's newest listing.
fn local_serial(harness: &Harness<'_, SftpWindow>) -> u64 {
    harness
        .state()
        .snapshot()
        .local
        .listing
        .as_ref()
        .map_or(0, |listing| listing.serial)
}

/// How many rows the local pane shows.
fn local_rows(harness: &Harness<'_, SftpWindow>) -> usize {
    harness.state().pane_state(Side::Local).row_count()
}

/// Presses the left button at a point and keeps it down.
fn press(harness: &mut Harness<'_, SftpWindow>, pos: Pos2) {
    harness.event(Event::PointerMoved(pos));
    harness.run_steps(1);
    harness.event(Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed: true,
        modifiers: Modifiers::NONE,
    });
    harness.run_steps(STEPS);
}

/// Lets the left button go.
fn release(harness: &mut Harness<'_, SftpWindow>, pos: Pos2) {
    harness.event(Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::NONE,
    });
    harness.run_steps(STEPS);
}

#[test]
fn a_changed_listing_keeps_the_selection_and_does_not_scroll() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    let before = local_rows(&harness);
    let names = selected(harness.state(), Side::Local);
    assert!(!names.is_empty());
    let cursor = harness
        .state()
        .pane_state(Side::Local)
        .cursor_name_for_test();
    let serial = local_serial(&harness) + 1;
    let listing = listing_with(harness.state(), serial, ListKind::Changed, "zz-new.txt");
    take(&mut harness, listing);
    assert!(!harness.state().scroll_pending(Side::Local));
    harness.run_steps(STEPS);
    assert_eq!(local_rows(&harness), before + 1);
    assert_eq!(selected(harness.state(), Side::Local), names);
    assert_eq!(
        harness
            .state()
            .pane_state(Side::Local)
            .cursor_name_for_test(),
        cursor
    );
    // A refresh of the same folder scrolls to the cursor, as before.
    let refresh = listing_with(
        harness.state(),
        serial + 1,
        ListKind::Refresh,
        "zz-newer.txt",
    );
    take(&mut harness, refresh);
    assert!(harness.state().scroll_pending(Side::Local));
}

#[test]
fn a_changed_listing_waits_while_a_button_is_down_over_the_pane() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    let before = local_rows(&harness);
    let pos = Pos2::new(150.0, row_y(0));
    press(&mut harness, pos);
    let serial = local_serial(&harness) + 1;
    let listing = listing_with(harness.state(), serial, ListKind::Changed, "zz-new.txt");
    deliver(&mut harness, listing);
    assert_eq!(
        local_rows(&harness),
        before,
        "held while the button is down"
    );
    release(&mut harness, pos);
    assert_eq!(local_rows(&harness), before + 1);
}

#[test]
fn a_button_down_over_the_other_pane_does_not_hold_it() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    let before = local_rows(&harness);
    let remote = harness.state().pane_rect(Side::Remote);
    press(&mut harness, remote.center());
    let serial = local_serial(&harness) + 1;
    let listing = listing_with(harness.state(), serial, ListKind::Changed, "zz-new.txt");
    deliver(&mut harness, listing);
    assert_eq!(local_rows(&harness), before + 1);
}

#[test]
fn a_newer_changed_listing_replaces_a_waiting_one() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    let before = local_rows(&harness);
    let pos = Pos2::new(150.0, row_y(0));
    press(&mut harness, pos);
    let serial = local_serial(&harness) + 1;
    let first = listing_with(harness.state(), serial, ListKind::Changed, "first.txt");
    let second = listing_with(harness.state(), serial + 1, ListKind::Changed, "second.txt");
    deliver(&mut harness, first);
    deliver(&mut harness, second);
    release(&mut harness, pos);
    let names: Vec<&str> = harness
        .state()
        .pane_state(Side::Local)
        .rows()
        .map(|row| row.name.as_str())
        .collect();
    assert_eq!(names.len(), before + 1);
    assert!(names.contains(&"second.txt"));
}

#[test]
fn a_changed_listing_waits_while_the_row_menu_is_open() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    let before = local_rows(&harness);
    click_at(
        &mut harness,
        Pos2::new(150.0, row_y(4)),
        PointerButton::Secondary,
    );
    assert!(harness.state().menu_open());
    let serial = local_serial(&harness) + 1;
    let listing = listing_with(harness.state(), serial, ListKind::Changed, "zz-new.txt");
    deliver(&mut harness, listing);
    assert_eq!(local_rows(&harness), before);
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
    assert!(!harness.state().menu_open());
    assert_eq!(local_rows(&harness), before + 1);
}

#[test]
fn a_listing_of_another_kind_is_not_held_and_drops_a_waiting_one() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    let before = local_rows(&harness);
    let pos = Pos2::new(150.0, row_y(0));
    press(&mut harness, pos);
    let serial = local_serial(&harness) + 1;
    let waiting = listing_with(harness.state(), serial, ListKind::Changed, "waiting.txt");
    let refresh = listing_with(
        harness.state(),
        serial + 1,
        ListKind::Refresh,
        "refreshed.txt",
    );
    deliver(&mut harness, waiting);
    deliver(&mut harness, refresh);
    assert_eq!(local_rows(&harness), before + 1);
    assert!(
        !harness.state().has_held_listing(Side::Local),
        "the newer listing drops the waiting one"
    );
    release(&mut harness, pos);
    let has_waiting = harness
        .state()
        .pane_state(Side::Local)
        .rows()
        .any(|row| row.name == "waiting.txt");
    assert!(!has_waiting);
}

#[test]
fn a_press_ended_by_a_drag_out_to_explorer_does_not_hold_listings() {
    use super::drag_out::{
        EmptyFolder, OUTSIDE_WINDOW, drag_out_window, drag_rows_held, explorer_that,
    };
    use super::sftp_panes::REMOTE_FILE_ROW;
    let temp = EmptyFolder::new();
    let explorer = explorer_that(DragOutcome::Nothing);
    let mut harness = drag_out_window(&explorer, &temp.0);
    // Windows takes the button-up of the drag out; egui never sees it.
    drag_rows_held(&mut harness, REMOTE_FILE_ROW, OUTSIDE_WINDOW);
    assert_eq!(explorer.lock().unwrap().drags, 1);
    // The press was on the remote pane, so that pane's listing must not wait.
    let before = harness.state().pane_state(Side::Remote).row_count();
    let mut listing = harness
        .state()
        .snapshot()
        .remote
        .listing
        .clone()
        .expect("the fixture lists the remote folder");
    let mut entries = (*listing.entries).clone();
    let mut extra = entries[0].clone();
    extra.name = "zz-new.txt".to_owned();
    entries.push(extra);
    listing.serial += 1;
    listing.kind = ListKind::Changed;
    listing.entries = Arc::new(entries);
    harness
        .state_mut()
        .change_snapshot(|snapshot| snapshot.remote.listing = Some(listing));
    harness.run_steps(STEPS);
    assert_eq!(
        harness.state().pane_state(Side::Remote).row_count(),
        before + 1
    );
}

#[test]
fn a_press_ended_by_a_drag_out_does_not_turn_the_next_ctrl_click_into_a_plain_click() {
    use super::drag_out::{
        EmptyFolder, OUTSIDE_WINDOW, drag_out_window, drag_rows_held, explorer_that,
    };
    use super::sftp_panes::REMOTE_FILE_ROW;
    let temp = EmptyFolder::new();
    let explorer = explorer_that(DragOutcome::Nothing);
    let mut harness = drag_out_window(&explorer, &temp.0);
    drag_rows_held(&mut harness, REMOTE_FILE_ROW, OUTSIDE_WINDOW);
    assert_eq!(selected(harness.state(), Side::Remote).len(), 1);
    // Ctrl+click on the selected row takes it out of the selection.
    harness.event(Event::ModifiersChanged(Modifiers::COMMAND));
    click_at(&mut harness, REMOTE_FILE_ROW, PointerButton::Primary);
    assert!(selected(harness.state(), Side::Remote).is_empty());
}

#[test]
fn losing_the_focus_during_a_press_lets_a_waiting_listing_in() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    let before = local_rows(&harness);
    press(&mut harness, Pos2::new(150.0, row_y(0)));
    let serial = local_serial(&harness) + 1;
    let listing = listing_with(harness.state(), serial, ListKind::Changed, "zz-new.txt");
    deliver(&mut harness, listing);
    assert_eq!(local_rows(&harness), before);
    // Alt+Tab: no button-up comes.
    harness.event(Event::WindowFocused(false));
    harness.run_steps(STEPS);
    assert_eq!(local_rows(&harness), before + 1);
}
