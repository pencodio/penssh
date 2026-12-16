// Design screens: 2.13, 2.14, 2.15 (bookmarks, the address bars and the pane keyboard).

//! UI tests of bookmarks, the address bars with their suggestions, and the keys of the panes.

use super::drag_out::last_log;
use super::main_window::sftp_screen;
use super::permissions::row_y;
use super::sftp_panes::{REMOTE_FILE_ROW, is_off};
use super::*;

// ---------------------------------------------------------------- bookmarks (screen 2.13)

/// Opens the Bookmarks list of a pane with its button.
///
/// @param harness the SFTP window.
/// @param side the pane: Local for the local pane's button.
pub(super) fn open_bookmarks(harness: &mut Harness<'_, SftpWindow>, side: Side) {
    let index = if side.is_local() { 0 } else { 1 };
    harness
        .get_all_by_label("Bookmarks")
        .nth(index)
        .expect("both panes have the button")
        .click();
    harness.run_steps(STEPS);
}

/// The bookmarks of a pane in the window's store.
///
/// @param window the SFTP window.
/// @param side the pane: Local for the local list.
/// @return the bookmarks in order.
pub(super) fn stored_bookmarks(window: &SftpWindow, side: Side) -> Vec<String> {
    let list = if side.is_local() {
        BookmarkList::Local
    } else {
        BookmarkList::Host("profile/web-01".to_owned())
    };
    window
        .places_store()
        .expect("the fixture window keeps bookmarks")
        .bookmarks(&list)
}

/// The remote folder the pane shows.
///
/// @param window the SFTP window.
/// @return the path text.
pub(super) fn remote_folder(window: &SftpWindow) -> String {
    window.pane_state(Side::Remote).path_text()
}

/// An SFTP window whose panes have not listed yet: core tries `/srv/missing` on the server and
/// `D:\Photos` on this PC.
///
/// @return the harness, after a few frames.
pub(super) fn window_trying_start_folders() -> Harness<'static, SftpWindow> {
    let window = SftpWindow::with_fixtures_changed("web-01", |snapshot| {
        for side in [Side::Local, Side::Remote] {
            let pane = snapshot.pane_mut(side);
            pane.listing = None;
            pane.loading = true;
        }
        snapshot.remote.opening = Some(Folder::from_remote_path("/srv/missing"));
        snapshot.local.opening = Some(Folder::local("D:", vec!["Photos".to_owned()]));
    });
    let mut harness = Harness::builder()
        .with_size([1100.0, 640.0])
        .with_accessibility_check(false)
        .with_context_setup(crate::ui::fonts::install)
        .build_ui_state(
            |ui, window: &mut SftpWindow| {
                window.show(ui);
            },
            window,
        );
    harness.run_steps(STEPS);
    harness
}

/// The middle of a part of the remote address bar, measured as the bar lays it out.
///
/// @param harness the window.
/// @param index the part after the root "/": 0 for the first folder.
/// @return the point.
pub(super) fn remote_path_part(harness: &Harness<'static, SftpWindow>, index: usize) -> Pos2 {
    let pane = harness.state().pane_rect(Side::Remote);
    // The bar: under the 8 px padding and the 28 px tools row, 6 px gap, 28 px high.
    let bar_left = pane.left() + 1.0 + 8.0;
    let bar_middle = pane.top() + 1.0 + 8.0 + 28.0 + 6.0 + 14.0;
    let font = crate::ui::theme::theme().mono(12.0);
    let width = |text: &str| {
        harness.ctx.fonts_mut(|fonts| {
            fonts
                .layout_no_wrap(text.to_owned(), font.clone(), eframe::egui::Color32::BLACK)
                .size()
                .x
        })
    };
    let parts = &harness.state().pane_state(Side::Remote).path;
    // The root "/" part, then each folder: a gap or a separator, and the part with 3 px sides.
    let mut x = bar_left + 8.0 + width("/") + 6.0;
    for (position, part) in parts.iter().enumerate() {
        if position == 0 {
            x += 2.0;
        } else {
            x += width("/") + 4.0;
        }
        let part_width = width(part) + 6.0;
        if position == index {
            return Pos2::new(x + part_width / 2.0, bar_middle);
        }
        x += part_width;
    }
    panic!("the bar has no part {index}");
}

