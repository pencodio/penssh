// Design screens: 1.12, 1.12b, 1.12c, 1.12d, 1.12e (the Updates dialog), 1.5c and 1.5d (the
// question before its restart, drawn by quit.rs).

//! The Updates dialog: what the updater's state says, the buttons that send its commands, the
//! daily check box, and the release pages the dialog and the banners open.

use std::mem::{Discriminant, discriminant};

use eframe::egui::{self, Key, Sense, Ui, Vec2};
use penssh_core::transfer::queue::format_size;
use penssh_core::update::release::Version;
use penssh_core::update::updater::{
    FailedStep, Unavailable, UpdateCommand, UpdateFailure, UpdateState, UpdateView,
};

use super::about::PROJECT_URL;
use super::quit::{self, OpenWork, QuitAnswer};
use super::{Banner, MainDialog, MainWindow, Source};
use crate::sftp::queue_view;
use crate::ui::dialog::{self, Badge, Head};
use crate::ui::icons::Icon;
use crate::ui::pen::{self, Button};
use crate::ui::theme::theme;

/// Seconds without the foot buttons and Enter after the state changed by itself: a press meant for
/// Hide must not land on the Restart now that took its place.
const SETTLE_TIME: f64 = 0.5;

/// Which kind of state the open dialog shows, and since when.
#[derive(Default)]
pub struct ShownState {
    kind: Option<Discriminant<UpdateState>>,
    settled_at: f64,
}

impl ShownState {
    fn is_settled(&mut self, state: &UpdateState, ctx: &egui::Context) -> bool {
        let now = ctx.input(|input| input.time);
        let kind = discriminant(state);
        if self.kind.is_some_and(|shown| shown != kind) {
            self.settled_at = now + SETTLE_TIME;
        }
        self.kind = Some(kind);
        let left = self.settled_at - now;
        if left > 0.0 {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(left));
        }
        left <= 0.0
    }

    fn follow_own_press(&mut self, state: &UpdateState) {
        self.kind = Some(discriminant(state));
    }
}

#[derive(Debug, Clone, Copy)]
enum Choice {
    Close,
    Send(UpdateCommand),
    Restart,
    ReleasePage(Version),
}

impl MainWindow {
    pub(super) fn open_updates(&mut self, check_now: bool) {
        self.open_dialog(MainDialog::Updates);
        self.restart.question = None;
        self.shown_update = ShownState::default();
        if check_now || self.updates.view().state == UpdateState::Idle {
            self.updates.send(UpdateCommand::Check);
        }
    }

    pub(super) fn open_release_page(&mut self, version: Version) {
        self.update_links
            .open_url(format!("{PROJECT_URL}/releases/tag/v{version}"));
    }

    pub(super) fn follow_update_links(&mut self, ctx: &egui::Context) {
        if self.update_links.poll() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        if let Some(reason) = self.update_links.note.take() {
            self.banner = Some(Banner {
                title: "The release page did not open.".to_owned(),
                detail: reason,
            });
        }
    }

    pub(super) fn updates_dialog(&mut self, ctx: &egui::Context) {
        if self.restart.question.is_some() {
            self.restart_question(ctx);
            return;
        }
        let theme = theme();
        let view = self.updates.view();
        // The Enter that opened the dialog must not press its default button too.
        let just_opened = std::mem::take(&mut self.focus_dialog);
        let settled = self.shown_update.is_settled(&view.state, ctx);
        let last_checked = view.last_check.map(|time| match self.source {
            Source::Fixtures => penssh_core::time::format_minutes(time),
            Source::Files { .. } => penssh_core::time::format_local_minutes(time),
        });
        let mut body_choice = None;
        let mut foot_choice = None;
        let head = Head {
            badge: Badge::Icon(Icon::Download, theme.primary, theme.primary_tint),
            title: "Updates",
            subtitle: &[],
        };
        let escape = dialog::show(
            ctx,
            pen::id("updates-dialog"),
            460.0,
            &head,
            |ui| body_choice = body(ui, &view, last_checked.as_deref()),
            |ui| foot_choice = foot(ui, &view.state),
        );
        let installing = is_installing(&view.state);
        let mut choice = foot_choice.filter(|_| settled).or(body_choice);
        if choice.is_none() && escape && !installing {
            choice = Some(Choice::Close);
        }
        let enter = ctx.input(|input| input.key_pressed(Key::Enter));
        if choice.is_none() && settled && !just_opened && enter {
            choice = default_choice(&view.state);
        }
        match choice {
            Some(Choice::Close) => self.dialog = None,
            Some(Choice::Send(command)) => {
                self.updates.send(command);
                if !matches!(command, UpdateCommand::SetDaily(_)) {
                    self.shown_update
                        .follow_own_press(&self.updates.view().state);
                }
            }
            Some(Choice::Restart) => {
                // The app asks about open SFTP windows before it sends Install.
                self.restart.clicked = true;
                ctx.request_repaint();
            }
            Some(Choice::ReleasePage(version)) => self.open_release_page(version),
            None => {}
        }
    }

