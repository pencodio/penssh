// Design screens: 1.1p, 2.1, 2.1b, 2.14 (lists that are longer than their box).

//! What the scrolling lists share: the fill their edges fade to, and the offset that shows a row
//! clear of the fade. The look of the fade and the scroll bar is set in `theme.rs`.

use eframe::egui::{Align, Color32, Frame, Layout, Rect, Ui, UiBuilder, UiKind, UiStackInfo};

use super::pen;
use super::theme::theme;

/// Lays out a scrolling list on a background that was painted by hand.
///
/// @param ui the parent ui.
/// @param rect the place.
/// @param fill the background.
/// @param id_salt a name for the child.
/// @param add the list.
/// @return what `add` returned.
pub fn place<R>(
    ui: &mut Ui,
    rect: Rect,
    fill: Color32,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    add: impl FnOnce(&mut Ui) -> R,
) -> R {
    // egui fades to the fill of the frame around the list; without one it draws no fade.
    let background = UiStackInfo::new(UiKind::Frame).with_frame(Frame::new().fill(fill));
    ui.scope_builder(
        UiBuilder::new()
            .id_salt(id_salt)
            .max_rect(rect)
            .layout(Layout::top_down(Align::Min))
            .ui_stack_info(background),
        add,
    )
    .inner
}

/// The scroll offset that shows a row clear of the fades, moving as little as possible.
///
/// @param index the row.
/// @param rows how many rows there are.
/// @param row_height the height of a row.
/// @param visible the height of the list's view.
/// @param offset the scroll offset now.
/// @return the new offset.
pub fn offset_showing(
    index: usize,
    rows: usize,
    row_height: f32,
    visible: f32,
    offset: f32,
) -> f32 {
    let fade = theme().scroll_fade_height;
    let top = pen::count_f32(index) * row_height;
    let first = (top - fade).max(0.0);
    let end = pen::count_f32(rows) * row_height;
    let last = (top + row_height + fade).min(end) - visible;
    if first < offset {
        first
    } else if last > offset {
        last
    } else {
        offset
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_reached_with_the_keys_is_not_under_the_fade() {
        let fade = theme().scroll_fade_height;
        assert_eq!(offset_showing(10, 40, 20.0, 100.0, 0.0), 120.0 + fade);
        assert_eq!(offset_showing(3, 40, 20.0, 100.0, 200.0), 60.0 - fade);
    }

    #[test]
    fn a_row_in_clear_view_does_not_move_the_list() {
        assert_eq!(offset_showing(7, 40, 20.0, 100.0, 100.0), 100.0);
    }

    #[test]
    fn the_first_and_last_rows_do_not_scroll_past_the_list() {
        assert_eq!(offset_showing(0, 40, 20.0, 100.0, 50.0), 0.0);
        assert_eq!(offset_showing(39, 40, 20.0, 100.0, 50.0), 700.0);
    }
}