#[test]
fn the_address_bars_show_the_start_folder_being_tried_not_the_root() {
    let mut harness = window_trying_start_folders();
    assert!(!harness.state().pane_state(Side::Remote).loaded);
    assert_eq!(remote_folder(harness.state()), "/srv/missing");
    assert_eq!(
        harness.state().pane_state(Side::Local).path_text(),
        r"D:\Photos"
    );
    // That folder failed: the bar moves on to the next try.
    harness.state_mut().change_snapshot(|snapshot| {
        snapshot.remote.opening = Some(Folder::from_remote_path("/var/www/shop"));
    });
    harness.run_steps(STEPS);
    assert_eq!(remote_folder(harness.state()), "/var/www/shop");
    // The listing arrives: the pane shows it, and later tries no longer move the bar.
    harness.state_mut().change_snapshot(|snapshot| {
        snapshot.remote.opening = None;
        snapshot.remote.loading = false;
        snapshot.remote.listing = Some(Listing {
            serial: 100,
            folder: Folder::from_remote_path("/var/www/shop"),
            entries: Arc::new(Vec::new()),
            kind: ListKind::Open,
            select: None,
        });
    });
    harness.run_steps(STEPS);
    assert!(harness.state().pane_state(Side::Remote).loaded);
    harness.state_mut().change_snapshot(|snapshot| {
        snapshot.remote.opening = Some(Folder::from_remote_path("/home/deploy"));
    });
    harness.run_steps(STEPS);
    assert_eq!(remote_folder(harness.state()), "/var/www/shop");
}

#[test]
fn a_part_of_the_folder_being_tried_can_be_clicked_while_it_loads() {
    let mut harness = window_trying_start_folders();
    harness.state_mut().change_snapshot(|snapshot| {
        snapshot.remote.opening = Some(Folder::from_remote_path("/var/www/shop"));
    });
    harness.run_steps(STEPS);
    // "www" of /var/www/shop: the user's folder wins over the start folder.
    let www = remote_path_part(&harness, 1);
    click_at(&mut harness, www, PointerButton::Primary);
    assert!(harness.state().pane_state(Side::Remote).loaded);
    assert_eq!(remote_folder(harness.state()), "/var/www");
    assert_eq!(harness.state().snapshot().remote.opening, None);
}

#[test]
fn a_part_clicked_while_connecting_is_opened_once_connected() {
    let mut harness = window_trying_start_folders();
    harness.state_mut().change_snapshot(|snapshot| {
        snapshot.connection = ConnectionState::Connecting;
        snapshot.remote.opening = Some(Folder::from_remote_path("/var/www/shop"));
    });
    harness.run_steps(STEPS);
    // "www" of /var/www/shop: the bar shows it at once, the pane waits for the connection.
    let www = remote_path_part(&harness, 1);
    click_at(&mut harness, www, PointerButton::Primary);
    let remote = harness.state().pane_state(Side::Remote);
    assert!(!remote.loaded);
    assert_eq!(remote.bar_folder().text(), "/var/www");
    // Connected: the clicked folder is listed instead of the start folder.
    harness.state_mut().change_snapshot(|snapshot| {
        snapshot.connection = ConnectionState::Connected;
    });
    harness.run_steps(STEPS);
    assert!(harness.state().pane_state(Side::Remote).loaded);
    assert_eq!(remote_folder(harness.state()), "/var/www");
}

#[test]
fn a_path_typed_while_the_start_folder_loads_is_opened() {
    let mut harness = window_trying_start_folders();
    // A click on the bar past its parts edits the folder being tried.
    let pane = harness.state().pane_rect(Side::Remote);
    let bar_end = Pos2::new(
        pane.right() - 30.0,
        pane.top() + 1.0 + 8.0 + 28.0 + 6.0 + 14.0,
    );
    click_at(&mut harness, bar_end, PointerButton::Primary);
    harness.event(Event::Text("/var/log".to_owned()));
    harness.run_steps(1);
    harness.key_press(Key::Enter);
    harness.run_steps(STEPS);
    assert!(harness.state().pane_state(Side::Remote).loaded);
    assert_eq!(remote_folder(harness.state()), "/var/log");
    assert_eq!(harness.state().snapshot().remote.opening, None);
}

/// Clicks a pane's address bar past its parts, so it is edited with its folder selected, and
/// types a text over it; the suggestions of the text have time to arrive.
///
/// @param harness the SFTP window.
/// @param side the pane.
/// @param text the text to type.
pub(super) fn type_in_bar(harness: &mut Harness<'_, SftpWindow>, side: Side, text: &str) {
    let pane = harness.state().pane_rect(side);
    let bar_end = Pos2::new(
        pane.right() - 30.0,
        pane.top() + 1.0 + 8.0 + 28.0 + 6.0 + 14.0,
    );
    click_at(harness, bar_end, PointerButton::Primary);
    harness.event(Event::Text(text.to_owned()));
    harness.run_steps(STEPS);
}

/// Presses a key with modifiers and lets the window draw.
///
/// @param harness the SFTP window.
/// @param modifiers the modifiers.
/// @param key the key.
pub(super) fn press(harness: &mut Harness<'_, SftpWindow>, modifiers: Modifiers, key: Key) {
    harness.key_press_modifiers(modifiers, key);
    harness.run_steps(STEPS);
}

