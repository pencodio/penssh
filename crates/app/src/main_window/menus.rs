// Design screens: 1.1, 1.1l, 1.4, 1.4b (menu bar and About), 2.6c (the drop-down lists look
// alike).

//! The menu bar of the main window (File, Help), its menu items and the About dialog.

use super::{
    Badge, Button, Head, Icon, LockAfter, MainAction, MainDialog, MainWindow, Menu, MenuItem,
    MenuOutcome, OpenList, Pos2, Rect, Sense, TerminalKind, Ui, Vec2, config_open, dialog, egui,
    file_menu, help_menu, pen, theme,
};

pub(super) fn help_menu_items() -> Vec<MenuItem> {
    vec![
        MenuItem::new("Check for updates…", "", Some(Icon::Download)),
        MenuItem::new("About PenSSH", "", Some(Icon::Info)),
    ]
}

impl MainWindow {
    // ------------------------------------------------------------------ menu bar

    /// Draws the menu bar (File, Help).
    ///
    /// @param ui the window.
    /// @param rect the bar.
    pub(super) fn menu_bar(&mut self, ui: &mut Ui, rect: Rect) {
        let theme = theme();
        ui.painter().rect_filled(rect, 0.0, theme.surface);
        pen::hline(
            ui,
            rect.left(),
            rect.right(),
            rect.bottom() - 1.0,
            theme.line,
        );
        let mut x = rect.left() + 6.0;
        for (name, list) in [("File", OpenList::File), ("Help", OpenList::Help)] {
            let galley = ui
                .painter()
                .layout_no_wrap(name.to_owned(), theme.body(13.0), theme.ink);
            let item = Rect::from_min_size(
                Pos2::new(x, rect.top() + 3.0),
                Vec2::new(galley.size().x + 18.0, rect.height() - 7.0),
            );
            let response = ui.interact(item, ui.scope_id().with(("menubar", name)), Sense::click());
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
            let open = self.menu.as_ref().is_some_and(|(open, _)| *open == list);
            if open || response.hovered() {
                ui.painter().rect_filled(item, 5.0, theme.chip);
            }
            ui.painter().galley(
                Pos2::new(item.left() + 9.0, item.center().y - galley.size().y / 2.0),
                galley,
                theme.ink,
            );
            if response.clicked() {
                let items = match list {
                    OpenList::File => self.file_menu_items(),
                    _ => help_menu_items(),
                };
                self.menu = Some((
                    list,
                    Menu::new(
                        ui.ctx(),
                        Pos2::new(item.left(), rect.bottom() + 2.0),
                        200.0,
                        items,
                    ),
                ));
            }
            x = item.right() + 2.0;
        }
    }

    /// The lines of the File menu: New profile, Open SSH config…, Settings…, Program access…, a
    /// separator and Quit. Open SSH config… is off, with its tooltip, while `~/.ssh/config` does not exist.
    ///
    /// @return the lines.
    pub(super) fn file_menu_items(&self) -> Vec<MenuItem> {
        vec![
            MenuItem::new("New profile", "", Some(Icon::Plus)),
            MenuItem::new("Open SSH config…", "", Some(Icon::File))
                .off_when(!self.config.exists, config_open::MISSING_TOOLTIP),
            MenuItem::new("Settings…", "", Some(Icon::Settings)),
            MenuItem::new("Program access…", "", Some(Icon::Shield)),
            MenuItem::separator(),
            MenuItem::new("Quit", "", None),
        ]
    }

    // ------------------------------------------------------------------ dialogs and lists

    /// Draws the About dialog (screen 1.4).
    ///
    /// @param ctx the egui context.
    pub(super) fn about_dialog(&mut self, ctx: &egui::Context) {
        let theme = theme();
        if self.about.poll() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        let mut close = false;
        let head = Head {
            badge: Badge::Logo,
            title: penssh_core::DISPLAY_NAME,
            subtitle: &[],
        };
        let escape = dialog::show(
            ctx,
            pen::id("about-dialog"),
            460.0,
            &head,
            |ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    let version = format!(
                        "Version {} · MIT License · © 2026 trananhmanh89",
                        penssh_core::VERSION
                    );
                    pen::text(ui, &version, theme.body(13.0), theme.ink);
                    pen::text(
                        ui,
                        "An SSH profile manager and two-pane SFTP client for Windows.",
                        theme.body(12.0),
                        theme.muted,
                    );
                });
                pen::note(ui, None, theme.subtle, None, |ui| {
                    pen::wrapped(
                        ui,
                        "Contains code based on e-sh (github.com/Nexetry/e-sh), Copyright (c) 2026 Nexetry, MIT License. \
                         Built with egui (MIT or Apache-2.0). Fonts: Noto Sans, SIL Open Font License 1.1.",
                        theme.body(12.0),
                        theme.ink2,
                    );
                });
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 14.0;
                    let licences =
                        pen::link(ui, "Third-party licences", theme.body(12.0), theme.primary);
                    if licences.clicked() {
                        self.about.open_notices();
                    }
                    let project = pen::link(
                        ui,
                        "github.com/pencodio/penssh",
                        theme.body(12.0),
                        theme.primary,
                    );
                    if project.clicked() {
                        self.about.open_project();
                    }
                });
                if let Some(note) = &self.about.note {
                    pen::note(
                        ui,
                        Some((Icon::Warn, theme.warn_text)),
                        theme.warn_box,
                        None,
                        |ui| {
                            let line = pen::wrapped(ui, note, theme.body(12.0), theme.warn_text);
                            line.widget_info(|| {
                                egui::WidgetInfo::labeled(egui::Role::Label, true, note)
                            });
                        },
                    );
                }
            },
            |ui| {
                dialog::right_side(ui, |ui| {
                    if Button::primary("Close").show(ui).clicked() {
                        close = true;
                    }
                });
            },
        );
        if close || escape {
            self.dialog = None;
            self.about.close();
        }
    }

    /// Draws the open menu or list and carries out a chosen line.
    ///
    /// @param ctx the egui context.
    /// @return what the app has to do, if anything.
    pub(super) fn show_menu(&mut self, ctx: &egui::Context) -> Option<MainAction> {
        let (list, menu) = self.menu.as_ref()?;
        let list = *list;
        match menu.show(ctx, pen::id("main-menu")) {
            MenuOutcome::Open => None,
            MenuOutcome::Closed => {
                self.menu = None;
                self.profile_menu = None;
                None
            }
            MenuOutcome::Chosen(index) => {
                self.menu = None;
                match list {
                    OpenList::LockAfter => {
                        if let Some(choice) = LockAfter::ALL.get(index) {
                            self.settings_dialog.lock_after = *choice;
                        }
                    }
                    OpenList::SettingsTerminal => {
                        if let Some(kind) = TerminalKind::ALL.get(index) {
                            self.settings_dialog.terminal = *kind;
                        }
                    }
                    OpenList::Help => match index {
                        help_menu::CHECK_FOR_UPDATES => self.open_updates(true),
                        _ => self.open_dialog(MainDialog::About),
                    },
                    OpenList::ProfileRow => return self.run_profile_menu(ctx, index),
                    OpenList::File => match index {
                        file_menu::NEW_PROFILE => self.open_new_profile(),
                        file_menu::OPEN_SSH_CONFIG => self.open_ssh_config(),
                        file_menu::SETTINGS => self.open_settings(),
                        file_menu::PROGRAM_ACCESS => self.open_dialog(MainDialog::ProgramAccess),
                        file_menu::QUIT => return Some(MainAction::Quit),
                        _ => {}
                    },
                }
                None
            }
        }
    }
}
