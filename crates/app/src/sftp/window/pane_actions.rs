// Design screens: 2.1, 2.6, 2.6b, 2.9, 2.14, 2.15 (what a click, a key or a button does in a pane).

//! What the SFTP window does with the events of its panes and its keys: opening, going up and
//! back, refreshing, copying paths, and starting a transfer.

use super::BottomTab;
use super::archive::side_of;
use super::{
    Event, Folder, Key, KeyOutcome, ListKind, Modifiers, Opened, Pane, PaneEvent, PathBuf,
    SftpCommand, SftpWindow, describe, egui,
};
use crate::sftp::pane::ListKey;

impl SftpWindow {
    // ------------------------------------------------------------------ pane events and keys

    /// Carries out what the user did in a pane.
    ///
    /// @param ctx the egui context.
    /// @param local the pane.
    /// @param events what the user did.
    pub(super) fn handle_pane_events(
        &mut self,
        ctx: &egui::Context,
        local: bool,
        events: Vec<PaneEvent>,
    ) {
        for event in events {
            match event {
                PaneEvent::Back => self.go_back(local),
                PaneEvent::Up => self.go_up(local),
                PaneEvent::ToggleHidden => self.toggle_hidden(),
                PaneEvent::Transfer => self.start_transfer(local, None),
                PaneEvent::NewFolder => {
                    self.active_local = local;
                    self.show_new_folder(local);
                }
                PaneEvent::Delete => {
                    self.active_local = local;
                    self.show_delete(local);
                }
                PaneEvent::Refresh => {
                    self.active_local = local;
                    self.refresh(local);
                }
                PaneEvent::Terminal => self.open_pane_terminal(side_of(local)),
                PaneEvent::DriveMenu(pos) => self.open_drive_menu(ctx, pos),
                PaneEvent::BookmarksMenu(pos) => self.open_bookmarks_menu(ctx, local, pos),
                PaneEvent::PathPart(index) => {
                    self.active_local = local;
                    let folder = self.pane(local).part_target(index);
                    self.list(local, folder, ListKind::Open);
                }
                PaneEvent::PathTyped(typed) => {
                    self.active_local = local;
                    if let Some(folder) = self.pane(local).typed_target(&typed) {
                        self.list(local, folder, ListKind::Open);
                    }
                }
                PaneEvent::FocusList => {
                    self.active_local = local;
                    self.pane(local).cursor_or_first();
                    let view = self.view(local);
                    view.show_cursor = true;
                    view.scroll_to_cursor = true;
                }
                PaneEvent::ListFolders(folder) => {
                    self.handle.send(SftpCommand::ListFolders { local, folder });
                }
                PaneEvent::Filter(filter) => self.pane(local).set_filter(&filter),
                PaneEvent::Sort(column) => self.pane(local).sort_by(column),
                PaneEvent::Pressed {
                    row,
                    control,
                    shift,
                } => {
                    self.active_local = local;
                    self.view(local).show_cursor = false;
                    ctx.memory_mut(|memory| {
                        if let Some(focused) = memory.focused() {
                            memory.surrender_focus(focused);
                        }
                    });
                    self.pane(local).press(row, control, shift);
                }
                PaneEvent::Released { row, dragged } => self.pane(local).release(row, dragged),
                PaneEvent::Opened(row) => self.open_row(local, row),
                PaneEvent::ContextMenu { row, pos } => self.open_context_menu(ctx, local, row, pos),
                PaneEvent::DragStarted => self.start_drag(local, None),
            }
        }
    }