#[test]
fn tab_completes_the_only_folder_and_keeps_the_keyboard_in_the_bar() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    type_in_bar(&mut harness, Side::Remote, "/var/www/sh");
    assert_eq!(harness.state().suggestion_lines(Side::Remote).0, ["shop"]);
    press(&mut harness, Modifiers::NONE, Key::Tab);
    assert_eq!(
        harness.state().path_edit(Side::Remote).as_deref(),
        Some("/var/www/shop/")
    );
    // The list now offers the folders of /var/www/shop: a link to a folder counts, files do not.
    assert_eq!(
        harness.state().suggestion_lines(Side::Remote).0,
        ["current", "html", "logs", "uploads"]
    );
    // Tab did not move the keyboard: typing goes on at the end of the bar.
    harness.event(Event::Text("u".to_owned()));
    harness.run_steps(STEPS);
    assert_eq!(
        harness.state().path_edit(Side::Remote).as_deref(),
        Some("/var/www/shop/u")
    );
    press(&mut harness, Modifiers::NONE, Key::Tab);
    assert_eq!(
        harness.state().path_edit(Side::Remote).as_deref(),
        Some("/var/www/shop/uploads/")
    );
    press(&mut harness, Modifiers::NONE, Key::Enter);
    assert_eq!(harness.state().path_edit(Side::Remote), None);
    assert_eq!(remote_folder(harness.state()), "/var/www/shop/uploads");
}

#[test]
fn tab_walks_several_local_matches_ignoring_case() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    type_in_bar(&mut harness, Side::Local, r"d:\photos\2");
    assert_eq!(
        harness.state().suggestion_lines(Side::Local).0,
        ["2025", "2026"]
    );
    // The common start first, then each match in turn; Shift+Tab goes back.
    press(&mut harness, Modifiers::NONE, Key::Tab);
    assert_eq!(
        harness.state().path_edit(Side::Local).as_deref(),
        Some(r"d:\photos\202")
    );
    assert_eq!(
        harness.state().suggestion_lines(Side::Local),
        (vec!["2025".to_owned(), "2026".to_owned()], None)
    );
    press(&mut harness, Modifiers::NONE, Key::Tab);
    assert_eq!(
        harness.state().path_edit(Side::Local).as_deref(),
        Some(r"d:\photos\2025")
    );
    assert_eq!(harness.state().suggestion_lines(Side::Local).1, Some(0));
    press(&mut harness, Modifiers::NONE, Key::Tab);
    assert_eq!(
        harness.state().path_edit(Side::Local).as_deref(),
        Some(r"d:\photos\2026")
    );
    press(&mut harness, Modifiers::SHIFT, Key::Tab);
    assert_eq!(
        harness.state().path_edit(Side::Local).as_deref(),
        Some(r"d:\photos\2025")
    );
    press(&mut harness, Modifiers::NONE, Key::Enter);
    assert_eq!(
        harness.state().pane_state(Side::Local).path_text(),
        r"D:\Photos\2025"
    );
}

#[test]
fn arrows_choose_a_suggestion_and_enter_opens_it() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    type_in_bar(&mut harness, Side::Remote, "/");
    assert_eq!(
        harness.state().suggestion_lines(Side::Remote),
        (
            vec![
                "etc".to_owned(),
                "home".to_owned(),
                "srv".to_owned(),
                "var".to_owned()
            ],
            None
        )
    );
    press(&mut harness, Modifiers::NONE, Key::ArrowDown);
    press(&mut harness, Modifiers::NONE, Key::ArrowDown);
    assert_eq!(harness.state().suggestion_lines(Side::Remote).1, Some(1));
    press(&mut harness, Modifiers::NONE, Key::ArrowUp);
    assert_eq!(harness.state().suggestion_lines(Side::Remote).1, Some(0));
    press(&mut harness, Modifiers::NONE, Key::ArrowDown);
    // The chosen folder fills the bar; the list keeps its four lines.
    assert_eq!(
        harness.state().path_edit(Side::Remote).as_deref(),
        Some("/home")
    );
    assert_eq!(harness.state().suggestion_lines(Side::Remote).0.len(), 4);
    press(&mut harness, Modifiers::NONE, Key::Enter);
    assert_eq!(remote_folder(harness.state()), "/home");
}

