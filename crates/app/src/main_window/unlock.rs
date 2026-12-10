// Design screens: 1.6, 1.6b.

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

/// The id of the passphrase text box, to wipe its state when the dialog closes.
const PASSPHRASE_ID: &str = "unlock-passphrase";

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
                 terminals and SFTP windows of every profile with this key log in without asking."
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
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 5.0;
                    pen::field_label(ui, "Passphrase");
                    let width = ui.available_width();
                    let response = pen::text_input(
                        ui,
                        PASSPHRASE_ID,
                        passphrase,
                        "",
                        width,
                        InputStyle {
                            password: true,
                            error: prompt.wrong,
                            ..InputStyle::default()
                        },
                    );
                    field_id = Some(response.id);
                    if focus {
                        response.request_focus();
                    }
                    if response.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter)) {
                        submit.set(true);
                    }
                    if prompt.wrong {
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
