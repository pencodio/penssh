// Design screens: 1.1, 1.1b, 1.1c, 1.2, 1.2b, 1.2c, 1.3, 1.4; its drop-down lists look like 2.6c.

//! The main window: the menu bar, the sidebar, the Hosts and Keys pages, and the profile and
//! About dialogs. The Hosts page and the profile dialogs are in `hosts.rs`.
//!
//! The Hosts page shows the profile store and `~/.ssh/config` from `penssh_core`; the Keys page
//! and the agent card still show fixtures until the agent milestone.

mod hosts;

use std::path::PathBuf;

use eframe::egui::{self, Color32, Key, Pos2, Rect, Sense, Ui, Vec2, text::LayoutJob};
use penssh_core::fixtures::{self, KeyFixture};
use penssh_core::profiles::ssh_config::SshConfig;
use penssh_core::profiles::store::ProfileStore;
use penssh_core::profiles::{FieldErrors, ProfileFields};
use penssh_core::terminal::{TerminalCommand, TerminalKind};

use crate::ui::dialog::{self, Badge, Head};
use crate::ui::icons::Icon;
use crate::ui::menu::{Menu, MenuItem, MenuOutcome, dropdown_box};
use crate::ui::pen::{self, Button, ButtonSize, ChipKind};
use crate::ui::theme::theme;

/// The pages of the sidebar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Hosts,
    Keys,
    Settings,
}

/// The dialog open over the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MainDialog {
    /// New profile or Edit profile (screens 1.2 and 1.2b).
    Profile,
    /// Delete profile confirmation (screen 1.2c), over Edit profile.
    DeleteProfile,
    About,
}

/// Which list or menu is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OpenList {
    File,
    View,
    Help,
    LockAfter,
    Terminal,
}

/// What the window asks the app to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MainAction {
    /// Open an SFTP window for a host (by name).
    OpenSftp(String),
    /// Close the app.
    Quit,
}

/// Where the window's data comes from.
#[derive(Debug, Clone)]
enum Source {
    /// The fixtures of the design screens: nothing is read, written or started.
    #[cfg_attr(
        not(any(test, feature = "design-preview")),
        expect(
            dead_code,
            reason = "only the design preview and the tests show fixtures"
        )
    )]
    Fixtures,
    /// The real files of the user.
    Files {
        /// `~/.ssh/config`, or None when the user folder is unknown.
        config_file: Option<PathBuf>,
        /// `~/.ssh`, where relative `Include` paths start.
        ssh_dir: PathBuf,
    },
}

/// An error shown in the banner of the Hosts page (screen 1.1c).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Banner {
    /// The bold first sentence.
    pub title: String,
    /// The rest.
    pub detail: String,
}

/// The state of the profile dialog.
#[derive(Debug, Clone, Default)]
pub struct ProfileDialog {
    /// The id of the profile being edited, or None for a new profile.
    pub editing: Option<String>,
    pub fields: ProfileFields,
    /// The messages from the last Save.
    pub errors: FieldErrors,
    /// Why the last Save could not write the file.
    pub save_error: Option<String>,
}

/// The lock times offered on the Keys page.
const LOCK_TIMES: [&str; 4] = ["15 minutes", "1 hour", "4 hours", "Never"];

/// How often the profile store and `~/.ssh/config` are checked for changes, in seconds.
const FILE_CHECK_SECONDS: f64 = 2.0;

/// Everything the main window shows.
pub struct MainWindow {
    pub page: Page,
    pub dialog: Option<MainDialog>,
    source: Source,
    pub store: ProfileStore,
    pub config: SshConfig,
    keys: Vec<KeyFixture>,
    /// The terminal of config hosts and new profiles.
    default_terminal: TerminalKind,
    /// The selected profile, by id.
    pub selected: Option<String>,
    pub search: String,
    pub profile: ProfileDialog,
    pub banner: Option<Banner>,
    pub lock_after: String,
    /// The open list or menu, and where.
    menu: Option<(OpenList, Menu)>,
    /// Put the keyboard in the search box next frame.
    pub focus_search: bool,
    /// The dialog's first field gets the keyboard when the dialog opens.
    focus_dialog: bool,
    /// When the files were last checked for changes (egui time, seconds).
    last_file_check: f64,
    /// Terminals asked for while showing fixtures, which start nothing (for tests).
    pub launched: Vec<TerminalCommand>,
}

