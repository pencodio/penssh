// Design screens: 1.1, 1.1b, 1.1c, 1.1d, 1.1e, 1.1f, 1.1g, 1.1h (Hosts page), 1.2, 1.2b, 1.2d,
// 1.2e, 1.2f (profile dialog), 1.2c (Delete profile); the Terminal list looks like 2.6c.

//! The Hosts page of the main window: the profiles, the hosts of `~/.ssh/config`, the error
//! banner, and the New / Edit / Delete profile dialogs. Saving, importing and starting terminals
//! go through `penssh_core`. The Key field of the profile dialog is in `key_field.rs`.

use std::path::Path;

use eframe::egui::{self, Color32, Key, Pos2, Rect, Sense, Ui, Vec2, text::LayoutJob};
use penssh_core::agent::{AgentCommand, TerminalOutcome, TerminalRequest};
use penssh_core::profiles::ssh_config::ConfigHost;
use penssh_core::profiles::{self, Login, Profile, ProfileFields};
use penssh_core::secrets;
use penssh_core::ssh::plan::{self, HostRef, Plan};
use penssh_core::terminal::{self, TerminalCommand, TerminalKind};

use super::config_open::MISSING_TOOLTIP;
use super::key_field::{self, KeyFieldView, file_name};
use super::ssh_setup::BannerButton;
use super::{
    Banner, MainAction, MainDialog, MainWindow, OpenList, ProfileDialog, Source, field, field_width,
};
use crate::ui::dialog::{self, Badge, Head};
use crate::ui::icons::Icon;
use crate::ui::menu::{MenuItem, dropdown_box};
use crate::ui::pen::{self, Button, ButtonKind, ButtonSize, ChipKind, InputStyle, Segment};
use crate::ui::theme::theme;

mod profile_actions;
mod profile_dialog;

/// What the save thread needs: a copy of the store and the fields to check.
struct SaveWork {
    store: penssh_core::profiles::store::ProfileStore,
    fields: ProfileFields,
    id: String,
    /// False for fixtures, which have no key files on disk.
    checks_files: bool,
}

/// What the save thread found.
pub(super) enum SaveAnswer {
    /// The profile is saved; the store is the updated copy.
    Saved {
        id: String,
        store: Box<penssh_core::profiles::store::ProfileStore>,
    },
    /// Fields that failed their check.
    Invalid(Box<profiles::FieldErrors>),
    /// The file could not be written.
    Failed(String),
}

impl SaveWork {
    /// Checks the fields (including that the key file exists) and writes the store.
    ///
    /// @return what was found.
    fn run(self) -> SaveAnswer {
        let SaveWork {
            mut store,
            fields,
            id,
            checks_files,
        } = self;
        let home = penssh_core::paths::home_dir();
        let checks = |path: &Path| !checks_files || path.is_file();
        let profile =
            match profiles::validate(&fields, &id, store.profiles(), home.as_deref(), &checks) {
                Ok(profile) => profile,
                Err(errors) => return SaveAnswer::Invalid(errors),
            };
        match store.save_profile(profile) {
            Ok(()) => SaveAnswer::Saved {
                id,
                store: Box::new(store),
            },
            Err(error) => SaveAnswer::Failed(error.to_string()),
        }
    }
}

/// One row of a host card, ready to draw.
struct HostRow {
    /// The index in the profile list or the config host list.
    index: usize,
    /// The profile id, for profiles.
    id: Option<String>,
    name: String,
    address: String,
    chip: (Option<Icon>, String, ChipKind),
}

/// What a click on a host row asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowAction {
    Select(usize),
    Edit(usize),
    Terminal(usize),
    Sftp(usize),
    Import(usize),
    /// The Open ~/.ssh/config button of the config card.
    OpenConfig,
}

/// The height of the green note after an install (screen 1.1g).
const INSTALLED_NOTE_HEIGHT: f32 = 32.0;

