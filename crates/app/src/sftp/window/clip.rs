// Design screens: 2.6, 2.6b, 2.6d, 2.16 (Cut, Copy and Paste), 2.20 (the items-already-exist
// question), 2.21 and 2.21b (faded cut rows, the clipboard in the status bar).

//! Cut, Copy and Paste in the SFTP window: what the lines and keys put on the shared clipboard,
//! when Paste is on, what a paste sends to core, the faded cut rows and the clipboard part of
//! the status bar. The clipboard itself and its rules are in `sftp/clipboard/`, the Windows
//! side in `win/clipboard.rs`; the work of a paste runs in core (`SftpCommand::Paste`,
//! `Upload`, `Download`).

use penssh_core::agent::Notify;
use penssh_core::paste::{ClashChoice, PasteItems, comes_from, paste_command};

use super::{
    BottomTab, Button, ButtonSize, Clipboard, ClipboardLink, Folder, Icon, Key, LogLevel,
    PasteClash, PathBuf, SftpCommand, SftpDialog, SftpWindow, Side, Ui, egui, paste_dialog, pen,
    theme,
};
use crate::sftp::clipboard::{
    ClipContent, CutSeen, Origin, PasteCheck, names_in_folder, paste_blocker, status_text,
};

/// A clipboard key of the lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ClipKey {
    Cut,
    Copy,
    Paste,
}

impl SftpWindow {
    // ------------------------------------------------------------------ the clipboard

    /// Joins the clipboard the app shares between its SFTP windows. A window made on its own
    /// has a clipboard of its own until then.
    ///
    /// @param clipboard the shared clipboard.
    /// @param wake repaints this window (None for none) when another window changes the clipboard.
    pub fn share_clipboard(&mut self, clipboard: Clipboard, wake: Option<Notify>) {
        self.clip = ClipboardLink::join(clipboard, wake);
    }

    /// The profile or host name the title shows, for the Paste tooltip.
    ///
    /// @return the name, such as "web-01".
    fn host_name(&self) -> String {
        let suffix = format!(" · SFTP · {}", penssh_core::DISPLAY_NAME);
        self.title
            .strip_suffix(suffix.as_str())
            .unwrap_or(&self.title)
            .to_owned()
    }

    /// Puts the selection of a pane on the clipboard (Cut and Copy, Ctrl+X and Ctrl+C), and on
    /// the Windows clipboard. It never touches the server, and does nothing without a selection
    /// or while the pane is not ready.
    ///
    /// @param side the pane.
    /// @param cut true for Cut, false for Copy.
    pub(super) fn cut_or_copy(&mut self, side: Side, cut: bool) {
        if !self.pane_ready(side) {
            return;
        }
        let names: Vec<String> = self
            .pane_of(side)
            .selected_entries()
            .iter()
            .map(|entry| entry.name.clone())
            .collect();
        if names.is_empty() {
            return;
        }
        self.active_side = side;
        let (items, server) = if side.is_local() {
            let paths = names
                .iter()
                .map(|name| PathBuf::from(self.local.path_of(name)))
                .collect();
            (PasteItems::Local(paths), String::new())
        } else {
            let folder = self.remote.folder();
            (
                PasteItems::Remote { folder, names },
                self.snapshot.address.clone(),
            )
        };
        let origin = Origin {
            window: Some(self.clip.window),
            server,
            host: self.host_name(),
        };
        let put = self
            .clip
            .clipboard()
            .put(ClipContent { items, cut, origin });
        self.log_windows_clipboard(put);
    }

    /// Writes "Could not use the Windows clipboard: <reason>" to the Log when it failed.
    ///
    /// @param result what the Windows clipboard answered.
    fn log_windows_clipboard(&mut self, result: Result<(), String>) {
        if let Err(reason) = result {
            self.handle.send(SftpCommand::AddLog {
                level: LogLevel::Error,
                text: format!("Could not use the Windows clipboard: {reason}"),
            });
        }
    }

    /// Why Paste is off in a pane, for the tooltip of its menu line.
    ///
    /// @param side the pane.
    /// @return None when Paste is on; else the tooltip, which is empty for a pane that is not
    ///   ready.
    pub(super) fn paste_blocker(&self, side: Side) -> Option<String> {
        let folder = self.pane_of(side).folder();
        self.clip.clipboard().read(|content| {
            paste_blocker(&PasteCheck {
                content,
                into: side,
                folder: &folder,
                ready: self.pane_ready(side),
                connected: self.connected(),
                server: &self.snapshot.address,
                tools: self.snapshot.archive_tools,
            })
        })
    }

    /// Pastes the clipboard into the folder a pane shows (Paste, Ctrl+V). A paste that finds
    /// some of its names in the folder asks first (screen 2.20); a cut pasted into the folder
    /// it came from does nothing.
    ///
    /// @param side the pane.
    pub(super) fn paste(&mut self, side: Side) {
        // Files another program copied since the frame began count too.
        self.clip.clipboard().follow_windows();
        if self.paste_blocker(side).is_some() {
            return;
        }
        let Some(content) = self.clip.clipboard().content() else {
            return;
        };
        self.active_side = side;
        let to = self.pane(side).folder();
        if content.items.side() != side {
            // Upload or Download: the file-exists question of those stays as it is.
            self.send_paste(side, to, content, ClashChoice::KeepBoth);
            return;
        }
        if comes_from(&content.items, &to) {
            if !content.cut {
                self.send_paste(side, to, content, ClashChoice::KeepBoth);
            }
            return;
        }
        let existing = self.pane(side).entry_names();
        match PasteClash::new(side, to.clone(), content.clone(), &existing) {
            Some(question) => {
                self.paste_clash = Some(question);
                self.dialog = Some(SftpDialog::PasteClash);
            }
            None => self.send_paste(side, to, content, ClashChoice::KeepBoth),
        }
    }

