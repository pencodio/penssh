// Design screens: 1.1, 1.1i (the column handles and the tooltips of the host lists).

//! UI tests of the host list column widths: the two handles in the head row of both cards, their
//! limits, a narrow window, a double-click, what a finished drag hands to save, and the tooltips
//! of a cut name.

use super::*;
use eframe::egui::CursorIcon;
use penssh_core::window_layout::HostColumns;

// In the 900 x 600 test window the cards are 860 wide and start at x = 20 (the panel's 8 and
// the page's 12). The Profiles card starts at y = 101.

/// The y of the column-head row of the Profiles card: 101 for the card, 34 for its title row and
/// half of the 27-point head row.
const PROFILES_HEAD_Y: f32 = 148.5;
/// The same for the config card, which starts at y = 361 below the five profile rows.
const CONFIG_HEAD_Y: f32 = 408.5;
/// The middle of the Name border at the default widths: 20 + 12 + 136 + 5.
const NAME_BORDER: f32 = 173.0;
/// The middle of the Login border at the default widths: 880 - 12 - 204 - 10 - 124 - 5.
const LOGIN_BORDER: f32 = 525.0;
/// The middle of the second profile row (shop-staging); the first (web-01) is 37 above.
const SECOND_ROW_Y: f32 = 218.0;

/// Presses at a point and moves the pointer to another one, as the window's event loop does:
/// the move, the press, then the moves.
///
/// @param harness the window.
/// @param from where to press.
/// @param to where to move the pointer.
fn press_and_move(harness: &mut Harness<'_, MainWindow>, from: Pos2, to: Pos2) {
    harness.event(Event::PointerMoved(from));
    harness.run_steps(1);
    harness.event(Event::PointerButton {
        pos: from,
        button: PointerButton::Primary,
        pressed: true,
        modifiers: Modifiers::NONE,
    });
    harness.run_steps(1);
    let middle = Pos2::new((from.x + to.x) / 2.0, to.y);
    for pos in [middle, to] {
        harness.event(Event::PointerMoved(pos));
        harness.run_steps(1);
    }
}

/// Lets go of the button.
///
/// @param harness the window.
/// @param at where the pointer is.
fn release(harness: &mut Harness<'_, MainWindow>, at: Pos2) {
    harness.event(Event::PointerButton {
        pos: at,
        button: PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::NONE,
    });
    harness.run_steps(STEPS);
}

/// A whole drag.
///
/// @param harness the window.
/// @param from where to press.
/// @param to where to let go.
fn drag(harness: &mut Harness<'_, MainWindow>, from: Pos2, to: Pos2) {
    press_and_move(harness, from, to);
    release(harness, to);
}

#[test]
fn dragging_the_name_handle_of_either_card_changes_the_one_set_of_widths() {
    let mut harness = main_window();
    harness.run_steps(STEPS);
    let from = Pos2::new(NAME_BORDER, PROFILES_HEAD_Y);
    drag(
        &mut harness,
        from,
        Pos2::new(NAME_BORDER + 40.0, PROFILES_HEAD_Y),
    );
    let widths = harness.state().host_columns();
    assert_eq!(widths.name_width, 176.0);
    assert_eq!(widths.login_width, 124.0);
    // The config card's handle is at the new border and moves the same widths.
    drag(
        &mut harness,
        Pos2::new(NAME_BORDER + 40.0, CONFIG_HEAD_Y),
        Pos2::new(NAME_BORDER + 10.0, CONFIG_HEAD_Y),
    );
    assert_eq!(harness.state().host_columns().name_width, 146.0);
}

#[test]
fn dragging_the_login_handle_left_makes_login_wider() {
    let mut harness = main_window();
    harness.run_steps(STEPS);
    drag(
        &mut harness,
        Pos2::new(LOGIN_BORDER, PROFILES_HEAD_Y),
        Pos2::new(LOGIN_BORDER - 30.0, PROFILES_HEAD_Y),
    );
    let widths = harness.state().host_columns();
    assert_eq!(widths.login_width, 154.0);
    assert_eq!(widths.name_width, 136.0);
}