/// What the user did with a banner this frame.
struct BannerEvents {
    /// How tall the banner is.
    height: f32,
    /// The x was clicked.
    closed: bool,
    /// The button was clicked.
    button_clicked: bool,
}

impl MainWindow {
    // ------------------------------------------------------------------ Hosts page

    /// Draws the Hosts page (screens 1.1, 1.1b and 1.1c to 1.1g).
    ///
    /// @param ui the window.
    /// @param rect the page.
    /// @return an SFTP window to open, if one was asked for.
    pub(super) fn hosts_page(&mut self, ui: &mut Ui, rect: Rect) -> Option<MainAction> {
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
        let mut new_profile = false;
        let mut open_settings = false;
        pen::place(
            ui,
            toolbar.shrink2(Vec2::new(12.0, 10.0)),
            pen::row(),
            "hosts-toolbar",
            |ui| {
                new_profile = Button::primary("New profile")
                    .icon(Icon::Plus)
                    .show(ui)
                    .clicked();
                ui.with_layout(pen::row_from_right(), |ui| {
                    // The gear is the rightmost control; the search box sits left of it.
                    let gear = Button::new("").icon(Icon::Settings).show(ui);
                    gear.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::Role::Button, true, "Settings")
                    });
                    open_settings = gear.on_hover_text("Settings").clicked();
                    self.search_box(ui);
                });
            },
        );
        if new_profile {
            self.open_new_profile();
        }
        if open_settings {
            self.open_settings();
        }

        let mut content = Rect::from_min_max(
            Pos2::new(rect.left() + 12.0, toolbar.bottom() + 12.0),
            Pos2::new(rect.right() - 12.0, rect.bottom() - 12.0),
        );
        if let Some(banner) = self.banner.clone() {
            let events = self.banner(ui, content, &banner, None, "banner");
            if events.closed {
                self.banner = None;
            }
            content.min.y += events.height + 12.0;
        }
        if let Some((banner, button)) = self.ssh.banner() {
            let events = self.banner(ui, content, &banner, Some(button), "ssh-banner");
            if events.closed {
                self.ssh.dismiss();
            }
            if events.button_clicked {
                self.ssh.start_install(crate::win::active_window());
            }
            content.min.y += events.height + 12.0;
        } else if let Some(text) = self.ssh.installed_note() {
            let height = self.installed_note(ui, content, text);
            content.min.y += height + 12.0;
        }

        let (height, open_unfinished) = self.unfinished_note(ui, content);
        if height > 0.0 {
            content.min.y += height + 12.0;
        }

        let search = self.search.trim().to_owned();
        let profile_rows: Vec<HostRow> = self
            .store
            .profiles()
            .iter()
            .enumerate()
            .map(|(index, profile)| profile_row(index, profile))
            .filter(|row| matches_row(row, &search))
            .collect();
        let config_rows: Vec<HostRow> = self
            .config
            .hosts
            .iter()
            .enumerate()
            .map(|(index, host)| config_row(index, host))
            .filter(|row| matches_row(row, &search))
            .collect();

        let profile_count = self.store.profiles().len();
        let profile_title = if search.is_empty() {
            format!(" · {}", profile_rows.len())
        } else {
            format!(" · {} of {profile_count}", profile_rows.len())
        };
        let profile_empty = if profile_count == 0 {
            "No profiles yet. New profile or Import adds one.".to_owned()
        } else {
            format!("No profile matches \"{search}\".")
        };
        // The cards scroll when they do not fit; the banners and notes above stay in place.
        let total_height = card_height(profile_rows.len()) + 12.0 + card_height(config_rows.len());
        let clicked = ui
            .scope_builder(egui::UiBuilder::new().max_rect(content), |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let origin = ui.cursor().min;
                        let width = ui.available_width();
                        ui.allocate_exact_size(Vec2::new(width, total_height), Sense::hover());
                        let card = Rect::from_min_size(
                            origin,
                            Vec2::new(width, card_height(profile_rows.len())),
                        );
                        let mut clicked = self
                            .host_card(
                                ui,
                                card,
                                ("Profiles", &profile_title),
                                &profile_rows,
                                false,
                                &search,
                                &profile_empty,
                            )
                            .map(|action| (false, action));

                        let config_count = self.config.hosts.len();
                        let config_title = if search.is_empty() {
                            format!(" · {config_count} · read only, Import makes a profile")
                        } else {
                            format!(
                                " · {} of {config_count} · read only, Import makes a profile",
                                config_rows.len()
                            )
                        };
                        let config_empty = if !self.config.exists {
                            "No ~/.ssh/config file.".to_owned()
                        } else if config_count == 0 {
                            "No Host entries in ~/.ssh/config.".to_owned()
                        } else {
                            format!("No host in ~/.ssh/config matches \"{search}\".")
                        };
                        let card = Rect::from_min_size(
                            Pos2::new(origin.x, card.bottom() + 12.0),
                            Vec2::new(width, card_height(config_rows.len())),
                        );
                        if let Some(action) = self.host_card(
                            ui,
                            card,
                            ("From ~/.ssh/config", &config_title),
                            &config_rows,
                            true,
                            &search,
                            &config_empty,
                        ) {
                            clicked = Some((true, action));
                        }
                        clicked
                    })
                    .inner
            })
            .inner;

        match clicked {
            Some((from_config, RowAction::Sftp(index))) => {
                // A key profile without a key file cannot log in: Edit profile instead.
                if !from_config && self.open_edit_without_key(index) {
                    return None;
                }
                let target = if from_config {
                    self.config
                        .hosts
                        .get(index)
                        .map(|host| HostRef::ConfigHost(host.name.clone()))
                } else {
                    self.store
                        .profiles()
                        .get(index)
                        .map(|profile| HostRef::Profile(profile.id.clone()))
                };
                return target.map(MainAction::OpenSftp);
            }
            Some((false, RowAction::Select(index))) => {
                self.selected = self
                    .store
                    .profiles()
                    .get(index)
                    .map(|profile| profile.id.clone());
            }
            Some((false, RowAction::Edit(index))) => self.open_edit_profile(index),
            Some((false, RowAction::Terminal(index))) => self.profile_terminal(index),
            Some((true, RowAction::Terminal(index))) => self.config_terminal(index),
            Some((true, RowAction::Import(index))) => self.import_host(index),
            Some((true, RowAction::OpenConfig)) => self.open_ssh_config(),
            _ => {}
        }
        // Open on a profile without a key file cannot log in either: Edit profile instead.
        if let Some(HostRef::Profile(id)) = open_unfinished.as_ref() {
            let index = self
                .store
                .profiles()
                .iter()
                .position(|profile| profile.id == *id);
            if let Some(index) = index
                && self.open_edit_without_key(index)
            {
                return None;
            }
        }
        open_unfinished.map(MainAction::OpenSftp)
    }

    /// Draws an error banner (screens 1.1c to 1.1f): the warning icon (a spinner while an install
    /// runs), the text, an optional button and the x.
    ///
    /// @param ui the window.
    /// @param area the page content; the banner takes its top.
    /// @param banner the error.
    /// @param button the button after the text, or None.
    /// @param id_salt tells two banners apart.
    /// @return the height, and what the user clicked.
    fn banner(
        &mut self,
        ui: &mut Ui,
        area: Rect,
        banner: &Banner,
        button: Option<BannerButton>,
        id_salt: &str,
    ) -> BannerEvents {
        let theme = theme();
        let text_left = area.left() + 12.0 + 16.0 + 10.0;
        let close_left = area.right() - 6.0 - 24.0;
        let button_icon = if button.is_some_and(|button| button.label == "Try again") {
            Icon::Refresh
        } else {
            Icon::Download
        };
        let button_widget = button.map(|button| {
            let widget = Button::primary(button.label)
                .size(ButtonSize::Small)
                .enabled(!button.busy);
            if button.busy {
                widget
            } else {
                widget.icon(button_icon).icon_size(14.0)
            }
        });
        let button_width = button_widget
            .as_ref()
            .map_or(0.0, |widget| widget.width(ui) + 10.0);
        let text_width = close_left - 10.0 - button_width - text_left;
        let mut job = LayoutJob::default();
        job.append(
            &banner.title,
            0.0,
            egui::TextFormat::simple(theme.bold(13.0), theme.error_text),
        );
        job.append(
            &banner.detail,
            4.0,
            egui::TextFormat::simple(theme.body(13.0), theme.error_text),
        );
        job.wrap.max_width = text_width;
        let galley = ui.painter().layout_job(job);
        let height = (galley.size().y + 16.0).max(36.0);
        let rect = Rect::from_min_size(area.min, Vec2::new(area.width(), height));
        ui.painter().rect(
            rect,
            8.0,
            theme.error_box,
            egui::Stroke::new(1.0, theme.error_border),
            egui::StrokeKind::Inside,
        );
        let icon_spot = Rect::from_center_size(
            Pos2::new(area.left() + 12.0 + 8.0, rect.center().y),
            Vec2::splat(16.0),
        );
        if button.is_some_and(|button| button.busy) {
            pen::spinner(ui, icon_spot.center(), theme.error_border, theme.error_dot);
        } else {
            Icon::Warn.paint(ui, icon_spot, theme.error_dot);
        }
        let text_top = rect.center().y - galley.size().y / 2.0;
        ui.painter()
            .galley(Pos2::new(text_left, text_top), galley, theme.error_text);

        let mut events = BannerEvents {
            height,
            closed: false,
            button_clicked: false,
        };
        if let Some(widget) = button_widget {
            let slot = Rect::from_min_max(
                Pos2::new(close_left - 10.0 - button_width, rect.top()),
                Pos2::new(close_left - 10.0, rect.bottom()),
            );
            pen::place(ui, slot, pen::row_from_right(), (id_salt, "button"), |ui| {
                events.button_clicked = widget.show(ui).clicked();
            });
        }
        let close = Rect::from_center_size(
            Pos2::new(rect.right() - 6.0 - 12.0, rect.center().y),
            Vec2::splat(24.0),
        );
        let response = ui
            .interact(
                close,
                ui.scope_id().with((id_salt, "close")),
                Sense::click(),
            )
            .on_hover_text("Dismiss");
        if response.hovered() {
            ui.painter().rect_filled(close, 6.0, theme.error_border);
        }
        Icon::X.paint(
            ui,
            Rect::from_center_size(close.center(), Vec2::splat(14.0)),
            theme.error_text,
        );
        events.closed = response.clicked();
        events
    }

    /// Draws the green note after a successful install (screen 1.1g).
    ///
    /// @param ui the window.
    /// @param area the page content; the note takes its top.
    /// @param text the message.
    /// @return the note's height.
    fn installed_note(&self, ui: &mut Ui, area: Rect, text: &str) -> f32 {
        let theme = theme();
        let height = INSTALLED_NOTE_HEIGHT;
        let rect = Rect::from_min_size(area.min, Vec2::new(area.width(), height));
        ui.painter().rect_filled(rect, 8.0, theme.ok_tint);
        Icon::Check.paint(
            ui,
            Rect::from_center_size(
                Pos2::new(rect.left() + 12.0 + 8.0, rect.center().y),
                Vec2::splat(16.0),
            ),
            theme.ok,
        );
        pen::paint_text(
            ui,
            Pos2::new(rect.left() + 12.0 + 16.0 + 10.0, rect.center().y),
            text,
            theme.body(13.0),
            theme.ok,
        );
        height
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
    /// @param title the bold and the grey part of the head.
    /// @param rows the hosts to list.
    /// @param from_config true for the hosts of `~/.ssh/config`.
    /// @param search the search text, for marking matches.
    /// @param empty the text shown when there are no rows.
    /// @return what a click asked for, if anything.
    #[expect(
        clippy::too_many_arguments,
        reason = "one card drawn from several pieces of the page state"
    )]
    fn host_card(
        &self,
        ui: &mut Ui,
        rect: Rect,
        title: (&str, &str),
        rows: &[HostRow],
        from_config: bool,
        search: &str,
        empty: &str,
    ) -> Option<RowAction> {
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
            title.0,
            theme.bold(12.0),
            theme.ink2,
        );
        pen::paint_text(
            ui,
            Pos2::new(title_rect.right() + 2.0, head.center().y),
            title.1,
            theme.body(12.0),
            theme.muted,
        );

        let mut action = None;
        if from_config {
            // Always shown, also while searching; off while the file does not exist.
            let exists = self.config.exists;
            pen::place(
                ui,
                Rect::from_min_max(head.min, Pos2::new(head.right() - 12.0, head.bottom())),
                pen::row_from_right(),
                "open-config",
                |ui| {
                    let response = Button::new("Open ~/.ssh/config")
                        .icon(Icon::File)
                        .size(ButtonSize::Tiny)
                        .enabled(exists)
                        .show(ui);
                    if exists {
                        if response.clicked() {
                            action = Some(RowAction::OpenConfig);
                        }
                    } else {
                        response.on_hover_text(MISSING_TOOLTIP);
                    }
                },
            );
        }

        let columns = host_columns(rect);
        if rows.is_empty() {
            let area = Rect::from_min_max(
                Pos2::new(rect.left() + 8.0, head.bottom() + 8.0),
                Pos2::new(rect.right() - 8.0, head.bottom() + 72.0),
            );
            pen::empty_state(ui, area, empty);
            return action;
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
        for (position, row) in rows.iter().enumerate() {
            let index = row.index;
            let line =
                Rect::from_min_size(Pos2::new(rect.left(), y), Vec2::new(rect.width(), 37.0));
            let response = ui.interact(line, ui.scope_id().with((title.0, index)), Sense::click());
            let selected =
                !from_config && search.is_empty() && row.id.is_some() && row.id == self.selected;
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
                &row.name,
                search,
                theme.bold(13.0),
                theme.ink,
                columns.1 - columns.0 - 34.0,
            );
            paint_marked(
                ui,
                Pos2::new(columns.1, line.center().y),
                &row.address,
                search,
                theme.mono(12.0),
                theme.ink2,
                columns.2 - columns.1 - 10.0,
            );
            let (chip_icon, chip_text, chip_kind) = &row.chip;
            pen::place(
                ui,
                Rect::from_min_max(
                    Pos2::new(columns.2, line.top()),
                    Pos2::new(columns.2 + 124.0, line.bottom()),
                ),
                pen::row(),
                ("chip", title.0, index),
                |ui| {
                    pen::chip(ui, *chip_icon, chip_text, *chip_kind, 128.0);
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
                ("actions", title.0, index),
                |ui| {
                    if from_config {
                        if Button::new("Import")
                            .icon(Icon::Import)
                            .size(ButtonSize::Tiny)
                            .show(ui)
                            .clicked()
                        {
                            action = Some(RowAction::Import(index));
                        }
                    } else if Button::new("")
                        .icon(Icon::More)
                        .icon_size(14.0)
                        .size(ButtonSize::Tiny)
                        .show(ui)
                        .on_hover_text("Edit profile")
                        .clicked()
                    {
                        action = Some(RowAction::Edit(index));
                    }
                    if Button::new("SFTP")
                        .size(ButtonSize::Tiny)
                        .show(ui)
                        .clicked()
                    {
                        action = Some(RowAction::Sftp(index));
                    }
                    if Button::new("Terminal")
                        .icon(Icon::Terminal)
                        .size(ButtonSize::Tiny)
                        .show(ui)
                        .clicked()
                    {
                        action = Some(RowAction::Terminal(index));
                    }
                },
            );
            if action.is_none() {
                if response.double_clicked() {
                    action = Some(RowAction::Sftp(index));
                } else if response.clicked() && !from_config {
                    action = Some(RowAction::Select(index));
                }
            }
            y = line.bottom();
        }
        action
    }
}

