// Design screens: 1.1p (the host cards when they are longer than the window).

//! The scroll area of the host cards: it reaches the bars above and below it, fades the rows at an
//! edge that hides more, and keeps a thin scroll bar in the right gutter.

use super::{Rect, Sense, Ui, Vec2, egui, theme};
use crate::ui::scroll;

/// The space around the page content.
pub(super) const GUTTER: f32 = 12.0;

/// Draws a list that scrolls when it does not fit.
///
/// @param ui the window.
/// @param content the page content the list may take, without the gutter around it.
/// @param height the height of the whole list.
/// @param add_list draws the list in the rectangle it is given.
/// @return what `add_list` returned.
pub(super) fn scroll_list<R>(
    ui: &mut Ui,
    content: Rect,
    height: f32,
    add_list: impl FnOnce(&mut Ui, Rect) -> R,
) -> R {
    let theme = theme();
    let area = content.expand(GUTTER);
    scroll::place(ui, area, theme.paper, "host-cards", |ui| {
        ui.spacing_mut().scroll.fade.size = theme.page_fade_height;
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                let size = Vec2::new(ui.available_width(), height + 2.0 * GUTTER);
                let (whole, _) = ui.allocate_exact_size(size, Sense::hover());
                add_list(ui, whole.shrink(GUTTER))
            })
            .inner
    })
}
