// Design screens: 1.2, 1.2b, 1.2d, 1.2e, 1.2f (profile dialog, with the Name hint), 1.2c (Delete
// profile).

//! The New / Edit profile dialog and the Delete profile dialog of the Hosts page.

use penssh_core::other_programs::alias::alias_for_name;
use penssh_core::profiles::Profile;

use super::{
    Badge, Button, ButtonKind, Head, Icon, InputStyle, Key, KeyFieldView, Login, MainDialog,
    MainWindow, MenuItem, OpenList, Pos2, Rect, Segment, Sense, TerminalKind, Ui, Vec2, dialog,
    dropdown_box, egui, field, field_width, key_field, pen, theme,
};

impl MainWindow {
    // ------------------------------------------------------------------ dialogs

    /// Draws the New profile / Edit profile dialog (screens 1.2, 1.2b and 1.2d).
    ///
    /// @param ctx the egui context.
    pub(in super::super) fn profile_dialog(&mut self, ctx: &egui::Context) {
        let theme = theme();
        let mut close = false;
        let mut save = false;
        let mut delete = false;
        let mut pick_key = false;
        let mut forget_key = false;
        let mut forget = false;
        let mut terminal_box = None;
        let focus = std::mem::take(&mut self.focus_dialog);
        let default_terminal = self.default_terminal;
        let editing = self.profile.editing.is_some();
        let saving = self.profile_save.is_some();
        let key_info = self.key_box.info.clone();
        let key_message = self.key_box.message.clone();
        let key_unlocked = self.dialog_key_unlocked();
        let saved_profiles = self.store.profiles();
        let dialog_state = &mut self.profile;
        let subtitle = [(
            r"Saved in %APPDATA%\penssh\profiles.toml, with no passwords.",
            theme.body(13.0),
            theme.muted,
        )];
        let head = Head {
            badge: Badge::None,
            title: if editing {
                "Edit profile"
            } else {
                "New profile"
            },
            subtitle: &subtitle,
        };
        let escape = dialog::show(
            ctx,
            pen::id("profile-dialog"),
            500.0,
            &head,
            |ui| {
                // While Save runs the fields are read-only: what was saved is what shows.
                ui.add_enabled_ui(!saving, |ui| {
                    let form = &mut dialog_state.fields;
                    let errors = &dialog_state.errors;
                    let full = ui.available_width();
                    let half = (full - 10.0) / 2.0;
                    let mono = InputStyle {
                        mono: true,
                        ..InputStyle::default()
                    };
                    let marked = |style: InputStyle, error: &Option<String>| InputStyle {
                        error: error.is_some(),
                        ..style
                    };
                    // The form's rows are 10 px apart (the dialog body has 12 px).
                    ui.spacing_mut().item_spacing.y = 10.0;
                    let hint =
                        name_hint(saved_profiles, dialog_state.editing.as_deref(), &form.name);
                    name_row(
                        ui,
                        &mut form.name,
                        errors.name.as_deref(),
                        hint.as_deref(),
                        focus,
                        full,
                    );
                    ui.horizontal_top(|ui| {
                        field_width(ui, full - 90.0, "Host", |ui| {
                            pen::text_input(
                                ui,
                                "host",
                                &mut form.host,
                                "",
                                full - 90.0,
                                marked(mono, &errors.host),
                            );
                        });
                        field_width(ui, 80.0, "Port", |ui| {
                            pen::text_input(
                                ui,
                                "port",
                                &mut form.port,
                                "",
                                80.0,
                                marked(mono, &errors.port),
                            );
                        });
                    });
                    joined_errors(ui, &[&errors.host, &errors.port]);
                    ui.horizontal_top(|ui| {
                        field_width(ui, half, "User", |ui| {
                            pen::text_input(
                                ui,
                                "user",
                                &mut form.user,
                                "",
                                half,
                                marked(InputStyle::default(), &errors.user),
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
                            ];
                            if let Some(index) = pen::segmented(
                                ui,
                                &segments,
                                login_index(form.login),
                                32.0,
                                Some(half),
                            ) {
                                form.login = login_from_index(index);
                            }
                        });
                    });
                    joined_errors(ui, &[&errors.user]);
                    if form.login == Login::Key {
                        field(ui, "Key", |ui| {
                            let view = KeyFieldView {
                                key_file: &form.key_file,
                                info: key_info.as_ref(),
                                unlocked: key_unlocked,
                                message: key_message.as_deref(),
                                error: errors.key_file.as_deref(),
                            };
                            let events = key_field::show(ui, &view);
                            pick_key |= events.pick;
                            forget_key |= events.forget;
                        });
                    }
                    if form.login == Login::Password {
                        let saved = dialog_state.password_saved;
                        field(ui, "Password", |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 7.0;
                                let width = if saved { full - 73.0 } else { full };
                                let (rect, _) =
                                    ui.allocate_exact_size(Vec2::new(width, 32.0), Sense::hover());
                                pen::paint_input_frame(ui, rect, false);
                                let text_left = if saved {
                                    Icon::Lock.paint(
                                        ui,
                                        Rect::from_center_size(
                                            Pos2::new(rect.left() + 17.0, rect.center().y),
                                            Vec2::splat(14.0),
                                        ),
                                        theme.ok,
                                    );
                                    rect.left() + 30.0
                                } else {
                                    rect.left() + 10.0
                                };
                                let (text, color) = if saved {
                                    ("Saved in Windows Credential Manager", theme.ink)
                                } else {
                                    ("Asked when connecting", theme.muted)
                                };
                                pen::paint_text(
                                    ui,
                                    Pos2::new(text_left, rect.center().y),
                                    text,
                                    theme.body(13.0),
                                    color,
                                );
                                if saved && Button::new("Forget").show(ui).clicked() {
                                    forget = true;
                                }
                            });
                            if saved {
                                pen::text(
                                    ui,
                                    "Forget deletes it there; the next connection asks for it.",
                                    theme.body(12.0),
                                    theme.muted,
                                );
                            }
                        });
                    }
                    field(ui, "ProxyJump", |ui| {
                        pen::text_input(
                            ui,
                            "proxy-jump",
                            &mut form.proxy_jump,
                            "none",
                            full,
                            marked(InputStyle::default(), &errors.proxy_jump),
                        );
                        error_text(ui, errors.proxy_jump.as_deref());
                    });
                    ui.horizontal_top(|ui| {
                        field_width(ui, half, "Terminal", |ui| {
                            let label = form.terminal.unwrap_or(default_terminal).label();
                            let response = dropdown_box(ui, half, 32.0, label, false);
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
                                marked(mono, &errors.remote_folder),
                            );
                        });
                    });
                    joined_errors(ui, &[&errors.remote_folder]);
                    if let Some(error) = dialog_state.save_error.as_deref() {
                        pen::wrapped(ui, error, theme.body(12.0), theme.error_text);
                    }
                });
            },
            |ui| {
                if editing
                    && Button::new("Delete profile")
                        .icon(Icon::Trash)
                        .icon_size(14.0)
                        .kind(ButtonKind::Danger)
                        .enabled(!saving)
                        .show(ui)
                        .clicked()
                {
                    delete = true;
                }
                dialog::right_side(ui, |ui| {
                    let save_label = if saving { "Saving…" } else { "Save" };
                    if Button::primary(save_label)
                        .enabled(!saving)
                        .show(ui)
                        .clicked()
                    {
                        save = true;
                    }
                    // Cancel means "not saved": it waits until a running save has answered.
                    if Button::new("Cancel").enabled(!saving).show(ui).clicked() {
                        close = true;
                    }
                });
            },
        );
        if let Some(rect) = terminal_box {
            let chosen = self.profile.fields.terminal.unwrap_or(default_terminal);
            let items = TerminalKind::ALL
                .iter()
                .map(|kind| MenuItem {
                    checked: *kind == chosen,
                    ..MenuItem::new(kind.label(), "", None)
                })
                .collect();
            self.open_list(ctx, OpenList::Terminal, rect, items);
        }
        if forget && let Some(id) = self.profile.editing.clone() {
            self.forget_password(&id);
        }
        if pick_key {
            self.pick_key_file();
        }
        if forget_key {
            self.key_box.forget();
        }
        if save {
            self.save_profile();
        }
        if delete {
            self.open_dialog(MainDialog::DeleteProfile);
            return;
        }
        if !saving && (close || (escape && self.menu.is_none())) {
            self.dialog = None;
        }
    }

    /// Draws the Delete profile confirmation (screen 1.2c). Cancel is the default and goes back
    /// to Edit profile.
    ///
    /// @param ctx the egui context.
    pub(in super::super) fn delete_profile_dialog(&mut self, ctx: &egui::Context) {
        let theme = theme();
        let mut confirmed = false;
        let mut cancelled = false;
        let name = self
            .profile
            .editing
            .as_deref()
            .and_then(|id| {
                self.store
                    .profiles()
                    .iter()
                    .find(|profile| profile.id == id)
            })
            .map(|profile| profile.name.clone())
            .unwrap_or_default();
        let title = format!("Delete profile {name}?");
        let head = Head {
            badge: Badge::Icon(Icon::Trash, theme.error_dot, theme.error_box),
            title: &title,
            subtitle: &[],
        };
        let escape = dialog::show(
            ctx,
            pen::id("delete-profile-dialog"),
            420.0,
            &head,
            |ui| {
                pen::wrapped(
                    ui,
                    "The profile is removed from profiles.toml.",
                    theme.body(13.0),
                    theme.ink,
                );
                pen::wrapped(
                    ui,
                    "Key files and ~/.ssh/config are not changed.",
                    theme.body(12.0),
                    theme.muted,
                );
            },
            |ui| {
                if Button::new("Delete")
                    .kind(ButtonKind::DangerSolid)
                    .show(ui)
                    .clicked()
                {
                    confirmed = true;
                }
                dialog::right_side(ui, |ui| {
                    if Button::primary("Cancel").show(ui).clicked() {
                        cancelled = true;
                    }
                });
            },
        );
        if ctx.input(|input| input.key_pressed(Key::Enter)) {
            cancelled = true;
        }
        if confirmed {
            self.delete_profile();
            self.dialog = None;
        } else if cancelled || escape {
            self.dialog = Some(MainDialog::Profile);
        }
    }
}

