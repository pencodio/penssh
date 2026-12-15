// Design screens: 2.6, 2.6b, 2.6c, 2.6d, 2.11, 2.13, 2.16 (the row, drive and bookmark menus, with
// the Open in terminal line and the Cut, Copy and Paste lines).

//! The menus of the SFTP window: opening the context, drive and bookmarks menus and running the
//! chosen item.

use super::{
    Folder, Icon, ListKind, Menu, MenuAction, MenuItem, MenuOutcome, OpenMenu, Pos2, SftpCommand,
    SftpWindow, Side, egui, pen, places, same_folder,
};

impl SftpWindow {
    // ------------------------------------------------------------------ menus

    /// Opens the right-click menu of a pane (screens 2.6 and 2.6b).
    ///
    /// @param ctx the egui context.
    /// @param side the pane.
    /// @param row the row, or None for the free space.
    /// @param pos where the click was.
    pub(super) fn open_context_menu(
        &mut self,
        ctx: &egui::Context,
        side: Side,
        row: Option<usize>,
        pos: Pos2,
    ) {
        self.active_side = side;
        let on_rows = self.pane(side).select_for_menu(row);
        // Remote lines are off while the connection is down.
        let off = !self.pane_ready(side);
        let (items, actions, width) = if on_rows {
            let (items, actions) = self.row_menu_lines(side, off);
            (items, actions, 236.0)
        } else {
            let (items, actions) = self.empty_menu_lines(side, off);
            (items, actions, 220.0)
        };
        self.menu = Some(OpenMenu {
            menu: Menu::new(ctx, pos, width, items),
            side,
            actions,
            bookmarks: false,
            context: true,
        });
    }

    /// The lines of the menu of rows: Open, the transfer, Compress…, Rename, Delete and the rest.
    ///
    /// @param side the pane.
    /// @param off true while the lines that need the server are off.
    /// @return the lines and what each does.
    fn row_menu_lines(&self, side: Side, off: bool) -> (Vec<MenuItem>, Vec<MenuAction>) {
        let (label, icon) = if side.is_local() {
            (
                format!("Upload to {}", self.remote.path_text()),
                Icon::Upload,
            )
        } else {
            (
                format!("Download to {}", self.local.path_text()),
                Icon::Download,
            )
        };
        // The transfer lines are off for the same reasons as the toolbar buttons.
        let blocker = self.transfer_blocker(side);
        let tooltip = blocker.unwrap_or("");
        let (terminal_line, terminal_action) = self.terminal_menu_line(side);
        let mut items = vec![
            MenuItem::new("Open", "Enter", Some(Icon::File)).off_when(off, ""),
            terminal_line,
            MenuItem::new(label, "", Some(icon)).off_when(blocker.is_some(), tooltip),
        ];
        let mut actions = vec![MenuAction::Open, terminal_action, MenuAction::Transfer];
        if side == Side::Remote {
            items.push(
                MenuItem::new("Download to…", "", Some(Icon::Download))
                    .off_when(blocker.is_some(), tooltip),
            );
            actions.push(MenuAction::DownloadTo);
        }
        // Cut, Copy and Paste (screens 2.6, 2.6d, 2.16).
        let paste_off = self.paste_blocker(side);
        items.extend([
            MenuItem::separator(),
            MenuItem::new("Cut", "Ctrl+X", Some(Icon::Cut)).off_when(off, ""),
            MenuItem::new("Copy", "Ctrl+C", Some(Icon::Copy)).off_when(off, ""),
            MenuItem::new("Paste", "Ctrl+V", Some(Icon::Paste))
                .off_when(paste_off.is_some(), paste_off.as_deref().unwrap_or("")),
        ]);
        actions.extend([
            MenuAction::None,
            MenuAction::Cut,
            MenuAction::Copy,
            MenuAction::Paste,
        ]);
        // Compress… and, on archives, Extract here and Extract to… (screens 2.6, 2.16).
        let (archive_items, archive_actions) = self.archive_menu_lines(side);
        items.push(MenuItem::separator());
        actions.push(MenuAction::None);
        items.extend(archive_items);
        actions.extend(archive_actions);
        items.extend([
            MenuItem::separator(),
            MenuItem::new("Rename", "F2", None).off_when(off, ""),
        ]);
        actions.extend([MenuAction::None, MenuAction::Rename]);
        if side == Side::Remote {
            // One permissions change runs at a time (screen 2.11).
            let running = self.snapshot.permissions.is_some();
            let tooltip = if running {
                "A permissions change is running."
            } else {
                ""
            };
            items.push(
                MenuItem::new("Permissions…", "", Some(Icon::Lock))
                    .off_when(off || running, tooltip),
            );
            actions.push(MenuAction::Permissions);
        }
        items.extend([
            MenuItem::new("Copy path", "", None),
            MenuItem::separator(),
            MenuItem {
                danger: true,
                ..MenuItem::new("Delete", "Del", Some(Icon::Trash))
            }
            .off_when(off, ""),
        ]);
        actions.extend([MenuAction::CopyPath, MenuAction::None, MenuAction::Delete]);
        (items, actions)
    }