#[test]
fn a_drag_stops_at_the_limits() {
    let mut harness = main_window();
    harness.run_steps(STEPS);
    // Name: not under 80, and the address keeps 120 (602 - 120 - 124 = 358).
    press_and_move(
        &mut harness,
        Pos2::new(NAME_BORDER, PROFILES_HEAD_Y),
        Pos2::new(5.0, PROFILES_HEAD_Y),
    );
    assert_eq!(harness.state().host_columns().name_width, 80.0);
    release(&mut harness, Pos2::new(5.0, PROFILES_HEAD_Y));
    // The border is at 20 + 12 + 80 + 5 now.
    press_and_move(
        &mut harness,
        Pos2::new(117.0, PROFILES_HEAD_Y),
        Pos2::new(890.0, PROFILES_HEAD_Y),
    );
    assert_eq!(harness.state().host_columns().name_width, 358.0);
    release(&mut harness, Pos2::new(890.0, PROFILES_HEAD_Y));
    // Login: to the right it is 80; to the left it stops where the address keeps 120.
    drag(
        &mut harness,
        Pos2::new(LOGIN_BORDER, PROFILES_HEAD_Y),
        Pos2::new(890.0, PROFILES_HEAD_Y),
    );
    assert_eq!(harness.state().host_columns().login_width, 80.0);
    assert_eq!(harness.state().host_columns().name_width, 358.0);
}

#[test]
fn a_narrow_window_draws_narrower_columns_but_keeps_the_stored_widths() {
    let mut harness = main_window();
    harness.state_mut().set_host_columns(HostColumns {
        name_width: 300.0,
        login_width: 124.0,
    });
    harness.set_size(Vec2::new(700.0, 600.0));
    harness.run_steps(STEPS);
    assert_eq!(harness.state().host_columns().name_width, 300.0);
    assert_eq!(harness.state().host_columns().login_width, 124.0);
    // The card is 660 wide: Login is drawn 80 and Name 202, so the Name border is at
    // 20 + 12 + 202 + 5. Dragging it 10 points left starts from the drawn width.
    drag(
        &mut harness,
        Pos2::new(239.0, PROFILES_HEAD_Y),
        Pos2::new(229.0, PROFILES_HEAD_Y),
    );
    assert_eq!(harness.state().host_columns().name_width, 192.0);
    assert_eq!(harness.state().host_columns().login_width, 124.0);
}

#[test]
fn a_double_click_on_a_handle_changes_nothing() {
    let mut harness = main_window();
    harness.run_steps(STEPS);
    let handle = Pos2::new(NAME_BORDER, PROFILES_HEAD_Y);
    for _ in 0..2 {
        click_at(&mut harness, handle, PointerButton::Primary);
    }
    assert_eq!(harness.state().host_columns(), HostColumns::default());
    assert_eq!(harness.state_mut().take_host_columns_to_save(), None);
}

#[test]
fn the_pointer_on_a_handle_is_the_column_resize_cursor() {
    let mut harness = main_window();
    harness.run_steps(STEPS);
    harness.event(Event::PointerMoved(Pos2::new(300.0, PROFILES_HEAD_Y)));
    harness.run_steps(STEPS);
    assert_ne!(
        harness.output().platform_output.cursor_icon,
        CursorIcon::ResizeColumn
    );
    harness.event(Event::PointerMoved(Pos2::new(
        NAME_BORDER + 2.0,
        PROFILES_HEAD_Y,
    )));
    harness.run_steps(STEPS);
    assert_eq!(
        harness.output().platform_output.cursor_icon,
        CursorIcon::ResizeColumn
    );
    // The handle is only in the head row, not in the rows.
    harness.event(Event::PointerMoved(Pos2::new(
        NAME_BORDER + 2.0,
        SECOND_ROW_Y - 37.0,
    )));
    harness.run_steps(STEPS);
    assert_ne!(
        harness.output().platform_output.cursor_icon,
        CursorIcon::ResizeColumn
    );
}

#[test]
fn a_drag_hands_the_widths_to_save_once_when_it_ends() {
    let mut harness = main_window();
    harness.run_steps(STEPS);
    let from = Pos2::new(NAME_BORDER, PROFILES_HEAD_Y);
    let to = Pos2::new(NAME_BORDER + 40.0, PROFILES_HEAD_Y);
    press_and_move(&mut harness, from, to);
    assert_eq!(harness.state_mut().take_host_columns_to_save(), None);
    release(&mut harness, to);
    let saved = harness.state_mut().take_host_columns_to_save();
    assert_eq!(
        saved,
        Some(HostColumns {
            name_width: 176.0,
            login_width: 124.0
        })
    );
    assert_eq!(harness.state_mut().take_host_columns_to_save(), None);
    // A press and release that moved nothing saves nothing.
    let at = Pos2::new(NAME_BORDER + 40.0, PROFILES_HEAD_Y);
    press_and_move(&mut harness, at, at);
    release(&mut harness, at);
    assert_eq!(harness.state_mut().take_host_columns_to_save(), None);
}