#[test]
fn a_separator_after_an_arrow_lists_the_folders_of_the_chosen_folder() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    type_in_bar(&mut harness, Side::Remote, "/v");
    press(&mut harness, Modifiers::NONE, Key::ArrowDown);
    assert_eq!(
        harness.state().path_edit(Side::Remote).as_deref(),
        Some("/var")
    );
    harness.event(Event::Text("/".to_owned()));
    harness.run_steps(STEPS);
    assert_eq!(
        harness.state().path_edit(Side::Remote).as_deref(),
        Some("/var/")
    );
    assert_eq!(
        harness.state().suggestion_lines(Side::Remote),
        (vec!["log".to_owned(), "www".to_owned()], None)
    );
    // Escape closes the list and keeps the text; the second one ends editing.
    press(&mut harness, Modifiers::NONE, Key::ArrowDown);
    assert_eq!(
        harness.state().path_edit(Side::Remote).as_deref(),
        Some("/var/log")
    );
    press(&mut harness, Modifiers::NONE, Key::Escape);
    assert!(harness.state().suggestion_lines(Side::Remote).0.is_empty());
    assert_eq!(
        harness.state().path_edit(Side::Remote).as_deref(),
        Some("/var/log")
    );
    press(&mut harness, Modifiers::NONE, Key::Escape);
    assert_eq!(harness.state().path_edit(Side::Remote), None);
    assert_eq!(remote_folder(harness.state()), "/var/www/shop");
}

#[test]
fn escape_closes_the_suggestions_then_ends_editing() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    type_in_bar(&mut harness, Side::Remote, "/v");
    assert_eq!(harness.state().suggestion_lines(Side::Remote).0, ["var"]);
    press(&mut harness, Modifiers::NONE, Key::Escape);
    assert!(harness.state().suggestion_lines(Side::Remote).0.is_empty());
    assert_eq!(
        harness.state().path_edit(Side::Remote).as_deref(),
        Some("/v")
    );
    press(&mut harness, Modifiers::NONE, Key::Escape);
    assert_eq!(harness.state().path_edit(Side::Remote), None);
    assert_eq!(remote_folder(harness.state()), "/var/www/shop");
}

#[test]
fn a_click_on_a_suggestion_opens_its_folder() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    type_in_bar(&mut harness, Side::Remote, "/var/");
    assert_eq!(
        harness.state().suggestion_lines(Side::Remote).0,
        ["log", "www"]
    );
    harness.get_by_label("www").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().path_edit(Side::Remote), None);
    assert_eq!(remote_folder(harness.state()), "/var/www");
}

#[test]
fn a_click_on_the_suggestion_list_outside_its_lines_keeps_editing() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    type_in_bar(&mut harness, Side::Remote, "/var/");
    assert_eq!(
        harness.state().suggestion_lines(Side::Remote).0,
        ["log", "www"]
    );
    // The list's 6 px margin, under the bar's left end (the scroll track behaves the same).
    let pane = harness.state().pane_rect(Side::Remote);
    let bar_bottom = pane.top() + 1.0 + 8.0 + 28.0 + 6.0 + 28.0;
    let margin = Pos2::new(pane.left() + 1.0 + 8.0 + 3.0, bar_bottom + 4.0 + 3.0);
    click_at(&mut harness, margin, PointerButton::Primary);
    assert_eq!(
        harness.state().path_edit(Side::Remote).as_deref(),
        Some("/var/")
    );
    assert_eq!(
        harness.state().suggestion_lines(Side::Remote).0,
        ["log", "www"]
    );
    // The keyboard is still in the bar.
    harness.event(Event::Text("w".to_owned()));
    harness.run_steps(STEPS);
    assert_eq!(
        harness.state().path_edit(Side::Remote).as_deref(),
        Some("/var/w")
    );
}

#[test]
fn a_folder_that_does_not_open_puts_the_old_folder_back_in_the_bar() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    type_in_bar(&mut harness, Side::Remote, "/nowhere");
    press(&mut harness, Modifiers::NONE, Key::Enter);
    assert_eq!(remote_folder(harness.state()), "/var/www/shop");
    assert_eq!(
        harness.state().pane_state(Side::Remote).bar_folder().text(),
        "/var/www/shop"
    );
    assert!(harness.state().snapshot().error.is_some());
    // A folder that opens is in the bar at once.
    type_in_bar(&mut harness, Side::Remote, "/var/log");
    press(&mut harness, Modifiers::NONE, Key::Enter);
    assert_eq!(
        harness.state().pane_state(Side::Remote).bar_folder().text(),
        "/var/log"
    );
}