    /// Sends a paste to core and shows the Queue tab. A cut empties the clipboard and the
    /// Windows clipboard, as Explorer does, even when some items fail later.
    ///
    /// @param side the pane pasted into.
    /// @param to the folder it shows.
    /// @param content what waits on the clipboard.
    /// @param clash what to do with names that exist.
    fn send_paste(&mut self, side: Side, to: Folder, content: ClipContent, clash: ClashChoice) {
        let cut = content.cut;
        self.handle
            .send(paste_command(side, to, content.items, cut, clash));
        self.bottom_tab = BottomTab::Queue;
        if cut {
            let cleared = self.clip.clipboard().clear(true);
            self.log_windows_clipboard(cleared);
        }
    }

    /// Empties the clipboard: the × button of the status bar. The Windows clipboard is emptied
    /// too while it still holds what PenSSH put there.
    pub(super) fn clear_clipboard(&mut self) {
        let cleared = self.clip.clipboard().clear(false);
        self.log_windows_clipboard(cleared);
    }

    // ------------------------------------------------------------------ the question

    /// Draws the items-already-exist question (screen 2.20) and sends the paste.
    ///
    /// @param ctx the egui context.
    /// @param id the dialog id.
    /// @return true when it closes.
    pub(super) fn paste_clash_dialog(&mut self, ctx: &egui::Context, id: egui::Id) -> bool {
        let Some(question) = self.paste_clash.as_mut() else {
            return true;
        };
        match paste_dialog::show(ctx, id, question) {
            paste_dialog::Outcome::Open => false,
            paste_dialog::Outcome::Cancelled => true,
            paste_dialog::Outcome::Paste(choice) => {
                if let Some(question) = self.paste_clash.take()
                    && !question.pastes_nothing(choice)
                {
                    self.send_paste(question.into, question.to, question.content, choice);
                }
                true
            }
        }
    }

    // ------------------------------------------------------------------ cut rows and status

    /// Fades the rows this window cut, in the pane and folder they came from. The rows are
    /// looked at again only when the clipboard or the folder of the pane changed.
    pub(super) fn sync_cut_rows(&mut self) {
        let generation = self.clip.clipboard().generation();
        for (index, side) in [Side::Local, Side::Remote].into_iter().enumerate() {
            let pane = self.pane_of(side);
            let seen = &self.cut_seen[index];
            if seen.generation == generation && seen.drive == pane.drive && seen.path == pane.path {
                continue;
            }
            let now = CutSeen {
                generation,
                drive: pane.drive.clone(),
                path: pane.path.clone(),
            };
            let window = self.clip.window;
            let folder = pane.folder();
            let names = self.clip.clipboard().read(|content| {
                content
                    .filter(|content| {
                        content.cut
                            && content.origin.window == Some(window)
                            && content.items.side() == side
                    })
                    .map(|content| names_in_folder(&content.items, &folder))
                    .unwrap_or_default()
            });
            self.pane(side).set_cut(&names);
            self.cut_seen[index] = now;
        }
    }

    /// Draws what waits on the clipboard at the left end of the status bar: the cut or copy
    /// icon, "3 items copied on this PC" and the × button that empties it (screens 2.21 and
    /// 2.21b). Nothing is drawn with nothing to paste.
    ///
    /// @param ui the status bar, laid out from the left.
    pub(super) fn clipboard_status(&mut self, ui: &mut Ui) {
        let Some(summary) = self.clip.clipboard().summary() else {
            return;
        };
        let theme = theme();
        let icon = if summary.cut { Icon::Cut } else { Icon::Copy };
        pen::icon(ui, icon, 14.0, theme.muted);
        pen::text(ui, &status_text(summary), theme.body(12.0), theme.muted);
        let clear = Button::new("")
            .icon(Icon::X)
            .icon_size(14.0)
            .size(ButtonSize::Small)
            .name("Clear the clipboard")
            .show(ui)
            .on_hover_text("Clear the clipboard");
        if clear.clicked() {
            self.clear_clipboard();
        }
    }
}

/// The clipboard keys pressed this frame: the cut, copy and paste events
/// `ui::clipboard_keys::restore` makes for Ctrl+X, Ctrl+C and Ctrl+V (Shift+Delete,
/// Ctrl+Insert, Shift+Insert), and the Ctrl+V key it leaves when the Windows clipboard holds no
/// text (files, an image, nothing).
///
/// @param input the input of the frame.
/// @return the keys in order; empty (no allocation) when none.
pub(super) fn clipboard_keys(input: &egui::InputState) -> Vec<ClipKey> {
    let mut keys = Vec::new();
    for event in &input.events {
        match event {
            egui::Event::Cut => keys.push(ClipKey::Cut),
            egui::Event::Copy => keys.push(ClipKey::Copy),
            egui::Event::Paste(_) => keys.push(ClipKey::Paste),
            egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } if modifiers.command && !modifiers.shift && !modifiers.alt => match key {
                Key::X => keys.push(ClipKey::Cut),
                Key::C => keys.push(ClipKey::Copy),
                Key::V => keys.push(ClipKey::Paste),
                _ => {}
            },
            _ => {}
        }
    }
    keys
}
