// Design screens: 1.11, 1.11b, 2.3, 2.3b (host key questions), 2.4 (password prompt).

//! The dialogs of a connection: the host key questions (new and changed key) and the password
//! prompt, with the bodies other windows share.

use super::{
    Badge, Button, ButtonKind, Color32, Head, Icon, InputStyle, Key, OpenPrompt, Prompt,
    PromptAnswer, Secret, SftpWindow, Ui, Vec2, dialog, egui, pen, theme,
};

impl SftpWindow {
    /// Draws the first-connection host key dialog (screen 2.3).
    ///
    /// @param ctx the egui context.
    /// @param id the dialog id.
    /// @return true when it closes.
    pub(super) fn host_key_dialog(&mut self, ctx: &egui::Context, id: egui::Id) -> bool {
        let theme = theme();
        let mut close = false;
        let mut trusted = false;
        let Some(OpenPrompt {
            prompt:
                Prompt::HostKeyNew {
                    hop,
                    host,
                    key_type,
                    fingerprint,
                },
            ..
        }) = self.prompt.clone()
        else {
            return true;
        };
        let host = if host.starts_with(&hop) {
            host
        } else {
            format!("{host} ({hop})")
        };
        let save = &mut self.save_host_key;
        let head = Head {
            badge: Badge::Icon(Icon::Shield, theme.primary, theme.primary_tint),
            title: "Trust this server?",
            subtitle: &[],
        };
        let escape = dialog::show(
            ctx,
            id,
            460.0,
            &head,
            |ui| host_key_new_body(ui, &host, &key_type, &fingerprint, save),
            |ui| {
                if Button::new("Cancel").show(ui).clicked() {
                    close = true;
                }
                dialog::right_side(ui, |ui| {
                    if Button::primary("Trust and connect").show(ui).clicked() {
                        trusted = true;
                    }
                });
            },
        );
        if trusted {
            let save = self.save_host_key;
            self.answer(PromptAnswer::TrustHostKey { save });
            return true;
        }
        if close || escape {
            self.answer(PromptAnswer::Cancel);
            return true;
        }
        false
    }

    /// Draws the warning about a changed host key (screen 2.3b). Cancel is the default.
    ///
    /// @param ctx the egui context.
    /// @param id the dialog id.
    /// @return true when it closes.
    pub(super) fn host_key_changed_dialog(&mut self, ctx: &egui::Context, id: egui::Id) -> bool {
        let theme = theme();
        let mut close = false;
        let mut replace = false;
        let Some(OpenPrompt {
            prompt:
                Prompt::HostKeyChanged {
                    hop,
                    host,
                    key_type,
                    saved_fingerprint,
                    fingerprint,
                },
            ..
        }) = self.prompt.clone()
        else {
            return true;
        };
        let host = if host.starts_with(&hop) {
            host
        } else {
            format!("{host} ({hop})")
        };
        let head = Head {
            badge: Badge::Icon(Icon::Warn, theme.error_dot, theme.error_box),
            title: "The server's key has changed",
            subtitle: &[],
        };
        let escape = dialog::show(
            ctx,
            id,
            500.0,
            &head,
            |ui| host_key_changed_body(ui, &host, &key_type, &saved_fingerprint, &fingerprint),
            |ui| {
                if Button::new("Replace the saved key")
                    .kind(ButtonKind::Danger)
                    .show(ui)
                    .clicked()
                {
                    replace = true;
                }
                dialog::right_side(ui, |ui| {
                    if Button::primary("Cancel").show(ui).clicked() {
                        close = true;
                    }
                });
            },
        );
        if replace {
            self.answer(PromptAnswer::ReplaceHostKey);
            return true;
        }
        if close || escape {
            self.answer(PromptAnswer::Cancel);
            return true;
        }
        false
    }

    /// Draws the Password dialog (screen 2.4). The password stays in memory only until the
    /// dialog closes.
    ///
    /// @param ctx the egui context.
    /// @param id the dialog id.
    /// @return true when it closes.
    pub(super) fn password_dialog(&mut self, ctx: &egui::Context, id: egui::Id) -> bool {
        let theme = theme();
        let mut close = false;
        let connect = std::cell::Cell::new(false);
        let Some(open) = self.prompt.clone() else {
            return true;
        };
        let (title, label, wrong, wrong_text, can_remember, hint, action) = match &open.prompt {
            Prompt::Password {
                target,
                wrong,
                can_remember,
            } => (
                format!("Password for {target}"),
                "Password",
                *wrong,
                "The password was not accepted.",
                *can_remember,
                "Saved only after the login works. Forget it later from the profile.",
                "Connect",
            ),
            Prompt::Passphrase {
                file_name, wrong, ..
            } => (
                format!("Passphrase for {file_name}"),
                "Passphrase",
                *wrong,
                "Wrong passphrase. Try again.",
                true,
                "The key is also unlocked on the Keys page.",
                "Unlock",
            ),
            _ => return true,
        };
        let head = Head {
            badge: Badge::Icon(Icon::Lock, theme.primary, theme.primary_tint),
            title: &title,
            subtitle: &[],
        };
        let focus = std::mem::take(&mut self.focus_password);
        let password = &mut self.password;
        let remember = &mut self.remember_password;
        let escape = dialog::show(
            ctx,
            id,
            420.0,
            &head,
            |ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 5.0;
                    pen::field_label(ui, label);
                    let width = ui.available_width();
                    let response = pen::text_input(
                        ui,
                        "password",
                        password,
                        "",
                        width,
                        InputStyle {
                            password: true,
                            error: wrong,
                            ..InputStyle::default()
                        },
                    );
                    if focus {
                        response.request_focus();
                    }
                    if response.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter)) {
                        connect.set(true);
                    }
                    if wrong {
                        pen::wrapped(ui, wrong_text, theme.body(12.0), theme.error_text);
                    }
                });
                if can_remember {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 6.0;
                        pen::checkbox(
                            ui,
                            remember,
                            &[(
                                "Remember in Windows Credential Manager",
                                theme.body(13.0),
                                theme.ink,
                            )],
                        );
                        ui.horizontal(|ui| {
                            ui.add_space(24.0);
                            pen::wrapped(ui, hint, theme.body(12.0), theme.muted);
                        });
                    });
                }
            },
            |ui| {
                if Button::new("Cancel").show(ui).clicked() {
                    close = true;
                }
                dialog::right_side(ui, |ui| {
                    if Button::primary(action).show(ui).clicked() {
                        connect.set(true);
                    }
                });
            },
        );
        if connect.get() {
            let secret = Secret::take(&mut self.password);
            let remember = can_remember && self.remember_password;
            self.answer(PromptAnswer::Secret { secret, remember });
            return true;
        }
        if close || escape {
            self.answer(PromptAnswer::Cancel);
            return true;
        }
        false
    }
}