#[test]
fn ctrl_l_edits_the_active_bar_and_tab_gives_the_keyboard_back_to_the_list() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    // The local pane is active at first.
    press(&mut harness, Modifiers::COMMAND, Key::L);
    assert_eq!(
        harness.state().path_edit(Side::Local).as_deref(),
        Some(r"D:\Photos\2026")
    );
    // Nothing typed: Tab leaves the bar, and the arrows move in the local list.
    press(&mut harness, Modifiers::NONE, Key::Tab);
    assert_eq!(harness.state().path_edit(Side::Local), None);
    assert!(harness.ctx.memory(|memory| memory.focused().is_none()));
    let before = harness.state().pane_state(Side::Local).cursor;
    press(&mut harness, Modifiers::NONE, Key::ArrowDown);
    assert_ne!(harness.state().pane_state(Side::Local).cursor, before);
    assert!(harness.state().pane_state(Side::Local).cursor.is_some());
    // Escape that ends editing gives the list the keyboard too.
    press(&mut harness, Modifiers::COMMAND, Key::L);
    assert!(harness.state().path_edit(Side::Local).is_some());
    press(&mut harness, Modifiers::NONE, Key::Escape);
    assert_eq!(harness.state().path_edit(Side::Local), None);
    let before = harness.state().pane_state(Side::Local).cursor;
    press(&mut harness, Modifiers::NONE, Key::ArrowDown);
    assert_ne!(harness.state().pane_state(Side::Local).cursor, before);
    // Once something is typed, Tab completes instead of leaving.
    press(&mut harness, Modifiers::COMMAND, Key::L);
    harness.event(Event::Text(r"D:\Pho".to_owned()));
    harness.run_steps(STEPS);
    press(&mut harness, Modifiers::NONE, Key::Tab);
    assert_eq!(
        harness.state().path_edit(Side::Local).as_deref(),
        Some(r"D:\Photos\")
    );
}

#[test]
fn tab_switches_panes_and_each_keeps_its_cursor_and_selection() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    click_at(
        &mut harness,
        Pos2::new(150.0, row_y(4)),
        PointerButton::Primary,
    );
    press(&mut harness, Modifiers::NONE, Key::ArrowDown);
    let local_cursor = harness.state().pane_state(Side::Local).cursor;
    let local_selection = selected(harness.state(), Side::Local);
    assert_eq!(local_selection.len(), 1);
    // Tab: the remote list has the keyboard, no button took it.
    press(&mut harness, Modifiers::NONE, Key::Tab);
    assert!(harness.ctx.memory(|memory| memory.focused().is_none()));
    press(&mut harness, Modifiers::NONE, Key::ArrowDown);
    assert_eq!(harness.state().pane_state(Side::Remote).cursor, Some(0));
    assert_eq!(selected(harness.state(), Side::Remote), ["html"]);
    // The local pane kept its row and selection meanwhile.
    assert_eq!(harness.state().pane_state(Side::Local).cursor, local_cursor);
    assert_eq!(selected(harness.state(), Side::Local), local_selection);
    // Back to the local pane: Down goes on from where it was.
    press(&mut harness, Modifiers::NONE, Key::Tab);
    press(&mut harness, Modifiers::NONE, Key::ArrowDown);
    assert_eq!(
        harness.state().pane_state(Side::Local).cursor,
        local_cursor.map(|row| row + 1)
    );
    // And the remote pane kept its own.
    press(&mut harness, Modifiers::NONE, Key::Tab);
    press(&mut harness, Modifiers::NONE, Key::ArrowDown);
    assert_eq!(selected(harness.state(), Side::Remote), ["logs"]);
}

/// The name of the row under a pane's keyboard cursor.
///
/// @param window the SFTP window.
/// @param side the pane.
/// @return the name, or None without a cursor.
pub(super) fn cursor_name(window: &SftpWindow, side: Side) -> Option<String> {
    let pane = window.pane_state(side);
    pane.cursor
        .and_then(|row| pane.row(row))
        .map(|row| row.name.clone())
}

#[test]
fn ctrl_f_filters_and_tab_or_escape_give_the_keyboard_back_to_the_list() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    click_at(
        &mut harness,
        Pos2::new(150.0, row_y(4)),
        PointerButton::Primary,
    );
    press(&mut harness, Modifiers::NONE, Key::ArrowDown);
    let old = cursor_name(harness.state(), Side::Local).expect("a cursor row");
    let first = harness
        .state()
        .pane_state(Side::Local)
        .row(0)
        .unwrap()
        .name
        .clone();
    assert_ne!(old, first);

    // A filter that keeps the cursor row: Tab leaves the box, the cursor stays on it.
    press(&mut harness, Modifiers::COMMAND, Key::F);
    harness.event(Event::Text(old.clone()));
    harness.run_steps(STEPS);
    assert_eq!(harness.state().pane_state(Side::Local).filter, old);
    press(&mut harness, Modifiers::NONE, Key::Tab);
    assert!(harness.ctx.memory(|memory| memory.focused().is_none()));
    assert_eq!(harness.state().pane_state(Side::Local).filter, old);
    assert_eq!(
        cursor_name(harness.state(), Side::Local).as_deref(),
        Some(old.as_str())
    );

    // Escape clears the filter; the cursor is still on the old row.
    press(&mut harness, Modifiers::COMMAND, Key::F);
    // All the text was selected: typing replaces it.
    harness.event(Event::Text(first.clone()));
    harness.run_steps(STEPS);
    assert_eq!(harness.state().pane_state(Side::Local).filter, first);
    assert_eq!(cursor_name(harness.state(), Side::Local), None);
    press(&mut harness, Modifiers::NONE, Key::Escape);
    assert_eq!(harness.state().pane_state(Side::Local).filter, "");
    assert!(harness.ctx.memory(|memory| memory.focused().is_none()));
    assert_eq!(
        cursor_name(harness.state(), Side::Local).as_deref(),
        Some(old.as_str())
    );
    press(&mut harness, Modifiers::NONE, Key::ArrowDown);
    assert_ne!(
        cursor_name(harness.state(), Side::Local).as_deref(),
        Some(old.as_str())
    );

    // A filter without the cursor row: Tab puts the cursor on the first row left.
    press(&mut harness, Modifiers::COMMAND, Key::F);
    harness.event(Event::Text(first.clone()));
    harness.run_steps(STEPS);
    press(&mut harness, Modifiers::NONE, Key::Tab);
    assert_eq!(harness.state().pane_state(Side::Local).cursor, Some(0));
    assert_eq!(
        cursor_name(harness.state(), Side::Local).as_deref(),
        Some(first.as_str())
    );
}

