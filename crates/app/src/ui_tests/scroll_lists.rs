// Design screens: 1.1, 1.1p, 1.8e, 2.1, 2.1c (lists that are longer than their box).

//! UI tests of the scrolling lists: where they end, their fades and their scroll bars.

use eframe::egui::accesskit::Role;
use eframe::egui::{Mesh, Shape};

use super::other_programs::access_window;
use super::*;
use crate::ui::theme::theme;

/// The space the test harness leaves around the window.
const HARNESS_MARGIN: f32 = 8.0;
const TOOLBAR_BOTTOM: f32 = HARNESS_MARGIN + 81.0;
const STATUS_BAR_TOP: f32 = 600.0 - HARNESS_MARGIN - 28.0;
const CARD_RIGHT: f32 = 900.0 - HARNESS_MARGIN - 12.0;

/// The main window with more hosts than fit.
fn long_list() -> Harness<'static, MainWindow> {
    let mut harness = main_window();
    harness.state_mut().show_screen("1.1p");
    harness.run_steps(STEPS);
    harness
}

/// Turns the wheel over the list, far enough to reach its end.
fn scroll_to_the_end(harness: &mut Harness<'_, MainWindow>) {
    harness.event(Event::PointerMoved(Pos2::new(450.0, 300.0)));
    harness.run_steps(1);
    harness.event(Event::MouseWheel {
        unit: eframe::egui::MouseWheelUnit::Point,
        phase: eframe::egui::TouchPhase::Move,
        source: eframe::egui::MouseWheelSource::Wheel,
        delta: Vec2::new(0.0, -2000.0),
        modifiers: Modifiers::NONE,
    });
    harness.run_steps(30);
}

/// The gradients over the edges of the lists.
fn fades<State>(harness: &Harness<'_, State>) -> Vec<Mesh> {
    harness
        .output()
        .shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            Shape::Mesh(mesh) => Some(mesh.as_ref().clone()),
            _ => None,
        })
        .filter(|mesh| {
            let alphas = || mesh.vertices.iter().map(|vertex| vertex.color.a());
            alphas().any(|alpha| alpha == 0) && alphas().any(|alpha| alpha > 200)
        })
        .collect()
}

#[test]
fn a_long_host_list_fades_out_at_the_status_bar_so_it_does_not_look_cut_off() {
    let harness = long_list();
    let fades = fades(&harness);
    assert_eq!(fades.len(), 1);
    assert_eq!(fades[0].calc_bounds().bottom(), STATUS_BAR_TOP);
}

#[test]
fn the_last_host_is_not_faded_and_keeps_its_gap_at_the_end_of_the_list() {
    let mut harness = long_list();
    scroll_to_the_end(&mut harness);
    let last = harness.get_all_by_label("Import").last().unwrap().rect();
    assert!(last.bottom() < STATUS_BAR_TOP - 12.0, "{last:?}");
    let fades = fades(&harness);
    assert_eq!(fades.len(), 1);
    assert_eq!(fades[0].calc_bounds().top(), TOOLBAR_BOTTOM);
}

#[test]
fn the_scroll_bar_stays_in_the_gutter_so_it_never_covers_the_row_buttons() {
    let harness = long_list();
    let bar = harness.get_by_role(Role::ScrollBar).rect();
    assert!(bar.left() >= CARD_RIGHT, "{bar:?}");
    assert_eq!(bar.y_range(), TOOLBAR_BOTTOM..=STATUS_BAR_TOP);
}

#[test]
fn a_list_that_fits_has_no_fade_and_no_scroll_bar() {
    let mut harness = main_window();
    harness.run_steps(STEPS);
    assert!(harness.query_by_role(Role::ScrollBar).is_none());
    assert!(fades(&harness).is_empty());
}

#[test]
fn both_file_lists_fade_out_when_they_are_longer_than_the_pane() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    assert_eq!(fades(&harness).len(), 2);
}

#[test]
fn the_dark_log_fades_to_its_own_colour_instead_of_white() {
    let mut harness = sftp_window();
    let ctx = harness.ctx.clone();
    harness.state_mut().show_screen(&ctx, "2.1c");
    harness.run_steps(STEPS);
    let dark = theme().log_bg.gamma_multiply(theme().scroll_fade_strength);
    let log_fades = fades(&harness)
        .iter()
        .filter(|mesh| mesh.vertices.iter().any(|vertex| vertex.color == dark))
        .count();
    assert_eq!(log_fades, 1);
}

#[test]
fn the_scroll_bar_of_the_access_requests_is_beside_the_cards() {
    let harness = access_window("1.8e");
    let button = harness
        .get_all_by_label("Allow until PenSSH closes")
        .next()
        .unwrap()
        .rect();
    let bar = harness.get_by_role(Role::ScrollBar).rect();
    let card_right = button.right() + 12.0;
    assert!(bar.left() >= card_right, "{bar:?} covers {card_right}");
}
