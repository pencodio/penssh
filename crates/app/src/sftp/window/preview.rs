// Design screens: 2.1, 2.1b, 2.1c, 2.1d, 2.1e, 2.1f, 2.2, 2.2b, 2.3, 2.3b, 2.4, 2.5, 2.5b, 2.6,
// 2.6b, 2.6c, 2.6d, 2.7, 2.7b, 2.8, 2.9, 2.10, 2.11, 2.12, 2.12b, 2.12c, 2.13, 2.14, 2.16, 2.17,
// 2.17b, 2.18, 2.19, 2.20, 2.21, 2.21b, 2.22.

//! The design-preview and test side of the SFTP window: fixture rows and screens for
//! `show_screen` and the accessors the tests read.

use penssh_core::archive::{ArchiveTools, ToolSet};
use penssh_core::entry::{Entry, EntryKind, sort_by_name};
use penssh_core::time::unix_time;

use super::{
    Arc, ChmodProgress, ConnectionState, Direction, Instant, OpenPrompt, PathBuf, Pos2, Prompt,
    QueueRow, QueueSummary, SftpCommand, SftpSnapshot, SftpWindow, Side, egui, fixtures, queue,
};
use crate::sftp::archive_dialogs::ArchiveDialog;
use penssh_core::paste::PasteItems;

/// The archive on the server in screens 2.16, 2.17b and 2.18.
#[cfg(any(test, feature = "design-preview"))]
pub(super) const REMOTE_ARCHIVE: &str = "backup-2026-12-08.tar.gz";

use super::BottomTab;
#[cfg(test)]
use super::{ClashAnswer, Pane, PermissionsDialog, Places, Rect, SftpDialog, Shell};

impl SftpWindow {
    // ------------------------------------------------------------------ design preview

    /// Fills the Queue tab with fixture rows, the way core would publish them.
    ///
    /// @param rows the rows.
    /// @param summary the summary next to the tabs.
    #[cfg(any(test, feature = "design-preview"))]
    pub(super) fn show_fixture_queue(&mut self, rows: Vec<QueueRow>, summary: QueueSummary) {
        self.edit_snapshot(move |snapshot| {
            snapshot.busy = queue::busy_counts(&rows);
            snapshot.queue = Arc::new(rows);
            snapshot.queue_summary = Some(summary);
        });
    }

    /// Selects rows of the remote pane (design preview and tests).
    ///
    /// @param rows the row indexes; the first replaces the selection, the others are added.
    #[cfg(any(test, feature = "design-preview"))]
    pub(super) fn select_remote_rows(&mut self, rows: &[usize]) {
        for (position, row) in rows.iter().enumerate() {
            self.remote.press(Some(*row), position > 0, false);
            self.remote.release(Some(*row), false);
        }
    }

    /// Adds the archive of screens 2.16, 2.17b and 2.18 to the server's listing, which the
    /// fixture folder does not hold, and selects it (design preview and tests).
    #[cfg(any(test, feature = "design-preview"))]
    pub(super) fn show_remote_archive(&mut self) {
        self.edit_snapshot(|snapshot| {
            let Some(listing) = snapshot.remote.listing.as_mut() else {
                return;
            };
            let mut entry = Entry::new(
                REMOTE_ARCHIVE,
                EntryKind::File,
                50_541_363,
                Some(unix_time(2026, 12, 8, 3, 10, 0)),
            );
            entry.permissions = Some(0o644);
            entry.owner = Some("deploy".to_owned());
            entry.group = Some("www-data".to_owned());
            let mut entries = listing.entries.as_ref().clone();
            entries.push(entry);
            sort_by_name(&mut entries);
            listing.entries = Arc::new(entries);
            listing.serial += 1;
        });
        self.remote.select_name(REMOTE_ARCHIVE);
        self.active_side = Side::Remote;
    }

    /// Changes the fixture snapshot and takes it over at once (design preview and tests).
    ///
    /// @param change what to change.
    #[cfg(any(test, feature = "design-preview"))]
    pub(super) fn edit_snapshot(&mut self, change: impl FnOnce(&mut SftpSnapshot)) {
        self.handle.edit_fixed(change);
        self.sync(0.0);
    }