/// Counts the rectangles of the last frame with a fill or an outline of a colour.
///
/// @param harness the test harness.
/// @param color the colour looked for.
/// @param outline true to match the outline colour, false the fill.
/// @return how many rectangles have it.
pub(super) fn rects_in(
    harness: &Harness<'_, SftpWindow>,
    color: eframe::egui::Color32,
    outline: bool,
) -> usize {
    /// Counts in one shape and the shapes inside it.
    ///
    /// @param shape the shape.
    /// @param color the colour looked for.
    /// @param outline true to match the outline colour.
    /// @return the count.
    fn count(shape: &eframe::egui::Shape, color: eframe::egui::Color32, outline: bool) -> usize {
        match shape {
            eframe::egui::Shape::Rect(rect) => {
                let found = if outline {
                    rect.stroke.color == color && rect.stroke.width > 0.0
                } else {
                    rect.fill == color
                };
                usize::from(found)
            }
            eframe::egui::Shape::Vec(shapes) => shapes
                .iter()
                .map(|inner| count(inner, color, outline))
                .sum(),
            _ => 0,
        }
    }
    harness
        .output()
        .shapes
        .iter()
        .map(|clipped| count(&clipped.shape, color, outline))
        .sum()
}

#[test]
fn the_pane_without_the_keyboard_shows_its_selection_and_cursor_in_grey() {
    let theme = crate::ui::theme::theme();
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    click_at(
        &mut harness,
        Pos2::new(150.0, row_y(4)),
        PointerButton::Primary,
    );
    press(&mut harness, Modifiers::NONE, Key::ArrowDown);
    harness.run_steps(STEPS);
    // The local pane has the keyboard: blue selection and cursor, nothing grey.
    assert!(rects_in(&harness, theme.primary_tint, false) >= 1);
    assert!(rects_in(&harness, theme.primary, true) >= 1);
    assert_eq!(rects_in(&harness, theme.selection_inactive, false), 0);
    assert_eq!(rects_in(&harness, theme.cursor_inactive, true), 0);

    // Tab and Down in the remote pane: the local row turns grey, the remote one is blue.
    press(&mut harness, Modifiers::NONE, Key::Tab);
    press(&mut harness, Modifiers::NONE, Key::ArrowDown);
    harness.run_steps(STEPS);
    assert_eq!(rects_in(&harness, theme.selection_inactive, false), 1);
    assert_eq!(rects_in(&harness, theme.cursor_inactive, true), 1);
    assert!(rects_in(&harness, theme.primary_tint, false) >= 1);
    assert_eq!(selected(harness.state(), Side::Remote), ["html"]);

    // Back to the local pane: the remote row is the grey one now.
    press(&mut harness, Modifiers::NONE, Key::Tab);
    harness.run_steps(STEPS);
    assert_eq!(rects_in(&harness, theme.selection_inactive, false), 1);
    assert_eq!(rects_in(&harness, theme.cursor_inactive, true), 1);
    assert!(harness.state().pane_state(Side::Local).cursor.is_some());
}

#[test]
fn a_typed_tilde_opens_the_home_folder() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    type_in_bar(&mut harness, Side::Remote, "~");
    press(&mut harness, Modifiers::NONE, Key::Enter);
    assert_eq!(remote_folder(harness.state()), "/home/deploy");
}

