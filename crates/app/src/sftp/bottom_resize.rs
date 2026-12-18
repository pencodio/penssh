// Design screens: 2.1, 2.1b (the grip in the gap above the bottom panel, which resizes it).

//! The height of the SFTP window's bottom panel (Queue and Log): its limits, the drag on the
//! gap above it and the value to save. The limits are plain functions, tested without a window.

use eframe::egui::{CursorIcon, Pos2, Rect, Sense, Ui, Vec2};
use penssh_core::window_layout::SFTP_BOTTOM_DEFAULT_HEIGHT;

use crate::ui::theme::theme;

/// The gap between the panes and the bottom panel, which is the drag handle.
pub const GAP: f32 = 12.0;

/// The height of the tab bar of the bottom panel with its line.
pub const TAB_BAR: f32 = 45.0;

/// How many queue rows the smallest panel still shows.
const MIN_ROWS: f32 = 3.0;

/// The height the panes keep at least.
const PANES_MIN: f32 = 200.0;

/// The lowest and highest height the panel can have now.
///
/// @param room the height from the top of the panes to the bottom of the panel area.
/// @return the lowest and the highest height; a window too small for the lowest gets the
///   highest for both.
pub fn limits(room: f32) -> (f32, f32) {
    let lowest = TAB_BAR + MIN_ROWS * (theme().queue_row_height + 1.0) + 2.0;
    let highest = (room - GAP - PANES_MIN).max(TAB_BAR);
    (lowest.min(highest), highest)
}

/// The height the panel is drawn with: the saved one, shrunk to fit the window.
///
/// @param saved the saved height.
/// @param room the height from the top of the panes to the bottom of the panel area.
/// @return the height to draw.
pub fn shown_height(saved: f32, room: f32) -> f32 {
    let (lowest, highest) = limits(room);
    saved.clamp(lowest, highest)
}

/// The height after the handle moved.
///
/// @param shown the height drawn now.
/// @param moved how far the pointer went down, in points (up makes the panel taller).
/// @param room the height from the top of the panes to the bottom of the panel area.
/// @return the new height, held between the limits.
pub fn dragged_height(shown: f32, moved: f32, room: f32) -> f32 {
    shown_height(shown - moved, room)
}

/// The panel's height as the user set it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BottomHeight {
    saved: f32,
    to_save: Option<f32>,
}

impl Default for BottomHeight {
    fn default() -> BottomHeight {
        BottomHeight {
            saved: SFTP_BOTTOM_DEFAULT_HEIGHT,
            to_save: None,
        }
    }
}

impl BottomHeight {
    /// Sets the height read from the file when the window opens.
    ///
    /// @param height the saved height.
    pub fn set(&mut self, height: f32) {
        self.saved = height;
    }

    /// The height as the user set it, before the window's size shrinks it.
    ///
    /// @return the height in points.
    pub fn saved(&self) -> f32 {
        self.saved
    }

    /// Takes the height to save once a drag or a double-click ended.
    ///
    /// @return the height, or None when nothing changed.
    pub fn take_to_save(&mut self) -> Option<f32> {
        self.to_save.take()
    }

    /// Draws the grip in the gap above the panel and handles the drag and the double-click.
    ///
    /// @param ui the window.
    /// @param panel the bottom panel's rectangle, drawn with the shown height.
    /// @param room the height from the top of the panes to the bottom of the panel area.
    /// @return true when the height changed this frame, so the layout above must be redone.
    pub fn handle(&mut self, ui: &mut Ui, panel: Rect, room: f32) -> bool {
        let theme = theme();
        let gap = Rect::from_min_max(
            Pos2::new(panel.left(), panel.top() - GAP),
            Pos2::new(panel.right(), panel.top()),
        );
        let response = ui
            .interact(
                gap,
                ui.make_persistent_id("bottom-resize"),
                Sense::click_and_drag(),
            )
            .on_hover_cursor(CursorIcon::ResizeVertical);
        let hot = response.hovered() || response.dragged();
        if hot {
            ui.ctx().set_cursor_icon(CursorIcon::ResizeVertical);
        }
        let grip = Rect::from_center_size(gap.center(), Vec2::new(40.0, 4.0));
        let color = if hot {
            theme.control
        } else {
            theme.cursor_inactive
        };
        ui.painter().rect_filled(grip, 2.0, color);

        let shown = panel.height();
        let mut changed = false;
        if response.double_clicked() {
            self.to_save = Some(SFTP_BOTTOM_DEFAULT_HEIGHT);
            self.saved = SFTP_BOTTOM_DEFAULT_HEIGHT;
            changed = true;
        } else if response.dragged() {
            let height = dragged_height(shown, response.drag_delta().y, room);
            changed = (height - shown).abs() > f32::EPSILON;
            self.saved = height;
        }
        if response.drag_stopped() {
            self.to_save = Some(self.saved);
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_panel_keeps_the_tab_bar_and_three_rows_at_least() {
        let (lowest, _) = limits(700.0);
        assert_eq!(lowest, TAB_BAR + 3.0 * 31.0 + 2.0);
        assert_eq!(shown_height(20.0, 700.0), lowest);
    }

    #[test]
    fn the_panes_keep_two_hundred_points_at_most() {
        let (_, highest) = limits(500.0);
        assert_eq!(highest, 500.0 - 12.0 - 200.0);
        assert_eq!(shown_height(900.0, 500.0), highest);
    }

    #[test]
    fn a_small_window_shrinks_the_panel_but_not_the_saved_height() {
        let mut height = BottomHeight::default();
        height.set(400.0);
        assert_eq!(shown_height(height.saved(), 330.0), 330.0 - 12.0 - 200.0);
        assert_eq!(height.saved(), 400.0);
    }

    #[test]
    fn a_window_too_small_for_the_lowest_height_gets_the_highest() {
        let (lowest, highest) = limits(240.0);
        assert_eq!(lowest, highest);
    }

    #[test]
    fn dragging_up_makes_the_panel_taller_and_down_makes_it_lower() {
        assert_eq!(dragged_height(172.0, -30.0, 700.0), 202.0);
        assert_eq!(dragged_height(172.0, 20.0, 700.0), 152.0);
        assert_eq!(dragged_height(172.0, 500.0, 700.0), limits(700.0).0);
    }
}
