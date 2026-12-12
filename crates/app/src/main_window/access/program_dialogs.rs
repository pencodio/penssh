// Design screens: 1.8c, 1.8d, 1.8f (the password and unlock prompts of an allowed program), 1.11,
// 1.11b (host keys that other programs meet).

//! The dialogs for a program that is allowed already: the unlock prompt of a locked key, the
//! password prompt and the host key dialogs.

use super::{
    AccessCard, AccessCommand, Badge, Button, ButtonKind, Cell, Head, HostKeyCard, Icon,
    MainWindow, dialog, egui, host_key_changed_body, host_key_new_body, labeled, passphrase_box,
    passphrase_id, password_box, password_refused_line, pen, profile_addresses, profile_names,
    stopped_waiting_note, theme,
};

impl MainWindow {
    /// Draws the unlock prompt of an allowed program whose key is locked (screen 1.8d), drawn
    /// like the terminal's prompt of screen 1.6. Escape is Cancel.
    ///
    /// @param ctx the egui context.
    /// @param card the card.
    pub(super) fn unlock_for_program_dialog(&mut self, ctx: &egui::Context, card: &AccessCard) {
        let theme = theme();
        let key_name = card.key.as_ref().map_or("key", |key| key.name.as_str());
        let title = format!("Unlock {key_name}");
        let type_text = card
            .key
            .as_ref()
            .and_then(|key| key.type_label.as_deref())
            .map(|label| format!(" · {label}"))
            .unwrap_or_default();
        // A key without a file is one PenSSH keeps itself.
        let place = card
            .key
            .as_ref()
            .map(|key| key.file.display().to_string())
            .filter(|path| !path.is_empty());
        let place_part = match place.as_deref() {
            Some(path) => (path, theme.mono(12.0), theme.muted),
            None => ("Kept by PenSSH", theme.body(13.0), theme.muted),
        };
        let subtitle = [
            place_part,
            (type_text.as_str(), theme.body(13.0), theme.muted),
        ];
        let head = Head {
            badge: Badge::Icon(Icon::Unlock, theme.primary, theme.primary_tint),
            title: &title,
            subtitle: &subtitle,
        };
        let reason = format!(
            "{} wants to use this key for {}.",
            card.program.name,
            profile_names(card)
        );
        // A card that arrives while the user types elsewhere never takes the keyboard.
        let focus =
            self.access.focused.insert(card.id) && ctx.memory(|memory| memory.focused().is_none());
        let typed = self.access.typed.entry(card.id).or_default();
        let submit = Cell::new(false);
        let mut cancel = false;
        let mut field_id = None;
        let escape = dialog::show(
            ctx,
            pen::id("unlock-for-program-dialog"),
            440.0,
            &head,
            |ui| {
                pen::wrapped(ui, &reason, theme.body(13.0), theme.ink);
                let boxed = passphrase_box(
                    ui,
                    passphrase_id("access-passphrase", card.id),
                    &mut typed.text,
                    &mut typed.remember,
                    card.wrong_passphrase,
                    focus,
                );
                field_id = Some(boxed.id);
                if boxed.enter {
                    submit.set(true);
                }
                if card.stopped_waiting {
                    stopped_waiting_note(ui);
                }
            },
            |ui| {
                if Button::new("Cancel").show(ui).clicked() {
                    cancel = true;
                }
                dialog::right_side(ui, |ui| {
                    let unlock = Button::primary("Unlock")
                        .icon(Icon::Unlock)
                        .enabled(!card.checking);
                    if unlock.show(ui).clicked() {
                        submit.set(true);
                    }
                });
            },
        );
        typed.field_id = field_id;
        if cancel || escape {
            self.access.wipe(ctx, card.id);
            self.programs
                .send_access(AccessCommand::CancelUnlock { card: card.id });
            return;
        }
        if submit.get() && !card.checking && self.access.has_text(card.id) {
            let (passphrase, remember) = self.access.take(ctx, card.id);
            self.programs.send_access(AccessCommand::Unlock {
                card: card.id,
                passphrase,
                remember,
            });
        }
    }

