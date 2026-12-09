// Design screens: 1.1, 1.1b, 1.2, 1.3, 1.4; its drop-down lists look like 2.6c.

//! The main window: the menu bar, the sidebar, the Hosts and Keys pages, and the Edit profile and
//! About dialogs.
//!
//! For now the window shows the fixture hosts and keys from `penssh_core::fixtures`; the profile
//! store, `~/.ssh/config` and the agent come with later milestones.

use eframe::egui::{self, Color32, Key, Pos2, Rect, Sense, Ui, Vec2, text::LayoutJob};
use penssh_core::fixtures::{self, HostFixture, KeyFixture, LoginKind};

use crate::ui::dialog::{self, Badge, Head};
use crate::ui::icons::Icon;
use crate::ui::menu::{Menu, MenuItem, MenuOutcome, dropdown_box};
use crate::ui::pen::{self, Button, ButtonKind, ButtonSize, ChipKind, InputStyle, Segment};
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
    Profile,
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

/// The fields of the Edit profile dialog.
#[derive(Debug, Clone, Default)]
pub struct ProfileForm {
    pub name: String,
    pub host: String,
    pub port: String,
    pub user: String,
    /// 0 key, 1 password, 2 agent.
    pub login: usize,
    pub key_file: String,
    pub proxy_jump: String,
    pub terminal: String,
    pub remote_folder: String,
}

/// The lock times offered on the Keys page.
const LOCK_TIMES: [&str; 4] = ["15 minutes", "1 hour", "4 hours", "Never"];

/// The terminals offered in Edit profile.
const TERMINALS: [&str; 3] = [
    "Windows Terminal",
    "PowerShell 7 (pwsh)",
    "Windows PowerShell",
];

/// Everything the main window shows.
pub struct MainWindow {
    pub page: Page,
    pub dialog: Option<MainDialog>,
    profiles: Vec<HostFixture>,
    config_hosts: Vec<HostFixture>,
    keys: Vec<KeyFixture>,
    /// The selected profile, by its index in `profiles`.
    selected: Option<usize>,
    pub search: String,
    pub form: ProfileForm,
    pub lock_after: String,
    /// The open list or menu, and where.
    menu: Option<(OpenList, Menu)>,
    /// Put the keyboard in the search box next frame.
    pub focus_search: bool,
    /// The dialog's first field gets the keyboard when the dialog opens.
    focus_dialog: bool,
}

impl MainWindow {
    /// The main window with the fixture data, as on screen 1.1.
    ///
    /// @return the window state.
    pub fn with_fixtures() -> MainWindow {
        let profiles = fixtures::profiles();
        let form = profiles.get(1).map(profile_form).unwrap_or_default();
        MainWindow {
            page: Page::Hosts,
            dialog: None,
            profiles,
            config_hosts: fixtures::config_hosts(),
            keys: fixtures::keys(),
            selected: Some(0),
            search: String::new(),
            form,
            lock_after: "1 hour".to_owned(),
            menu: None,
            focus_search: false,
            focus_dialog: false,
        }
    }

    /// Opens a dialog.
    ///
    /// @param dialog the dialog.
    pub fn open_dialog(&mut self, dialog: MainDialog) {
        self.dialog = Some(dialog);
        self.focus_dialog = true;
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
            Some(MainDialog::About) => self.about_dialog(ui.ctx()),
            None => {}
        }
        if let Some(menu_action) = self.show_menu(ui.ctx()) {
            action = Some(menu_action);
        }
        action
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
                (self.profiles.len() + self.config_hosts.len()).to_string(),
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

    // ------------------------------------------------------------------ Hosts page

    /// Draws the Hosts page (screens 1.1 and 1.1b).
    ///
    /// @param ui the window.
    /// @param rect the page.
    /// @return an SFTP window to open, if one was asked for.
    fn hosts_page(&mut self, ui: &mut Ui, rect: Rect) -> Option<MainAction> {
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
            "hosts-toolbar",
            |ui| {
                if Button::primary("New profile")
                    .icon(Icon::Plus)
                    .show(ui)
                    .clicked()
                {
                    self.form = ProfileForm {
                        terminal: TERMINALS[0].to_owned(),
                        login: 0,
                        port: "22".to_owned(),
                        ..ProfileForm::default()
                    };
                    self.open_dialog(MainDialog::Profile);
                }
                Button::new("Reload ssh config")
                    .icon(Icon::Refresh)
                    .show(ui);
                ui.with_layout(pen::row_from_right(), |ui| self.search_box(ui));
            },
        );

