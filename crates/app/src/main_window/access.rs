// Design screens: 1.8, 1.8b, 1.8c, 1.8d, 1.8e, 1.8f, 1.8g (what other programs ask: access
// requests, the password of a password profile and the prompts of an allowed program), 1.9 (the Program access log), 1.11 and 1.11b (host keys
// that other programs meet, drawn like 2.3 and 2.3b).

//! The prompts of other programs (docs/spec.md, Milestone 11, "Access control" and "Host keys of
//! other programs"): the Access requests dialog with one card per waiting request, the unlock
//! prompt of a program that is allowed already, the host key dialogs and the Program access log.
//!
//! Core owns everything behind them (`penssh_core::other_programs`): this file reads
//! `access_view()` and `access_log()` each frame, draws what they say and sends
//! `AccessCommand`s. The only thing kept here is what the user is typing: a passphrase per card
//! (wiped when it is sent or its card goes away) and the "Save it in ~/.ssh/known_hosts" box of
//! each host key dialog.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};

use eframe::egui::{self, CornerRadius, Frame, Margin, Pos2, Rect, ScrollArea, Sense, Ui, Vec2};
use penssh_core::other_programs::access::{
    AccessCard, AccessCommand, AccessView, AllowScope, CardKind, HostKeyCard, LogLine,
};
use penssh_core::other_programs::signer::Signer;
use penssh_core::secrets::Secret;

use super::MainWindow;
use super::unlock::{passphrase_box, passphrase_id, password_box, password_refused_line};
use crate::sftp::window::{host_key_changed_body, host_key_new_body};
use crate::ui::dialog::{self, Badge, Head};
use crate::ui::icons::Icon;
use crate::ui::pen::{self, Button, ButtonKind, ButtonSize, ChipKind};
use crate::ui::theme::theme;

/// The height a dialog's head, foot and margins take, to leave the rest of the window to a
/// scrolling body.
const CHROME_HEIGHT: f32 = 144.0;

/// The height of a row of the Program access log (28 and its top line).
const LOG_ROW_HEIGHT: f32 = 29.0;

/// The height of the log's header.
const LOG_HEADER_HEIGHT: f32 = 28.0;

/// The width of the label column of the grey box of a card.
const LABEL_WIDTH: f32 = 80.0;

/// What the user is typing for one card or host key dialog.
#[derive(Default)]
struct Typed {
    /// The passphrase or password; wiped when it is sent or the card goes.
    text: String,
    /// "Remember in Windows Credential Manager".
    remember: bool,
    /// The text box, to drop its own copy of the text with the passphrase.
    field_id: Option<egui::Id>,
}

/// What the main window keeps for the prompts of other programs.
#[derive(Default)]
pub(super) struct AccessState {
    /// What core showed at the start of this frame.
    pub view: AccessView,
    /// The passphrases and passwords typed in cards, by card id.
    typed: HashMap<u64, Typed>,
    /// The "Save it in ~/.ssh/known_hosts" box of each host key dialog, by dialog id; ticked
    /// until the user unticks it.
    save_host_key: HashMap<u64, bool>,
    /// The cards whose passphrase or password field got the keyboard when it first showed.
    focused: HashSet<u64>,
}

/// The dialog to show now.
enum Shown {
    /// The Access requests dialog: screens 1.8, 1.8b, 1.8e and 1.8g.
    Requests(Vec<AccessCard>),
    /// The unlock prompt of an allowed program: screen 1.8d.
    Unlock(Box<AccessCard>),
    /// The password prompt of an allowed program: screen 1.8f.
    Password(Box<AccessCard>),
    /// A host key dialog: screens 1.11 and 1.11b.
    HostKey(Box<HostKeyCard>),
}

/// What a click in a dialog asks for; sent after the dialog is drawn.
#[derive(Clone, Copy)]
enum Choice {
    Deny(u64),
    Allow(u64, AllowScope),
}