    /// Draws the password prompt of an allowed program (screen 1.8f): no password is saved for
    /// the profile, or the server did not accept the last one. Log in sends the typed password;
    /// Cancel and Escape send CancelPassword. Enter in the field is Log in, as in 1.8d.
    ///
    /// @param ctx the egui context.
    /// @param card the card.
    pub(super) fn password_for_program_dialog(&mut self, ctx: &egui::Context, card: &AccessCard) {
        let theme = theme();
        let title = card.title();
        let head = Head {
            badge: Badge::Icon(Icon::Lock, theme.primary, theme.primary_tint),
            title: &title,
            subtitle: &[],
        };
        let program_line = format!(
            "{} wants to log in to {}.",
            card.program.name,
            profile_addresses(card)
        );
        // A card that arrives while the user types elsewhere never takes the keyboard.
        let focus =
            self.access.focused.insert(card.id) && ctx.memory(|memory| memory.focused().is_none());
        let typed = self.access.typed.entry(card.id).or_default();
        let submit = Cell::new(false);
        let mut cancel = false;
        let mut field_id = None;
        let escape = dialog::show(
            ctx,
            pen::id("password-for-program-dialog"),
            440.0,
            &head,
            |ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    let line = pen::spans(
                        ui,
                        &[
                            (
                                &format!("{} wants to log in to ", card.program.name),
                                theme.body(13.0),
                                theme.ink,
                            ),
                            (&profile_addresses(card), theme.mono(12.0), theme.ink),
                            (".", theme.body(13.0), theme.ink),
                        ],
                    );
                    labeled(line, &program_line);
                    if card.password_rejected {
                        password_refused_line(ui);
                    }
                });
                let boxed = password_box(
                    ui,
                    passphrase_id("access-password", card.id),
                    &mut typed.text,
                    &mut typed.remember,
                    focus,
                );
                field_id = Some(boxed.id);
                if boxed.enter {
                    submit.set(true);
                }
                if card.stopped_waiting {
                    stopped_waiting_note(ui);
                }
            },
            |ui| {
                if Button::new("Cancel").show(ui).clicked() {
                    cancel = true;
                }
                dialog::right_side(ui, |ui| {
                    if Button::primary("Log in")
                        .enabled(!card.checking)
                        .show(ui)
                        .clicked()
                    {
                        submit.set(true);
                    }
                });
            },
        );
        typed.field_id = field_id;
        if cancel || escape {
            self.access.wipe(ctx, card.id);
            self.programs
                .send_access(AccessCommand::CancelPassword { card: card.id });
            return;
        }
        if submit.get() && !card.checking && self.access.has_text(card.id) {
            let (password, remember) = self.access.take(ctx, card.id);
            self.programs.send_access(AccessCommand::LogIn {
                card: card.id,
                password,
                remember,
            });
        }
    }

    /// Draws the host key dialog of another program's ssh (screens 1.11 and 1.11b): the texts of
    /// 2.3 or 2.3b with the line naming the program first. Escape is Cancel.
    ///
    /// @param ctx the egui context.
    /// @param card the dialog.
    pub(super) fn program_host_key_dialog(&mut self, ctx: &egui::Context, card: &HostKeyCard) {
        let theme = theme();
        let head = if card.changed {
            Head {
                badge: Badge::Icon(Icon::Warn, theme.error_dot, theme.error_box),
                title: "The server's key has changed",
                subtitle: &[],
            }
        } else {
            Head {
                badge: Badge::Icon(Icon::Shield, theme.primary, theme.primary_tint),
                title: "Trust this server?",
                subtitle: &[],
            }
        };
        let host = if card.host.contains(':') {
            format!("[{}]:{}", card.host, card.port)
        } else {
            format!("{}:{}", card.host, card.port)
        };
        let saved_fingerprint = card.saved_fingerprint.clone().unwrap_or_default();
        let save = self.access.save_host_key.entry(card.id).or_insert(true);
        let mut trust = false;
        let mut cancel = false;
        let escape = dialog::show(
            ctx,
            pen::id("program-host-key-dialog"),
            500.0,
            &head,
            |ui| {
                let connecting = format!("{} is connecting ({}).", card.program, card.chain);
                let line = pen::spans(
                    ui,
                    &[
                        (
                            &format!("{} is connecting (", card.program),
                            theme.body(12.0),
                            theme.muted,
                        ),
                        (&card.chain, theme.mono(12.0), theme.muted),
                        (").", theme.body(12.0), theme.muted),
                    ],
                );
                labeled(line, &connecting);
                if card.changed {
                    host_key_changed_body(
                        ui,
                        &host,
                        &card.key_type,
                        &saved_fingerprint,
                        &card.fingerprint,
                    );
                } else {
                    host_key_new_body(ui, &host, &card.key_type, &card.fingerprint, save);
                }
                if card.stopped_waiting {
                    stopped_waiting_note(ui);
                }
            },
            |ui| {
                if card.changed {
                    if Button::new("Replace the saved key")
                        .kind(ButtonKind::Danger)
                        .show(ui)
                        .clicked()
                    {
                        trust = true;
                    }
                    dialog::right_side(ui, |ui| {
                        if Button::primary("Cancel").show(ui).clicked() {
                            cancel = true;
                        }
                    });
                } else {
                    if Button::new("Cancel").show(ui).clicked() {
                        cancel = true;
                    }
                    dialog::right_side(ui, |ui| {
                        if Button::primary("Trust and connect").show(ui).clicked() {
                            trust = true;
                        }
                    });
                }
            },
        );
        // Replacing a saved key always saves the new one.
        let save_it = *save || card.changed;
        if trust {
            self.programs.send_access(AccessCommand::TrustHostKey {
                card: card.id,
                save: save_it,
            });
        } else if cancel || escape {
            self.programs
                .send_access(AccessCommand::CancelHostKey { card: card.id });
        }
    }
}
