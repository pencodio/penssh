// Design screens: 1.6, 1.6b (the passphrase dialog), 1.8c and 1.8f (the Password field and its
// Remember box, shared with the access cards).

//! The passphrase dialog asked before a terminal: "Unlock <key file>" with the passphrase field
//! and "Remember in Windows Credential Manager". The key, the profile and the dialog's state
//! come from the agent's snapshot in `penssh_core::agent`; this file only draws the dialog and
//! sends commands.

use eframe::egui::{self, Key};
use penssh_core::agent::{AgentCommand, UnlockPrompt};
use penssh_core::secrets::Secret;

use super::MainWindow;
use crate::ui::dialog::{self, Badge, Head};
use crate::ui::icons::Icon;
use crate::ui::pen::{self, Button, InputStyle};
use crate::ui::theme::theme;

/// The name of the passphrase text box's id, to wipe its state when the dialog closes.
const PASSPHRASE_ID: &str = "unlock-passphrase";

/// The id of a passphrase text box. It does not depend on the layout around the field, so the
/// field keeps its id (and the keyboard) when a dialog changes its layout, and wiping the text
/// box state by this id leaves no copy of the passphrase under an older id.
///
/// @param name the field's name, the same between frames.
/// @param card the card the field belongs to, or 0 for the terminal's dialog.
/// @return the id.
pub(super) fn passphrase_id(name: &str, card: u64) -> egui::Id {
    pen::id((name, card))
}

/// What [`passphrase_box`] found out while drawing.
pub(super) struct PassphraseBox {
    /// The id of the text box, to wipe its state when the passphrase is sent or dropped.
    pub id: egui::Id,
    /// Enter was pressed in the field.
    pub enter: bool,
}

/// Draws the Passphrase field with its red line after a wrong one, the "Remember in Windows
/// Credential Manager" box and its hint: the same block in the terminal dialog (1.6, 1.6b), the
/// combined access prompt (1.8b) and the unlock prompt of an allowed program (1.8d).
///
/// @param ui the dialog body.
/// @param id the text box's id, from [`passphrase_id`].
/// @param passphrase the typed text.
/// @param remember the state of the box.
/// @param wrong the last passphrase was wrong: red frame and line.
/// @param focus give the field the keyboard now.
/// @return the field's id and whether Enter was pressed in it.
pub(super) fn passphrase_box(
    ui: &mut egui::Ui,
    id: egui::Id,
    passphrase: &mut String,
    remember: &mut bool,
    wrong: bool,
    focus: bool,
) -> PassphraseBox {
    let theme = theme();
    let mut found = PassphraseBox {
        id: egui::Id::NULL,
        enter: false,
    };
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 5.0;
        pen::field_label(ui, "Passphrase");
        let width = ui.available_width();
        let response = pen::text_input_with_id(
            ui,
            id,
            passphrase,
            "",
            width,
            InputStyle {
                password: true,
                error: wrong,
                ..InputStyle::default()
            },
        );
        found.id = response.id;
        if focus {
            response.request_focus();
        }
        if response.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter)) {
            found.enter = true;
        }
        if wrong {
            pen::wrapped(
                ui,
                "Wrong passphrase. Try again.",
                theme.body(12.0),
                theme.error_text,
            );
        }
    });
    ui.vertical(|ui| {
        // The hint sits close under the checkbox (`margin-top:-6px` in the mockup).
        ui.spacing_mut().item_spacing.y = 2.0;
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
            pen::wrapped(
                ui,
                "Then PenSSH unlocks it without asking. Forget it in Edit profile.",
                theme.body(12.0),
                theme.muted,
            );
        });
    });
    found
}

/// The hint under "Remember in Windows Credential Manager" of the password prompts.
const PASSWORD_HINT: &str =
    "Saved at once: PenSSH cannot see whether the login works. Forget it in Edit profile.";

/// The red line of 1.8f, shown above the Password field after the server refused a password.
const PASSWORD_REFUSED: &str = "The server did not accept the password. Type it again.";

/// Draws the red "The server did not accept the password" line (screen 1.8f).
///
/// @param ui the dialog body.
pub(super) fn password_refused_line(ui: &mut egui::Ui) {
    let theme = theme();
    let line = pen::wrapped(ui, PASSWORD_REFUSED, theme.body(12.0), theme.error_text);
    line.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, PASSWORD_REFUSED));
}

/// Draws the Password field, the "Remember in Windows Credential Manager" box and its hint: the
/// same block in the access card of a password profile with none saved (1.8c) and in the
/// password prompt of an allowed program (1.8f). Enter is only reported; the caller decides
/// whether it means anything.
///
/// @param ui the dialog body.
/// @param id the text box's id, from [`passphrase_id`].
/// @param password the typed text.
/// @param remember the state of the box.
/// @param focus give the field the keyboard now.
/// @return the field's id and whether Enter was pressed in it.
pub(super) fn password_box(
    ui: &mut egui::Ui,
    id: egui::Id,
    password: &mut String,
    remember: &mut bool,
    focus: bool,
) -> PassphraseBox {
    let theme = theme();
    let mut found = PassphraseBox {
        id: egui::Id::NULL,
        enter: false,
    };
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 5.0;
        pen::field_label(ui, "Password");
        let width = ui.available_width();
        let response = pen::text_input_with_id(
            ui,
            id,
            password,
            "",
            width,
            InputStyle {
                password: true,
                ..InputStyle::default()
            },
        );
        found.id = response.id;
        if focus {
            response.request_focus();
        }
        if response.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter)) {
            found.enter = true;
        }
    });
    ui.vertical(|ui| {
        // The hint sits close under the checkbox (`margin-top:-6px` in the mockup).
        ui.spacing_mut().item_spacing.y = 2.0;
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
            let hint = pen::wrapped(ui, PASSWORD_HINT, theme.body(12.0), theme.muted);
            hint.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, PASSWORD_HINT));
        });
    });
    found
}