/// Works out which dialog shows. Access requests come first (they are the cards the user
/// answers one by one), then the unlock or password prompt of an allowed program (the oldest
/// first), then the host key dialogs.
/// A dialog that Escape or its close button hid stays away until core shows it again.
///
/// @param view what core shows.
/// @return the dialog, or None when nothing waits or the dialog is hidden.
fn choose(view: &AccessView) -> Option<Shown> {
    if view.hidden || view.waiting() == 0 {
        return None;
    }
    let requests: Vec<AccessCard> = view
        .cards
        .iter()
        .filter(|card| card.kind == CardKind::Access)
        .cloned()
        .collect();
    if !requests.is_empty() {
        return Some(Shown::Requests(requests));
    }
    if let Some(card) = view.cards.first() {
        let card = Box::new(card.clone());
        return Some(match card.kind {
            CardKind::Password => Shown::Password(card),
            CardKind::Access | CardKind::Unlock => Shown::Unlock(card),
        });
    }
    view.host_keys
        .first()
        .map(|card| Shown::HostKey(Box::new(card.clone())))
}

/// The card's profiles for a sentence: "web-01", or "web-01 or shop-staging".
///
/// @param card the card.
/// @return the names.
fn profile_names(card: &AccessCard) -> String {
    let names: Vec<&str> = card
        .profiles
        .iter()
        .map(|profile| profile.name.as_str())
        .collect();
    names.join(" or ")
}

/// The Profile row's address part: one address, or each of several joined with " or ".
///
/// @param card the card.
/// @return the text.
fn profile_addresses(card: &AccessCard) -> String {
    let mut addresses: Vec<&str> = Vec::new();
    for profile in &card.profiles {
        if !addresses.contains(&profile.address.as_str()) {
            addresses.push(profile.address.as_str());
        }
    }
    addresses.join(" or ")
}

/// What the card says the program wants: "It wants to log in with the key servers_ed25519." or
/// "It wants the password of this profile.".
///
/// @param card the card.
/// @return the sentence.
fn wants_line(card: &AccessCard) -> String {
    match &card.key {
        Some(key) if card.needs_passphrase => format!(
            "It wants to log in with the key {}, which is locked.",
            key.name
        ),
        Some(key) => format!("It wants to log in with the key {}.", key.name),
        None => "It wants the password of this profile.".to_owned(),
    }
}

/// A count as the start of a sentence: "Two", "Three", then digits.
///
/// @param count the count, 2 or more.
/// @return the word.
fn count_word(count: usize) -> String {
    match count {
        2 => "Two".to_owned(),
        3 => "Three".to_owned(),
        other => other.to_string(),
    }
}

/// The muted lines under the subtitle of the Access requests dialog, one per program that two or
/// more cards come from.
///
/// @param cards the cards of the dialog.
/// @return the lines; empty when no program asks twice.
fn same_program_lines(cards: &[AccessCard]) -> Vec<String> {
    let view = AccessView {
        cards: cards.to_vec(),
        ..AccessView::default()
    };
    view.repeated_programs()
        .iter()
        .map(|name| {
            let count = cards
                .iter()
                .filter(|card| &card.program.name == name)
                .count();
            format!(
                "{} requests come from {name}. If you cannot tell which session one is, deny it \
                 and ask the program to try again.",
                count_word(count)
            )
        })
        .collect()
}

/// The text of the "N access request(s) waiting" part of the status bar.
///
/// @param waiting how many prompts wait.
/// @return the text.
pub(super) fn waiting_text(waiting: usize) -> String {
    if waiting == 1 {
        "1 access request waiting".to_owned()
    } else {
        format!("{waiting} access requests waiting")
    }
}

/// The text of the "N program(s) allowed" part of the status bar.
///
/// @param allowed how many programs have a grant.
/// @return the text.
pub(super) fn allowed_text(allowed: usize) -> String {
    if allowed == 1 {
        "· 1 program allowed".to_owned()
    } else {
        format!("· {allowed} programs allowed")
    }
}

/// Forgets the text box's own copy of a passphrase (its undo history).
///
/// @param ctx the egui context.
/// @param id the text box, when it was drawn.
fn forget_field(ctx: &egui::Context, id: Option<egui::Id>) {
    if let Some(id) = id {
        ctx.data_mut(|data| data.remove::<egui::text_edit::TextEditState>(id));
    }
}

impl AccessState {
    /// Wipes the passphrase typed for a card.
    ///
    /// @param ctx the egui context.
    /// @param card the card's id.
    fn wipe(&mut self, ctx: &egui::Context, card: u64) {
        if let Some(typed) = self.typed.get_mut(&card) {
            drop(Secret::take(&mut typed.text));
            forget_field(ctx, typed.field_id.take());
        }
    }