    /// Types a path in a pane's address bar with its suggestions read, and chooses a line as
    /// Down does (design screen 2.14).
    ///
    /// @param side the pane.
    /// @param text the typed text.
    /// @param downs how many times Down is pressed.
    #[cfg(any(test, feature = "design-preview"))]
    pub(super) fn show_typed_path(&mut self, side: Side, text: &str, downs: usize) {
        self.view(side).type_path(text);
        let place = crate::sftp::path_suggest::Place::of(self.pane(side));
        if let Some(split) = penssh_core::sftp::completion::split_typed(
            text,
            side,
            &place.current,
            place.home.as_ref(),
        ) {
            self.handle.send(SftpCommand::ListFolders {
                side,
                folder: split.folder,
            });
        }
        let snapshot = self.handle.snapshot();
        self.view(side)
            .take_folder_names(&snapshot.pane(side).folder_names);
        for _ in 0..downs {
            self.view(side).step_suggestion(&place);
        }
    }

    /// Puts the window in one of the states of the design screens, with fixture data. The menu,
    /// dialog and drag screens go through the same code as a real click.
    ///
    /// @param ctx the egui context.
    /// @param screen the design screen number: 2.1 to 2.21.
    /// @return false when the screen is not an SFTP window screen.
    #[cfg(any(test, feature = "design-preview"))]
    pub fn show_screen(&mut self, ctx: &egui::Context, screen: &str) -> bool {
        self.show_queue_screen(ctx, screen)
            || self.show_connection_screen(screen)
            || self.show_menu_screen(ctx, screen)
            || self.show_dialog_screen(screen)
    }

    /// The screens that show the Queue tab (and the close warning).
    ///
    /// @param ctx the egui context.
    /// @param screen the design screen number.
    /// @return false when the screen is not one of them.
    #[cfg(any(test, feature = "design-preview"))]
    fn show_queue_screen(&mut self, ctx: &egui::Context, screen: &str) -> bool {
        match screen {
            "2.1b" => {
                let (rows, summary) = fixtures::queue_2_1b(false);
                self.show_fixture_queue(rows, summary);
                self.queue_follow.stop();
            }
            "2.1c" => {
                let (rows, summary) = fixtures::queue_2_1b(false);
                self.show_fixture_queue(rows, summary);
                self.bottom_tab = BottomTab::Log;
            }
            "2.1f" => {
                let (rows, summary) = fixtures::queue_2_1f();
                self.show_fixture_queue(rows, summary);
                self.queue_follow.stop();
            }
            "2.1g" => {
                let (rows, summary) = fixtures::queue_2_1g();
                self.show_fixture_queue(rows, summary);
            }
            "2.1i" => {
                let (rows, summary) = fixtures::queue_2_1i();
                self.show_fixture_queue(rows, summary);
            }
            "2.1h" => {
                let (rows, summary) = fixtures::queue_2_1h();
                let restored = rows.len();
                self.show_fixture_queue(rows, summary);
                self.edit_snapshot(move |snapshot| snapshot.restored = restored);
            }
            "2.2" => {
                let (rows, summary) = fixtures::queue_2_1b(false);
                self.show_fixture_queue(rows, summary);
                self.edit_snapshot(|snapshot| {
                    snapshot.file_exists = Some(fixtures::file_exists_question(Direction::Upload));
                });
            }
            "2.2b" => {
                let (rows, summary) = fixtures::queue_2_1f();
                self.show_fixture_queue(rows, summary);
                self.queue_follow.stop();
                self.edit_snapshot(|snapshot| {
                    snapshot.edit_changed = Some(fixtures::edit_changed_question());
                });
                self.follow_edit_changed();
            }
            "2.19" => {
                let (rows, summary) = fixtures::queue_2_19();
                self.show_fixture_queue(rows, summary);
            }
            "2.22" => {
                let (rows, summary) = fixtures::queue_2_22();
                self.show_fixture_queue(rows, summary);
            }
            "2.21" => {
                let (rows, summary) = fixtures::queue_2_21();
                self.show_fixture_queue(rows, summary);
                // index.php and robots.txt of the server are cut and wait for a paste.
                self.select_remote_rows(&[6, 7]);
                self.cut_or_copy(Side::Remote, true);
                self.remote.select_only(None);
                self.active_side = Side::Local;
            }
            // The three selected photos are copied.
            "2.21b" => self.cut_or_copy(Side::Local, false),
            "2.10" => {
                let (rows, summary) = fixtures::queue_2_1f();
                self.show_fixture_queue(rows, summary);
                self.queue_follow.stop();
                // The mockup adds two running compress or extract jobs to the close warning.
                self.edit_snapshot(|snapshot| snapshot.busy.archives = 2);
                self.allow_close(ctx);
            }
            _ => return false,
        }
        true
    }