    /// Handles the list keys of the active pane while no text box, menu or dialog has them.
    ///
    /// @param ctx the egui context.
    pub(super) fn handle_keys(&mut self, ctx: &egui::Context) {
        if self.dialog.is_some() || self.menu.is_some() {
            return;
        }
        if ctx.input(|input| input.key_pressed(Key::Escape)) && self.drag.is_some() {
            self.drag = None;
            return;
        }
        if ctx.input_mut(|input| input.consume_key(Modifiers::COMMAND, Key::L)) {
            // Ctrl+L: the active pane's address bar, all its text selected.
            let local = self.active_local;
            let text = self.pane(local).bar_folder().text();
            self.view(local).edit_path(text);
            return;
        }
        if ctx.input_mut(|input| input.consume_key(Modifiers::COMMAND, Key::F)) {
            // Ctrl+F: the active pane's filter box, all its text selected.
            let local = self.active_local;
            self.view(local).focus_filter = true;
            return;
        }
        if ctx.memory(|memory| memory.focused().is_some()) {
            return;
        }
        let presses = ctx.input(key_presses);
        for (key, modifiers) in presses {
            let list_key = match key {
                Key::ArrowUp => ListKey::Up,
                Key::ArrowDown => ListKey::Down,
                Key::Home => ListKey::Home,
                Key::End => ListKey::End,
                Key::Enter => ListKey::Open,
                Key::Backspace => ListKey::Parent,
                Key::F2 => ListKey::Rename,
                Key::Delete => ListKey::Delete,
                Key::F5 => ListKey::Refresh,
                Key::A if modifiers.command => ListKey::SelectAll,
                Key::D if modifiers.command => {
                    self.toggle_bookmark(self.active_local);
                    continue;
                }
                Key::Tab => {
                    // The other pane's list keeps its own cursor and selection. egui would
                    // give the keyboard to the first button: keep it in the lists.
                    self.active_local = !self.active_local;
                    ctx.memory_mut(|memory| memory.move_focus(egui::FocusDirection::None));
                    let view = self.view(self.active_local);
                    view.show_cursor = true;
                    view.scroll_to_cursor = true;
                    continue;
                }
                _ => continue,
            };
            let local = self.active_local;
            let outcome = self.pane(local).key(list_key, modifiers.shift);
            let view = self.view(local);
            view.show_cursor = true;
            view.scroll_to_cursor = true;
            match outcome {
                KeyOutcome::Done => {}
                KeyOutcome::Open(row) => self.open_row(local, row),
                KeyOutcome::Parent => self.go_up(local),
                KeyOutcome::Rename => self.show_rename(local),
                KeyOutcome::Delete => self.show_delete(local),
                KeyOutcome::Refresh => self.refresh(local),
            }
        }
    }

    // ------------------------------------------------------------------ actions

    /// Opens a row: lists a folder; a local file opens in its Windows app, a remote file opens
    /// for editing (its row shows in the Queue tab).
    ///
    /// @param local the pane.
    /// @param row the row.
    pub(super) fn open_row(&mut self, local: bool, row: usize) {
        self.active_local = local;
        match self.pane(local).open_row(row) {
            Opened::Folder(folder) => self.list(local, folder, ListKind::Open),
            Opened::File(name) => {
                let folder = self.pane(local).folder();
                if local {
                    self.handle.send(SftpCommand::OpenLocal {
                        path: folder.local_path().join(name),
                    });
                } else {
                    self.handle.send(SftpCommand::OpenRemote { folder, name });
                    self.bottom_tab = BottomTab::Queue;
                }
            }
            Opened::Nothing => {}
        }
    }

    /// Goes to the parent folder of a pane.
    ///
    /// @param local the pane.
    pub(super) fn go_up(&mut self, local: bool) {
        self.active_local = local;
        if let Some(folder) = self.pane(local).parent_target() {
            self.list(local, folder, ListKind::Open);
        }
    }

    /// Goes back to the folder shown before.
    ///
    /// @param local the pane.
    pub(super) fn go_back(&mut self, local: bool) {
        self.active_local = local;
        if !local && !self.connected() {
            return;
        }
        if let Some(folder) = self.pane(local).back_target() {
            self.list(local, folder, ListKind::Back);
        }
    }

    /// Lists a pane's folder again, keeping the selection by name.
    ///
    /// @param local the pane.
    pub(super) fn refresh(&mut self, local: bool) {
        let pane = self.pane(local);
        if !pane.loaded {
            return;
        }
        pane.notice = None;
        let folder = pane.folder();
        self.list(local, folder, ListKind::Refresh);
        if local {
            self.handle.send(SftpCommand::Drives);
        }
    }

    /// Shows or hides hidden files in both panes.
    pub(super) fn toggle_hidden(&mut self) {
        self.show_hidden = !self.show_hidden;
        let show = self.show_hidden;
        self.local.set_show_hidden(show);
        self.remote.set_show_hidden(show);
    }

    /// Tells whether an action on a pane can run: the remote pane needs the connection.
    ///
    /// @param local the pane.
    /// @return true when it can.
    pub(super) fn pane_ready(&self, local: bool) -> bool {
        if local {
            self.local.loaded
        } else {
            self.connected() && self.remote.loaded
        }
    }