    /// Takes the passphrase typed for a card to send it, leaving the field empty.
    ///
    /// @param ctx the egui context.
    /// @param card the card's id.
    /// @return the passphrase and the state of the Remember box.
    fn take(&mut self, ctx: &egui::Context, card: u64) -> (Secret, bool) {
        let Some(typed) = self.typed.get_mut(&card) else {
            return (Secret::take(&mut String::new()), false);
        };
        let secret = Secret::take(&mut typed.text);
        forget_field(ctx, typed.field_id);
        (secret, typed.remember)
    }

    /// Whether anything is typed for a card.
    ///
    /// @param card the card's id.
    /// @return true when the field holds text.
    fn has_text(&self, card: u64) -> bool {
        self.typed
            .get(&card)
            .is_some_and(|typed| !typed.text.is_empty())
    }
}

impl MainWindow {
    /// Reads what core shows of other programs' prompts, and drops what the user typed for cards
    /// that are gone or no longer ask for a passphrase or password (another card unlocked the same
    /// key or saved the password).
    ///
    /// @param ctx the egui context.
    pub(super) fn follow_access(&mut self, ctx: &egui::Context) {
        let view = self.programs.access_view();
        let waiting: HashSet<u64> = view.cards.iter().map(|card| card.id).collect();
        let gone: Vec<u64> = self
            .access
            .typed
            .keys()
            .copied()
            .filter(|id| !waiting.contains(id))
            .collect();
        for id in gone {
            self.access.wipe(ctx, id);
            self.access.typed.remove(&id);
            self.access.focused.remove(&id);
        }
        for card in &view.cards {
            if card.kind == CardKind::Access && !card.needs_passphrase && !card.needs_password {
                self.access.wipe(ctx, card.id);
            }
        }
        let host_keys: HashSet<u64> = view.host_keys.iter().map(|card| card.id).collect();
        self.access
            .save_host_key
            .retain(|id, _| host_keys.contains(id));
        self.access.view = view;
    }

    /// Whether a dialog of another program shows over the window now.
    ///
    /// @return true when there is one.
    pub(super) fn access_dialog_shows(&self) -> bool {
        choose(&self.access.view).is_some()
    }

    /// Draws the dialog of another program that shows now and sends what the user answers.
    ///
    /// @param ctx the egui context.
    pub(super) fn show_access_dialog(&mut self, ctx: &egui::Context) {
        match choose(&self.access.view) {
            Some(Shown::Requests(cards)) => self.access_requests_dialog(ctx, &cards),
            Some(Shown::Unlock(card)) => self.unlock_for_program_dialog(ctx, &card),
            Some(Shown::Password(card)) => self.password_for_program_dialog(ctx, &card),
            Some(Shown::HostKey(card)) => self.program_host_key_dialog(ctx, &card),
            None => {}
        }
    }

    /// Sends one of a card's Allow buttons: a card with a passphrase field unlocks first with the
    /// typed text, a card with a Password field passes the typed password; the text leaves the
    /// field here.
    ///
    /// @param ctx the egui context.
    /// @param card the card.
    /// @param scope the button.
    fn send_allow(&mut self, ctx: &egui::Context, card: &AccessCard, scope: AllowScope) {
        let (mut passphrase, mut password, mut remember) = (None, None, false);
        if card.needs_passphrase {
            let (secret, typed_remember) = self.access.take(ctx, card.id);
            (passphrase, remember) = (Some(secret), typed_remember);
        } else if card.needs_password {
            let (secret, typed_remember) = self.access.take(ctx, card.id);
            (password, remember) = (Some(secret), typed_remember);
        }
        self.programs.send_access(AccessCommand::Allow {
            card: card.id,
            scope,
            passphrase,
            password,
            remember,
        });
    }