impl MainWindow {
    /// The main window with the fixture data, as on screen 1.1.
    ///
    /// @return the window state.
    #[cfg(any(test, feature = "design-preview"))]
    pub fn with_fixtures() -> MainWindow {
        let store = ProfileStore::in_memory(fixtures::profiles());
        let config = SshConfig::from_hosts(fixtures::config_hosts());
        let selected = store.profiles().first().map(|profile| profile.id.clone());
        MainWindow::new(
            Source::Fixtures,
            store,
            config,
            TerminalKind::WindowsTerminal,
            selected,
        )
    }

    /// The main window with the user's profiles and `~/.ssh/config`.
    ///
    /// @return the window state; problems reading the files show in the banner.
    pub fn load() -> MainWindow {
        let home = penssh_core::paths::home_dir();
        let ssh_dir = penssh_core::paths::ssh_dir().unwrap_or_default();
        let config_file = penssh_core::paths::ssh_config_file();
        let store = match penssh_core::paths::profiles_file() {
            Some(path) => ProfileStore::open(path),
            None => ProfileStore::in_memory(Vec::new()),
        };
        let config = match config_file.as_deref() {
            Some(path) => SshConfig::load(path, &ssh_dir, home.as_deref()),
            None => SshConfig::default(),
        };
        let source = Source::Files {
            config_file,
            ssh_dir,
        };
        let terminal = penssh_core::terminal::default_terminal();
        let mut window = MainWindow::new(source, store, config, terminal, None);
        window.show_file_errors();
        window
    }

    /// Builds the window state.
    ///
    /// @param source where the data comes from.
    /// @param store the profiles.
    /// @param config the hosts of `~/.ssh/config`.
    /// @param default_terminal the terminal of config hosts and new profiles.
    /// @param selected the selected profile id.
    /// @return the window state.
    fn new(
        source: Source,
        store: ProfileStore,
        config: SshConfig,
        default_terminal: TerminalKind,
        selected: Option<String>,
    ) -> MainWindow {
        MainWindow {
            page: Page::Hosts,
            dialog: None,
            source,
            store,
            config,
            keys: fixtures::keys(),
            default_terminal,
            selected,
            search: String::new(),
            profile: ProfileDialog::default(),
            banner: None,
            lock_after: "1 hour".to_owned(),
            menu: None,
            focus_search: false,
            focus_dialog: false,
            last_file_check: 0.0,
            launched: Vec::new(),
        }
    }

    /// Opens a dialog.
    ///
    /// @param dialog the dialog.
    pub fn open_dialog(&mut self, dialog: MainDialog) {
        self.dialog = Some(dialog);
        self.focus_dialog = true;
    }

    /// Puts the window in the state of a design screen.
    ///
    /// @param screen the screen number: 1.1 to 1.4.
    /// @return false when it is not a main window screen.
    #[cfg(any(test, feature = "design-preview"))]
    pub fn show_screen(&mut self, screen: &str) -> bool {
        match screen {
            "1.1" => {}
            "1.1b" => "st".clone_into(&mut self.search),
            "1.1c" => {
                self.banner = Some(Banner {
                    title: "Could not open a terminal for web-01.".to_owned(),
                    detail: penssh_core::terminal::TerminalError::NotFound {
                        terminal: TerminalKind::WindowsTerminal.label(),
                        program: TerminalKind::WindowsTerminal.program(),
                    }
                    .to_string(),
                });
            }
            "1.2" => {
                self.open_edit_profile(1);
                // The mockup keeps the first profile selected behind the dialog.
                self.selected = self
                    .store
                    .profiles()
                    .first()
                    .map(|profile| profile.id.clone());
            }
            "1.2b" => {
                self.open_new_profile();
                let fields = &mut self.profile.fields;
                "web-02".clone_into(&mut fields.name);
                "22x".clone_into(&mut fields.port);
                "deploy".clone_into(&mut fields.user);
                "~/.ssh/servers_ed25519".clone_into(&mut fields.key_file);
                self.save_profile();
            }
            "1.2c" => {
                self.open_edit_profile(0);
                self.open_dialog(MainDialog::DeleteProfile);
            }
            "1.3" => self.page = Page::Keys,
            "1.4" => self.open_dialog(MainDialog::About),
            _ => return false,
        }
        true
    }