/// Builds the row of a profile.
///
/// @param index the profile's place in the list.
/// @param profile the profile.
/// @return the row.
fn profile_row(index: usize, profile: &Profile) -> HostRow {
    let chip = match profile.login {
        Login::Key if profile.key_file.trim().is_empty() => {
            (Some(Icon::Warn), "No key".to_owned(), ChipKind::Warn)
        }
        Login::Key => (
            Some(Icon::Key),
            file_name(&profile.key_file),
            ChipKind::Primary,
        ),
        Login::Password => (Some(Icon::Lock), "Password".to_owned(), ChipKind::Grey),
    };
    HostRow {
        index,
        id: Some(profile.id.clone()),
        name: profile.name.clone(),
        address: profile.address(),
        chip,
    }
}

/// Builds the row of a host of `~/.ssh/config`.
///
/// @param index the host's place in the list.
/// @param host the host.
/// @return the row.
fn config_row(index: usize, host: &ConfigHost) -> HostRow {
    let chip = if let Some(key) = host.identity_files.first() {
        (Some(Icon::Key), file_name(key), ChipKind::Grey)
    } else if let Some(jump) = host.proxy_jump.as_deref() {
        let first = jump.split(',').next().unwrap_or(jump);
        (None, format!("via {first}"), ChipKind::Grey)
    } else {
        (None, "Default".to_owned(), ChipKind::Grey)
    };
    HostRow {
        index,
        id: None,
        name: host.name.clone(),
        address: host.address(),
        chip,
    }
}

