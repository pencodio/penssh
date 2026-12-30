// Design screens: 1.8, 1.8b, 1.8c, 1.8d, 1.8e, 1.8f, 1.8g (what other programs ask: access
// requests, the password of a password profile and the prompts of an allowed program), 1.9 (the
// Program access log), 1.11 and 1.11b (host keys that other programs meet, drawn like 2.3 and
// 2.3b).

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

mod cards;
mod log_table;
mod program_dialogs;

#[cfg(test)]
use cards::primary_scope;
use cards::{CardLook, answer_buttons, card_contents, card_frame, stopped_waiting_note};
use log_table::{labeled, log_table};

/// The height a dialog's head, foot and margins take, to leave the rest of the window to a
/// scrolling body.
const CHROME_HEIGHT: f32 = 144.0;

/// The height of a row of the Program access log (28 and its top line).
const LOG_ROW_HEIGHT: f32 = 29.0;

/// The height of the log's header.
const LOG_HEADER_HEIGHT: f32 = 28.0;

/// The width of the label column of the grey box of a card.
const LABEL_WIDTH: f32 = 80.0;

/// Puts the scroll bar of the requests in the dialog's padding, beside the cards.
const SCROLL_BAR_MARGIN: f32 = -12.0;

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
    pub view: std::sync::Arc<AccessView>,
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
                ui.spacing_mut().scroll.bar_outer_margin = SCROLL_BAR_MARGIN;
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