    /// The lines of the menu of the free space: New folder, Refresh, Up and the rest.
    ///
    /// @param side the pane.
    /// @param off true while the lines that need the server are off.
    /// @return the lines and what each does.
    fn empty_menu_lines(&self, side: Side, off: bool) -> (Vec<MenuItem>, Vec<MenuAction>) {
        let (terminal_line, terminal_action) = self.terminal_menu_line(side);
        let paste_off = self.paste_blocker(side);
        (
            vec![
                MenuItem::new("New folder", "", Some(Icon::NewFolder)).off_when(off, ""),
                MenuItem::new("Paste", "Ctrl+V", Some(Icon::Paste))
                    .off_when(paste_off.is_some(), paste_off.as_deref().unwrap_or("")),
                terminal_line,
                MenuItem::new("Refresh", "F5", Some(Icon::Refresh)).off_when(off, ""),
                MenuItem::new("Up", "Backspace", Some(Icon::Up)).off_when(off, ""),
                MenuItem::separator(),
                MenuItem {
                    checked: self.show_hidden,
                    ..MenuItem::new("Show hidden files", "", None)
                },
            ],
            vec![
                MenuAction::NewFolder,
                MenuAction::Paste,
                terminal_action,
                MenuAction::Refresh,
                MenuAction::Up,
                MenuAction::None,
                MenuAction::ToggleHidden,
            ],
        )
    }

    /// Opens the drive list of the local pane (screen 2.6c).
    ///
    /// @param ctx the egui context.
    /// @param pos the top-left corner of the list.
    pub(super) fn open_drive_menu(&mut self, ctx: &egui::Context, pos: Pos2) {
        let drives = &self.snapshot.drives;
        let items = drives
            .iter()
            .map(|drive| {
                let text = if drive.label.is_empty() {
                    drive.letter.clone()
                } else {
                    format!("{}  {}", drive.letter, drive.label)
                };
                MenuItem {
                    checked: drive.letter == self.local.drive,
                    ..MenuItem::new(text, "", Some(Icon::Server))
                }
            })
            .collect();
        let actions = drives
            .iter()
            .map(|drive| MenuAction::Drive(drive.letter.clone()))
            .collect();
        self.menu = Some(OpenMenu {
            menu: Menu::new(ctx, pos, 180.0, items),
            side: Side::Local,
            actions,
            bookmarks: false,
            context: false,
        });
    }

    /// Tells whether the Bookmarks list of a pane is open.
    ///
    /// @param side the pane.
    /// @return true while it is open.
    pub(super) fn bookmarks_open(&self, side: Side) -> bool {
        self.menu
            .as_ref()
            .is_some_and(|open| open.bookmarks && open.side == side)
    }

