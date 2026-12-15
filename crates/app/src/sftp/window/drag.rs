// Design screens: 2.9 (the drop target and the drag chip).

//! Dragging rows between the panes, dropping files from Explorer onto the window and dragging
//! rows out to Explorer.

use super::BottomTab;
use super::{
    DragOutcome, Folder, Icon, Marker, Path, PathBuf, Pos2, Receiver, Rect, SftpCommand,
    SftpWindow, Side, TryRecvError, Ui, Vec2, describe, describe_paths, drag_out, egui,
    explorer_drop, pen, theme,
};

/// Rows being dragged from one pane to the other.
#[derive(Debug, Clone)]
pub(super) struct Drag {
    pub(super) from_side: Side,
    /// "3 files".
    pub(super) label: String,
    /// A fixed pointer position for the design preview; None follows the pointer.
    pub(super) pos: Option<Pos2>,
    /// False after a drag out to Explorer came back, until the pointer is seen inside the
    /// window again; only then may leaving start a new drag out.
    pub(super) may_leave: bool,
}

/// Files dragged in from Explorer that hover the window.
#[derive(Debug, Clone)]
pub(super) struct ExplorerHover {
    pub(super) paths: Vec<PathBuf>,
    /// "3 files", "1 folder" or "4 items".
    pub(super) what: String,
}

/// Remote rows dropped on an Explorer folder view, waiting for core to find the folder.
pub(super) struct DropLookup {
    /// Where core sends the folder, or None when there is no folder there.
    pub(super) answer: Receiver<Option<PathBuf>>,
    /// The remote folder of the rows.
    pub(super) from: Folder,
    pub(super) names: Vec<String>,
    /// "3 files".
    pub(super) what: String,
}

impl SftpWindow {
    // ------------------------------------------------------------------ drag and drop

    /// Starts dragging the selection of a pane.
    ///
    /// @param side the pane the rows come from.
    /// @param pos a fixed pointer position (design preview), or None.
    pub(super) fn start_drag(&mut self, side: Side, pos: Option<Pos2>) {
        let label = describe(&self.pane(side).selected_entries());
        self.drag = Some(Drag {
            from_side: side,
            label,
            pos,
            may_leave: true,
        });
    }

    /// Draws rows being dragged over the other pane with its drop target (screen 2.9) and
    /// starts the transfer when the button is released over it. There is no drop target while
    /// the transfer cannot start (not connected, nothing selected).
    ///
    /// @param ui the window.
    pub(super) fn drag_and_drop(&mut self, ui: &mut Ui) {
        if self.dialog.is_some() {
            self.drag = None;
            return;
        }
        let Some(drag) = self.drag.clone() else {
            return;
        };
        let ctx = ui.ctx().clone();
        let pointer = drag
            .pos
            .or_else(|| ctx.input(|input| input.pointer.latest_pos()));
        let left_window = pointer.is_none_or(|pos| !ui.max_rect().contains(pos));
        if !left_window
            && !drag.may_leave
            && let Some(current) = self.drag.as_mut()
        {
            current.may_leave = true;
        }
        if drag.from_side == Side::Remote
            && drag.pos.is_none()
            && drag.may_leave
            && left_window
            && ctx.input(|input| input.pointer.primary_down())
            && self.can_drag_out()
        {
            self.drag = None;
            self.drag_out(&ctx);
            return;
        }
        let target = if drag.from_side.is_local() {
            self.remote_view.rect
        } else {
            self.local_view.rect
        };
        let over_target = pointer.is_some_and(|pos| target.contains(pos))
            && self.transfer_blocker(drag.from_side).is_none();
        if over_target {
            let what = &drag.label;
            let hint = if drag.from_side.is_local() {
                format!("Drop to upload {what} to {}", self.remote.path_text())
            } else {
                format!("Drop to download {what} to {}", self.local.path_text())
            };
            let icon = if drag.from_side.is_local() {
                Icon::Upload
            } else {
                Icon::Download
            };
            drop_target(ui, target, icon, &hint);
        }
        if let Some(pos) = pointer {
            drag_chip(ui, pos, &drag.label);
        }
        if drag.pos.is_none() && ctx.input(|input| !input.pointer.primary_down()) {
            self.drag = None;
            if over_target {
                self.start_transfer(drag.from_side, None);
            }
        }
    }

