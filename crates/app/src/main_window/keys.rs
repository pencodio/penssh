// Design screens: 1.3, 1.3b, 1.3c, 1.3d, 1.6, 1.6b.

//! The Keys page of the main window and its Unlock key dialog, which is also asked before a
//! terminal (1.6, 1.6b). The keys, their state and the dialog come from the agent's snapshot in
//! `penssh_core::agent`; this file only draws them and sends commands.

use std::time::Instant;

use eframe::egui::{self, Key, Pos2, Rect, Ui, Vec2, text::LayoutJob};
use penssh_core::agent::{AgentCommand, AgentStatus, KeyState, KeyView, LockAfter, UnlockPrompt};
use penssh_core::secrets::Secret;

use super::{MainWindow, OpenList, Source};
use crate::ui::dialog::{self, Badge, Head};
use crate::ui::icons::Icon;
use crate::ui::menu::{Menu, MenuItem, dropdown_box};
use crate::ui::pen::{self, Button, ButtonSize, ChipKind, InputStyle};
use crate::ui::theme::theme;

/// Height of a key row without warnings.
const ROW_HEIGHT: f32 = 54.0;

/// Where the first warning starts, below the middle of the name line.
const WARNINGS_TOP: f32 = 32.0;

/// The smallest height of a key row with warnings (as on screen 1.3).
const ROW_WITH_WARNINGS: f32 = 90.0;

/// The id of the passphrase text box, to wipe its state when the dialog closes.
const PASSPHRASE_ID: &str = "unlock-passphrase";