        let mut action = None;
        let content = Rect::from_min_max(
            Pos2::new(rect.left() + 12.0, toolbar.bottom() + 12.0),
            Pos2::new(rect.right() - 12.0, rect.bottom() - 12.0),
        );
        let search = self.search.trim().to_owned();
        let profile_rows: Vec<usize> = (0..self.profiles.len())
            .filter(|index| {
                self.profiles
                    .get(*index)
                    .is_some_and(|host| matches_host(host, &search))
            })
            .collect();
        let config_rows: Vec<usize> = (0..self.config_hosts.len())
            .filter(|index| {
                self.config_hosts
                    .get(*index)
                    .is_some_and(|host| matches_host(host, &search))
            })
            .collect();

        let mut y = content.top();
        let profile_title = if search.is_empty() {
            format!(" · {}", profile_rows.len())
        } else {
            format!(" · {} of {}", profile_rows.len(), self.profiles.len())
        };
        let height = card_height(profile_rows.len());
        let card = Rect::from_min_size(
            Pos2::new(content.left(), y),
            Vec2::new(content.width(), height),
        );
        self.host_card(
            ui,
            card,
            "Profiles",
            &profile_title,
            &profile_rows,
            false,
            &search,
            &mut action,
        );
        y = card.bottom() + 12.0;