    fn restart_question(&mut self, ctx: &egui::Context) {
        let answer = match &self.restart.question {
            Some(OpenWork::Busy(windows)) => {
                quit::restart_busy_dialog(ctx, pen::id("restart-busy-dialog"), windows)
            }
            Some(OpenWork::Idle(titles)) => {
                quit::restart_open_dialog(ctx, pen::id("restart-open-dialog"), titles)
            }
            None => None,
        };
        match answer {
            Some(QuitAnswer::Quit) => {
                self.restart.confirmed = true;
                ctx.request_repaint();
            }
            Some(QuitAnswer::Cancel) => self.restart.question = None,
            None => {}
        }
    }
}

fn is_installing(state: &UpdateState) -> bool {
    matches!(
        state,
        UpdateState::Installing { .. } | UpdateState::Installed(_)
    )
}

// Restart now must ask about open SFTP windows, also when it is the Try again of an install.
fn retry_choice(failure: &UpdateFailure) -> Choice {
    if failure.step == FailedStep::Install {
        Choice::Restart
    } else {
        Choice::Send(failure.retry())
    }
}

fn default_choice(state: &UpdateState) -> Option<Choice> {
    match state {
        UpdateState::NotAvailable(_)
        | UpdateState::Idle
        | UpdateState::Checking
        | UpdateState::NothingNewer
        | UpdateState::Downloading { .. }
        | UpdateState::Verifying { .. } => Some(Choice::Close),
        UpdateState::Newer { .. } => Some(Choice::Send(UpdateCommand::Download)),
        UpdateState::Ready { .. } => Some(Choice::Restart),
        UpdateState::Installing { .. } | UpdateState::Installed(_) => None,
        UpdateState::Failed(failure) => Some(retry_choice(failure)),
    }
}

fn body(ui: &mut Ui, view: &UpdateView, last_checked: Option<&str>) -> Option<Choice> {
    let theme = theme();
    let mut choice = None;
    pen::wrapped(
        ui,
        &format!("You have PenSSH {}.", view.own),
        theme.body(13.0),
        theme.muted,
    );
    match &view.state {
        UpdateState::NotAvailable(reason) => {
            let text = match reason {
                Unavailable::ThisBuild => "Updates are not available in this build.",
                Unavailable::NotFromZip => {
                    "This PenSSH was not installed from the release zip, so it cannot update itself."
                }
            };
            pen::wrapped(ui, text, theme.body(13.0), theme.ink);
            return None;
        }
        UpdateState::Idle | UpdateState::Checking => {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                pen::spinner(ui, rect.center(), theme.line, theme.primary);
                pen::text(ui, "Checking for updates…", theme.body(13.0), theme.ink);
            });
        }
        UpdateState::NothingNewer => {
            let mut text = "This is the newest version.".to_owned();
            if let Some(time) = last_checked {
                text = format!("{text} Last checked {time}.");
            }
            pen::note(
                ui,
                Some((Icon::Check, theme.ok)),
                theme.ok_tint,
                None,
                |ui| {
                    pen::wrapped(ui, &text, theme.body(13.0), theme.ok);
                },
            );
        }
        UpdateState::Newer { version, size } => {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                let title = format!("PenSSH {version} is available");
                pen::text(ui, &title, theme.bold(13.0), theme.ink);
                pen::text(ui, &format_size(*size), theme.body(12.0), theme.muted);
                ui.with_layout(pen::row_from_right(), |ui| {
                    let notes =
                        pen::link(ui, "What's new on GitHub", theme.body(12.0), theme.primary);
                    if notes.clicked() {
                        choice = Some(Choice::ReleasePage(*version));
                    }
                });
            });
            pen::wrapped(
                ui,
                "PenSSH downloads it from GitHub, checks it, and asks before it restarts.",
                theme.body(12.0),
                theme.muted,
            );
        }
        UpdateState::Downloading {
            version,
            received,
            size,
        } => {
            let amount = format!("{} of {}", format_size(*received), format_size(*size));
            let per_mille = received.saturating_mul(1000) / (*size).max(1);
            let done = f32::from(u16::try_from(per_mille).unwrap_or(1000)) / 1000.0;
            let title = format!("Downloading PenSSH {version}…");
            progress(ui, &title, &amount, done);
        }
        UpdateState::Verifying { .. } => progress(ui, "Checking the download…", "", 1.0),
        UpdateState::Ready { version } | UpdateState::Installing { version } => {
            ready(ui, *version);
        }
        UpdateState::Installed(plan) => ready(ui, plan.pending.to),
        UpdateState::Failed(failure) => {
            pen::note(
                ui,
                Some((Icon::Warn, theme.error_dot)),
                theme.error_box,
                Some(theme.error_border),
                |ui| {
                    pen::spans(
                        ui,
                        &[
                            (&failure.title(), theme.bold(13.0), theme.error_text),
                            (" ", theme.body(13.0), theme.error_text),
                            (&failure.reason, theme.body(13.0), theme.error_text),
                        ],
                    );
                },
            );
        }
    }
    let mut daily_check = view.daily_check;
    let label = [("Check for updates once a day", theme.body(13.0), theme.ink)];
    if pen::checkbox(ui, &mut daily_check, &label).clicked() {
        choice = Some(Choice::Send(UpdateCommand::SetDaily(daily_check)));
    }
    if let Some(error) = &view.daily_check_error {
        pen::wrapped(ui, error, theme.body(12.0), theme.error_text);
    }
    choice
}