/// The height of a host card with some rows; an empty card has room for the empty state.
///
/// @param rows the number of rows.
/// @return the height.
fn card_height(rows: usize) -> f32 {
    if rows == 0 {
        return 34.0 + 80.0;
    }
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

/// Tells whether a host row matches the search text (name or address, any case).
///
/// @param row the row.
/// @param search the trimmed search text.
/// @return true when it matches or the search is empty.
fn matches_row(row: &HostRow, search: &str) -> bool {
    if search.is_empty() {
        return true;
    }
    let search = search.to_lowercase();
    row.name.to_lowercase().contains(&search) || row.address.to_lowercase().contains(&search)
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

#[cfg(test)]
mod tests {
    use super::{file_name, profile_row, split_match};
    use crate::ui::icons::Icon;
    use crate::ui::pen::ChipKind;
    use penssh_core::fixtures;

    #[test]
    fn splits_around_the_match() {
        assert_eq!(split_match("shop-staging", "st"), ("shop-", "st", "aging"));
        assert_eq!(split_match("web-01", "st"), ("web-01", "", ""));
    }

    #[test]
    fn key_file_names() {
        assert_eq!(file_name("~/.ssh/servers_ed25519"), "servers_ed25519");
        assert_eq!(file_name(r"D:\keys\storage.ppk"), "storage.ppk");
    }

    #[test]
    fn a_key_profile_without_a_file_shows_a_yellow_no_key_chip() {
        let profiles = fixtures::profiles();
        let no_key = profiles.iter().find(|profile| profile.name == "web-02");
        let row = profile_row(4, no_key.unwrap());
        assert_eq!(
            row.chip,
            (Some(Icon::Warn), "No key".to_owned(), ChipKind::Warn)
        );
        // A key profile with a file shows its name; a password profile says Password.
        let web = profile_row(0, &profiles[0]);
        assert_eq!(web.chip.1, "servers_ed25519");
        assert_eq!(web.chip.2, ChipKind::Primary);
        let password = profile_row(2, &profiles[2]);
        assert_eq!(password.chip.1, "Password");
        // Only spaces are no file either.
        let mut blank = profiles[0].clone();
        blank.key_file = "  ".to_owned();
        assert_eq!(profile_row(0, &blank).chip.1, "No key");
    }
}