    /// Copies the full paths of the selected rows, one per line.
    ///
    /// @param ctx the egui context.
    /// @param local the pane.
    pub(super) fn copy_paths(&mut self, ctx: &egui::Context, local: bool) {
        let pane = self.pane(local);
        let paths: Vec<String> = pane
            .selected_entries()
            .iter()
            .map(|entry| pane.path_of(&entry.name))
            .collect();
        if !paths.is_empty() {
            ctx.copy_text(paths.join("\r\n"));
        }
    }

    // ------------------------------------------------------------------ starting transfers

    /// Gives a pane to read.
    ///
    /// @param local true for the local pane.
    /// @return the pane.
    pub(super) fn pane_of(&self, local: bool) -> &Pane {
        if local { &self.local } else { &self.remote }
    }

    /// Tells why a transfer from a pane cannot start (the tooltip of the off Upload and Download
    /// buttons and menu lines).
    ///
    /// @param from_local true for an upload (the local pane's selection), false for a download.
    /// @return the reason, or None when the transfer can start.
    pub(super) fn transfer_blocker(&self, from_local: bool) -> Option<&'static str> {
        if !self.connected() {
            return Some("Not connected.");
        }
        if self.pane_of(from_local).selected_entries().is_empty() {
            return Some(if from_local {
                "Select files in the local pane first."
            } else {
                "Select files on the server first."
            });
        }
        if !self.local.loaded || !self.remote.loaded {
            return Some("The folders are still loading.");
        }
        None
    }

    /// Sends the selection of a pane to the current folder of the other pane (or to a picked
    /// folder) and shows the Queue tab. Core logs the "Upload … to …" line.
    ///
    /// @param from_local true to upload the local selection, false to download the remote one.
    /// @param folder the local folder of a download picked with "Download to…", or None for the
    ///   local pane's folder.
    pub(super) fn start_transfer(&mut self, from_local: bool, folder: Option<Folder>) {
        if self.transfer_blocker(from_local).is_some() {
            return;
        }
        let names: Vec<String> = self
            .pane_of(from_local)
            .selected_entries()
            .iter()
            .map(|entry| entry.name.clone())
            .collect();
        if from_local {
            let paths = names
                .iter()
                .map(|name| PathBuf::from(self.local.path_of(name)))
                .collect();
            let to = self.remote.folder();
            self.handle.send(SftpCommand::Upload { paths, to });
        } else {
            let from = self.remote.folder();
            let to = folder.unwrap_or_else(|| self.local.folder());
            self.handle.send(SftpCommand::Download { from, names, to });
        }
        self.bottom_tab = BottomTab::Queue;
    }

    /// Asks for a local folder with the Windows folder picker (starting in the local pane's
    /// folder) and downloads the remote selection into it.
    pub(super) fn pick_download_folder(&mut self) {
        if self.transfer_blocker(false).is_some() {
            return;
        }
        let entries = self.remote.selected_entries();
        let what = describe(&entries);
        let names = entries.iter().map(|entry| entry.name.clone()).collect();
        let from = self.remote.folder();
        self.pick_folder_for(from, names, &what);
    }

    /// Asks for a local folder with the Windows folder picker (starting in the local pane's
    /// folder) and downloads remote rows into it. Cancelling the picker does nothing.
    ///
    /// @param from the remote folder of the rows.
    /// @param names the rows.
    /// @param what the rows described: "3 files".
    pub(super) fn pick_folder_for(&mut self, from: Folder, names: Vec<String>, what: &str) {
        #[cfg(test)]
        {
            self.pickers_opened += 1;
            if let Some(path) = self.picked_folder.clone() {
                self.download_to(from, names, what, &path);
            }
        }
        #[cfg(not(test))]
        {
            let mut picker = rfd::FileDialog::new().set_title("Download to");
            let start = PathBuf::from(self.local.path_text());
            if start.is_dir() {
                picker = picker.set_directory(start);
            }
            let Some(path) = picker.pick_folder() else {
                return;
            };
            self.download_to(from, names, what, &path);
        }
    }
}

/// The key presses of this frame, read inside the input without copying its other events.
///
/// @param input the input of the frame.
/// @return each pressed key with its modifiers, in order; empty (no allocation) when none.
fn key_presses(input: &egui::InputState) -> Vec<(Key, Modifiers)> {
    let mut presses = Vec::new();
    for event in &input.events {
        if let Event::Key {
            key,
            pressed: true,
            modifiers,
            ..
        } = event
        {
            presses.push((*key, *modifiers));
        }
    }
    presses
}