    /// Draws the window and handles its input.
    ///
    /// @param ui the whole window.
    /// @return what the app has to do, if anything.
    pub fn show(&mut self, ui: &mut Ui) -> Option<MainAction> {
        let theme = theme();
        let whole = ui.max_rect();
        ui.painter().rect_filled(whole, 0.0, theme.paper);
        let mut action = None;
        self.check_files(ui.ctx());

        if self.dialog.is_none() && self.menu.is_none() {
            let (find, escape) = ui.input_mut(|input| {
                (
                    input.consume_key(egui::Modifiers::COMMAND, Key::F),
                    input.key_pressed(Key::Escape),
                )
            });
            if find && self.page == Page::Hosts {
                self.focus_search = true;
            }
            if escape && !self.search.is_empty() {
                self.search.clear();
            }
        }

        let menubar = Rect::from_min_size(whole.min, Vec2::new(whole.width(), 28.0));
        self.menu_bar(ui, menubar);
        let nav = Rect::from_min_max(
            Pos2::new(whole.left(), menubar.bottom()),
            Pos2::new(whole.left() + theme.sidebar_width, whole.bottom()),
        );
        self.sidebar(ui, nav);
        let main = Rect::from_min_max(Pos2::new(nav.right(), menubar.bottom()), whole.max);
        match self.page {
            Page::Hosts => {
                if let Some(open) = self.hosts_page(ui, main) {
                    action = Some(open);
                }
            }
            Page::Keys => self.keys_page(ui, main),
            Page::Settings => settings_page(ui, main),
        }

        match self.dialog {
            Some(MainDialog::Profile) => self.profile_dialog(ui.ctx()),
            Some(MainDialog::DeleteProfile) => self.delete_profile_dialog(ui.ctx()),
            Some(MainDialog::About) => self.about_dialog(ui.ctx()),
            None => {}
        }
        if let Some(menu_action) = self.show_menu(ui.ctx()) {
            action = Some(menu_action);
        }
        action
    }