/// Draws a field's error message in red, if there is one.
///
/// @param ui the field.
/// @param error the message, or None.
pub(super) fn error_text(ui: &mut Ui, error: Option<&str>) {
    if let Some(error) = error {
        let theme = theme();
        pen::wrapped(ui, error, theme.body(12.0), theme.error_text);
    }
}

/// Draws the messages of a row of fields on one line under the row (screen 1.2b).
///
/// @param ui the dialog body.
/// @param errors the messages of the row's fields.
pub(super) fn joined_errors(ui: &mut Ui, errors: &[&Option<String>]) {
    let text: Vec<&str> = errors.iter().filter_map(|error| error.as_deref()).collect();
    if text.is_empty() {
        return;
    }
    // Pull the line up to 5 points under the fields, as in the mockup.
    ui.add_space(-7.0);
    error_text(ui, Some(&text.join(" ")));
}

/// The place of a login in the Key / Password control.
///
/// @param login the login.
/// @return 0 or 1.
pub(super) fn login_index(login: Login) -> usize {
    match login {
        Login::Key => 0,
        Login::Password => 1,
    }
}

/// The login at a place of the Key / Password control.
///
/// @param index 0 or 1.
/// @return the login.
pub(super) fn login_from_index(index: usize) -> Login {
    match index {
        1 => Login::Password,
        _ => Login::Key,
    }
}

