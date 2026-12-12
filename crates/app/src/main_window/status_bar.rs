// Design screens: 1.1, 1.7b, 1.8g, 1.9 (the status bar at the bottom of the window).

//! The status bar of the main window: what it shows about the agent and the programs, and how it
//! is drawn.

use super::{
    AgentSnapshot, AgentStatus, Button, ButtonSize, Icon, MainWindow, Pos2, Rect, Ui, access, egui,
    pen, theme,
};

impl MainWindow {
    /// What the status bar shows now.
    ///
    /// @return the state of the bar for the agent's snapshot of this frame. While no key is
    ///   unlocked, the bar still shows when a program is allowed or a request waits.
    pub fn status_bar_state(&self) -> StatusBar {
        let state = status_bar_for(&self.agent_view, std::time::Instant::now());
        let programs = self.programs_bar();
        if state == StatusBar::Hidden && (programs.allowed > 0 || programs.waiting > 0) {
            return StatusBar::NoKey;
        }
        state
    }

    /// What the status bar says about other programs. A request is named in the bar while its
    /// dialog is hidden (Escape or the close button): with the dialog up, the dialog is the
    /// reminder and the bar stays as it is.
    ///
    /// @return how many programs are allowed and how many prompts wait behind a hidden dialog.
    pub fn programs_bar(&self) -> ProgramsBar {
        let view = &self.access.view;
        ProgramsBar {
            allowed: view.programs_allowed(),
            waiting: if view.hidden { view.waiting() } else { 0 },
        }
    }

    /// Locks every fixture key, as the mockups without a status bar need (fixtures only).
    #[cfg(any(test, feature = "design-preview"))]
    pub(super) fn lock_every_key(&mut self) {
        self.agent.edit_fixed(|snapshot| {
            for key in &mut snapshot.keys {
                key.state = penssh_core::agent::KeyState::Locked;
            }
        });
    }
}

/// What the status bar at the bottom of the window shows (screens 1.1, 1.7b, 1.8g and 1.9).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StatusBar {
    /// No key is unlocked, the agent runs and no other program is involved: no bar.
    Hidden,
    /// Keys are unlocked: the green dot, the count and Lock all.
    Unlocked {
        /// How many keys are unlocked.
        count: usize,
        /// The minutes until the first of them locks, rounded up; None when none ever locks
        /// ("Until PenSSH closes").
        first_locks_in: Option<u64>,
    },
    /// No key is unlocked, but a program is allowed or a request waits: the green dot and "No
    /// key unlocked".
    NoKey,
    /// The agent pipe could not be created: the red dot and the reason.
    AgentDown {
        /// Why, as the agent said it.
        reason: String,
    },
}

/// What the status bar says about other programs (screens 1.8g and 1.9).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProgramsBar {
    /// How many programs have an active grant: "· 1 program allowed".
    pub allowed: usize,
    /// How many prompts wait: "1 access request waiting".
    pub waiting: usize,
}

/// What a click in the status bar asks for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct StatusClicks {
    /// Lock all.
    pub(super) lock_all: bool,
    /// Open: show the hidden dialog of waiting requests again.
    pub(super) open_requests: bool,
    /// Activity: open the Program access log.
    pub(super) activity: bool,
}

/// Works out what the status bar shows.
///
/// @param snapshot what the agent showed this frame.
/// @param now the current time.
/// @return the bar's state.
pub fn status_bar_for(snapshot: &AgentSnapshot, now: std::time::Instant) -> StatusBar {
    if let AgentStatus::NotRunning(reason) = &snapshot.status {
        return StatusBar::AgentDown {
            reason: reason.clone(),
        };
    }
    let count = snapshot.unlocked_count();
    if count == 0 {
        return StatusBar::Hidden;
    }
    let first_locks_in = snapshot
        .keys
        .iter()
        .filter_map(|key| key.minutes_left(now))
        .min();
    StatusBar::Unlocked {
        count,
        first_locks_in,
    }
}

/// The key part of the status bar: the text after the dot, and the minutes until a key locks.
///
/// @param state the bar's state.
/// @return the text, the minutes and whether the text says "locks" (one key) rather than "the
///   first locks" (several).
pub(super) fn keys_part(state: &StatusBar) -> (String, Option<u64>, bool) {
    match state {
        StatusBar::Unlocked {
            count: 1,
            first_locks_in,
        } => ("1 key unlocked".to_owned(), *first_locks_in, true),
        StatusBar::Unlocked {
            count,
            first_locks_in,
        } => (format!("{count} keys unlocked"), *first_locks_in, false),
        _ => ("No key unlocked".to_owned(), None, true),
    }
}