impl MainWindow {
    /// Wipes the passphrase field when the dialog closed, and gives it the keyboard when the
    /// dialog opens. After a wrong passphrase the field stays marked and without the keyboard,
    /// as on screen 1.6b. A terminal's dialog also brings the main window to the front.
    ///
    /// @param ctx the egui context.
    pub(super) fn follow_prompt(&mut self, ctx: &egui::Context) {
        let now = self
            .agent_view
            .prompt
            .as_ref()
            .map(|prompt| (prompt.key.clone(), prompt.wrong));
        let before = self.prompt_seen.take();
        let new_key = match (&before, &now) {
            (None, Some(_)) => true,
            (Some((old_key, _)), Some((key, _))) => old_key != key,
            _ => false,
        };
        let for_terminal = self
            .agent_view
            .prompt
            .as_ref()
            .is_some_and(|prompt| prompt.profile.is_some());
        if std::mem::take(&mut self.focus_main_window) {
            // Restored last frame; winit only focuses a window that is not minimized.
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Focus);
        }
        if new_key && for_terminal {
            // A terminal asked from an SFTP window, or with the main window minimized: the
            // dialog shows in the main window, so it is restored now and focused next frame
            // (winit restores it on its own thread, and ignores Focus while it is minimized).
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Visible(true));
            ctx.send_viewport_cmd_to(
                egui::ViewportId::ROOT,
                egui::ViewportCommand::Minimized(false),
            );
            self.focus_main_window = true;
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
        match (&before, &now) {
            (Some(_), None) => {
                self.clear_passphrase(ctx);
                self.remember_passphrase = false;
            }
            (None, Some((_, wrong))) if !wrong => self.focus_passphrase = true,
            (Some((old_key, _)), Some((key, wrong))) if old_key != key && !wrong => {
                self.focus_passphrase = true;
            }
            _ => {}
        }
        self.prompt_seen = now;
    }

    /// Empties the passphrase field and forgets the text box's own copy (its undo history).
    ///
    /// @param ctx the egui context.
    fn clear_passphrase(&mut self, ctx: &egui::Context) {
        drop(Secret::take(&mut self.passphrase));
        ctx.data_mut(|data| data.remove::<egui::text_edit::TextEditState>(self.passphrase_id));
    }

    /// Draws the passphrase dialog (screens 1.6 and 1.6b).
    ///
    /// @param ctx the egui context.
    /// @param prompt what the agent asks for.
    pub(super) fn unlock_dialog(&mut self, ctx: &egui::Context, prompt: &UnlockPrompt) {
        let theme = theme();
        let title = format!("Unlock {}", prompt.name);
        let type_text = prompt
            .type_label
            .as_deref()
            .map(|label| format!(" · {label}"))
            .unwrap_or_default();
        let subtitle = [
            (prompt.path.as_str(), theme.mono(12.0), theme.muted),
            (type_text.as_str(), theme.body(13.0), theme.muted),
        ];
        let head = Head {
            badge: Badge::Icon(Icon::Unlock, theme.primary, theme.primary_tint),
            title: &title,
            subtitle: &subtitle,
        };
        let focus = std::mem::take(&mut self.focus_passphrase);
        let submit = std::cell::Cell::new(false);
        let mut cancel = false;
        let passphrase = &mut self.passphrase;
        let remember = &mut self.remember_passphrase;
        let mut field_id = None;
        let reason = prompt.profile.as_ref().map(|profile| {
            format!(
                "{profile} logs in with this key. PenSSH asks once; until the key locks, \
                 terminals, SFTP windows and allowed programs of every profile with this key log in \
                 without asking."
            )
        });
        let escape = dialog::show(
            ctx,
            pen::id("unlock-dialog"),
            440.0,
            &head,
            |ui| {
                if let Some(reason) = reason.as_deref() {
                    pen::wrapped(ui, reason, theme.body(13.0), theme.ink);
                }
                let boxed = passphrase_box(
                    ui,
                    passphrase_id(PASSPHRASE_ID, 0),
                    passphrase,
                    remember,
                    prompt.wrong,
                    focus,
                );
                field_id = Some(boxed.id);
                if boxed.enter {
                    submit.set(true);
                }
            },
            |ui| {
                if Button::new("Cancel").show(ui).clicked() {
                    cancel = true;
                }
                dialog::right_side(ui, |ui| {
                    let button = match prompt.profile {
                        Some(_) => Button::primary("Unlock and open terminal").icon(Icon::Terminal),
                        None => Button::primary("Unlock"),
                    };
                    if button.enabled(!prompt.checking).show(ui).clicked() {
                        submit.set(true);
                    }
                });
            },
        );
        if let Some(id) = field_id {
            self.passphrase_id = id;
        }
        if cancel || escape {
            self.agent.send(AgentCommand::CancelPrompt);
            self.clear_passphrase(ctx);
            return;
        }
        if submit.get() && !prompt.checking && !self.passphrase.is_empty() {
            let passphrase = Secret::take(&mut self.passphrase);
            ctx.data_mut(|data| data.remove::<egui::text_edit::TextEditState>(self.passphrase_id));
            self.agent.send(AgentCommand::SubmitPassphrase {
                key: prompt.key.clone(),
                passphrase,
                remember: self.remember_passphrase,
            });
        }
    }
}