fn progress(ui: &mut Ui, title: &str, amount: &str, done: f32) {
    let theme = theme();
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 6.0;
        ui.horizontal(|ui| {
            pen::text(ui, title, theme.body(13.0), theme.ink);
            ui.with_layout(pen::row_from_right(), |ui| {
                pen::text(ui, amount, theme.body(13.0), theme.muted);
            });
        });
        let (bar, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 6.0), Sense::hover());
        queue_view::progress_bar(ui, bar, done, theme.primary);
    });
}

fn ready(ui: &mut Ui, version: Version) {
    let theme = theme();
    let title = format!("PenSSH {version} is ready to install");
    pen::wrapped(ui, &title, theme.bold(13.0), theme.ink);
    pen::note(
        ui,
        Some((Icon::Info, theme.muted)),
        theme.subtle,
        None,
        |ui| {
            pen::wrapped(
                ui,
                "Restarting locks every key, and programs ask again before they use a profile. \
                 Terminals that are already connected stay open.",
                theme.body(12.0),
                theme.ink2,
            );
        },
    );
    pen::wrapped(
        ui,
        "If you quit PenSSH before restarting here, the update is downloaded again next time.",
        theme.body(12.0),
        theme.muted,
    );
}

fn foot(ui: &mut Ui, state: &UpdateState) -> Option<Choice> {
    let mut choice = None;
    let mut button = |ui: &mut Ui, widget: Button, on_click: Choice| {
        if widget.show(ui).clicked() {
            choice = Some(on_click);
        }
    };
    match state {
        UpdateState::NotAvailable(_) | UpdateState::Idle | UpdateState::Checking => {
            dialog::right_side(ui, |ui| {
                button(ui, Button::primary("Close"), Choice::Close);
            });
        }
        UpdateState::NothingNewer => {
            let check = Choice::Send(UpdateCommand::Check);
            button(ui, Button::new("Check now"), check);
            dialog::right_side(ui, |ui| {
                button(ui, Button::primary("Close"), Choice::Close);
            });
        }
        UpdateState::Newer { .. } => dialog::right_side(ui, |ui| {
            let download = Button::primary("Download").icon(Icon::Download);
            button(ui, download, Choice::Send(UpdateCommand::Download));
            button(ui, Button::new("Later"), Choice::Close);
        }),
        UpdateState::Downloading { .. } | UpdateState::Verifying { .. } => {
            let cancel = Choice::Send(UpdateCommand::Cancel);
            button(ui, Button::new("Cancel"), cancel);
            dialog::right_side(ui, |ui| {
                button(ui, Button::primary("Hide"), Choice::Close);
            });
        }
        UpdateState::Ready { .. } | UpdateState::Installing { .. } | UpdateState::Installed(_) => {
            let installing = is_installing(state);
            let restart = if installing {
                "Installing…"
            } else {
                "Restart now"
            };
            dialog::right_side(ui, |ui| {
                let restart = Button::primary(restart).enabled(!installing);
                button(ui, restart, Choice::Restart);
                let later = Button::new("Later").enabled(!installing);
                button(ui, later, Choice::Close);
            });
        }
        UpdateState::Failed(failure) => {
            if let Some(version) = failure.version {
                let page = Choice::ReleasePage(version);
                button(ui, Button::new("Release page"), page);
            }
            dialog::right_side(ui, |ui| {
                button(ui, Button::primary("Try again"), retry_choice(failure));
                button(ui, Button::new("Close"), Choice::Close);
            });
        }
    }
    choice
}