/// Hovers a point and tells whether a tooltip with this text shows.
///
/// @param harness the window.
/// @param at the point.
/// @param text the tooltip's text.
/// @return true when it shows.
fn tooltip_at(harness: &mut Harness<'_, MainWindow>, at: Pos2, text: &str) -> bool {
    harness.event(Event::PointerMoved(at));
    harness.run_steps(STEPS * 4);
    harness.query_by_label(text).is_some()
}

#[test]
fn a_cut_name_shows_its_tooltip_and_a_short_one_does_not() {
    let mut harness = main_window();
    harness.state_mut().set_host_columns(HostColumns {
        name_width: 80.0,
        login_width: 124.0,
    });
    harness.run_steps(STEPS);
    // At 80 points only 56 are left for the text: shop-staging is cut, web-01 is not.
    assert!(tooltip_at(
        &mut harness,
        Pos2::new(70.0, SECOND_ROW_Y),
        "shop-staging"
    ));
    harness.event(Event::PointerMoved(Pos2::new(600.0, 100.0)));
    harness.run_steps(STEPS * 4);
    assert!(!tooltip_at(
        &mut harness,
        Pos2::new(70.0, SECOND_ROW_Y - 37.0),
        "web-01"
    ));
}

#[test]
fn a_cut_address_shows_its_tooltip() {
    let mut harness = main_window();
    harness.state_mut().set_host_columns(HostColumns {
        name_width: 358.0,
        login_width: 124.0,
    });
    harness.run_steps(STEPS);
    // The address column is 120 wide (602 - 358 - 124): the long address of shop-staging is cut.
    assert!(tooltip_at(
        &mut harness,
        Pos2::new(450.0, SECOND_ROW_Y),
        "deploy@staging.shop.example.com:2222"
    ));
}

#[test]
fn a_click_on_a_cut_name_still_selects_the_row() {
    let mut harness = main_window();
    harness.state_mut().set_host_columns(HostColumns {
        name_width: 80.0,
        login_width: 124.0,
    });
    harness.run_steps(STEPS);
    let second = harness.state().store.profiles()[1].id.clone();
    assert_ne!(harness.state().selected.as_deref(), Some(second.as_str()));
    // Hover first, so the tooltip is up when the click comes.
    assert!(tooltip_at(
        &mut harness,
        Pos2::new(70.0, SECOND_ROW_Y),
        "shop-staging"
    ));
    click_at(
        &mut harness,
        Pos2::new(70.0, SECOND_ROW_Y),
        PointerButton::Primary,
    );
    assert_eq!(harness.state().selected.as_deref(), Some(second.as_str()));
}

#[test]
fn a_press_without_a_move_on_a_narrow_window_changes_and_saves_nothing() {
    let mut harness = main_window();
    let stored = HostColumns {
        name_width: 300.0,
        login_width: 124.0,
    };
    harness.state_mut().set_host_columns(stored);
    harness.set_size(Vec2::new(700.0, 600.0));
    harness.run_steps(STEPS);
    // The drawn Name border (Name is drawn 202 wide) and the Login border (drawn 80 wide).
    for border in [239.0, 20.0 + 660.0 - 12.0 - 204.0 - 10.0 - 80.0 - 5.0] {
        let at = Pos2::new(border, PROFILES_HEAD_Y);
        // A double-click, then a press and release that moved nothing.
        for _ in 0..2 {
            click_at(&mut harness, at, PointerButton::Primary);
        }
        press_and_move(&mut harness, at, at);
        release(&mut harness, at);
        assert_eq!(harness.state().host_columns(), stored);
        assert_eq!(harness.state_mut().take_host_columns_to_save(), None);
    }
}

#[test]
fn a_plain_click_keeps_a_fractional_stored_width() {
    let mut harness = main_window();
    let stored = HostColumns {
        name_width: 210.5,
        login_width: 124.0,
    };
    harness.state_mut().set_host_columns(stored);
    harness.run_steps(STEPS);
    let at = Pos2::new(20.0 + 12.0 + 210.5 + 5.0, PROFILES_HEAD_Y);
    click_at(&mut harness, at, PointerButton::Primary);
    assert_eq!(harness.state().host_columns(), stored);
    assert_eq!(harness.state_mut().take_host_columns_to_save(), None);
}