    /// The screens of the connection states, prompts and error banners.
    ///
    /// @param screen the design screen number.
    /// @return false when the screen is not one of them.
    #[cfg(any(test, feature = "design-preview"))]
    fn show_connection_screen(&mut self, screen: &str) -> bool {
        let saved = "SHA256:q3VtR0hN6l1yW8cKsB2fJ5eD0aTgUu4oMiPz8X9w";
        let lost_at = "12:41".to_owned();
        let reason = "Connection reset by peer.".to_owned();
        let prompt = |prompt: Prompt| {
            move |snapshot: &mut SftpSnapshot| {
                snapshot.connection = ConnectionState::Connecting;
                snapshot.prompt = Some(OpenPrompt { serial: 1, prompt });
            }
        };
        match screen {
            "2.1d" => self.edit_snapshot(|snapshot| {
                snapshot.connection = ConnectionState::Failed {
                    reason: "Login failed: the server did not accept the key servers_ed25519 or the password.".to_owned(),
                };
            }),
            "2.1e" => self.edit_snapshot(|snapshot| {
                snapshot.show_error("Could not delete logs.", "Permission denied.");
            }),
            "2.3" => self.edit_snapshot(prompt(Prompt::HostKeyNew {
                hop: "web-01".to_owned(),
                host: "web-01.example.com:22".to_owned(),
                key_type: "ED25519".to_owned(),
                fingerprint: saved.to_owned(),
            })),
            "2.3b" => self.edit_snapshot(prompt(Prompt::HostKeyChanged {
                hop: "web-01".to_owned(),
                host: "web-01.example.com:22".to_owned(),
                key_type: "ED25519".to_owned(),
                saved_fingerprint: saved.to_owned(),
                fingerprint: "SHA256:H7nLw2QeR9sTzY0vXc3bK8pMaJ1uGd6fE4iO5lNq".to_owned(),
            })),
            "2.4" => {
                self.edit_snapshot(|snapshot| {
                    "backup@10.0.4.17:22".clone_into(&mut snapshot.address);
                    prompt(Prompt::Password {
                        target: "backup@10.0.4.17".to_owned(),
                        wrong: false,
                        can_remember: true,
                    })(snapshot);
                });
                // Sample text so the dots show; not a real password.
                "sample-pw!".clone_into(&mut self.password);
            }
            "2.5" | "2.5b" => {
                let (rows, summary) = fixtures::queue_2_1b(true);
                self.show_fixture_queue(rows, summary);
                let reconnecting = screen == "2.5b";
                self.edit_snapshot(move |snapshot| {
                    snapshot.connection = if reconnecting {
                        ConnectionState::Reconnecting {
                            lost_at,
                            reason,
                            attempt: 2,
                            attempts: 5,
                            next_attempt_at: Some(
                                Instant::now() + std::time::Duration::from_millis(3_500),
                            ),
                        }
                    } else {
                        ConnectionState::Disconnected {
                            lost_at,
                            reason,
                            attempts: 5,
                        }
                    };
                });
            }
            _ => return false,
        }
        true
    }