    /// Handles files dragged in from Explorer: while they hover the remote pane it shows the
    /// drop target with their count (screen 2.9), and dropping them there uploads them to the
    /// remote folder. The local pane shows no target and ignores drops. winit gives no pointer
    /// position while files hover, so the pane under the pointer is found with `GetCursorPos`
    /// against this window's own position and scale (docs/brief.md, "Known egui limits").
    ///
    /// @param ui the window.
    pub(super) fn explorer_drop(&mut self, ui: &mut Ui) {
        #[cfg(test)]
        {
            self.explorer_hint = None;
        }
        let ctx = ui.ctx().clone();
        let (hovered, dropped, inner, pixels_per_point) = ctx.input(|input| {
            let hovered: Vec<PathBuf> = input
                .raw
                .hovered_files
                .iter()
                .filter_map(|file| file.path.clone())
                .collect();
            let dropped: Vec<PathBuf> = input
                .raw
                .dropped_files
                .iter()
                .map(|file| file.path().to_path_buf())
                .collect();
            (
                hovered,
                dropped,
                input.viewport().inner_rect,
                input.pixels_per_point,
            )
        });
        if hovered.is_empty() && dropped.is_empty() {
            self.explorer = None;
            return;
        }
        let screen = self
            .fixed_screen_pointer
            .or_else(crate::win::cursor_position);
        let remote = self.remote_view.rect;
        let over_remote = explorer_drop::pointer_over(screen, inner, pixels_per_point, remote);
        if !dropped.is_empty() {
            self.explorer = None;
            if over_remote && self.dialog.is_none() {
                self.upload_dropped(dropped);
            }
            return;
        }
        // No pointer events come while files hover, so look at the pointer again soon.
        ctx.request_repaint_after(std::time::Duration::from_millis(50));
        let what = match &self.explorer {
            Some(hover) if hover.paths == hovered => hover.what.clone(),
            _ => {
                let what = describe_paths(&hovered);
                self.explorer = Some(ExplorerHover {
                    paths: hovered,
                    what: what.clone(),
                });
                what
            }
        };
        if over_remote && self.dialog.is_none() && self.explorer_blocker().is_none() {
            let hint = format!("Drop to upload {what} to {}", self.remote.path_text());
            drop_target(ui, remote, Icon::Upload, &hint);
            #[cfg(test)]
            {
                self.explorer_hint = Some(hint);
            }
        }
    }

    /// Tells why files from Explorer cannot be uploaded now.
    ///
    /// @return the reason, or None when they can.
    pub(super) fn explorer_blocker(&self) -> Option<&'static str> {
        if !self.connected() {
            return Some("Not connected.");
        }
        if !self.remote.loaded {
            return Some("The server folder is still loading.");
        }
        None
    }

    /// Uploads files and folders dropped from Explorer on the remote pane to its folder and
    /// shows the Queue tab, or shows the error banner when that cannot be done now.
    ///
    /// @param paths the dropped files and folders.
    pub(super) fn upload_dropped(&mut self, paths: Vec<PathBuf>) {
        if let Some(reason) = self.explorer_blocker() {
            let what = describe_paths(&paths);
            self.handle.send(SftpCommand::ReportError {
                title: format!("Could not upload {what}."),
                reason: reason.to_owned(),
            });
            return;
        }
        let to = self.remote.folder();
        self.handle.send(SftpCommand::Upload {
            paths,
            to,
            remove_sources: false,
        });
        self.bottom_tab = BottomTab::Queue;
    }

    // ------------------------------------------------------------------ dragging out to Explorer

    /// Tells whether remote rows dragged out of the window may start a drag to Explorer: only
    /// while a download could start, and with a temp folder for the marker.
    ///
    /// @return true when the drag out may start.
    pub(super) fn can_drag_out(&self) -> bool {
        self.transfer_blocker(Side::Remote).is_none() && self.drag_temp.is_some()
    }

    /// Drags the remote selection out to Explorer (docs/spec.md, Milestone 7, "Dragging to
    /// Explorer"; `explorer_drag.rs`): drags a marker file with OLE and, when the user drops,
    /// has core find the folder under the pointer off the UI thread ([`Self::follow_drop_lookup`]
    /// downloads into it), opens the folder picker where there is no folder, or does nothing
    /// after Escape or a drop on another PenSSH window. Coming back over the window with the
    /// button down hands the drag back to the window. The drop itself is always cancelled, so
    /// Explorer copies nothing; the marker goes when the drag ends. Blocks until the user drops,
    /// like a dialog.
    ///
    /// @param ctx the egui context.
    pub(super) fn drag_out(&mut self, ctx: &egui::Context) {
        let Some(temp) = self.drag_temp.clone() else {
            return;
        };
        let entries = self.remote.selected_entries();
        let what = describe(&entries);
        let names: Vec<String> = entries.iter().map(|entry| entry.name.clone()).collect();
        let from = self.remote.folder();
        let Ok(marker) = Marker::create(&temp) else {
            return;
        };
        let outcome = self.shell.drag(marker.path());
        // Windows took the button-up: the press on the row is over.
        self.remote_view.clear_press();
        drop(marker);
        ctx.request_repaint();
        if outcome == DragOutcome::Back {
            // The button is still down: the drag goes on inside the window (screen 2.9).
            self.drag = Some(Drag {
                from_side: Side::Remote,
                label: what,
                pos: None,
                may_leave: false,
            });
            return;
        }
        // egui saw neither the button come up nor the drag end while Windows ran the drag, so
        // it would keep the row as dragged and never start a new drag of it.
        ctx.stop_dragging();
        match outcome {
            DragOutcome::Find { view_folders, item } => {
                // A newer drop wins: the answer for an older one is no longer wanted.
                self.drop_lookup = Some(DropLookup {
                    answer: drag_out::find_in_background(view_folders, item),
                    from,
                    names,
                    what,
                });
            }
            DragOutcome::Picker => self.pick_folder_for(from, names, &what),
            DragOutcome::Back | DragOutcome::Nothing | DragOutcome::Failed => {}
        }
    }

    /// Takes core's answer for the drop folder once it is there: downloads into the folder, or
    /// asks with the folder picker when there is none. Until then the window keeps working.
    ///
    /// @param ctx the egui context, to look again soon while the answer is not there yet.
    pub(super) fn follow_drop_lookup(&mut self, ctx: &egui::Context) {
        let Some(lookup) = &self.drop_lookup else {
            return;
        };
        let found = match lookup.answer.try_recv() {
            Ok(found) => found,
            Err(TryRecvError::Disconnected) => None,
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(50));
                return;
            }
        };
        let Some(lookup) = self.drop_lookup.take() else {
            return;
        };
        match found {
            Some(folder) => self.download_to(lookup.from, lookup.names, &lookup.what, &folder),
            None => self.pick_folder_for(lookup.from, lookup.names, &lookup.what),
        }
    }

    /// Downloads remote rows into a local folder and shows the Queue tab, or shows the error
    /// banner when that cannot be done (a folder without a drive letter, not connected). Core
    /// logs the "Download … to …" line.
    ///
    /// @param from the remote folder of the rows.
    /// @param names the rows.
    /// @param what the rows described, for the banner: "3 files".
    /// @param folder the local folder.
    pub(super) fn download_to(
        &mut self,
        from: Folder,
        names: Vec<String>,
        what: &str,
        folder: &Path,
    ) {
        let Some(to) = Folder::from_local_path(folder) else {
            self.handle.send(SftpCommand::ReportError {
                title: "Could not download to that folder.".to_owned(),
                reason: "Pick a folder on a drive with a letter.".to_owned(),
            });
            return;
        };
        if !self.connected() {
            self.handle.send(SftpCommand::ReportError {
                title: format!("Could not download {what}."),
                reason: "Not connected.".to_owned(),
            });
            return;
        }
        self.handle.send(SftpCommand::Download {
            from,
            names,
            to,
            remove_sources: false,
        });
        self.bottom_tab = BottomTab::Queue;
    }
}