impl MainWindow {
    /// Draws the Keys page (screens 1.3 and 1.3d).
    ///
    /// @param ui the window.
    /// @param rect the page.
    pub(super) fn keys_page(&mut self, ui: &mut Ui, rect: Rect) {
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
        let lock_after = self.agent_view.lock_after;
        let mut pick = false;
        let mut lock_all = false;
        pen::place(
            ui,
            toolbar.shrink2(Vec2::new(12.0, 10.0)),
            pen::row(),
            "keys-toolbar",
            |ui| {
                if Button::primary("Unlock key…")
                    .icon(Icon::Unlock)
                    .show(ui)
                    .clicked()
                {
                    pick = true;
                }
                if Button::new("Lock all").icon(Icon::Lock).show(ui).clicked() {
                    lock_all = true;
                }
                ui.with_layout(pen::row_from_right(), |ui| {
                    let response = dropdown_box(ui, 110.0, 28.0, lock_after.label(), false);
                    if response.clicked() {
                        let items = LockAfter::ALL
                            .iter()
                            .map(|choice| MenuItem {
                                checked: *choice == lock_after,
                                ..MenuItem::new(choice.label(), "", None)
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
        if pick {
            self.pick_key_file();
        }
        if lock_all {
            self.agent.send(AgentCommand::LockAll);
        }

        let content = Rect::from_min_max(
            Pos2::new(rect.left() + 12.0, toolbar.bottom() + 12.0),
            Pos2::new(rect.right() - 12.0, rect.bottom() - 12.0),
        );
        let keys = self.agent_view.keys.clone();
        let mut bottom = content.top();
        if !keys.is_empty() {
            bottom = self.key_card(ui, content, &keys);
        }
        let note = Rect::from_min_max(
            Pos2::new(
                content.left(),
                bottom + if keys.is_empty() { 0.0 } else { 12.0 },
            ),
            Pos2::new(content.right(), content.bottom()),
        );
        self.keys_notes(ui, note, keys.is_empty());
    }

    /// Draws the card with the keys.
    ///
    /// @param ui the window.
    /// @param content the page below the toolbar.
    /// @param keys the keys.
    /// @return the bottom of the card.
    fn key_card(&mut self, ui: &mut Ui, content: Rect, keys: &[KeyView]) -> f32 {
        let theme = theme();
        let state_x = content.right() - 12.0 - 140.0 - 10.0 - 150.0;
        let actions_x = content.right() - 12.0 - 140.0;
        // The warnings wrap in the key column; lay them out first to know each row's height.
        let warning_width = state_x - 10.0 - content.left() - 12.0 - 41.0;
        let warnings: Vec<Vec<std::sync::Arc<egui::Galley>>> = keys
            .iter()
            .map(|key| {
                key.warnings
                    .iter()
                    .map(|warning| {
                        let job = LayoutJob::simple(
                            warning.clone(),
                            theme.body(12.0),
                            theme.warn_text,
                            warning_width,
                        );
                        ui.painter().layout_job(job)
                    })
                    .collect()
            })
            .collect();
        let row_heights: Vec<f32> = warnings.iter().map(|lines| row_height(lines)).collect();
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

        let now = Instant::now();
        let mut y = head.bottom();
        for (index, key) in keys.iter().enumerate() {
            let height = row_heights.get(index).copied().unwrap_or(ROW_HEIGHT);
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
                &key.name,
                theme.bold(13.0),
                theme.ink,
            );
            if let Some(key_type) = key.type_label.as_deref() {
                pen::place(
                    ui,
                    Rect::from_min_max(
                        Pos2::new(name.right() + 8.0, first - 11.0),
                        Pos2::new(state_x, first + 11.0),
                    ),
                    pen::row(),
                    ("key-type", index),
                    |ui| {
                        pen::chip(ui, None, key_type, ChipKind::Grey, 200.0);
                    },
                );
            }
            let detail = match key.fingerprint.as_deref() {
                Some(fingerprint) => format!("{} · {fingerprint}", key.path),
                None => key.path.clone(),
            };
            let galley = pen::elided(ui, &detail, theme.mono(12.0), state_x - 10.0 - left - 24.0);
            ui.painter()
                .galley(Pos2::new(left + 24.0, first + 13.0), galley, theme.muted);
            let mut warn_top = first + WARNINGS_TOP;
            for galley in warnings.get(index).into_iter().flatten() {
                Icon::Warn.paint(
                    ui,
                    Rect::from_center_size(
                        Pos2::new(left + 30.0, warn_top + 8.0),
                        Vec2::splat(12.0),
                    ),
                    theme.warn,
                );
                let height = galley.size().y;
                ui.painter().galley(
                    Pos2::new(left + 41.0, warn_top),
                    galley.clone(),
                    theme.warn_text,
                );
                warn_top += height;
            }

            let minutes_left = key.minutes_left(now);
            let state = Rect::from_min_max(
                Pos2::new(state_x, line.center().y - 11.0),
                Pos2::new(actions_x - 10.0, line.center().y + 11.0),
            );
            let state = if minutes_left.is_some() {
                state.translate(Vec2::new(0.0, -9.0))
            } else {
                state
            };
            let unlocked = matches!(key.state, KeyState::Unlocked { .. });
            pen::place(ui, state, pen::row(), ("key-state", index), |ui| {
                if unlocked {
                    pen::chip(ui, Some(Icon::Unlock), "Unlocked", ChipKind::Ok, 150.0);
                } else {
                    pen::chip(ui, Some(Icon::Lock), "Locked", ChipKind::Grey, 150.0);
                }
            });
            if let Some(minutes) = minutes_left {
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
            let mut command = None;
            pen::place(
                ui,
                actions,
                pen::row_from_right(),
                ("key-actions", index),
                |ui| {
                    if Button::new("Remove")
                        .size(ButtonSize::Tiny)
                        .show(ui)
                        .clicked()
                    {
                        command = Some(AgentCommand::Remove(key.id.clone()));
                    }
                    if unlocked {
                        if Button::new("Lock")
                            .icon(Icon::Lock)
                            .size(ButtonSize::Tiny)
                            .show(ui)
                            .clicked()
                        {
                            command = Some(AgentCommand::Lock(key.id.clone()));
                        }
                    } else if Button::new("Unlock")
                        .icon(Icon::Unlock)
                        .size(ButtonSize::Tiny)
                        .enabled(key.can_unlock)
                        .show(ui)
                        .clicked()
                    {
                        command = Some(AgentCommand::Unlock(key.id.clone()));
                    }
                },
            );
            if let Some(command) = command {
                self.agent.send(command);
            }
            y = line.bottom();
        }
        card.bottom()
    }

    /// Draws the notes under the key list: problems, then where the keys are served.
    ///
    /// @param ui the window.
    /// @param rect the space under the card.
    /// @param empty true when the list has no keys.
    fn keys_notes(&self, ui: &mut Ui, rect: Rect, empty: bool) {
        let theme = theme();
        let view = &self.agent_view;
        pen::place(
            ui,
            rect,
            egui::Layout::top_down(egui::Align::Min),
            "keys-note",
            |ui| {
                ui.spacing_mut().item_spacing.y = 12.0;
                if empty {
                    pen::note(
                        ui,
                        Some((Icon::Key, theme.muted)),
                        theme.subtle,
                        None,
                        |ui| {
                            pen::wrapped(
                                ui,
                                "No keys yet. Unlock key… adds a key file and unlocks it; PenSSH remembers the path, never the key.",
                                theme.body(13.0),
                                theme.ink2,
                            );
                        },
                    );
                }
                if let Some(message) = view.message.as_deref() {
                    error_note(ui, None, message);
                }
                match &view.status {
                    AgentStatus::NotRunning(reason) => {
                        let text = format!(
                            "{reason} Terminals ask for passphrases until PenSSH is started again."
                        );
                        error_note(ui, Some("The agent is not running."), &text);
                    }
                    AgentStatus::Running | AgentStatus::Starting => {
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
                                        (&view.pipe_name, theme.mono(12.0), theme.ink2),
                                        (
                                            ", open to your Windows account only.",
                                            theme.body(13.0),
                                            theme.ink2,
                                        ),
                                    ],
                                );
                            },
                        );
                    }
                }
            },
        );
    }

    /// Lets the user pick a key file (Unlock key…), adds it to the list and unlocks it.
    fn pick_key_file(&mut self) {
        if matches!(self.source, Source::Fixtures) {
            return;
        }
        let mut picker = rfd::FileDialog::new().set_title("Unlock key");
        if let Some(ssh_dir) = penssh_core::paths::ssh_dir().filter(|dir| dir.is_dir()) {
            picker = picker.set_directory(ssh_dir);
        }
        if let Some(path) = picker.pick_file() {
            self.agent.send(AgentCommand::AddAndUnlock(path));
        }
    }

    /// Wipes the passphrase field when the Unlock key dialog closed, and gives it the keyboard
    /// when the dialog opens. After a wrong passphrase the field stays marked and without the
    /// keyboard, as on screen 1.3c.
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

    /// Draws the Unlock key dialog (screens 1.3b and 1.3c).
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
        // Before a terminal (1.6) the dialog says why it asks; on the Keys page (1.3b) it does
        // not.
        let reason = prompt.profile.as_ref().map(|profile| {
            format!(
                "{profile} logs in with this key. PenSSH asks once; until the key locks, \
                 terminals and SFTP windows of every profile with this key log in without asking."
            )
        });
        let (width, remember_hint) = match reason {
            Some(_) => (
                440.0,
                "Then PenSSH unlocks it without asking. Forget it in Edit profile.",
            ),
            None => (
                420.0,
                "Then Unlock works without asking. Remove forgets it.",
            ),
        };
        let escape = dialog::show(
            ctx,
            pen::id("unlock-dialog"),
            width,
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
                        pen::wrapped(ui, remember_hint, theme.body(12.0), theme.muted);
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

/// The height of a key row: room for every warning line under the path.
///
/// @param warnings the laid-out warnings of the key.
/// @return the height in points.
fn row_height(warnings: &[std::sync::Arc<egui::Galley>]) -> f32 {
    if warnings.is_empty() {
        return ROW_HEIGHT;
    }
    let lines: f32 = warnings.iter().map(|galley| galley.size().y).sum();
    // 17 points from the row top to the name's middle, then the warnings, then 6 points.
    (17.0 + WARNINGS_TOP + lines + 6.0).max(ROW_WITH_WARNINGS)
}
/// Draws a red note with an optional bold first sentence.
///
/// @param ui where to draw.
/// @param title the bold sentence, or None.
/// @param detail the rest.
fn error_note(ui: &mut Ui, title: Option<&str>, detail: &str) {
    let theme = theme();
    pen::note(
        ui,
        Some((Icon::Warn, theme.error_dot)),
        theme.error_box,
        Some(theme.error_border),
        |ui| {
            let detail = match title {
                Some(_) => format!(" {detail}"),
                None => detail.to_owned(),
            };
            let mut parts = Vec::new();
            if let Some(title) = title {
                parts.push((title, theme.bold(13.0), theme.error_text));
            }
            parts.push((detail.as_str(), theme.body(13.0), theme.error_text));
            pen::spans(ui, &parts);
        },
    );
}