    /// The screens of the row menus, the other menus and the drag.
    ///
    /// @param ctx the egui context.
    /// @param screen the design screen number.
    /// @return false when the screen is not one of them.
    #[cfg(any(test, feature = "design-preview"))]
    fn show_menu_screen(&mut self, ctx: &egui::Context, screen: &str) -> bool {
        match screen {
            "2.6" => self.open_context_menu(ctx, Side::Local, Some(4), Pos2::new(236.0, 143.0)),
            "2.6b" => self.open_context_menu(ctx, Side::Remote, None, Pos2::new(760.0, 281.0)),
            // Under the drive box, which sits after the Bookmarks button (milestone 9).
            "2.6c" => self.open_drive_menu(ctx, Pos2::new(122.0, 102.0)),
            // The remote Bookmarks list under its button; /var/www/shop is bookmarked.
            "2.13" => self.open_bookmarks_menu(ctx, Side::Remote, Pos2::new(632.0, 104.0)),
            // A path typed in the remote bar: the folders of /var/www/shop, "html" chosen.
            "2.14" => self.show_typed_path(Side::Remote, "/var/www/shop/", 2),
            // Tab moved the keyboard to the remote pane: the local selection turns grey.
            "2.15" => {
                self.local.cursor = Some(5);
                self.local_view.show_cursor = true;
                self.select_remote_rows(&[5]);
                self.remote_view.show_cursor = true;
                self.active_side = Side::Remote;
            }
            "2.6d" => self.open_context_menu(ctx, Side::Remote, Some(5), Pos2::new(760.0, 99.0)),
            // A server archive: the menu with Extract here and Extract to… (milestone 12).
            "2.16" => {
                self.show_remote_archive();
                let row = self.remote.cursor;
                self.open_context_menu(ctx, Side::Remote, row, Pos2::new(760.0, 99.0));
            }
            "2.11" => {
                self.select_remote_rows(&[6]);
                self.open_context_menu(ctx, Side::Remote, Some(6), Pos2::new(760.0, 344.0));
            }
            "2.9" => self.start_drag(Side::Local, Some(Pos2::new(760.0, 312.0))),
            _ => return false,
        }
        true
    }

    /// The screens of the dialogs.
    ///
    /// @param screen the design screen number.
    /// @return false when the screen is not one of them.
    #[cfg(any(test, feature = "design-preview"))]
    fn show_dialog_screen(&mut self, screen: &str) -> bool {
        match screen {
            "2.1" => {}
            "2.17" => self.show_compress(Side::Local),
            // index.php and robots.txt of /var/www/shop are copied and pasted into
            // /var/www/backup, which has them already.
            "2.20" => {
                self.select_remote_rows(&[6, 7]);
                self.cut_or_copy(Side::Remote, false);
                // A third item that the backup folder does not have.
                if let Some(mut content) = self.clip.clipboard().content() {
                    if let PasteItems::Remote { names, .. } = &mut content.items {
                        names.push("styles.css".to_owned());
                    }
                    self.clip.clipboard().set(content);
                }
                self.remote.select_only(None);
                self.remote.path = vec!["var".to_owned(), "www".to_owned(), "backup".to_owned()];
                self.paste(Side::Remote);
            }
            // The server has no zip, and the typed name is taken.
            "2.17b" => {
                self.show_remote_archive();
                self.edit_snapshot(|snapshot| {
                    snapshot.archive_tools = ArchiveTools::Found(ToolSet {
                        zip: false,
                        ..ToolSet::all()
                    });
                });
                self.select_remote_rows(&[0]);
                self.active_side = Side::Remote;
                self.show_compress(Side::Remote);
                if let Some(ArchiveDialog::Compress(dialog)) = self.archive.as_mut() {
                    dialog.type_name(REMOTE_ARCHIVE);
                }
            }
            "2.18" => {
                self.show_remote_archive();
                self.show_extract_to(Side::Remote);
            }
            "2.7" => self.show_delete(Side::Local),
            // logs and uploads (folders) and index.php of the server.
            "2.7b" => {
                self.select_remote_rows(&[1, 2, 6]);
                self.show_delete(Side::Remote);
            }
            "2.12" => {
                self.select_remote_rows(&[6]);
                self.show_permissions();
            }
            "2.12b" => {
                self.select_remote_rows(&[0, 2, 6]);
                self.show_permissions();
                // The mockup shows the folder part after the box was ticked.
                if let Some(dialog) = self.permissions.as_mut() {
                    dialog.set_inside(true);
                }
            }
            "2.12c" => self.edit_snapshot(|snapshot| {
                snapshot.remote.busy = true;
                snapshot.permissions = Some(ChmodProgress {
                    done: 340,
                    total: 1204,
                    more: true,
                });
            }),
            "2.8" => {
                self.local.press(Some(3), false, false);
                self.local.release(Some(3), false);
                self.local.cursor = Some(3);
                self.show_rename(Side::Local);
            }
            _ => return false,
        }
        true
    }

