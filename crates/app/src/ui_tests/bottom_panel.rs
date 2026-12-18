// Design screens: 2.1b (the grip above the bottom panel, the Follow button of the Queue tab).

//! UI tests of the bottom panel of the SFTP window: dragging its grip to resize it, and the
//! Queue list that follows the work until the user scrolls.

use super::sftp_panes::drag_rows;
use super::*;
use crate::sftp::queue_follow;
use penssh_core::transfer::queue::QueueRow;

/// A point in the gap above the bottom panel (the panel is 172 points high at the default, in a
/// 640-point window with a 28-point status bar and 12-point margins).
const GAP_POINT: Pos2 = Pos2::new(550.0, 422.0);

/// Moves the pointer from a point to another in steps, with the button down.
fn drag_gap(harness: &mut Harness<'_, SftpWindow>, to_y: f32) {
    drag_rows(harness, GAP_POINT, Pos2::new(GAP_POINT.x, to_y), false);
}

#[test]
fn dragging_the_gap_up_makes_the_panel_taller_and_hands_over_one_height_to_save() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    assert_eq!(harness.state_mut().take_bottom_height_to_save(), None);
    drag_gap(&mut harness, GAP_POINT.y - 50.0);
    let saved = harness
        .state_mut()
        .take_bottom_height_to_save()
        .expect("the drag ended");
    assert!((saved - 222.0).abs() < 8.0, "{saved}");
    assert_eq!(harness.state_mut().take_bottom_height_to_save(), None);
}

#[test]
fn a_drag_cannot_make_the_panel_lower_than_the_tab_bar_and_three_rows() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    drag_gap(&mut harness, 630.0);
    let saved = harness
        .state_mut()
        .take_bottom_height_to_save()
        .expect("the drag ended");
    assert_eq!(saved, 140.0);
}

#[test]
fn double_clicking_the_gap_saves_the_default_height() {
    let mut harness = sftp_window();
    harness.state_mut().set_bottom_height(300.0);
    harness.run_steps(STEPS);
    // The panel is 300 high now, so its gap is higher up: 612 - 12 - 300 - 6.
    let gap = Pos2::new(550.0, 294.0);
    // The harness's frames are a quarter second apart, so a double-click needs a longer delay.
    harness
        .ctx
        .options_mut(|options| options.input_options.max_double_click_delay = 2.0);
    for _ in 0..2 {
        harness.drag_at(gap);
        harness.run_steps(1);
        harness.drop_at(gap);
        harness.run_steps(1);
    }
    harness.run_steps(STEPS);
    assert_eq!(
        harness.state_mut().take_bottom_height_to_save(),
        Some(172.0)
    );
}

#[test]
fn scrolling_the_queue_by_hand_stops_following_and_the_follow_button_resumes_it() {
    let mut harness = sftp_window();
    let ctx = harness.ctx.clone();
    harness.state_mut().show_screen(&ctx, "2.1b");
    harness.run_steps(STEPS);
    assert!(!harness.state().queue_following());
    harness.get_by_label("Follow").click();
    harness.run_steps(STEPS);
    assert!(harness.state().queue_following());
    assert!(harness.query_by_label("Follow").is_none());

    harness.hover_at(Pos2::new(400.0, 520.0));
    harness.run_steps(1);
    harness.event(Event::MouseWheel {
        unit: eframe::egui::MouseWheelUnit::Point,
        phase: eframe::egui::TouchPhase::Move,
        source: eframe::egui::MouseWheelSource::Wheel,
        delta: Vec2::new(0.0, 60.0),
        modifiers: Modifiers::NONE,
    });
    harness.run_steps(STEPS);
    assert!(!harness.state().queue_following());
    assert!(harness.query_by_label("Follow").is_some());
}

#[test]
fn following_deep_into_a_long_list_draws_the_target_row() {
    let (template, _) = fixtures::queue_2_1b(false);
    let done = template.first().cloned().expect("the fixture has rows");
    let running = template
        .get(1)
        .cloned()
        .expect("the fixture has a running row");
    // Only the running rows have a Cancel button, so it is drawn only when they are in view.
    let rows: Vec<_> = (0..100_u64)
        .map(|index| {
            let base = if (90..92).contains(&index) {
                &running
            } else {
                &done
            };
            QueueRow {
                id: index + 1,
                ..base.clone()
            }
        })
        .collect();
    let mut harness = Harness::builder()
        .with_size([1000.0, 200.0])
        .with_accessibility_check(false)
        .with_context_setup(crate::ui::fonts::install)
        .build_ui_state(
            |ui, state: &mut (Vec<QueueRow>, queue_follow::QueueFollow)| {
                let rect = ui.max_rect();
                queue_view::tab(ui, rect, &state.0, &mut state.1);
            },
            (rows, queue_follow::QueueFollow::default()),
        );
    harness.run_steps(STEPS);
    assert_eq!(harness.get_all_by_label("Cancel").count(), 2);
}
