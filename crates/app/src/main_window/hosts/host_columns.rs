// Design screens: 1.1, 1.1b, 1.1i (the column widths of the host lists and the handles that change
// them).

//! The column widths of the two host lists of the Hosts page: where the columns of a card are
//! drawn, the two handles in the head row that change the Name and Login widths for both cards at
//! once, and the widths to save when a drag ends. The saving itself is `crate::window_layout`.

use eframe::egui::{CursorIcon, Pos2, Rect, Response, Sense, Ui, Vec2};
use penssh_core::window_layout::{HOST_COLUMN_MIN_WIDTH, HostColumns};

/// The space between the card's edge and its first and last column.
const SIDE: f32 = 12.0;
/// The space between two columns.
const GAP: f32 = 10.0;
/// The fixed width of the buttons column.
const ACTIONS: f32 = 204.0;
/// The narrowest the "User and host" column is made by a drag.
const ADDRESS_MIN_WIDTH: f32 = 120.0;
/// The height of the card's title row, above the column heads.
const TITLE_HEIGHT: f32 = 34.0;
/// The height of the column-head row.
pub(in crate::main_window) const HEAD_HEIGHT: f32 = 27.0;
/// The width of a handle, centred in the gap between two columns.
const HANDLE_WIDTH: f32 = 8.0;
/// The width of the line drawn on a hovered or dragged handle.
const LINE_WIDTH: f32 = 2.0;

/// One of the two borders that can be dragged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::main_window) enum Handle {
    /// Between Name and "User and host".
    Name,
    /// Between "User and host" and Login.
    Login,
}

/// Where the columns of one card are drawn, in the card's coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(in crate::main_window) struct Columns {
    /// The left edge of the Name column.
    pub name: f32,
    /// The left edge of the "User and host" column.
    pub address: f32,
    /// The left edge of the Login column.
    pub login: f32,
    /// The left edge of the buttons column.
    pub actions: f32,
    /// The width the Name column is drawn with.
    pub name_width: f32,
    /// The width the Login column is drawn with.
    pub login_width: f32,
    /// What Name, "User and host" and Login share (the card without its margins and gaps).
    space: f32,
}

impl Columns {
    /// Works out the columns of a card. A card too narrow for the stored widths draws Login
    /// narrower first, then Name (each down to the minimum), then "User and host"; the stored
    /// widths themselves are not changed.
    ///
    /// @param card the card.
    /// @param stored the widths the user chose.
    /// @return the columns to draw.
    pub(in crate::main_window) fn of(card: Rect, stored: HostColumns) -> Columns {
        let name = card.left() + SIDE;
        let actions = card.right() - SIDE - ACTIONS;
        let space = card.width() - 2.0 * SIDE - ACTIONS - 3.0 * GAP;
        let missing = stored.name_width + stored.login_width + ADDRESS_MIN_WIDTH - space;
        let login_width = (stored.login_width - missing.max(0.0)).max(HOST_COLUMN_MIN_WIDTH);
        let missing = stored.name_width + login_width + ADDRESS_MIN_WIDTH - space;
        let name_width = (stored.name_width - missing.max(0.0)).max(HOST_COLUMN_MIN_WIDTH);
        Columns {
            name,
            address: name + name_width + GAP,
            login: actions - GAP - login_width,
            actions,
            name_width,
            login_width,
            space,
        }
    }

    /// The x of the middle of a handle: the middle of the gap it sits in.
    ///
    /// @param handle the handle.
    /// @return the x position.
    pub(in crate::main_window) fn border(&self, handle: Handle) -> f32 {
        match handle {
            Handle::Name => self.address - GAP / 2.0,
            Handle::Login => self.login - GAP / 2.0,
        }
    }

    /// The line drawn on a hovered or dragged handle, over the head row.
    ///
    /// @param handle the handle.
    /// @param header the card's column-head row.
    /// @return the line's rectangle.
    pub(in crate::main_window) fn line(&self, handle: Handle, header: Rect) -> Rect {
        let x = self.border(handle);
        Rect::from_min_max(
            Pos2::new(x - LINE_WIDTH / 2.0, header.top() + 1.0),
            Pos2::new(x + LINE_WIDTH / 2.0, header.bottom()),
        )
    }

    /// The width of the "User and host" column.
    ///
    /// @return the width, never negative.
    pub(in crate::main_window) fn address_width(&self) -> f32 {
        (self.login - GAP - self.address).max(0.0)
    }
}