    /// Gives the state of the open Permissions dialog (tests).
    ///
    /// @return the dialog, or None.
    #[cfg(test)]
    pub fn permissions_state(&self) -> Option<&PermissionsDialog> {
        self.permissions.as_ref()
    }

    /// Gives the open dialog (tests).
    ///
    /// @return the dialog, or None.
    #[cfg(test)]
    pub fn dialog(&self) -> Option<SftpDialog> {
        self.dialog
    }

    /// Gives the open Compress or Extract to… dialog (tests).
    ///
    /// @return the dialog, or None.
    #[cfg(test)]
    pub fn archive_state(&self) -> Option<&ArchiveDialog> {
        self.archive.as_ref()
    }

    /// Gives the file-exists dialog's choice and the "same for the others" box (tests).
    ///
    /// @return the chosen option and the box.
    #[cfg(test)]
    pub fn conflict_answer(&self) -> (ClashAnswer, bool) {
        (self.conflict_choice, self.conflict_same)
    }

    /// Puts the pointer at a fixed screen point instead of reading it with `GetCursorPos`, as
    /// files dragged in from Explorer would have it (tests).
    ///
    /// @param pointer the point in physical screen pixels, or None for none.
    #[cfg(test)]
    pub fn set_screen_pointer(&mut self, pointer: Option<(i32, i32)>) {
        self.fixed_screen_pointer = pointer;
    }

    /// Gives the drop target text drawn last frame for files from Explorer (tests).
    ///
    /// @return the text, or None when no target was drawn.
    #[cfg(test)]
    pub fn explorer_hint(&self) -> Option<&str> {
        self.explorer_hint.as_deref()
    }

    /// Tells whether rows are being dragged (tests).
    ///
    /// @return true during a drag.
    #[cfg(test)]
    pub fn drag_active(&self) -> bool {
        self.drag.is_some()
    }

    /// Lets remote rows be dragged out to Explorer, with the marker made in a temp folder.
    /// Real windows get this PenSSH's temp folder when they connect; the design preview uses
    /// the user's temp folder.
    ///
    /// @param temp the folder to make the marker in.
    #[cfg(any(test, feature = "design-preview"))]
    pub fn allow_drag_out(&mut self, temp: PathBuf) {
        self.drag_temp = Some(temp);
    }

    /// Puts a stand-in for Explorer in place of the real shell (tests).
    ///
    /// @param shell the stand-in.
    #[cfg(test)]
    pub fn set_shell(&mut self, shell: Box<dyn Shell>) {
        self.shell = shell;
    }

    /// Sets what the folder picker answers (tests).
    ///
    /// @param folder the picked folder, or None for Cancel.
    #[cfg(test)]
    pub fn set_picked_folder(&mut self, folder: Option<PathBuf>) {
        self.picked_folder = folder;
    }

    /// Tells how often the folder picker opened (tests).
    ///
    /// @return the count.
    #[cfg(test)]
    pub fn pickers_opened(&self) -> usize {
        self.pickers_opened
    }
    /// Tells whether core is still looking for the folder of a drop on Explorer (tests).
    ///
    /// @return true while the answer has not been taken.
    #[cfg(test)]
    pub fn drop_lookup_pending(&self) -> bool {
        self.drop_lookup.is_some()
    }

    /// Tells whether the user answered Close window in the 2.10 dialog (tests).
    ///
    /// @return true after that answer.
    #[cfg(test)]
    pub fn close_confirmed(&self) -> bool {
        self.close_confirmed
    }

    /// Gives the tab shown in the bottom panel (tests).
    ///
    /// @return the tab.
    #[cfg(test)]
    pub fn bottom_tab(&self) -> BottomTab {
        self.bottom_tab
    }