    /// Draws the Access requests dialog (screens 1.8, 1.8b, 1.8e and 1.8g): the card of the one
    /// waiting request in the dialog itself, or one card per request in a scrolling list.
    /// Escape and the close button hide it without answering anything.
    ///
    /// @param ctx the egui context.
    /// @param cards the waiting requests, oldest first.
    fn access_requests_dialog(&mut self, ctx: &egui::Context, cards: &[AccessCard]) {
        let theme = theme();
        let single = cards.len() == 1;
        let title = match cards.first() {
            Some(card) if single => card.title(),
            _ => "Access requests".to_owned(),
        };
        let subtitle_text = format!(
            "{} requests are waiting. Answer each one; nothing here answers for the others.",
            cards.len()
        );
        let subtitle = [(subtitle_text.as_str(), theme.body(13.0), theme.muted)];
        let head = Head {
            badge: Badge::Icon(Icon::Shield, theme.primary, theme.primary_tint),
            title: &title,
            subtitle: if single { &[] } else { &subtitle },
        };
        let same_program = same_program_lines(cards);
        let max_height = (ctx.content_rect().height() - CHROME_HEIGHT).max(120.0);
        let choice: Cell<Option<Choice>> = Cell::new(None);
        let can_allow = Cell::new(true);
        let typed = &mut self.access.typed;
        let focused = &mut self.access.focused;
        let escape = dialog::show(
            ctx,
            pen::id("access-requests-dialog"),
            600.0,
            &head,
            |ui| {
                ScrollArea::vertical()
                    .max_height(max_height)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 12.0;
                        for line in &same_program {
                            labeled(pen::wrapped(ui, line, theme.body(12.0), theme.muted), line);
                        }
                        for card in cards {
                            let mut look = CardLook {
                                typed: &mut *typed,
                                focused: &mut *focused,
                                choice: &choice,
                            };
                            if single {
                                can_allow.set(card_contents(ui, card, false, &mut look));
                            } else {
                                card_frame(ui, card, &mut look);
                            }
                        }
                    });
            },
            |ui| match cards {
                [card] => answer_buttons(ui, card, ButtonSize::Normal, can_allow.get(), &choice),
                _ => {
                    pen::text(
                        ui,
                        "Escape hides this dialog; the requests keep waiting.",
                        theme.body(12.0),
                        theme.muted,
                    );
                }
            },
        );
        match choice.get() {
            Some(Choice::Allow(id, scope)) => {
                if let Some(card) = cards.iter().find(|card| card.id == id) {
                    self.send_allow(ctx, card, scope);
                }
            }
            Some(Choice::Deny(id)) => self.programs.send_access(AccessCommand::Deny { card: id }),
            _ => {
                if escape {
                    // What was typed is kept only until it is sent.
                    let waiting: Vec<u64> =
                        self.access.view.cards.iter().map(|card| card.id).collect();
                    for card in waiting {
                        self.access.wipe(ctx, card);
                    }
                    self.programs.send_access(AccessCommand::Hide);
                }
            }
        }
    }

    /// Draws the unlock prompt of an allowed program whose key is locked (screen 1.8d), drawn
    /// like the terminal's prompt of screen 1.6. Escape is Cancel.
    ///
    /// @param ctx the egui context.
    /// @param card the card.
    fn unlock_for_program_dialog(&mut self, ctx: &egui::Context, card: &AccessCard) {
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
    fn password_for_program_dialog(&mut self, ctx: &egui::Context, card: &AccessCard) {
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
    fn program_host_key_dialog(&mut self, ctx: &egui::Context, card: &HostKeyCard) {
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

    /// Draws the Program access log (screen 1.9). Clear empties the log in core; Close and
    /// Escape close the dialog.
    ///
    /// @param ctx the egui context.
    pub(super) fn program_access_dialog(&mut self, ctx: &egui::Context) {
        let theme = theme();
        let lines = self.programs.access_log();
        let subtitle = [(
            "Since PenSSH started. Nothing here is saved.",
            theme.body(13.0),
            theme.muted,
        )];
        let head = Head {
            badge: Badge::Icon(Icon::Shield, theme.primary, theme.primary_tint),
            title: "Program access",
            subtitle: &subtitle,
        };
        let max_height = (ctx.content_rect().height() - CHROME_HEIGHT - 20.0).max(120.0);
        let mut clear = false;
        let mut close = false;
        let escape = dialog::show(
            ctx,
            pen::id("program-access-dialog"),
            760.0,
            &head,
            |ui| log_table(ui, &lines, max_height),
            |ui| {
                if Button::new("Clear")
                    .enabled(!lines.is_empty())
                    .show(ui)
                    .clicked()
                {
                    clear = true;
                }
                dialog::right_side(ui, |ui| {
                    if Button::primary("Close").show(ui).clicked() {
                        close = true;
                    }
                });
            },
        );
        if clear {
            self.programs.send_access(AccessCommand::ClearLog);
        }
        if close || escape {
            self.dialog = None;
        }
    }

    /// Puts the window in the state of a design screen of this file: other programs' prompts
    /// from the fixtures, with the status bar the mockup shows.
    ///
    /// @param screen the screen number: 1.8, 1.8b, 1.8c, 1.8d, 1.8e, 1.8f, 1.8g, 1.9, 1.11 or 1.11b.
    /// @return false when it is not one of them.
    #[cfg(any(test, feature = "design-preview"))]
    pub(super) fn show_access_screen(&mut self, screen: &str) -> bool {
        use super::MainDialog;
        use penssh_core::fixtures;
        let mut view = AccessView::default();
        let mut log = Vec::new();
        match screen {
            "1.8" => view.cards = vec![fixtures::access_card_web_01(1)],
            "1.8b" => {
                self.lock_every_key();
                view.cards = vec![fixtures::access_card_storage(1)];
                // Fixture text: twelve characters typed, as the mockup shows.
                self.type_passphrase(1, "fixture-text");
            }
            "1.8c" => {
                view.cards = vec![fixtures::access_card_db_backup(1)];
                // Fixture text: eight characters typed, as the mockup shows.
                self.type_passphrase(1, "fixture-");
            }
            "1.8f" => view.cards = vec![fixtures::password_card_db_backup(1)],
            "1.8d" => {
                self.lock_every_key();
                view.cards = vec![fixtures::unlock_card_web_01(1)];
                self.type_passphrase(1, "fixture-text");
            }
            "1.8e" => {
                let mut first = fixtures::access_card_web_01(1);
                first.requests = 2;
                view.cards = vec![first, fixtures::access_card_shop_staging(2)];
            }
            "1.8g" => {
                self.one_key_for_47_minutes();
                let mut card = fixtures::access_card_web_01(1);
                card.stopped_waiting = true;
                view.cards = vec![card];
            }
            "1.9" => {
                self.one_key_for_47_minutes();
                view.grants = vec![fixtures::grant_web_01()];
                log = fixtures::program_access_log();
                self.open_dialog(MainDialog::ProgramAccess);
            }
            "1.11" => view.host_keys = vec![fixtures::host_key_card(1, false)],
            "1.11b" => view.host_keys = vec![fixtures::host_key_card(1, true)],
            _ => return false,
        }
        self.set_other_programs(penssh_core::other_programs::OtherPrograms::fixed_access(
            view, log,
        ));
        self.follow_access(&egui::Context::default());
        true
    }

    /// Fills a card's passphrase or password field, as if the user had typed (fixtures and tests).
    ///
    /// @param card the card's id.
    /// @param text the text.
    #[cfg(any(test, feature = "design-preview"))]
    pub fn type_passphrase(&mut self, card: u64, text: &str) {
        self.access.typed.entry(card).or_default().text = text.to_owned();
    }

    /// Leaves one fixture key unlocked for 47 minutes, as screens 1.8g and 1.9 show.
    #[cfg(any(test, feature = "design-preview"))]
    fn one_key_for_47_minutes(&mut self) {
        self.agent.edit_fixed(|snapshot| {
            for key in &mut snapshot.keys {
                key.state = penssh_core::agent::KeyState::Locked;
            }
            if let Some(key) = snapshot.keys.first_mut() {
                let seconds = 46 * 60 + 30;
                key.state = penssh_core::agent::KeyState::Unlocked {
                    locks_at: Some(
                        std::time::Instant::now() + std::time::Duration::from_secs(seconds),
                    ),
                };
            }
        });
    }

    /// The passphrase or password typed for a card (tests).
    ///
    /// @param card the card's id.
    /// @return the text; empty when none.
    #[cfg(test)]
    pub fn typed_passphrase(&self, card: u64) -> String {
        self.access
            .typed
            .get(&card)
            .map(|typed| typed.text.clone())
            .unwrap_or_default()
    }

    /// The id the passphrase or password field of a card had when it was last drawn (tests).
    ///
    /// @param card the card's id.
    /// @return the id, or None when it was not drawn.
    #[cfg(test)]
    pub fn passphrase_field_id(&self, card: u64) -> Option<egui::Id> {
        self.access
            .typed
            .get(&card)
            .and_then(|typed| typed.field_id)
    }

    /// The "Save it in ~/.ssh/known_hosts" box of a host key dialog (tests).
    ///
    /// @param card the dialog's id.
    /// @return the state; None before the dialog was drawn.
    #[cfg(test)]
    pub fn host_key_save_box(&self, card: u64) -> Option<bool> {
        self.access.save_host_key.get(&card).copied()
    }

    /// The commands access control got from the fixture handle (tests).
    ///
    /// @return the commands in order.
    #[cfg(test)]
    pub fn access_sent(&self) -> Vec<AccessCommand> {
        self.programs.access_sent().to_vec()
    }
}

/// The parts of the window a card writes to while it is drawn.
struct CardLook<'a> {
    /// The typed passphrases, by card id.
    typed: &'a mut HashMap<u64, Typed>,
    /// The cards whose field already got the keyboard.
    focused: &'a mut HashSet<u64>,
    /// What the user clicked.
    choice: &'a Cell<Option<Choice>>,
}

/// Draws one card of the list: a bordered box with its own title, the details and its buttons.
///
/// @param ui the scrolling list.
/// @param card the card.
/// @param look where the card writes what the user does.
fn card_frame(ui: &mut Ui, card: &AccessCard, look: &mut CardLook<'_>) {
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
fn card_contents(ui: &mut Ui, card: &AccessCard, in_list: bool, look: &mut CardLook<'_>) -> bool {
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
            if card.password_rejected {
                password_refused_line(ui);
            }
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
fn stopped_waiting_note(ui: &mut Ui) {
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
fn answer_buttons(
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
fn caller_box(ui: &mut Ui, card: &AccessCard) {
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
fn box_row(ui: &mut Ui, label: &str, value: impl FnOnce(&mut Ui)) {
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

/// The widths of the log's columns: time, program, profile and result; "what" takes the rest.
const LOG_COLUMNS: [f32; 4] = [64.0, 90.0, 90.0, 170.0];

/// The space between the log's columns and at its edges.
const LOG_GAP: f32 = 10.0;

/// Where the log's five columns start and how wide they are.
///
/// @param width the width of a row.
/// @return the left edge and width of each column, from the row's left edge.
fn log_columns(width: f32) -> [(f32, f32); 5] {
    let [time, program, profile, result] = LOG_COLUMNS;
    let what =
        (width - 2.0 * LOG_GAP - 4.0 * LOG_GAP - time - program - profile - result).max(40.0);
    let mut x = LOG_GAP;
    let mut place = |column_width: f32| {
        let start = x;
        x += column_width + LOG_GAP;
        (start, column_width)
    };
    [
        place(time),
        place(program),
        place(profile),
        place(what),
        place(result),
    ]
}

/// Draws the log's table: a header and one row per line, newest first, scrolling when long.
///
/// @param ui the dialog body.
/// @param lines the log lines, newest first.
/// @param max_height the most the table may take before it scrolls.
fn log_table(ui: &mut Ui, lines: &[LogLine], max_height: f32) {
    let theme = theme();
    Frame::new()
        .stroke(theme.line_stroke())
        .corner_radius(CornerRadius::same(8))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            let width = ui.available_width();
            let columns = log_columns(width);
            let (header, _) =
                ui.allocate_exact_size(Vec2::new(width, LOG_HEADER_HEIGHT), Sense::hover());
            ui.painter().rect_filled(
                header,
                CornerRadius {
                    nw: 7,
                    ne: 7,
                    sw: 0,
                    se: 0,
                },
                theme.subtle,
            );
            for (label, (start, column_width)) in ["Time", "Program", "Profile", "What", "Result"]
                .iter()
                .zip(columns)
            {
                log_cell(
                    ui,
                    header,
                    start,
                    column_width,
                    label,
                    theme.body(12.0),
                    theme.muted,
                );
            }
            if lines.is_empty() {
                let (row, _) = ui.allocate_exact_size(Vec2::new(width, 56.0), Sense::hover());
                let text = "No program has asked since PenSSH started.";
                log_cell(
                    ui,
                    row,
                    LOG_GAP,
                    width - 2.0 * LOG_GAP,
                    text,
                    theme.body(12.0),
                    theme.muted,
                );
                return;
            }
            ScrollArea::vertical()
                .max_height((max_height - LOG_HEADER_HEIGHT).max(LOG_ROW_HEIGHT))
                .auto_shrink([false, true])
                .show_rows(ui, LOG_ROW_HEIGHT, lines.len(), |ui, range| {
                    ui.spacing_mut().item_spacing = Vec2::ZERO;
                    for line in &lines[range] {
                        let (row, response) = ui
                            .allocate_exact_size(Vec2::new(width, LOG_ROW_HEIGHT), Sense::hover());
                        let summary = format!(
                            "{} {} {} {} {}",
                            line.time, line.program, line.profile, line.what, line.result
                        );
                        labeled(response, &summary);
                        pen::hline(ui, row.left(), row.right(), row.top(), theme.divider);
                        let result_color = if line.result.starts_with("denied")
                            || line.result == "no answer"
                            || line.result == "too many requests waiting"
                        {
                            theme.error_text
                        } else {
                            theme.ink
                        };
                        let cells = [
                            (line.time.as_str(), theme.mono(12.0), theme.muted),
                            (line.program.as_str(), theme.body(12.0), theme.ink),
                            (line.profile.as_str(), theme.body(12.0), theme.ink),
                            (line.what.as_str(), theme.body(12.0), theme.ink),
                            (line.result.as_str(), theme.body(12.0), result_color),
                        ];
                        for ((text, font, color), (start, column_width)) in
                            cells.into_iter().zip(columns)
                        {
                            log_cell(ui, row, start, column_width, text, font, color);
                        }
                    }
                });
        });
}

/// Draws one cell of the log: one line of text, cut with "…" when it is too wide, centred
/// vertically in its row.
///
/// @param ui the table.
/// @param row the row's rectangle.
/// @param start the cell's left edge from the row's left edge.
/// @param width the cell's width.
/// @param text the text.
/// @param font the font.
/// @param color the colour.
fn log_cell(
    ui: &Ui,
    row: Rect,
    start: f32,
    width: f32,
    text: &str,
    font: egui::FontId,
    color: egui::Color32,
) {
    let galley = pen::elided(ui, text, font, width);
    let top = row.center().y - galley.size().y / 2.0;
    ui.painter()
        .galley(Pos2::new(row.left() + start, top), galley, color);
}

/// Gives a piece of drawn text an accessible label, so screen readers and the UI tests find it.
///
/// @param response the response of the text.
/// @param text the text.
fn labeled(response: egui::Response, text: &str) {
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, text));
}

/// The Allow button that is the primary one: "Allow for 1 hour", or "Allow once" for a profile
/// that logs in as root.
///
/// @param root true when a profile logs in as root.
/// @return the scope of the primary button.
fn primary_scope(root: bool) -> AllowScope {
    if root {
        AllowScope::Once
    } else {
        AllowScope::Hour
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use penssh_core::fixtures;

    #[test]
    fn allow_once_is_primary_for_root_and_one_hour_otherwise() {
        assert_eq!(primary_scope(true), AllowScope::Once);
        assert_eq!(primary_scope(false), AllowScope::Hour);
    }

    #[test]
    fn the_same_program_line_counts_the_requests_of_each_program() {
        let two = [
            fixtures::access_card_web_01(1),
            fixtures::access_card_shop_staging(2),
        ];
        let lines = same_program_lines(&two);
        assert_eq!(lines.len(), 1);
        assert!(lines[0].starts_with("Two requests come from claude.exe."));
        let mixed = [
            fixtures::access_card_web_01(1),
            fixtures::access_card_storage(2),
        ];
        assert!(same_program_lines(&mixed).is_empty());
        assert_eq!(count_word(3), "Three");
        assert_eq!(count_word(5), "5");
    }

    #[test]
    fn requests_come_before_unlock_prompts_and_host_keys_and_hidden_shows_nothing() {
        let mut view = AccessView {
            cards: vec![
                fixtures::unlock_card_web_01(1),
                fixtures::access_card_web_01(2),
            ],
            host_keys: vec![fixtures::host_key_card(3, false)],
            ..AccessView::default()
        };
        match choose(&view) {
            Some(Shown::Requests(cards)) => assert_eq!(cards.len(), 1),
            _ => panic!("expected the access requests"),
        }
        view.cards.remove(1);
        assert!(matches!(choose(&view), Some(Shown::Unlock(_))));
        view.cards.clear();
        assert!(matches!(choose(&view), Some(Shown::HostKey(_))));
        view.hidden = true;
        assert!(choose(&view).is_none());
    }
}