/// Draws the label / value table of the host key dialogs: labels 90 points wide.
///
/// @param ui the dialog body.
/// @param rows label, value, mono font, value colour.
pub(super) fn key_table(ui: &mut Ui, rows: &[(&str, &str, bool, Color32)]) {
    let theme = theme();
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 6.0;
        for (label, value, mono, color) in rows {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                ui.allocate_ui_with_layout(
                    Vec2::new(90.0, 18.0),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.set_width(90.0);
                        pen::text(ui, label, theme.body(13.0), theme.muted);
                    },
                );
                let font = if *mono {
                    theme.mono(12.0)
                } else {
                    theme.body(13.0)
                };
                ui.allocate_ui_with_layout(
                    Vec2::new(ui.available_width(), 18.0),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        pen::wrapped(ui, value, font, *color);
                    },
                );
            });
        }
    });
}

/// Draws the body of the first-connection host key dialog (screen 2.3): the text, the key table
/// and the "Save it in ~/.ssh/known_hosts" box. The main window draws the same body for the host
/// keys that other programs meet (screen 1.11).
///
/// @param ui the dialog body.
/// @param host the host as the table shows it: `web-01.example.com:22`.
/// @param key_type the key type: "ED25519".
/// @param fingerprint the key's `SHA256:…` fingerprint.
/// @param save the state of the box.
pub(crate) fn host_key_new_body(
    ui: &mut Ui,
    host: &str,
    key_type: &str,
    fingerprint: &str,
    save: &mut bool,
) {
    let theme = theme();
    pen::wrapped(
        ui,
        "PenSSH has not connected to this server before. Check that the fingerprint matches the one your server admin gave you.",
        theme.body(13.0),
        theme.ink,
    );
    key_table(
        ui,
        &[
            ("Host", host, true, theme.ink),
            ("Key type", key_type, false, theme.ink),
            ("Fingerprint", fingerprint, true, theme.ink),
        ],
    );
    pen::checkbox(
        ui,
        save,
        &[
            ("Save it in ", theme.body(13.0), theme.ink),
            ("~/.ssh/known_hosts", theme.mono(12.0), theme.ink),
            (" (also used by ssh.exe)", theme.body(13.0), theme.ink),
        ],
    );
}

/// Draws the body of the changed host key dialog (screen 2.3b): the warning, the table of the
/// saved and the new key and the hint. The main window draws the same body for the host keys
/// that other programs meet (screen 1.11b).
///
/// @param ui the dialog body.
/// @param host the host as the table shows it.
/// @param key_type the key type: "ED25519".
/// @param saved_fingerprint the saved key's `SHA256:…` fingerprint.
/// @param fingerprint the new key's `SHA256:…` fingerprint.
pub(crate) fn host_key_changed_body(
    ui: &mut Ui,
    host: &str,
    key_type: &str,
    saved_fingerprint: &str,
    fingerprint: &str,
) {
    let theme = theme();
    let saved = format!("{key_type} {saved_fingerprint}");
    let new = format!("{key_type} {fingerprint}");
    pen::note(
        ui,
        Some((Icon::Warn, theme.error_dot)),
        theme.error_box,
        None,
        |ui| {
            pen::spans(
                ui,
                &[
                    (
                        "The server's key is not the one saved in ",
                        theme.body(13.0),
                        theme.ink,
                    ),
                    ("~/.ssh/known_hosts", theme.mono(12.0), theme.ink),
                    (
                        ". Someone may be intercepting the connection, or the server was reinstalled.",
                        theme.body(13.0),
                        theme.ink,
                    ),
                ],
            );
        },
    );
    key_table(
        ui,
        &[
            ("Host", host, true, theme.ink),
            ("Saved key", saved.as_str(), true, theme.ink),
            ("New key", new.as_str(), true, theme.error_text),
        ],
    );
    pen::wrapped(
        ui,
        "Ask the server admin whether the key changed before you replace it.",
        theme.body(12.0),
        theme.muted,
    );
}