#[test]
fn the_bookmarks_list_lists_the_bookmarks_and_marks_the_current_folder() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    open_bookmarks(&mut harness, Side::Remote);
    assert!(harness.state().menu_open());
    for path in fixtures::REMOTE_BOOKMARKS {
        assert!(harness.query_by_label(path).is_some(), "{path} is listed");
    }
    // The pane's folder /var/www/shop is a bookmark: the last line removes it.
    assert!(harness.query_by_label("Remove this bookmark").is_some());
    assert!(harness.query_by_label("Bookmark this folder").is_none());
    assert!(harness.query_by_label("No bookmarks yet.").is_none());
    // The local list has the local bookmarks only.
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
    open_bookmarks(&mut harness, Side::Local);
    assert!(harness.query_by_label(r"D:\Work\Clients").is_some());
    assert!(harness.query_by_label("/var/log/nginx").is_none());
}

#[test]
fn a_bookmark_opens_its_folder_and_back_returns() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    let list = BookmarkList::Host("profile/web-01".to_owned());
    harness
        .state()
        .places_store()
        .unwrap()
        .add_bookmark(&list, "/var/www/shop/html")
        .unwrap();
    open_bookmarks(&mut harness, Side::Remote);
    harness.get_by_label("/var/www/shop/html").click();
    harness.run_steps(STEPS);
    assert!(!harness.state().menu_open());
    assert_eq!(remote_folder(harness.state()), "/var/www/shop/html");
    // The html folder is a bookmark now: the list marks it and offers to remove it.
    open_bookmarks(&mut harness, Side::Remote);
    assert!(harness.query_by_label("Remove this bookmark").is_some());
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
    harness.get_all_by_label("Back").nth(1).unwrap().click();
    harness.run_steps(STEPS);
    assert_eq!(remote_folder(harness.state()), "/var/www/shop");
}

#[test]
fn a_bookmark_that_does_not_open_keeps_the_folder_and_the_bookmark() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    open_bookmarks(&mut harness, Side::Remote);
    harness.get_by_label("/var/log/nginx").click();
    harness.run_steps(STEPS);
    assert_eq!(remote_folder(harness.state()), "/var/www/shop");
    assert_eq!(
        harness
            .state()
            .snapshot()
            .error
            .as_ref()
            .map(|banner| banner.title.clone()),
        Some("Could not open /var/log/nginx.".to_owned())
    );
    assert!(stored_bookmarks(harness.state(), Side::Remote).contains(&"/var/log/nginx".to_owned()));
}

#[test]
fn the_last_line_removes_and_adds_the_current_folder() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    open_bookmarks(&mut harness, Side::Remote);
    harness.get_by_label("Remove this bookmark").click();
    harness.run_steps(STEPS);
    assert_eq!(
        last_log(harness.state()).as_deref(),
        Some("Removed the bookmark /var/www/shop")
    );
    assert!(!stored_bookmarks(harness.state(), Side::Remote).contains(&"/var/www/shop".to_owned()));
    open_bookmarks(&mut harness, Side::Remote);
    assert!(harness.query_by_label("Remove this bookmark").is_none());
    harness.get_by_label("Bookmark this folder").click();
    harness.run_steps(STEPS);
    assert_eq!(
        last_log(harness.state()).as_deref(),
        Some("Bookmarked /var/www/shop")
    );
    // A new bookmark goes to the end of the list.
    assert_eq!(
        stored_bookmarks(harness.state(), Side::Remote)
            .last()
            .map(String::as_str),
        Some("/var/www/shop")
    );
}

#[test]
fn an_empty_list_says_so_and_can_still_bookmark() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    let store = harness.state().places_store().unwrap().clone();
    for path in fixtures::LOCAL_BOOKMARKS {
        store.remove_bookmark(&BookmarkList::Local, path).unwrap();
    }
    open_bookmarks(&mut harness, Side::Local);
    assert!(harness.query_by_label("No bookmarks yet.").is_some());
    // The line is only a note: a click on it does nothing.
    harness.get_by_label("No bookmarks yet.").click();
    harness.run_steps(STEPS);
    assert!(harness.state().menu_open());
    harness.get_by_label("Bookmark this folder").click();
    harness.run_steps(STEPS);
    assert_eq!(
        stored_bookmarks(harness.state(), Side::Local),
        vec![r"D:\Photos\2026".to_owned()]
    );
}