    /// Why the Bookmarks button of a pane is off.
    ///
    /// @param side the pane.
    /// @return "Not connected." for the remote pane while the connection is down, else None.
    pub(super) fn bookmarks_off(&self, side: Side) -> Option<&'static str> {
        if (side == Side::Remote && !self.connected()) || self.handle.bookmarks(side).is_none() {
            return Some("Not connected.");
        }
        None
    }

    /// The bookmarks of a pane and whether its folder is one of them.
    ///
    /// @param side the pane.
    /// @return the bookmarks (none when the pane keeps none) and the bookmark of the pane's
    ///   folder, if any.
    pub(super) fn pane_bookmarks(&self, side: Side) -> (Vec<String>, Option<String>) {
        let bookmarks = self.handle.bookmarks(side).unwrap_or_default();
        let pane = self.pane_of(side);
        if !pane.loaded {
            return (bookmarks, None);
        }
        let folder = pane.path_text();
        let current = bookmarks
            .iter()
            .find(|path| same_folder(side, path, &folder))
            .cloned();
        (bookmarks, current)
    }

    /// Opens the Bookmarks list of a pane under its button (screen 2.13).
    ///
    /// @param ctx the egui context.
    /// @param side the pane.
    /// @param pos the top-left corner of the list.
    pub(super) fn open_bookmarks_menu(&mut self, ctx: &egui::Context, side: Side, pos: Pos2) {
        if self.bookmarks_off(side).is_some() {
            return;
        }
        self.active_side = side;
        let (bookmarks, current) = self.pane_bookmarks(side);
        let mut items = Vec::new();
        let mut actions = Vec::new();
        if bookmarks.is_empty() {
            items.push(MenuItem::note("No bookmarks yet."));
            actions.push(MenuAction::None);
        }
        for path in &bookmarks {
            items.push(MenuItem {
                checked: current.as_deref() == Some(path.as_str()),
                tooltip: Some(path.clone()),
                elide_middle: true,
                ..MenuItem::new(path.clone(), "", Some(Icon::Folder))
            });
            actions.push(MenuAction::OpenBookmark(path.clone()));
        }
        // A long list scrolls; the separator and the last line always show.
        let scrolling = items.len();
        items.push(MenuItem::separator());
        actions.push(MenuAction::None);
        let loaded = if side.is_local() {
            self.local.loaded
        } else {
            self.remote.loaded
        };
        let last = if current.is_some() {
            MenuItem::new("Remove this bookmark", "Ctrl+D", Some(Icon::X))
        } else if bookmarks.len() >= places::MAX_BOOKMARKS {
            MenuItem::new("Bookmark this folder", "Ctrl+D", Some(Icon::Bookmark))
                .off_when(true, places::FULL_TEXT)
        } else {
            MenuItem::new("Bookmark this folder", "Ctrl+D", Some(Icon::Bookmark))
        };
        items.push(last.off_when(!loaded, ""));
        actions.push(MenuAction::ToggleBookmark);
        self.menu = Some(OpenMenu {
            menu: Menu::new(ctx, pos, 320.0, items).scrolling(scrolling),
            side,
            actions,
            bookmarks: true,
            context: false,
        });
    }

    /// Bookmarks the folder of a pane, or removes its bookmark ("Bookmark this folder",
    /// "Remove this bookmark", Ctrl+D). Core saves it and logs it.
    ///
    /// @param side the pane.
    pub(super) fn toggle_bookmark(&mut self, side: Side) {
        if self.bookmarks_off(side).is_some() {
            return;
        }
        let pane = self.pane_of(side);
        if !pane.loaded {
            return;
        }
        let (_, current) = self.pane_bookmarks(side);
        let command = match current {
            Some(path) => SftpCommand::Bookmark {
                side,
                path,
                add: false,
            },
            None => SftpCommand::Bookmark {
                side,
                path: pane.path_text(),
                add: true,
            },
        };
        self.handle.send(command);
    }

    /// Opens the folder of a bookmark like a typed path: Back returns; a folder that does not
    /// open keeps the pane where it is and shows the error banner.
    ///
    /// @param side the pane.
    /// @param path the bookmark.
    pub(super) fn open_bookmark(&mut self, side: Side, path: &str) {
        self.active_side = side;
        if let Some(folder) = self.pane(side).typed_target(path) {
            self.list(side, folder, ListKind::Open);
        }
    }

    /// Draws the open menu and carries out a chosen line.
    ///
    /// @param ctx the egui context.
    pub(super) fn show_menu(&mut self, ctx: &egui::Context) {
        let Some(open) = self.menu.as_ref() else {
            return;
        };
        match open
            .menu
            .show(ctx, pen::id(("sftp-menu", self.title.as_str())))
        {
            MenuOutcome::Open => {}
            MenuOutcome::Closed => self.menu = None,
            MenuOutcome::Chosen(index) => {
                let side = open.side;
                let action = open.actions.get(index).cloned().unwrap_or(MenuAction::None);
                self.menu = None;
                self.menu_action(ctx, side, action);
            }
        }
    }

    /// Carries out a menu line.
    ///
    /// @param ctx the egui context.
    /// @param side the pane the menu belongs to.
    /// @param action what to do.
    pub(super) fn menu_action(&mut self, ctx: &egui::Context, side: Side, action: MenuAction) {
        match action {
            MenuAction::None => {}
            MenuAction::Open => {
                if let Some(row) = self.pane(side).cursor {
                    self.open_row(side, row);
                }
            }
            MenuAction::Transfer => self.start_transfer(side, None),
            MenuAction::DownloadTo => self.pick_download_folder(),
            MenuAction::Rename => self.show_rename(side),
            MenuAction::Cut => self.cut_or_copy(side, true),
            MenuAction::Copy => self.cut_or_copy(side, false),
            MenuAction::Paste => self.paste(side),
            MenuAction::OpenInTerminal => self.open_menu_terminal(side),
            MenuAction::Compress => self.show_compress(side),
            MenuAction::ExtractHere => self.extract_here(side),
            MenuAction::ExtractTo => self.show_extract_to(side),
            MenuAction::Permissions => self.show_permissions(),
            MenuAction::CopyPath => self.copy_paths(ctx, side),
            MenuAction::Delete => self.show_delete(side),
            MenuAction::NewFolder => self.show_new_folder(side),
            MenuAction::Refresh => self.refresh(side),
            MenuAction::Up => self.go_up(side),
            MenuAction::ToggleHidden => self.toggle_hidden(),
            MenuAction::Drive(drive) => {
                self.active_side = Side::Local;
                self.list(
                    Side::Local,
                    Folder::local(&drive, Vec::new()),
                    ListKind::Open,
                );
            }
            MenuAction::OpenBookmark(path) => self.open_bookmark(side, &path),
            MenuAction::ToggleBookmark => self.toggle_bookmark(side),
        }
    }
}
