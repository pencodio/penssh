// Design screens: 2.1, 2.1c (the panes and the Log tab show what a listing brings).

//! Taking core's newest snapshot into the window: listings into the panes, the loading cover
//! timers and the prompt.

use super::{SftpWindow, Side};

impl SftpWindow {
    /// Takes the newest snapshot from core: listings, the prompt, the connection state. `show`
    /// does it every frame; the app does it too for a window egui does not draw (minimized or
    /// covered), before it reads what the window still has to do.
    ///
    /// @param now the egui time, for the spinner cover.
    pub fn sync(&mut self, now: f64) {
        let Some(snapshot) = self.handle.changed_since(&mut self.seen) else {
            return;
        };
        for side in [Side::Local, Side::Remote] {
            let pane_snapshot = snapshot.pane(side);
            if let Some(listing) = pane_snapshot.listing.as_ref()
                && self.pane(side).apply(listing)
            {
                self.view(side).scroll_to_cursor = true;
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
}