#[test]
fn fifty_bookmarks_turn_bookmark_this_folder_off() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    let store = harness.state().places_store().unwrap().clone();
    let list = BookmarkList::Host("profile/web-01".to_owned());
    store.remove_bookmark(&list, "/var/www/shop").unwrap();
    let mut index = 0;
    while store.bookmarks(&list).len() < penssh_core::places::MAX_BOOKMARKS {
        store
            .add_bookmark(&list, &format!("/srv/f{index}"))
            .unwrap();
        index += 1;
    }
    open_bookmarks(&mut harness, Side::Remote);
    assert!(is_off(&harness, "Bookmark this folder"));
    // 52 lines do not fit the window: the bookmarks scroll and the last line stays inside it.
    let last_line = harness
        .get_by_label("Bookmark this folder")
        .accesskit_node()
        .bounding_box()
        .expect("the line is drawn");
    assert!(last_line.y1 <= 640.0, "{last_line:?}");
    harness.get_by_label("Bookmark this folder").hover();
    harness.run_steps(STEPS * 4);
    assert!(
        harness
            .query_by_label("50 bookmarks at most. Remove one first.")
            .is_some()
    );
    // Ctrl+D cannot add a 51st either; the banner says why.
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
    click_at(&mut harness, REMOTE_FILE_ROW, PointerButton::Primary);
    harness.run_steps(STEPS);
    harness.key_press_modifiers(Modifiers::COMMAND, Key::D);
    harness.run_steps(STEPS);
    assert_eq!(
        store.bookmarks(&list).len(),
        penssh_core::places::MAX_BOOKMARKS
    );
    assert_eq!(
        harness
            .state()
            .snapshot()
            .error
            .as_ref()
            .map(|banner| (banner.title.clone(), banner.reason.clone())),
        Some((
            "Could not save the bookmark.".to_owned(),
            "50 bookmarks at most. Remove one first.".to_owned()
        ))
    );
}

#[test]
fn the_remote_bookmarks_button_is_off_while_not_connected() {
    let mut harness = sftp_screen("2.5");
    let remote_off = harness
        .get_all_by_label("Bookmarks")
        .nth(1)
        .unwrap()
        .accesskit_node()
        .is_disabled();
    assert!(remote_off);
    let local_off = harness
        .get_all_by_label("Bookmarks")
        .next()
        .unwrap()
        .accesskit_node()
        .is_disabled();
    assert!(!local_off);
    harness
        .get_all_by_label("Bookmarks")
        .nth(1)
        .unwrap()
        .hover();
    harness.run_steps(STEPS * 4);
    assert!(harness.query_by_label("Not connected.").is_some());
    harness
        .get_all_by_label("Bookmarks")
        .nth(1)
        .unwrap()
        .click();
    harness.run_steps(STEPS);
    assert!(!harness.state().menu_open());
    // Ctrl+D in the remote pane changes nothing either.
    let before = stored_bookmarks(harness.state(), Side::Remote);
    click_at(&mut harness, REMOTE_FILE_ROW, PointerButton::Primary);
    harness.run_steps(STEPS);
    harness.key_press_modifiers(Modifiers::COMMAND, Key::D);
    harness.run_steps(STEPS);
    assert_eq!(stored_bookmarks(harness.state(), Side::Remote), before);
}

#[test]
fn ctrl_d_bookmarks_the_folder_of_the_active_pane() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    // The local pane is active at first; D:\Photos\2026 is a bookmark.
    harness.key_press_modifiers(Modifiers::COMMAND, Key::D);
    harness.run_steps(STEPS);
    assert_eq!(
        last_log(harness.state()).as_deref(),
        Some(r"Removed the bookmark D:\Photos\2026")
    );
    assert_eq!(
        stored_bookmarks(harness.state(), Side::Local),
        vec![r"D:\Work\Clients".to_owned()]
    );
    harness.key_press_modifiers(Modifiers::COMMAND, Key::D);
    harness.run_steps(STEPS);
    assert_eq!(
        last_log(harness.state()).as_deref(),
        Some(r"Bookmarked D:\Photos\2026")
    );
    // A click in the remote pane makes it the active one.
    click_at(&mut harness, REMOTE_FILE_ROW, PointerButton::Primary);
    harness.run_steps(STEPS);
    harness.key_press_modifiers(Modifiers::COMMAND, Key::D);
    harness.run_steps(STEPS);
    assert_eq!(
        last_log(harness.state()).as_deref(),
        Some("Removed the bookmark /var/www/shop")
    );
    assert!(!stored_bookmarks(harness.state(), Side::Remote).contains(&"/var/www/shop".to_owned()));
}

#[test]
fn deleting_a_profile_removes_its_bookmarks_and_last_folders() {
    let mut window = MainWindow::with_fixtures();
    let id = window.store.profiles()[0].id.clone();
    let deleted = BookmarkList::Host(format!("profile/{id}"));
    let other = BookmarkList::Host("config/other".to_owned());
    window.places.add_bookmark(&deleted, "/var/www").unwrap();
    window.places.add_bookmark(&other, "/srv").unwrap();
    window
        .places
        .save_last_folders(&format!("profile/{id}"), Some("/var/www"), None)
        .unwrap();
    window.open_edit_profile(0);
    window.delete_profile_now();
    assert!(
        window
            .store
            .profiles()
            .iter()
            .all(|profile| profile.id != id)
    );
    assert!(window.places.bookmarks(&deleted).is_empty());
    assert_eq!(
        window.places.last_folders(&format!("profile/{id}")).remote,
        None
    );
    // Other hosts keep theirs.
    assert_eq!(window.places.bookmarks(&other), vec!["/srv".to_owned()]);
}