    /// Changes the fixture snapshot and takes it over at once (tests).
    ///
    /// @param change what to change.
    #[cfg(test)]
    pub fn change_snapshot(&mut self, change: impl FnOnce(&mut SftpSnapshot)) {
        self.edit_snapshot(change);
    }

    /// Changes the fixture snapshot on core's side only, as core does while the window is not
    /// drawn; the window takes it at its next `sync` (tests).
    ///
    /// @param change what to change.
    #[cfg(test)]
    pub fn change_core_snapshot(&mut self, change: impl FnOnce(&mut SftpSnapshot)) {
        self.handle.edit_fixed(change);
    }

    /// Gives a pane (tests).
    ///
    /// @param side the pane.
    /// @return the pane.
    #[cfg(test)]
    pub fn pane_state(&self, side: Side) -> &Pane {
        self.pane_of(side)
    }

    /// Gives the text of a pane's address bar while it is edited (tests).
    ///
    /// @param side the pane.
    /// @return the text, or None when the bar is not edited.
    #[cfg(test)]
    pub fn path_edit(&self, side: Side) -> Option<String> {
        let view = if side.is_local() {
            &self.local_view
        } else {
            &self.remote_view
        };
        view.editing_path().map(str::to_owned)
    }

    /// Gives the lines of a pane's suggestion list while it shows, and the chosen one (tests).
    ///
    /// @param side the pane.
    /// @return the folder names (empty when the list does not show) and the chosen index.
    #[cfg(test)]
    pub fn suggestion_lines(&self, side: Side) -> (Vec<String>, Option<usize>) {
        let (view, pane) = if side.is_local() {
            (&self.local_view, &self.local)
        } else {
            (&self.remote_view, &self.remote)
        };
        view.suggestion_lines(pane)
    }

    /// Gives where a pane was drawn last (tests).
    ///
    /// @param side the pane.
    /// @return the pane's rectangle.
    #[cfg(test)]
    pub fn pane_rect(&self, side: Side) -> Rect {
        if side.is_local() {
            self.local_view.rect
        } else {
            self.remote_view.rect
        }
    }

    /// Tells whether a quiet listing waits for a pane (tests).
    ///
    /// @param side the pane.
    /// @return true when one is held.
    #[cfg(test)]
    pub fn has_held_listing(&self, side: Side) -> bool {
        self.held[usize::from(!side.is_local())].is_some()
    }

    /// Tells whether a pane will scroll its cursor into view at its next frame (tests).
    ///
    /// @param side the pane.
    /// @return true when a scroll is waiting.
    #[cfg(test)]
    pub fn scroll_pending(&self, side: Side) -> bool {
        if side.is_local() {
            self.local_view.scroll_to_cursor
        } else {
            self.remote_view.scroll_to_cursor
        }
    }

    /// Gives the snapshot shown (tests).
    ///
    /// @return the snapshot.
    #[cfg(test)]
    pub fn snapshot(&self) -> &SftpSnapshot {
        &self.snapshot
    }

    /// Tells whether the Password box is empty (tests).
    ///
    /// @return true when nothing typed is kept.
    #[cfg(test)]
    pub fn password_is_empty(&self) -> bool {
        self.password.is_empty()
    }

    /// Tells whether a menu is open (tests).
    ///
    /// @return true when one is open.
    #[cfg(test)]
    pub fn menu_open(&self) -> bool {
        self.menu.is_some()
    }

    /// What waits on the clipboard (tests).
    ///
    /// @return the count and kind, or None when nothing waits.
    #[cfg(test)]
    pub fn clipboard_summary(&self) -> Option<crate::sftp::clipboard::Summary> {
        self.clip.clipboard().summary()
    }

    /// The option chosen in the open items-already-exist question (tests).
    ///
    /// @return the option, or None when the question is not open.
    #[cfg(test)]
    pub fn paste_choice(&self) -> Option<penssh_core::paste::ClashChoice> {
        self.paste_clash.as_ref().map(|question| question.choice)
    }

    /// Gives the store of the window's bookmarks (tests fill it).
    ///
    /// @return the store, or None.
    #[cfg(test)]
    pub fn places_store(&self) -> Option<&Places> {
        self.handle.places()
    }
}