/// The widths after a handle is dragged so that its border is at an x position. The border stops
/// where Name or Login would be narrower than the minimum, or "User and host" narrower than its
/// minimum at this card's width.
///
/// @param handle the handle that is dragged.
/// @param card the card the handle is in.
/// @param stored the widths before this move.
/// @param border the x the border should be at.
/// @return the new widths; only the dragged column changes.
pub(in crate::main_window) fn resized(
    handle: Handle,
    card: Rect,
    stored: HostColumns,
    border: f32,
) -> HostColumns {
    let now = Columns::of(card, stored);
    let mut widths = stored;
    match handle {
        Handle::Name => {
            let most = (now.space - ADDRESS_MIN_WIDTH - now.login_width).max(HOST_COLUMN_MIN_WIDTH);
            widths.name_width = (border - GAP / 2.0 - now.name)
                .round()
                .max(HOST_COLUMN_MIN_WIDTH)
                .min(most);
        }
        Handle::Login => {
            let most = (now.space - ADDRESS_MIN_WIDTH - now.name_width).max(HOST_COLUMN_MIN_WIDTH);
            widths.login_width = (now.actions - GAP - (border + GAP / 2.0))
                .round()
                .max(HOST_COLUMN_MIN_WIDTH)
                .min(most);
        }
    }
    widths
}

/// A drag in progress.
#[derive(Debug, Clone, Copy)]
struct Drag {
    handle: Handle,
    /// How far right of the border's middle the pointer was when the drag started.
    grab: f32,
    /// The widths when it started, to tell whether anything changed.
    start: HostColumns,
    /// Where the pointer was when it started.
    press_x: f32,
    /// The pointer has moved since the press; until then no width changes.
    moved: bool,
}

/// The widths of the host lists, the handle under the pointer and the drag in progress.
#[derive(Debug, Default)]
pub(in crate::main_window) struct ColumnState {
    columns: HostColumns,
    drag: Option<Drag>,
    hovered: Option<Handle>,
    /// A handle drawn as if hovered, for the design preview.
    pub(in crate::main_window) pinned: Option<Handle>,
    /// The index of the profile whose address shows its tooltip, for the design preview.
    pub(in crate::main_window) pinned_tip: Option<usize>,
    /// The widths of a drag that ended with a change, until the app takes them to save.
    to_save: Option<HostColumns>,
}

impl ColumnState {
    /// The widths now.
    ///
    /// @return the widths both cards use.
    pub(in crate::main_window) fn widths(&self) -> HostColumns {
        self.columns
    }

    /// Sets the widths (the file's, at start).
    ///
    /// @param columns the widths.
    pub(in crate::main_window) fn set(&mut self, columns: HostColumns) {
        self.columns = columns;
    }

    /// The handle whose line is drawn: the one dragged, or else the one under the pointer.
    ///
    /// @return the handle, if any.
    pub(in crate::main_window) fn active(&self) -> Option<Handle> {
        self.drag
            .map(|drag| drag.handle)
            .or(self.hovered)
            .or(self.pinned)
    }

    /// Takes the widths a finished drag changed.
    ///
    /// @return the widths to save, once per finished drag.
    pub(in crate::main_window) fn take_to_save(&mut self) -> Option<HostColumns> {
        self.to_save.take()
    }

    /// Handles the pointer on the handles of every card that has a head row, before the cards
    /// are drawn: the cursor, the hover, and the drag, which changes the shared widths at once.
    ///
    /// @param ui where the cards are drawn.
    /// @param cards the cards that have a head row.
    pub(in crate::main_window) fn interact(&mut self, ui: &Ui, cards: &[Rect]) {
        self.hovered = None;
        for (index, card) in cards.iter().enumerate() {
            for handle in [Handle::Name, Handle::Login] {
                let border = Columns::of(*card, self.columns).border(handle);
                let rect = Rect::from_center_size(
                    Pos2::new(border, card.top() + TITLE_HEIGHT + HEAD_HEIGHT / 2.0),
                    Vec2::new(HANDLE_WIDTH, HEAD_HEIGHT),
                );
                let id = ui
                    .scope_id()
                    .with(("host-column-handle", index, handle == Handle::Name));
                let response = ui.interact(rect, id, Sense::drag());
                if response.hovered() || response.dragged() {
                    ui.ctx().set_cursor_icon(CursorIcon::ResizeColumn);
                    self.hovered = Some(handle);
                }
                self.follow(&response, handle, *card, border);
            }
        }
        // A release that no handle saw (the cards were not drawn) still ends the drag.
        if self.drag.is_some() && !ui.input(|input| input.pointer.primary_down()) {
            self.finish_drag();
        }
    }

