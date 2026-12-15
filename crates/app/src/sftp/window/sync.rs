// Design screens: 2.1, 2.1c (the panes and the Log tab show what a listing brings).

//! Taking core's newest snapshot into the window: listings into the panes, the loading cover
//! timers and the prompt.

use super::{ListKind, Listing, SftpWindow, Side, egui};

/// The place of a pane in the window's two-item arrays.
fn side_index(side: Side) -> usize {
    if side.is_local() { 0 } else { 1 }
}

impl SftpWindow {
    /// Takes the newest snapshot from core: listings, the prompt, the connection state. `show`
    /// does it every frame; the app does it too for a window egui does not draw (minimized or
    /// covered), before it reads what the window still has to do.
    ///
    /// @param now the egui time, for the spinner cover.
    pub fn sync(&mut self, now: f64) {
        for side in [Side::Local, Side::Remote] {
            if !self.holding[side_index(side)]
                && let Some(listing) = self.held[side_index(side)].take()
            {
                self.show_listing(side, &listing);
            }
        }
        let Some(snapshot) = self.handle.changed_since(&mut self.seen) else {
            return;
        };
        for side in [Side::Local, Side::Remote] {
            let pane_snapshot = snapshot.pane(side);
            if let Some(listing) = pane_snapshot.listing.as_ref() {
                self.take_listing(side, listing);
            }
            if let Some(folder) = pane_snapshot.opening.as_ref() {
                self.pane(side).show_opening(folder);
            }
            self.pane(side)
                .follow_request(pane_snapshot.loading, pane_snapshot.failed_lists);
            self.pane(side).home.clone_from(&pane_snapshot.home);
            self.view(side)
                .take_folder_names(&pane_snapshot.folder_names);
            let waiting = match side {
                Side::Local => &mut self.local_waiting,
                Side::Remote => &mut self.remote_waiting,
            };
            if !pane_snapshot.loading {
                *waiting = None;
            } else if waiting.is_none() {
                *waiting = Some(now);
            }
        }
        if snapshot.connection.is_connected() && !self.snapshot.connection.is_connected() {
            // Remote folders asked for while connecting had no answer: ask again.
            self.remote_view.ask_folder_names_again();
        }
        let new_prompt = snapshot.prompt.clone();
        if new_prompt.as_ref().map(|open| open.serial)
            != self.prompt.as_ref().map(|open| open.serial)
        {
            self.open_prompt(new_prompt);
        }
        self.snapshot = snapshot;
    }

    /// Takes a listing from the snapshot: a quiet one waits while the user holds the pane,
    /// any other shows at once and replaces a waiting one.
    ///
    /// @param side the pane.
    /// @param listing the snapshot's newest listing of the pane.
    fn take_listing(&mut self, side: Side, listing: &Listing) {
        let held = &mut self.held[side_index(side)];
        if listing.kind == ListKind::Changed && self.holding[side_index(side)] {
            if held
                .as_ref()
                .is_none_or(|waiting| waiting.serial < listing.serial)
            {
                *held = Some(listing.clone());
            }
            return;
        }
        if held
            .as_ref()
            .is_some_and(|waiting| waiting.serial < listing.serial)
        {
            *held = None;
        }
        self.show_listing(side, listing);
    }

    /// Gives a listing to its pane. A quiet one does not scroll the list.
    ///
    /// @param side the pane.
    /// @param listing the listing.
    fn show_listing(&mut self, side: Side, listing: &Listing) {
        if self.pane(side).apply(listing) && listing.kind != ListKind::Changed {
            self.view(side).scroll_to_cursor = true;
        }
    }

    /// Works out, once a frame, which panes the user holds a quiet listing back on: a mouse
    /// button is down over the pane (or a press that began on its list is held), a row menu
    /// of the pane is open, or a drag from the pane runs.
    ///
    /// @param ctx the egui context.
    pub(super) fn update_holds(&mut self, ctx: &egui::Context) {
        let (down, pointer) =
            ctx.input(|input| (input.pointer.any_down(), input.pointer.latest_pos()));
        for side in [Side::Local, Side::Remote] {
            let view = self.view(side);
            let pressed = view.is_pressed()
                || (down && pointer.is_some_and(|pos| view.list_rect.contains(pos)));
            let menu = self
                .menu
                .as_ref()
                .is_some_and(|open| open.side == side && open.context);
            let drag = self
                .drag
                .as_ref()
                .is_some_and(|drag| drag.from_side == side);
            self.holding[side_index(side)] = pressed || menu || drag;
        }
    }
}