        let config_title = if search.is_empty() {
            format!(
                " · {} · read only, Import makes a profile",
                config_rows.len()
            )
        } else {
            format!(
                " · {} of {} · read only, Import makes a profile",
                config_rows.len(),
                self.config_hosts.len()
            )
        };
        let height = if config_rows.is_empty() {
            34.0 + 80.0
        } else {
            card_height(config_rows.len())
        };
        let card = Rect::from_min_size(
            Pos2::new(content.left(), y),
            Vec2::new(content.width(), height),
        );
        self.host_card(
            ui,
            card,
            "From ~/.ssh/config",
            &config_title,
            &config_rows,
            true,
            &search,
            &mut action,
        );
        action
    }

    /// Draws the search box of the Hosts page.
    ///
    /// @param ui the toolbar, laid out from the right.
    fn search_box(&mut self, ui: &mut Ui) {
        let theme = theme();
        let (rect, _) = ui.allocate_exact_size(Vec2::new(240.0, 32.0), Sense::hover());
        let id = ui.scope_id().with("host-search");
        if self.focus_search {
            ui.memory_mut(|memory| memory.request_focus(id));
            self.focus_search = false;
        }
        let focused = ui.memory(|memory| memory.has_focus(id));
        pen::paint_input_frame(ui, rect, focused);
        Icon::Search.paint(
            ui,
            Rect::from_center_size(
                Pos2::new(rect.left() + 17.0, rect.center().y),
                Vec2::splat(14.0),
            ),
            theme.muted,
        );
        let right = if self.search.is_empty() {
            if !focused {
                ui.painter().text(
                    Pos2::new(rect.right() - 10.0, rect.center().y),
                    egui::Align2::RIGHT_CENTER,
                    "Ctrl+F",
                    theme.body(12.0),
                    theme.disabled,
                );
            }
            rect.right() - 50.0
        } else {
            let clear = Rect::from_center_size(
                Pos2::new(rect.right() - 17.0, rect.center().y),
                Vec2::splat(20.0),
            );
            let response = ui.interact(clear, id.with("clear"), Sense::click());
            Icon::X.paint(
                ui,
                Rect::from_center_size(clear.center(), Vec2::splat(14.0)),
                theme.muted,
            );
            if response.clicked() {
                self.search.clear();
            }
            rect.right() - 30.0
        };
        let edit = Rect::from_min_max(
            Pos2::new(rect.left() + 30.0, rect.center().y - 9.0),
            Pos2::new(right, rect.center().y + 9.0),
        );
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(edit).layout(pen::row()));
        child.add(
            egui::TextEdit::singleline(&mut self.search)
                .id(id)
                .frame(egui::Frame::NONE)
                .margin(egui::Margin::ZERO)
                .font(theme.body(13.0))
                .text_color(theme.ink)
                .hint_text(egui::RichText::new("Search hosts").color(theme.disabled))
                .desired_width(edit.width()),
        );
    }

    /// Draws one card of hosts.
    ///
    /// @param ui the window.
    /// @param rect the card.
    /// @param title the bold part of the head.
    /// @param detail the grey part of the head.
    /// @param rows indexes of the hosts to list.
    /// @param from_config true for the hosts of `~/.ssh/config`.
    /// @param search the search text, for marking matches.
    /// @param action set when a host's SFTP button is clicked.
    #[expect(
        clippy::too_many_arguments,
        reason = "one card drawn from several pieces of the page state"
    )]
    fn host_card(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        title: &str,
        detail: &str,
        rows: &[usize],
        from_config: bool,
        search: &str,
        action: &mut Option<MainAction>,
    ) {
        let theme = theme();
        pen::paint_card(ui, rect);
        let head = Rect::from_min_size(rect.min, Vec2::new(rect.width(), 34.0));
        let clip = ui.painter().with_clip_rect(rect.shrink(1.0));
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
        let title_rect = pen::paint_text(
            ui,
            Pos2::new(head.left() + 12.0, head.center().y),
            title,
            theme.bold(12.0),
            theme.ink2,
        );
        pen::paint_text(
            ui,
            Pos2::new(title_rect.right() + 2.0, head.center().y),
            detail,
            theme.body(12.0),
            theme.muted,
        );

        let columns = host_columns(rect);
        if rows.is_empty() {
            let empty = Rect::from_min_max(
                Pos2::new(rect.left() + 8.0, head.bottom() + 8.0),
                Pos2::new(rect.right() - 8.0, head.bottom() + 72.0),
            );
            pen::empty_state(
                ui,
                empty,
                &format!("No host in ~/.ssh/config matches \"{search}\"."),
            );
            return;
        }
        let header = Rect::from_min_size(
            Pos2::new(rect.left(), head.bottom()),
            Vec2::new(rect.width(), 27.0),
        );
        pen::hline(
            ui,
            rect.left() + 1.0,
            rect.right() - 1.0,
            header.top(),
            theme.divider,
        );
        for (label, column) in [
            ("Name", columns.0),
            ("User and host", columns.1),
            ("Login", columns.2),
        ] {
            pen::paint_text(
                ui,
                Pos2::new(column, header.center().y),
                label,
                theme.body(11.0),
                theme.muted,
            );
        }
        let mut y = header.bottom();
        for (position, index) in rows.iter().enumerate() {
            let list = if from_config {
                &self.config_hosts
            } else {
                &self.profiles
            };
            let Some(host) = list.get(*index).copied() else {
                continue;
            };
            let line =
                Rect::from_min_size(Pos2::new(rect.left(), y), Vec2::new(rect.width(), 37.0));
            let response = ui.interact(line, ui.scope_id().with((title, *index)), Sense::click());
            let selected = !from_config && search.is_empty() && self.selected == Some(*index);
            if selected {
                let bottom_round = if position + 1 == rows.len() { 9 } else { 0 };
                clip.rect_filled(
                    line.shrink2(Vec2::new(1.0, 0.0)),
                    egui::CornerRadius {
                        nw: 0,
                        ne: 0,
                        sw: bottom_round,
                        se: bottom_round,
                    },
                    theme.primary_tint,
                );
            }
            pen::hline(
                ui,
                rect.left() + 1.0,
                rect.right() - 1.0,
                line.top(),
                theme.divider,
            );
            Icon::Server.paint(
                ui,
                Rect::from_center_size(
                    Pos2::new(columns.0 + 8.0, line.center().y),
                    Vec2::splat(16.0),
                ),
                theme.muted,
            );
            paint_marked(
                ui,
                Pos2::new(columns.0 + 24.0, line.center().y),
                host.name,
                search,
                theme.bold(13.0),
                theme.ink,
                columns.1 - columns.0 - 34.0,
            );
            let address = if host.port == 22 {
                host.address.to_owned()
            } else {
                format!("{}:{}", host.address, host.port)
            };
            paint_marked(
                ui,
                Pos2::new(columns.1, line.center().y),
                &address,
                search,
                theme.mono(12.0),
                theme.ink2,
                columns.2 - columns.1 - 10.0,
            );
            let (chip_icon, chip_text, chip_kind) = login_chip(&host, from_config);
            pen::place(
                ui,
                Rect::from_min_max(
                    Pos2::new(columns.2, line.top()),
                    Pos2::new(columns.2 + 124.0, line.bottom()),
                ),
                pen::row(),
                ("chip", title, *index),
                |ui| {
                    pen::chip(ui, chip_icon, &chip_text, chip_kind, 128.0);
                },
            );
            let actions = Rect::from_min_max(
                Pos2::new(columns.3, line.top()),
                Pos2::new(rect.right() - 12.0, line.bottom()),
            );
            pen::place(
                ui,
                actions,
                pen::row_from_right(),
                ("actions", title, *index),
                |ui| {
                    if from_config {
                        Button::new("Import")
                            .icon(Icon::Import)
                            .size(ButtonSize::Tiny)
                            .show(ui);
                    } else if Button::new("")
                        .icon(Icon::More)
                        .icon_size(14.0)
                        .size(ButtonSize::Tiny)
                        .show(ui)
                        .clicked()
                    {
                        self.selected = Some(*index);
                        self.form = profile_form(&host);
                        self.open_dialog(MainDialog::Profile);
                    }
                    if Button::new("SFTP")
                        .size(ButtonSize::Tiny)
                        .show(ui)
                        .clicked()
                    {
                        *action = Some(MainAction::OpenSftp(host.name.to_owned()));
                    }
                    Button::new("Terminal")
                        .icon(Icon::Terminal)
                        .size(ButtonSize::Tiny)
                        .show(ui);
                },
            );
            if response.clicked() && !from_config {
                self.selected = Some(*index);
            }
            if response.double_clicked() {
                *action = Some(MainAction::OpenSftp(host.name.to_owned()));
            }
            y = line.bottom();
        }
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

    /// Draws the Edit profile dialog (screen 1.2).
    ///
    /// @param ctx the egui context.
    fn profile_dialog(&mut self, ctx: &egui::Context) {
        let theme = theme();
        let mut close = false;
        let mut terminal_box = None;
        let focus = std::mem::take(&mut self.focus_dialog);
        let form = &mut self.form;
        let subtitle = [(
            r"Saved in %APPDATA%\penssh\profiles.toml. No password or passphrase is stored there.",
            theme.body(13.0),
            theme.muted,
        )];
        let head = Head {
            badge: Badge::None,
            title: "Edit profile",
            subtitle: &subtitle,
        };
        let escape = dialog::show(
            ctx,
            pen::id("profile-dialog"),
            500.0,
            &head,
            |ui| {
                let full = ui.available_width();
                let half = (full - 10.0) / 2.0;
                field(ui, "Name", |ui| {
                    let response = pen::text_input(
                        ui,
                        "name",
                        &mut form.name,
                        "",
                        full,
                        InputStyle::default(),
                    );
                    if focus {
                        response.request_focus();
                    }
                });
                ui.horizontal_top(|ui| {
                    field_width(ui, full - 90.0, "Host", |ui| {
                        pen::text_input(
                            ui,
                            "host",
                            &mut form.host,
                            "",
                            full - 90.0,
                            InputStyle {
                                mono: true,
                                ..InputStyle::default()
                            },
                        );
                    });
                    field_width(ui, 80.0, "Port", |ui| {
                        pen::text_input(
                            ui,
                            "port",
                            &mut form.port,
                            "",
                            80.0,
                            InputStyle {
                                mono: true,
                                ..InputStyle::default()
                            },
                        );
                    });
                });
                ui.horizontal_top(|ui| {
                    field_width(ui, half, "User", |ui| {
                        pen::text_input(
                            ui,
                            "user",
                            &mut form.user,
                            "",
                            half,
                            InputStyle::default(),
                        );
                    });
                    field_width(ui, half, "Login with", |ui| {
                        let segments = [
                            Segment {
                                label: "Key",
                                count: "",
                            },
                            Segment {
                                label: "Password",
                                count: "",
                            },
                            Segment {
                                label: "Agent",
                                count: "",
                            },
                        ];
                        if let Some(index) =
                            pen::segmented(ui, &segments, form.login, 32.0, Some(half))
                        {
                            form.login = index;
                        }
                    });
                });
                if form.login == 0 {
                    field(ui, "Key file", |ui| {
                        ui.horizontal(|ui| {
                            pen::text_input(
                                ui,
                                "key-file",
                                &mut form.key_file,
                                "",
                                full - 87.0,
                                InputStyle {
                                    mono: true,
                                    ..InputStyle::default()
                                },
                            );
                            Button::new("Browse…").show(ui);
                        });
                        pen::text(
                            ui,
                            "PenSSH reads the key where it is and never copies it. .ppk files work as they are.",
                            theme.body(12.0),
                            theme.muted,
                        );
                    });
                }
                field(ui, "ProxyJump", |ui| {
                    pen::text_input(
                        ui,
                        "proxy-jump",
                        &mut form.proxy_jump,
                        "none",
                        full,
                        InputStyle::default(),
                    );
                });
                ui.horizontal_top(|ui| {
                    field_width(ui, half, "Terminal", |ui| {
                        let response = dropdown_box(ui, half, 32.0, &form.terminal, false);
                        if response.clicked() {
                            terminal_box = Some(response.rect);
                        }
                    });
                    field_width(ui, half, "Remote folder", |ui| {
                        pen::text_input(
                            ui,
                            "remote-folder",
                            &mut form.remote_folder,
                            "",
                            half,
                            InputStyle {
                                mono: true,
                                ..InputStyle::default()
                            },
                        );
                    });
                });
            },
            |ui| {
                if Button::new("Delete profile")
                    .icon(Icon::Trash)
                    .icon_size(14.0)
                    .kind(ButtonKind::Danger)
                    .show(ui)
                    .clicked()
                {
                    close = true;
                }
                dialog::right_side(ui, |ui| {
                    if Button::primary("Save").show(ui).clicked() {
                        close = true;
                    }
                    if Button::new("Cancel").show(ui).clicked() {
                        close = true;
                    }
                });
            },
        );
        if let Some(rect) = terminal_box {
            let items = TERMINALS
                .iter()
                .map(|name| MenuItem {
                    checked: *name == self.form.terminal,
                    ..MenuItem::new(*name, "", None)
                })
                .collect();
            self.menu = Some((
                OpenList::Terminal,
                Menu::new(
                    ctx,
                    Pos2::new(rect.left(), rect.bottom() + 4.0),
                    rect.width(),
                    items,
                ),
            ));
        }
        if close || (escape && self.menu.is_none()) {
            self.dialog = None;
        }
    }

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
                    OpenList::Terminal => self.form.terminal = label,
                    OpenList::Help => self.open_dialog(MainDialog::About),
                    OpenList::View => {
                        self.page = match index {
                            0 => Page::Hosts,
                            1 => Page::Keys,
                            _ => Page::Settings,
                        };
                    }
                    OpenList::File => match index {
                        0 => {
                            self.form = ProfileForm {
                                terminal: TERMINALS[0].to_owned(),
                                port: "22".to_owned(),
                                ..ProfileForm::default()
                            };
                            self.open_dialog(MainDialog::Profile);
                        }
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

/// The height of a host card with some rows.
///
/// @param rows the number of rows.
/// @return the height.
fn card_height(rows: usize) -> f32 {
    // Each row and the column heads have a 1-point line on top.
    34.0 + 27.0 + 37.0 * pen::count_f32(rows) + 2.0
}

/// The left edges of the host columns: name, address, login, actions.
///
/// @param card the card.
/// @return the four x positions.
fn host_columns(card: Rect) -> (f32, f32, f32, f32) {
    let left = card.left() + 12.0;
    let actions = card.right() - 12.0 - 204.0;
    let login = actions - 10.0 - 124.0;
    let address = left + 136.0 + 10.0;
    (left, address, login, actions)
}

/// The login chip of a host.
///
/// @param host the host.
/// @param from_config true for a host of `~/.ssh/config` (grey chips).
/// @return icon, text and colours.
fn login_chip(host: &HostFixture, from_config: bool) -> (Option<Icon>, String, ChipKind) {
    match host.login {
        LoginKind::Key => (
            Some(Icon::Key),
            host.login_text.to_owned(),
            if from_config {
                ChipKind::Grey
            } else {
                ChipKind::Primary
            },
        ),
        LoginKind::Password if from_config => (None, "Password".to_owned(), ChipKind::Grey),
        LoginKind::Password => (Some(Icon::Lock), "Password".to_owned(), ChipKind::Grey),
        LoginKind::Other => (None, host.login_text.to_owned(), ChipKind::Grey),
    }
}

/// Tells whether a host matches the search text (name or address, any case).
///
/// @param host the host.
/// @param search the trimmed search text.
/// @return true when it matches or the search is empty.
fn matches_host(host: &HostFixture, search: &str) -> bool {
    if search.is_empty() {
        return true;
    }
    let search = search.to_lowercase();
    let address = format!("{}:{}", host.address, host.port);
    host.name.to_lowercase().contains(&search) || address.to_lowercase().contains(&search)
}

/// Draws one line of text with the first match of the search marked in light yellow.
///
/// @param ui where to draw.
/// @param pos the middle of the left edge.
/// @param text the text.
/// @param search the search text.
/// @param font the font.
/// @param color the colour.
/// @param max_width the widest it may be; longer text is cut with "…".
fn paint_marked(
    ui: &Ui,
    pos: Pos2,
    text: &str,
    search: &str,
    font: egui::FontId,
    color: Color32,
    max_width: f32,
) {
    let theme = theme();
    let (before, hit, after) = split_match(text, search);
    let mut job = LayoutJob::default();
    let plain = egui::TextFormat {
        font_id: font,
        color,
        ..Default::default()
    };
    job.append(before, 0.0, plain.clone());
    job.append(
        hit,
        0.0,
        egui::TextFormat {
            background: theme.mark,
            ..plain.clone()
        },
    );
    job.append(after, 0.0, plain);
    job.wrap.max_width = max_width;
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let galley = ui.painter().layout_job(job);
    let size = galley.size();
    ui.painter()
        .galley(Pos2::new(pos.x, pos.y - size.y / 2.0), galley, color);
}

/// Splits a text around the first case-insensitive match of the search text.
///
/// @param text the text to search in.
/// @param search the search text.
/// @return the part before the match, the match, and the part after; the whole text comes first
///   when there is no match.
fn split_match<'a>(text: &'a str, search: &str) -> (&'a str, &'a str, &'a str) {
    if search.is_empty() {
        return (text, "", "");
    }
    let lower_text = text.to_lowercase();
    let lower_search = search.to_lowercase();
    // Lower-casing can change byte lengths for some scripts; only use the position when it is
    // still a valid split of the original text.
    match lower_text.find(&lower_search) {
        Some(start)
            if lower_text.len() == text.len()
                && text.is_char_boundary(start)
                && text.is_char_boundary(start + search.len()) =>
        {
            let end = start + search.len();
            (&text[..start], &text[start..end], &text[end..])
        }
        _ => (text, "", ""),
    }
}

/// Fills the Edit profile form from a profile.
///
/// @param profile the profile.
/// @return the form.
fn profile_form(profile: &HostFixture) -> ProfileForm {
    let (user, host) = profile
        .address
        .split_once('@')
        .unwrap_or(("", profile.address));
    let login = match profile.login {
        LoginKind::Key => 0,
        LoginKind::Password => 1,
        LoginKind::Other => 2,
    };
    ProfileForm {
        name: profile.name.to_owned(),
        host: host.to_owned(),
        port: profile.port.to_string(),
        user: user.to_owned(),
        login,
        key_file: if login == 0 {
            format!("~/.ssh/{}", profile.login_text)
        } else {
            String::new()
        },
        proxy_jump: String::new(),
        terminal: TERMINALS[0].to_owned(),
        remote_folder: "/var/www/shop".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::split_match;

    #[test]
    fn splits_around_the_match() {
        assert_eq!(split_match("shop-staging", "st"), ("shop-", "st", "aging"));
        assert_eq!(split_match("web-01", "st"), ("web-01", "", ""));
    }
}