    /// Follows one handle's drag.
    ///
    /// @param response the handle's response.
    /// @param handle the handle.
    /// @param card the card the handle is in.
    /// @param border where the handle's border was drawn this frame.
    fn follow(&mut self, response: &Response, handle: Handle, card: Rect, border: f32) {
        let pointer = response.interact_pointer_pos();
        if response.drag_started() {
            self.drag = Some(Drag {
                handle,
                grab: pointer.map_or(0.0, |pointer| pointer.x - border),
                start: self.columns,
                press_x: pointer.map_or(0.0, |pointer| pointer.x),
                moved: false,
            });
        }
        if response.dragged()
            && let (Some(drag), Some(pointer)) = (self.drag.as_mut(), pointer)
            && drag.handle == handle
        {
            // A press that has not moved changes nothing: the stored widths stay as they are.
            drag.moved |= pointer.x != drag.press_x;
            if drag.moved {
                let border = pointer.x - drag.grab;
                self.columns = resized(handle, card, self.columns, border);
            }
        }
        if response.drag_stopped() {
            self.finish_drag();
        }
    }

    /// Ends the drag in progress; a changed width is kept to be saved.
    fn finish_drag(&mut self) {
        if let Some(drag) = self.drag.take()
            && drag.start != self.columns
        {
            self.to_save = Some(self.columns);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A card of a width, as the Hosts page lays it out.
    ///
    /// @param width the card's width.
    /// @return the card.
    fn card(width: f32) -> Rect {
        Rect::from_min_size(Pos2::new(12.0, 100.0), Vec2::new(width, 200.0))
    }

    /// Stored widths.
    ///
    /// @param name the Name width.
    /// @param login the Login width.
    /// @return the widths.
    fn widths(name: f32, login: f32) -> HostColumns {
        HostColumns {
            name_width: name,
            login_width: login,
        }
    }

    #[test]
    fn the_default_widths_draw_the_columns_as_before() {
        let columns = Columns::of(card(876.0), HostColumns::default());
        assert_eq!(columns.name, 24.0);
        assert_eq!(columns.address, 24.0 + 146.0);
        assert_eq!(columns.actions, 12.0 + 876.0 - 12.0 - 204.0);
        assert_eq!(columns.login, columns.actions - 134.0);
        assert_eq!(columns.address_width(), 358.0);
    }

    #[test]
    fn a_narrow_card_shrinks_login_first_then_name_then_the_address() {
        // The three columns share 618 points at the default window.
        let stored = widths(300.0, 150.0);
        let wide = Columns::of(card(876.0), stored);
        assert_eq!((wide.name_width, wide.login_width), (300.0, 150.0));
        assert_eq!(wide.address_width(), 168.0);
        // 100 points narrower: Login gives the missing points, Name keeps its width, the
        // address keeps 120.
        let narrower = Columns::of(card(776.0), stored);
        assert_eq!((narrower.name_width, narrower.login_width), (300.0, 98.0));
        assert_eq!(narrower.address_width(), 120.0);
        // Narrower still: Login is at its minimum, Name gives the rest.
        let small = Columns::of(card(676.0), stored);
        assert_eq!((small.name_width, small.login_width), (218.0, 80.0));
        assert_eq!(small.address_width(), 120.0);
        // At the minimums the address shrinks.
        let tiny = Columns::of(card(446.0), stored);
        assert_eq!((tiny.name_width, tiny.login_width), (80.0, 80.0));
        assert_eq!(tiny.address_width(), 28.0);
        // The stored widths are untouched, so a wide card gives them back.
        assert_eq!(Columns::of(card(876.0), stored), wide);
    }

    #[test]
    fn a_drag_follows_the_pointer_and_stops_at_the_limits() {
        let card = card(876.0);
        let now = HostColumns::default();
        let name = Columns::of(card, now).border(Handle::Name);
        // 40 points right of the border: Name is 40 wider.
        assert_eq!(
            resized(Handle::Name, card, now, name + 40.0).name_width,
            176.0
        );
        // Far left: the minimum. Far right: the address keeps 120 (618 - 120 - 124 = 374).
        assert_eq!(resized(Handle::Name, card, now, -500.0).name_width, 80.0);
        assert_eq!(resized(Handle::Name, card, now, 5000.0).name_width, 374.0);
        let login = Columns::of(card, now).border(Handle::Login);
        // Dragging the Login border left makes Login wider.
        assert_eq!(
            resized(Handle::Login, card, now, login - 30.0).login_width,
            154.0
        );
        assert_eq!(resized(Handle::Login, card, now, 5000.0).login_width, 80.0);
        assert_eq!(resized(Handle::Login, card, now, -500.0).login_width, 362.0);
        // Only the dragged column changes.
        assert_eq!(
            resized(Handle::Name, card, now, name + 40.0).login_width,
            now.login_width
        );
    }
}