    /// Reads the profile store and `~/.ssh/config` again when they changed on disk. Runs every
    /// two seconds, also while nothing else happens.
    ///
    /// @param ctx the egui context.
    fn check_files(&mut self, ctx: &egui::Context) {
        if matches!(self.source, Source::Fixtures) {
            return;
        }
        let now = ctx.input(|input| input.time);
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(FILE_CHECK_SECONDS));
        if now - self.last_file_check < FILE_CHECK_SECONDS {
            return;
        }
        self.last_file_check = now;
        let profiles_changed = self.store.reload_if_changed();
        let config_changed = self.config.changed();
        if config_changed {
            self.read_config();
        }
        if profiles_changed || config_changed {
            self.show_file_errors();
        }
    }

    /// Reads `~/.ssh/config` again (Reload ssh config, or a change on disk).
    fn read_config(&mut self) {
        let Source::Files {
            config_file: Some(path),
            ssh_dir,
        } = &self.source
        else {
            return;
        };
        let home = penssh_core::paths::home_dir();
        let config = SshConfig::load(path, ssh_dir, home.as_deref());
        // A file that cannot be read keeps the hosts read before.
        if config.error.is_some() && config.hosts.is_empty() {
            self.config.error = config.error;
        } else {
            self.config = config;
        }
    }

    /// Reads both files again now (Reload ssh config).
    fn reload_files(&mut self) {
        if matches!(self.source, Source::Fixtures) {
            return;
        }
        self.store.reload_if_changed();
        self.read_config();
        self.show_file_errors();
    }

    /// Puts a read error of the profile store or `~/.ssh/config` in the banner.
    fn show_file_errors(&mut self) {
        if let Some(error) = self.store.load_error() {
            self.banner = Some(Banner {
                title: "Your profiles could not be read.".to_owned(),
                detail: error.to_string(),
            });
        } else if let Some(error) = self.config.error.as_ref() {
            self.banner = Some(Banner {
                title: "~/.ssh/config could not be read completely.".to_owned(),
                detail: error.clone(),
            });
        }
    }

    // ------------------------------------------------------------------ menu bar and sidebar

    /// Draws the menu bar (File, View, Help).
    ///
    /// @param ui the window.
    /// @param rect the bar.
    fn menu_bar(&mut self, ui: &mut Ui, rect: Rect) {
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
        for (name, list) in [
            ("File", OpenList::File),
            ("View", OpenList::View),
            ("Help", OpenList::Help),
        ] {
            let galley = ui
                .painter()
                .layout_no_wrap(name.to_owned(), theme.body(13.0), theme.ink);
            let item = Rect::from_min_size(
                Pos2::new(x, rect.top() + 3.0),
                Vec2::new(galley.size().x + 18.0, rect.height() - 7.0),
            );
            let response = ui.interact(item, ui.scope_id().with(("menubar", name)), Sense::click());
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
                    OpenList::File => vec![
                        MenuItem::new("New profile", "", Some(Icon::Plus)),
                        MenuItem::new("Reload ssh config", "", Some(Icon::Refresh)),
                        MenuItem::separator(),
                        MenuItem::new("Quit", "", None),
                    ],
                    OpenList::View => vec![
                        MenuItem {
                            checked: self.page == Page::Hosts,
                            ..MenuItem::new("Hosts", "", None)
                        },
                        MenuItem {
                            checked: self.page == Page::Keys,
                            ..MenuItem::new("Keys", "", None)
                        },
                        MenuItem {
                            checked: self.page == Page::Settings,
                            ..MenuItem::new("Settings", "", None)
                        },
                    ],
                    _ => vec![MenuItem::new("About PenSSH", "", Some(Icon::Info))],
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

    /// Draws the sidebar: logo, pages and the agent card.
    ///
    /// @param ui the window.
    /// @param rect the sidebar.
    fn sidebar(&mut self, ui: &mut Ui, rect: Rect) {
        let theme = theme();
        ui.painter().rect_filled(rect, 0.0, theme.hover);
        ui.painter().line_segment(
            [
                Pos2::new(rect.right() - 0.5, rect.top()),
                Pos2::new(rect.right() - 0.5, rect.bottom()),
            ],
            theme.line_stroke(),
        );
        let inner = rect.shrink2(Vec2::new(10.0, 14.0));
        let logo = Rect::from_min_size(
            Pos2::new(inner.left() + 6.0, inner.top()),
            Vec2::splat(28.0),
        );
        egui::Image::new(crate::ui::icons::logo()).paint_at(ui, logo);
        pen::paint_text(
            ui,
            Pos2::new(logo.right() + 10.0, logo.center().y),
            penssh_core::DISPLAY_NAME,
            theme.bold(18.0),
            theme.ink,
        );

        let mut y = logo.bottom() + 14.0;
        let pages = [
            (
                Page::Hosts,
                Icon::Server,
                "Hosts",
                (self.store.profiles().len() + self.config.hosts.len()).to_string(),
            ),
            (Page::Keys, Icon::Key, "Keys", self.keys.len().to_string()),
            (Page::Settings, Icon::Settings, "Settings", String::new()),
        ];
        for (page, icon, label, count) in pages {
            let item =
                Rect::from_min_size(Pos2::new(inner.left(), y), Vec2::new(inner.width(), 32.0));
            let response = ui.interact(item, ui.scope_id().with(("nav", label)), Sense::click());
            let on = self.page == page;
            let (fill, color) = if on {
                (theme.primary_tint, theme.primary_dark)
            } else if response.hovered() {
                (theme.chip, theme.ink2)
            } else {
                (Color32::TRANSPARENT, theme.ink2)
            };
            ui.painter()
                .rect_filled(item, theme.corner(theme.radius_control), fill);
            icon.paint(
                ui,
                Rect::from_center_size(
                    Pos2::new(item.left() + 18.0, item.center().y),
                    Vec2::splat(16.0),
                ),
                color,
            );
            pen::paint_text(
                ui,
                Pos2::new(item.left() + 36.0, item.center().y),
                label,
                theme.body(13.0),
                color,
            );
            if !count.is_empty() {
                ui.painter().text(
                    Pos2::new(item.right() - 10.0, item.center().y),
                    egui::Align2::RIGHT_CENTER,
                    count,
                    theme.body(11.0),
                    theme.muted,
                );
            }
            if response.clicked() {
                self.page = page;
            }
            y = item.bottom() + 2.0;
        }

        let unlocked = self
            .keys
            .iter()
            .filter(|key| key.unlocked_minutes_left.is_some())
            .count();
        let card = Rect::from_min_max(Pos2::new(inner.left(), inner.bottom() - 59.0), inner.max);
        ui.painter().rect(
            card,
            8.0,
            theme.surface,
            theme.line_stroke(),
            egui::StrokeKind::Inside,
        );
        let first = Pos2::new(card.left() + 10.0, card.top() + 19.0);
        ui.painter()
            .circle_filled(Pos2::new(first.x + 4.0, first.y), 4.0, theme.ok);
        pen::paint_text(
            ui,
            Pos2::new(first.x + 14.0, first.y),
            "Agent running",
            theme.bold(12.0),
            theme.ink,
        );
        let keys = if unlocked == 1 {
            "1 key unlocked".to_owned()
        } else {
            format!("{unlocked} keys unlocked")
        };
        pen::paint_text(
            ui,
            Pos2::new(first.x, first.y + 21.0),
            &keys,
            theme.body(12.0),
            theme.muted,
        );
    }

    // ------------------------------------------------------------------ Keys page

    /// Draws the Keys page (screen 1.3).
    ///
    /// @param ui the window.
    /// @param rect the page.
    fn keys_page(&mut self, ui: &mut Ui, rect: Rect) {
        let theme = theme();
        let toolbar = Rect::from_min_size(rect.min, Vec2::new(rect.width(), 53.0));
        ui.painter().rect_filled(toolbar, 0.0, theme.surface);
        pen::hline(
            ui,
            toolbar.left(),
            toolbar.right(),
            toolbar.bottom() - 1.0,
            theme.line,
        );
        pen::place(
            ui,
            toolbar.shrink2(Vec2::new(12.0, 10.0)),
            pen::row(),
            "keys-toolbar",
            |ui| {
                Button::primary("Unlock key…").icon(Icon::Unlock).show(ui);
                Button::new("Lock all").icon(Icon::Lock).show(ui);
                ui.with_layout(pen::row_from_right(), |ui| {
                    let response = dropdown_box(ui, 110.0, 28.0, &self.lock_after, false);
                    if response.clicked() {
                        let items = LOCK_TIMES
                            .iter()
                            .map(|time| MenuItem {
                                checked: *time == self.lock_after,
                                ..MenuItem::new(*time, "", None)
                            })
                            .collect();
                        let pos = Pos2::new(response.rect.left(), response.rect.bottom() + 4.0);
                        self.menu =
                            Some((OpenList::LockAfter, Menu::new(ui.ctx(), pos, 180.0, items)));
                    }
                    ui.add_space(0.0);
                    pen::text(
                        ui,
                        "Lock unlocked keys after",
                        theme.body(12.0),
                        theme.muted,
                    );
                });
            },
        );

        let content = Rect::from_min_max(
            Pos2::new(rect.left() + 12.0, toolbar.bottom() + 12.0),
            Pos2::new(rect.right() - 12.0, rect.bottom() - 12.0),
        );
        let row_heights: Vec<f32> = self
            .keys
            .iter()
            .map(|key| if key.warning.is_empty() { 54.0 } else { 90.0 })
            .collect();
        let card = Rect::from_min_size(
            content.min,
            Vec2::new(content.width(), 28.0 + row_heights.iter().sum::<f32>()),
        );
        pen::paint_card(ui, card);
        let clip = ui.painter().with_clip_rect(card.shrink(1.0));
        let head = Rect::from_min_size(card.min, Vec2::new(card.width(), 28.0));
        clip.rect_filled(
            head.shrink(0.5),
            egui::CornerRadius {
                nw: 9,
                ne: 9,
                sw: 0,
                se: 0,
            },
            theme.subtle,
        );
        let state_x = card.right() - 12.0 - 140.0 - 10.0 - 150.0;
        let actions_x = card.right() - 12.0 - 140.0;
        pen::paint_text(
            ui,
            Pos2::new(card.left() + 12.0, head.center().y),
            "Key · file · fingerprint",
            theme.body(11.0),
            theme.muted,
        );
        pen::paint_text(
            ui,
            Pos2::new(state_x, head.center().y),
            "State",
            theme.body(11.0),
            theme.muted,
        );

        let mut y = head.bottom();
        for (index, key) in self.keys.iter().enumerate() {
            let height = row_heights.get(index).copied().unwrap_or(54.0);
            let line =
                Rect::from_min_size(Pos2::new(card.left(), y), Vec2::new(card.width(), height));
            pen::hline(
                ui,
                card.left() + 1.0,
                card.right() - 1.0,
                line.top(),
                theme.divider,
            );
            let left = line.left() + 12.0;
            let first = line.top() + 6.0 + 11.0;
            Icon::Key.paint(
                ui,
                Rect::from_center_size(Pos2::new(left + 8.0, first), Vec2::splat(16.0)),
                theme.muted,
            );
            let name = pen::paint_text(
                ui,
                Pos2::new(left + 24.0, first),
                key.name,
                theme.bold(13.0),
                theme.ink,
            );
            pen::place(
                ui,
                Rect::from_min_max(
                    Pos2::new(name.right() + 8.0, first - 11.0),
                    Pos2::new(state_x, first + 11.0),
                ),
                pen::row(),
                ("key-type", index),
                |ui| {
                    pen::chip(ui, None, key.key_type, ChipKind::Grey, 200.0);
                },
            );
            let detail = format!("{} · {}", key.path, key.fingerprint);
            let galley = pen::elided(ui, &detail, theme.mono(12.0), state_x - 10.0 - left - 24.0);
            ui.painter()
                .galley(Pos2::new(left + 24.0, first + 13.0), galley, theme.muted);
            if !key.warning.is_empty() {
                let warn_top = first + 32.0;
                Icon::Warn.paint(
                    ui,
                    Rect::from_center_size(
                        Pos2::new(left + 30.0, warn_top + 8.0),
                        Vec2::splat(12.0),
                    ),
                    theme.warn,
                );
                let job = LayoutJob::simple(
                    key.warning.to_owned(),
                    theme.body(12.0),
                    theme.warn_text,
                    state_x - 10.0 - left - 41.0,
                );
                let galley = ui.painter().layout_job(job);
                ui.painter()
                    .galley(Pos2::new(left + 41.0, warn_top), galley, theme.warn_text);
            }
            let state = Rect::from_min_max(
                Pos2::new(state_x, line.center().y - 11.0),
                Pos2::new(actions_x - 10.0, line.center().y + 11.0),
            );
            let state = if key.unlocked_minutes_left.is_some() {
                state.translate(Vec2::new(0.0, -9.0))
            } else {
                state
            };
            pen::place(ui, state, pen::row(), ("key-state", index), |ui| match key
                .unlocked_minutes_left
            {
                Some(_) => {
                    pen::chip(ui, Some(Icon::Unlock), "Unlocked", ChipKind::Ok, 150.0);
                }
                None => {
                    pen::chip(ui, Some(Icon::Lock), "Locked", ChipKind::Grey, 150.0);
                }
            });
            if let Some(minutes) = key.unlocked_minutes_left {
                pen::paint_text(
                    ui,
                    Pos2::new(state_x, state.bottom() + 10.0),
                    &format!("locks in {minutes} min"),
                    theme.body(12.0),
                    theme.muted,
                );
            }
            let actions = Rect::from_min_max(
                Pos2::new(actions_x, line.top()),
                Pos2::new(card.right() - 12.0, line.bottom()),
            );
            pen::place(
                ui,
                actions,
                pen::row_from_right(),
                ("key-actions", index),
                |ui| {
                    Button::new("Remove").size(ButtonSize::Tiny).show(ui);
                    if key.unlocked_minutes_left.is_some() {
                        Button::new("Lock")
                            .icon(Icon::Lock)
                            .size(ButtonSize::Tiny)
                            .show(ui);
                    } else {
                        Button::new("Unlock")
                            .icon(Icon::Unlock)
                            .size(ButtonSize::Tiny)
                            .show(ui);
                    }
                },
            );
            y = line.bottom();
        }

        let note = Rect::from_min_max(
            Pos2::new(content.left(), card.bottom() + 12.0),
            Pos2::new(content.right(), content.bottom()),
        );
        pen::place(
            ui,
            note,
            egui::Layout::top_down(egui::Align::Min),
            "keys-note",
            |ui| {
                pen::note(
                    ui,
                    Some((Icon::Info, theme.muted)),
                    theme.subtle,
                    None,
                    |ui| {
                        pen::spans(
                            ui,
                            &[
                                (
                                    "Unlocked keys stay in PenSSH's memory only and are wiped when they lock or PenSSH closes. Terminals reach them through the pipe ",
                                    theme.body(13.0),
                                    theme.ink2,
                                ),
                                (r"\\.\pipe\penssh-agent-dev", theme.mono(12.0), theme.ink2),
                                (
                                    ", open to your Windows account only.",
                                    theme.body(13.0),
                                    theme.ink2,
                                ),
                            ],
                        );
                    },
                );
            },
        );
    }

    // ------------------------------------------------------------------ dialogs and lists

    /// Draws the About dialog (screen 1.4).
    ///
    /// @param ctx the egui context.
    fn about_dialog(&mut self, ctx: &egui::Context) {
        let theme = theme();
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
                        env!("CARGO_PKG_VERSION")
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
                    pen::text(ui, "Third-party licences", theme.body(12.0), theme.primary);
                    pen::text(
                        ui,
                        "github.com/trananhmanh89/penssh",
                        theme.body(12.0),
                        theme.primary,
                    );
                });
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
        }
    }

    /// Draws the open menu or list and carries out a chosen line.
    ///
    /// @param ctx the egui context.
    /// @return what the app has to do, if anything.
    fn show_menu(&mut self, ctx: &egui::Context) -> Option<MainAction> {
        let (list, menu) = self.menu.as_ref()?;
        let list = *list;
        match menu.show(ctx, pen::id("main-menu")) {
            MenuOutcome::Open => None,
            MenuOutcome::Closed => {
                self.menu = None;
                None
            }
            MenuOutcome::Chosen(index) => {
                let label = menu
                    .items
                    .get(index)
                    .map(|item| item.label.clone())
                    .unwrap_or_default();
                self.menu = None;
                match list {
                    OpenList::LockAfter => self.lock_after = label,
                    OpenList::Terminal => {
                        if let Some(kind) = TerminalKind::ALL.get(index) {
                            self.profile.fields.terminal = Some(*kind);
                        }
                    }
                    OpenList::Help => self.open_dialog(MainDialog::About),
                    OpenList::View => {
                        self.page = match index {
                            0 => Page::Hosts,
                            1 => Page::Keys,
                            _ => Page::Settings,
                        };
                    }
                    OpenList::File => match index {
                        0 => self.open_new_profile(),
                        1 => self.reload_files(),
                        3 => return Some(MainAction::Quit),
                        _ => {}
                    },
                }
                None
            }
        }
    }
}

/// Draws the Settings page, which has no design yet.
///
/// @param ui the window.
/// @param rect the page.
fn settings_page(ui: &mut Ui, rect: Rect) {
    pen::empty_state(
        ui,
        rect.shrink(12.0),
        "Settings come with a later milestone.",
    );
}

/// Draws a labelled field the width of the dialog.
///
/// @param ui the dialog body.
/// @param label the label.
/// @param control the control and its hint.
fn field(ui: &mut Ui, label: &str, control: impl FnOnce(&mut Ui)) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 5.0;
        pen::field_label(ui, label);
        control(ui);
    });
}

/// Draws a labelled field of a given width, for fields side by side.
///
/// @param ui the row.
/// @param width the field width.
/// @param label the label.
/// @param control the control.
fn field_width(ui: &mut Ui, width: f32, label: &str, control: impl FnOnce(&mut Ui)) {
    ui.allocate_ui_with_layout(
        Vec2::new(width, 0.0),
        egui::Layout::top_down(egui::Align::Min),
        |ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing.y = 5.0;
            pen::field_label(ui, label);
            control(ui);
        },
    );
}