/// Draws the drop target over a pane and its label (screen 2.9).
///
/// @param ui the window.
/// @param pane the pane.
/// @param icon the arrow of the label.
/// @param text the label.
pub(super) fn drop_target(ui: &Ui, pane: Rect, icon: Icon, text: &str) {
    let theme = theme();
    let painter = ui.ctx().layer_painter(egui::LayerId::new(
        egui::Order::Foreground,
        pen::id("drop-target"),
    ));
    painter.rect(
        pane,
        theme.corner(theme.radius_card),
        theme.drop_tint,
        egui::Stroke::new(2.0, theme.primary),
        egui::StrokeKind::Inside,
    );
    let galley = painter.layout_no_wrap(text.to_owned(), theme.bold(13.0), theme.primary_dark);
    let label = Rect::from_center_size(pane.center(), galley.size() + Vec2::new(28.0 + 24.0, 16.0));
    painter.add(
        egui::Shadow {
            offset: [0, 6],
            blur: 18,
            spread: 0,
            color: theme.menu_shadow,
        }
        .as_shape(label, 8.0),
    );
    painter.rect_filled(label, 8.0, theme.surface);
    let icon_rect = Rect::from_center_size(
        Pos2::new(label.left() + 14.0 + 8.0, label.center().y),
        Vec2::splat(16.0),
    );
    icon.paint_with(&painter, icon_rect, theme.primary);
    painter.galley(
        Pos2::new(
            icon_rect.right() + 8.0,
            label.center().y - galley.size().y / 2.0,
        ),
        galley,
        theme.primary_dark,
    );
}

/// Draws the chip that follows the pointer while rows are dragged: "3 files".
///
/// @param ui the window.
/// @param pos the pointer.
/// @param label the text.
pub(super) fn drag_chip(ui: &Ui, pos: Pos2, label: &str) {
    let theme = theme();
    let painter = ui.ctx().layer_painter(egui::LayerId::new(
        egui::Order::Tooltip,
        pen::id("drag-chip"),
    ));
    let galley = painter.layout_no_wrap(label.to_owned(), theme.body(12.0), theme.on_primary);
    let chip = Rect::from_min_size(
        pos,
        Vec2::new(
            9.0 + 14.0 + 6.0 + galley.size().x + 9.0,
            galley.size().y.max(14.0) + 8.0,
        ),
    );
    painter.add(
        egui::Shadow {
            offset: [0, 6],
            blur: 16,
            spread: 0,
            color: theme.menu_shadow,
        }
        .as_shape(chip, 6.0),
    );
    painter.rect_filled(chip, 6.0, theme.primary);
    let icon_rect = Rect::from_center_size(
        Pos2::new(chip.left() + 9.0 + 7.0, chip.center().y),
        Vec2::splat(14.0),
    );
    Icon::File.paint_with(&painter, icon_rect, theme.on_primary);
    painter.galley(
        Pos2::new(
            icon_rect.right() + 6.0,
            chip.center().y - galley.size().y / 2.0,
        ),
        galley,
        theme.on_primary,
    );
}
