// Design screens: 1.8, 1.8b, 1.8e, 1.8g (one card of the Access requests dialog).

//! One card of the Access requests dialog: its frame, the caller box and the answer buttons.

use super::{
    AccessCard, AllowScope, Button, ButtonKind, ButtonSize, Cell, ChipKind, Choice, CornerRadius,
    Frame, HashMap, HashSet, Icon, LABEL_WIDTH, Margin, Signer, Typed, Ui, Vec2, dialog, labeled,
    passphrase_box, passphrase_id, password_box, pen, profile_addresses, profile_names, theme,
    wants_line,
};

/// The parts of the window a card writes to while it is drawn.
pub(super) struct CardLook<'a> {
    /// The typed passphrases, by card id.
    pub(super) typed: &'a mut HashMap<u64, Typed>,
    /// The cards whose field already got the keyboard.
    pub(super) focused: &'a mut HashSet<u64>,
    /// What the user clicked.
    pub(super) choice: &'a Cell<Option<Choice>>,
}

/// Draws one card of the list: a bordered box with its own title, the details and its buttons.
///
/// @param ui the scrolling list.
/// @param card the card.
/// @param look where the card writes what the user does.
pub(super) fn card_frame(ui: &mut Ui, card: &AccessCard, look: &mut CardLook<'_>) {
    let theme = theme();
    Frame::new()
        .stroke(theme.line_stroke())
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 8.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                pen::text(ui, &card.title(), theme.bold(13.0), theme.ink);
                if card.requests > 1 {
                    pen::chip(
                        ui,
                        None,
                        &format!("{} requests", card.requests),
                        ChipKind::Grey,
                        120.0,
                    );
                }
            });
            card_contents(ui, card, true, look);
        });
}

/// Draws what a card shows under its title: the grey box, what the program wants, the passphrase
/// or password field, the "stopped waiting" note and, in a list, the card's buttons.
///
/// @param ui where to draw.
/// @param card the card.
/// @param in_list true for a card of the list (smaller text, its own buttons); false for the
///   one card of the dialog, whose buttons are the dialog's foot.
/// @param look where the card writes what the user does.
/// @return whether the Allow buttons may be used: off while a passphrase is missing or checked.
pub(super) fn card_contents(
    ui: &mut Ui,
    card: &AccessCard,
    in_list: bool,
    look: &mut CardLook<'_>,
) -> bool {
    let theme = theme();
    if !in_list && card.requests > 1 {
        pen::chip(
            ui,
            None,
            &format!("{} requests", card.requests),
            ChipKind::Grey,
            120.0,
        );
    }
    caller_box(ui, card);
    let font = if in_list {
        theme.body(12.0)
    } else {
        theme.body(13.0)
    };
    let wants = wants_line(card);
    labeled(pen::wrapped(ui, &wants, font, theme.ink), &wants);
    let mut enabled = !card.checking;
    if card.needs_passphrase || card.needs_password {
        let focus =
            look.focused.insert(card.id) && ui.ctx().memory(|memory| memory.focused().is_none());
        let typed = look.typed.entry(card.id).or_default();
        let boxed = if card.needs_password {
            password_box(
                ui,
                passphrase_id("access-password", card.id),
                &mut typed.text,
                &mut typed.remember,
                focus,
            )
        } else {
            passphrase_box(
                ui,
                passphrase_id("access-passphrase", card.id),
                &mut typed.text,
                &mut typed.remember,
                card.wrong_passphrase,
                focus,
            )
        };
        typed.field_id = Some(boxed.id);
        enabled = enabled && !typed.text.is_empty();
    }
    if card.stopped_waiting {
        stopped_waiting_note(ui);
    }
    if in_list {
        ui.horizontal(|ui| {
            answer_buttons(ui, card, ButtonSize::Small, enabled, look.choice);
        });
    }
    enabled
}

/// Draws the note that says the program stopped waiting (screen 1.8g).
///
/// @param ui where to draw.
pub(super) fn stopped_waiting_note(ui: &mut Ui) {
    let theme = theme();
    pen::note(
        ui,
        Some((Icon::Info, theme.muted)),
        theme.subtle,
        None,
        |ui| {
            let text = "The program stopped waiting. Your answer counts for its next try.";
            labeled(pen::wrapped(ui, text, theme.body(13.0), theme.ink2), text);
        },
    );
}

