// Design screens: 1.1, 1.1b, 1.1c, 1.1d, 1.1e, 1.1f, 1.1g, 1.1h, 1.1i (Hosts page), 1.2, 1.2b, 1.2d,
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

mod banner;
mod host_card;
mod host_columns;
mod profile_actions;
mod profile_dialog;

#[cfg(test)]
use host_card::split_match;
use host_card::{card_height, config_row, matches_row, profile_row};
pub(super) use host_columns::ColumnState;
#[cfg(any(test, feature = "design-preview"))]
pub(super) use host_columns::Handle;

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
                        let config_card = Rect::from_min_size(
                            Pos2::new(origin.x, card.bottom() + 12.0),
                            Vec2::new(width, card_height(config_rows.len())),
                        );
                        // The handles of both cards are handled first, so a drag moves both.
                        let with_head: Vec<Rect> =
                            [(card, profile_rows.len()), (config_card, config_rows.len())]
                                .into_iter()
                                .filter(|(_, rows)| *rows > 0)
                                .map(|(rect, _)| rect)
                                .collect();
                        self.host_columns.interact(ui, &with_head);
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
                        if let Some(action) = self.host_card(
                            ui,
                            config_card,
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