/// Draws the status bar: white, a line on top, 12 pt text.
///
/// @param ui the window.
/// @param rect the bar.
/// @param state what to show of the keys.
/// @param programs what to show of other programs.
/// @return what was clicked.
pub(super) fn draw_status_bar(
    ui: &mut Ui,
    rect: Rect,
    state: &StatusBar,
    programs: &ProgramsBar,
) -> StatusClicks {
    let theme = theme();
    ui.painter().rect_filled(rect, 0.0, theme.surface);
    pen::hline(ui, rect.left(), rect.right(), rect.top(), theme.line);
    let mut clicks = StatusClicks::default();
    let left = rect.left() + 12.0;
    match state {
        StatusBar::Hidden => {}
        StatusBar::Unlocked { .. } | StatusBar::NoKey => {
            draw_status_dot(ui, rect, left, theme.ok);
            let (text, minutes, single) = keys_part(state);
            let used = pen::paint_text(
                ui,
                Pos2::new(left + 16.0, rect.center().y),
                &text,
                theme.body(12.0),
                theme.ink,
            );
            let mut right = used.right();
            let mut muted = Vec::new();
            if let Some(minutes) = minutes {
                muted.push(if single {
                    format!("· locks in {minutes} min")
                } else {
                    format!("· the first locks in {minutes} min")
                });
            }
            if programs.allowed > 0 {
                muted.push(access::allowed_text(programs.allowed));
            }
            if programs.waiting > 0
                && let Some(last) = muted.last_mut()
            {
                // The waiting part follows the muted ones after a separator.
                last.push_str(" ·");
            }
            for note in &muted {
                right = pen::paint_text(
                    ui,
                    Pos2::new(right + 8.0, rect.center().y),
                    note,
                    theme.body(12.0),
                    theme.muted,
                )
                .right();
            }
            if programs.waiting > 0 {
                right = pen::paint_text(
                    ui,
                    Pos2::new(right + 8.0, rect.center().y),
                    &access::waiting_text(programs.waiting),
                    theme.body(12.0),
                    theme.warn_text,
                )
                .right();
            }
            let slot = Rect::from_min_max(
                Pos2::new(right + 8.0, rect.top()),
                Pos2::new(rect.right() - 12.0, rect.bottom()),
            );
            let keys_unlocked = matches!(state, StatusBar::Unlocked { .. });
            pen::place(ui, slot, pen::row(), "status-buttons", |ui| {
                if programs.waiting > 0 {
                    clicks.open_requests = Button::new("Open")
                        .size(ButtonSize::Tiny)
                        .show(ui)
                        .clicked();
                }
                if programs.waiting > 0 || programs.allowed > 0 {
                    clicks.activity = Button::new("Activity")
                        .icon(Icon::Shield)
                        .size(ButtonSize::Tiny)
                        .show(ui)
                        .clicked();
                }
                if keys_unlocked || programs.allowed > 0 {
                    clicks.lock_all = Button::new("Lock all")
                        .icon(Icon::Lock)
                        .size(ButtonSize::Tiny)
                        .show(ui)
                        .clicked();
                }
            });
        }
        StatusBar::AgentDown { reason } => {
            draw_status_dot(ui, rect, left, theme.error_dot);
            let title = pen::paint_text(
                ui,
                Pos2::new(left + 16.0, rect.center().y),
                "Agent not running.",
                theme.bold(12.0),
                theme.error_text,
            );
            let detail = format!(
                "{}; terminals ask for passphrases.",
                reason.trim_end_matches('.')
            );
            let x = title.right() + 8.0;
            let galley = pen::elided(ui, &detail, theme.body(12.0), rect.right() - 12.0 - x);
            ui.painter().galley(
                Pos2::new(x, rect.center().y - galley.size().y / 2.0),
                galley,
                theme.muted,
            );
        }
    }
    clicks
}

/// Draws the round dot at the left of the status bar.
///
/// @param ui the window.
/// @param bar the status bar.
/// @param x the left edge of the dot's box.
/// @param color the dot's colour.
pub(super) fn draw_status_dot(ui: &Ui, bar: Rect, x: f32, color: egui::Color32) {
    ui.painter()
        .circle_filled(Pos2::new(x + 4.0, bar.center().y), 4.0, color);
}