/// Draws a card's buttons: Deny on the left and the three Allow buttons on the right. The
/// primary one is "Allow for 1 hour", or "Allow once" for a profile that logs in as root. No
/// button takes Enter by itself.
///
/// @param ui a row.
/// @param card the card the buttons answer.
/// @param size the buttons' size.
/// @param enabled whether the Allow buttons may be used.
/// @param choice receives the click.
pub(super) fn answer_buttons(
    ui: &mut Ui,
    card: &AccessCard,
    size: ButtonSize,
    enabled: bool,
    choice: &Cell<Option<Choice>>,
) {
    let deny = Button::new("Deny").kind(ButtonKind::Danger).size(size);
    if deny.enabled(!card.checking).show(ui).clicked() {
        choice.set(Some(Choice::Deny(card.id)));
    }
    dialog::right_side(ui, |ui| {
        // Drawn from the right edge: the last button of the row first.
        let buttons = [
            ("Allow until PenSSH closes", AllowScope::UntilClose, false),
            (
                "Allow for 1 hour",
                AllowScope::Hour,
                primary_scope(card.root) == AllowScope::Hour,
            ),
            (
                "Allow once",
                AllowScope::Once,
                primary_scope(card.root) == AllowScope::Once,
            ),
        ];
        for (label, scope, primary) in buttons {
            let kind = if primary {
                ButtonKind::Primary
            } else {
                ButtonKind::Secondary
            };
            let button = Button::new(label).kind(kind).size(size).enabled(enabled);
            if button.show(ui).clicked() {
                choice.set(Some(Choice::Allow(card.id, scope)));
            }
        }
    });
}

/// Draws the grey box of a card: Program, Process, Started by, Command (only when the request
/// came through `penssh ssh`) and Profile.
///
/// @param ui where to draw.
/// @param card the card.
pub(super) fn caller_box(ui: &mut Ui, card: &AccessCard) {
    let theme = theme();
    Frame::new()
        .fill(theme.subtle)
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(12, 9))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            box_row(ui, "Program", |ui| {
                pen::text(ui, &card.program.name, theme.bold(13.0), theme.ink);
                if let Some(path) = &card.program.path {
                    pen::wrapped(ui, path, theme.mono(12.0), theme.ink);
                }
                match &card.program.signer {
                    Some(Signer::NotSigned) => {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            pen::icon(ui, Icon::Warn, 12.0, theme.warn);
                            let text = Signer::NotSigned.text();
                            labeled(
                                pen::text(ui, &text, theme.body(12.0), theme.warn_text),
                                &text,
                            );
                        });
                    }
                    Some(signer) => {
                        pen::text(ui, &signer.text(), theme.body(12.0), theme.muted);
                    }
                    None => {
                        pen::text(ui, "Checking the signature…", theme.body(12.0), theme.muted);
                    }
                }
            });
            if let Some(pid) = card.program.pid {
                box_row(ui, "Process", |ui| {
                    let started = card
                        .program
                        .started
                        .as_deref()
                        .map(|time| format!(" · started {time}"))
                        .unwrap_or_default();
                    pen::text(
                        ui,
                        &format!("PID {pid}{started}"),
                        theme.mono(12.0),
                        theme.ink,
                    );
                    if let Some(command_line) = &card.program.command_line {
                        pen::text(ui, command_line, theme.mono(12.0), theme.muted);
                    }
                });
            }
            box_row(ui, "Started by", |ui| {
                match card.chain.strip_suffix("(ended)") {
                    Some(chain) => {
                        let spans = pen::spans(
                            ui,
                            &[
                                (chain, theme.mono(12.0), theme.ink),
                                ("(ended)", theme.mono(12.0), theme.muted),
                            ],
                        );
                        labeled(spans, &card.chain);
                    }
                    None => {
                        let line = pen::wrapped(ui, &card.chain, theme.mono(12.0), theme.ink);
                        labeled(line, &card.chain);
                    }
                }
            });
            if let Some(command) = &card.command {
                box_row(ui, "Command", |ui| {
                    pen::wrapped(ui, command, theme.mono(12.0), theme.ink);
                });
            }
            box_row(ui, "Profile", |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    // The row is as high as its text, not as a button.
                    ui.spacing_mut().interact_size.y = 0.0;
                    pen::spans(
                        ui,
                        &[
                            (&profile_names(card), theme.body(12.0), theme.ink),
                            (" · ", theme.body(12.0), theme.ink),
                            (&profile_addresses(card), theme.mono(12.0), theme.ink),
                        ],
                    );
                    if card.root {
                        pen::icon(ui, Icon::Warn, 12.0, theme.warn);
                        pen::text(ui, "logs in as root", theme.body(12.0), theme.warn_text);
                    }
                });
            });
        });
}

/// Draws one row of the grey box: a muted label at the left and the value at the right.
///
/// @param ui the grey box.
/// @param label the label.
/// @param value draws the value's lines.
pub(super) fn box_row(ui: &mut Ui, label: &str, value: impl FnOnce(&mut Ui)) {
    let theme = theme();
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        ui.allocate_ui(Vec2::new(LABEL_WIDTH, 16.0), |ui| {
            ui.set_width(LABEL_WIDTH);
            pen::text(ui, label, theme.body(12.0), theme.muted);
        });
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            value(ui);
        });
    });
}

/// The Allow button that is the primary one: "Allow for 1 hour", or "Allow once" for a profile
/// that logs in as root.
///
/// @param root true when a profile logs in as root.
/// @return the scope of the primary button.
pub(super) fn primary_scope(root: bool) -> AllowScope {
    if root {
        AllowScope::Once
    } else {
        AllowScope::Hour
    }
}