/// The Name hint's alias: what other programs call the profile (`ssh <alias>`), or None while the
/// name is empty.
///
/// @param profiles the saved profiles.
/// @param editing the id of the profile being edited, or None for a new one.
/// @param name the name as typed.
/// @return the alias to show.
fn name_hint(profiles: &[Profile], editing: Option<&str>, name: &str) -> Option<String> {
    if name.trim().is_empty() {
        return None;
    }
    Some(alias_for_name(profiles, editing, name))
}

/// Draws a labelled field whose label line also carries "Other programs: ssh <alias>" at the right
/// (muted 12 px, the alias in mono).
///
/// @param ui the dialog body.
/// @param label the label.
/// @param alias the alias for the hint, or None for no hint.
/// @param control the control.
fn field_with_hint(ui: &mut Ui, label: &str, alias: Option<&str>, control: impl FnOnce(&mut Ui)) {
    let theme = theme();
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 5.0;
        let width = ui.available_width();
        ui.allocate_ui_with_layout(
            Vec2::new(width, 0.0),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_width(width);
                pen::field_label(ui, label);
                if let Some(alias) = alias {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        // Right to left: the alias is added first, so it sits at the far right.
                        // The prefix keeps its whole width; a long alias is cut at its end.
                        let prefix = "Other programs: ssh ";
                        let prefix_font = theme.body(12.0);
                        let prefix_width = pen::elided(ui, prefix, prefix_font.clone(), f32::MAX)
                            .size()
                            .x;
                        let alias_room = ui.available_width() - prefix_width;
                        ui.scope(|ui| {
                            ui.set_max_width(alias_room);
                            let response = pen::text(ui, alias, theme.mono(12.0), theme.muted);
                            response.widget_info(|| {
                                egui::WidgetInfo::labeled(egui::Role::Label, true, alias)
                            });
                        });
                        let response = pen::text(ui, prefix, prefix_font, theme.muted);
                        response.widget_info(|| {
                            egui::WidgetInfo::labeled(egui::Role::Label, true, prefix)
                        });
                    });
                }
            },
        );
        control(ui);
    });
}

/// Draws the Name row: the label with its hint, the input and its error.
///
/// @param ui the dialog body.
/// @param name the name being typed.
/// @param error the error under the input, or None.
/// @param hint the alias for the hint, or None for no hint.
/// @param focus true to give the input the keyboard.
/// @param width the input width.
fn name_row(
    ui: &mut Ui,
    name: &mut String,
    error: Option<&str>,
    hint: Option<&str>,
    focus: bool,
    width: f32,
) {
    field_with_hint(ui, "Name", hint, |ui| {
        let style = InputStyle {
            error: error.is_some(),
            ..InputStyle::default()
        };
        let response = pen::text_input(ui, "name", name, "", width, style);
        if focus {
            response.request_focus();
        }
        error_text(ui, error);
    });
}
