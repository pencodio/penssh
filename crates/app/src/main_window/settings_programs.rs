// Design screens: 1.7 (Other programs, not set up), 1.7c (set up), 1.7d (Add PenSSH's hosts to
// ~/.ssh/config), 1.7e (Add the penssh command to PATH, with the note about an older PenSSH's
// folder), 1.7f (a debug build: no command to copy), 1.7g (the copied command is out of date).

//! The "Other programs" section of the Settings dialog and the two confirmations behind its
//! buttons. Core (`penssh_core::other_programs::settings_rows`) checks and edits
//! `~/.ssh/config` and the user's PATH on a thread of its own; this file shows the
//! [`RowsView`] it hands out every frame and sends [`RowsCommand`]s.

use eframe::egui::{self, Align, Layout, Margin, Pos2, Rect, Sense, Stroke, Ui, Vec2};
use penssh_core::other_programs::settings_rows::{
    IncludeRow, PathRow, PathUnavailable, RowAction, RowsCommand, RowsView,
};

use super::MainWindow;
use crate::ui::dialog::{self, Badge, Head};
use crate::ui::icons::Icon;
use crate::ui::pen::{self, Button, ButtonSize};
use crate::ui::theme::theme;

/// The red line under the ssh row when `~/.ssh/config.penssh-old` is left over.
pub const OLD_COPY_LEFT: &str =
    "~/.ssh/config.penssh-old is left from an earlier try; check it, then delete it.";

/// The confirmation open over the Settings dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Confirm {
    /// "Add PenSSH's hosts to ~/.ssh/config?" (screen 1.7d).
    AddInclude,
    /// "Add the penssh command to PATH?" (screen 1.7e).
    AddToPath,
}

impl Confirm {
    /// The command the confirmation's primary button sends.
    ///
    /// @return the command.
    fn command(self) -> RowsCommand {
        match self {
            Confirm::AddInclude => RowsCommand::AddInclude,
            Confirm::AddToPath => RowsCommand::AddToPath,
        }
    }

    /// The edit of the confirmation's primary button, whose error keeps it open.
    ///
    /// @return the edit.
    fn action(self) -> RowAction {
        match self {
            Confirm::AddInclude => RowAction::AddInclude,
            Confirm::AddToPath => RowAction::AddToPath,
        }
    }

    /// Tells whether the row behind the confirmation is done.
    ///
    /// @param view what the rows show.
    /// @return true when the row is `SetUp` or `OnPath`.
    fn row_is_done(self, view: &RowsView) -> bool {
        match self {
            Confirm::AddInclude => view.include == IncludeRow::SetUp,
            Confirm::AddToPath => view.path == PathRow::OnPath,
        }
    }
}

/// What the user clicked in the section.
#[derive(Debug, Default, Clone, Copy)]
pub(super) struct SectionClicks {
    /// "Add to ~/.ssh/config…".
    add_include: bool,
    /// "Add to PATH…".
    add_to_path: bool,
    /// "Remove from PATH".
    remove_from_path: bool,
    /// "Remove old folder".
    remove_old: bool,
}

/// What the user did in a confirmation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConfirmAnswer {
    /// The primary button.
    Confirm,
    /// Cancel or Escape.
    Cancel,
}

/// Draws a line of text and gives it a name for screen readers and tests.
///
/// @param ui where to draw.
/// @param text the text.
/// @param font the font.
/// @param color the colour.
fn labelled(ui: &mut Ui, text: &str, font: egui::FontId, color: egui::Color32) {
    let line = pen::wrapped(ui, text, font, color);
    line.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, text));
}

/// Draws an error under a row or a line, in red.
///
/// @param ui where to draw.
/// @param text the error text from core.
fn error_line(ui: &mut Ui, text: &str) {
    labelled(ui, text, theme().body(12.0), theme().error_text);
}

/// Draws a line made of an icon at the left, text next to it and a button at the right, all
/// centred on the line's middle.
///
/// @param ui where to draw.
/// @param icon the icon, its size in points and its colour.
/// @param gap the space between the parts.
/// @param text_height the height of the text, measured by the caller for the width it gets.
/// @param button the button and its height, if any.
/// @param text draws the text; it gets the width left for it.
/// @return true when the button was clicked.
fn icon_line(
    ui: &mut Ui,
    icon: (Icon, f32, egui::Color32),
    gap: f32,
    text_height: f32,
    button: Option<(Button, f32)>,
    text: impl FnOnce(&mut Ui, f32),
) -> bool {
    let (icon, icon_size, icon_color) = icon;
    let width = ui.available_width();
    let button_height = button.as_ref().map_or(0.0, |(_, height)| *height);
    let button_room = button
        .as_ref()
        .map_or(0.0, |(button, _)| button.width(ui) + gap);
    let height = text_height.max(button_height);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let middle = rect.center().y;
    icon.paint(
        ui,
        Rect::from_center_size(
            Pos2::new(rect.left() + icon_size / 2.0, middle),
            Vec2::splat(icon_size),
        ),
        icon_color,
    );
    let text_left = rect.left() + icon_size + gap;
    let text_width = (rect.right() - button_room - text_left).max(0.0);
    let text_rect = Rect::from_min_size(
        Pos2::new(text_left, middle - text_height / 2.0),
        Vec2::new(text_width, text_height),
    );
    pen::place(
        ui,
        text_rect,
        Layout::top_down(Align::Min),
        "icon-line-text",
        |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            text(ui, text_width);
        },
    );
    let mut clicked = false;
    if let Some((button, height)) = button {
        let button_width = button.width(ui);
        let button_rect = Rect::from_min_size(
            Pos2::new(rect.right() - button_width, middle - height / 2.0),
            Vec2::new(button_width, height),
        );
        pen::place(ui, button_rect, pen::row(), "icon-line-button", |ui| {
            clicked = button.show(ui).clicked();
        });
    }
    clicked
}

/// Draws one row of the section: icon, bold line, state under it and an optional button.
///
/// @param ui the section.
/// @param icon the icon at the left.
/// @param title the bold line.
/// @param state the line under it.
/// @param ok true when the state is green.
/// @param button the button at the right, if any.
/// @return true when the button was clicked.
fn row(
    ui: &mut Ui,
    icon: Icon,
    title: &str,
    state: &str,
    ok: bool,
    button: Option<Button>,
) -> bool {
    let theme = theme();
    let mut clicked = false;
    egui::Frame::new()
        .stroke(Stroke::new(theme.stroke_line, theme.line))
        .corner_radius(egui::CornerRadius::same(8))
        .inner_margin(Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let lines_height = ui.fonts_mut(|fonts| {
                fonts.row_height(&theme.bold(13.0)) + fonts.row_height(&theme.body(12.0))
            });
            clicked = icon_line(
                ui,
                (icon, 16.0, theme.muted),
                10.0,
                lines_height,
                button.map(|button| (button, theme.small_control_height)),
                |ui, _width| {
                    labelled(ui, title, theme.bold(13.0), theme.ink);
                    let color = if ok { theme.ok } else { theme.muted };
                    labelled(ui, state, theme.body(12.0), color);
                },
            );
        });
    clicked
}

/// The state line of the ssh row.
///
/// @param include what the row shows.
/// @return the text and whether it is green.
fn include_state(include: IncludeRow) -> (&'static str, bool) {
    match include {
        IncludeRow::Checking => ("Checking…", false),
        IncludeRow::NotSetUp { .. } | IncludeRow::Unavailable => ("Not set up", false),
        IncludeRow::SetUp => ("~/.ssh/config includes PenSSH's hosts", true),
    }
}

/// The state line of the PATH row.
///
/// @param path what the row shows.
/// @return the text and whether it is green.
fn path_state(path: PathRow) -> (String, bool) {
    match path {
        PathRow::Checking => ("Checking…".to_owned(), false),
        PathRow::NotOnPath => ("Not on PATH".to_owned(), false),
        PathRow::OnPath => ("On PATH".to_owned(), true),
        PathRow::NotAvailable(PathUnavailable::DebugBuild) => {
            ("Not available in this build".to_owned(), false)
        }
        PathRow::NotAvailable(PathUnavailable::Missing(file)) => {
            (format!("{file} is missing next to penssh.exe"), false)
        }
        PathRow::NotAvailable(PathUnavailable::NoDataFolder) => {
            ("Not available: LOCALAPPDATA is not set".to_owned(), false)
        }
    }
}

/// The error of an edit, when it is one of the given edits.
///
/// @param view what the rows show.
/// @param actions the edits whose error belongs to the place being drawn.
/// @return the error text.
fn error_of<'a>(view: &'a RowsView, actions: &[RowAction]) -> Option<&'a str> {
    view.error
        .as_ref()
        .filter(|error| actions.contains(&error.action))
        .map(|error| error.text.as_str())
}

/// Draws the warning line about the folder of an older PenSSH, with its button and its error
/// under it (screen 1.7e; the same line sits under the PATH row of Settings).
///
/// @param ui where to draw.
/// @param view what the rows show; nothing is drawn without old folders.
/// @return true when "Remove old folder" was clicked.
fn old_folder_line(ui: &mut Ui, view: &RowsView) -> bool {
    // A build from source has no folder of its own on PATH: it never offers to remove one.
    if view.old_path_folders.is_empty()
        || view.path == PathRow::NotAvailable(PathUnavailable::DebugBuild)
    {
        return false;
    }
    let theme = theme();
    let folders = view
        .old_path_folders
        .iter()
        .map(|folder| folder.display().to_string())
        .collect::<Vec<_>>()
        .join(", ");
    let button = Button::new("Remove old folder")
        .size(ButtonSize::Tiny)
        .enabled(view.busy.is_none());
    let gap = 6.0;
    let icon_size = 12.0;
    let text_width = (ui.available_width() - icon_size - gap * 2.0 - button.width(ui)).max(0.0);
    let parts = [
        (
            "PATH still has the folder of an older PenSSH: ",
            theme.body(12.0),
            theme.warn_text,
        ),
        (folders.as_str(), theme.mono(12.0), theme.warn_text),
    ];
    let text_height = spans_height(ui, &parts, text_width);
    let text = format!("PATH still has the folder of an older PenSSH: {folders}");
    let clicked = icon_line(
        ui,
        (Icon::Warn, icon_size, theme.warn),
        gap,
        text_height,
        Some((button, theme.tiny_button_height)),
        |ui, _width| {
            let line = pen::spans(ui, &parts);
            line.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &text));
        },
    );
    if let Some(text) = error_of(view, &[RowAction::RemoveOldFromPath]) {
        error_line(ui, text);
    }
    clicked
}

/// Draws the amber line about the copy of the penssh command (screen 1.7g): a warning icon and
/// the sentence from core, no button.
///
/// @param ui where to draw.
/// @param view what the rows show; nothing is drawn without a command problem.
fn command_problem_line(ui: &mut Ui, view: &RowsView) {
    let Some(text) = view.command_problem.as_deref() else {
        return;
    };
    let theme = theme();
    let gap = 6.0;
    let icon_size = 12.0;
    let text_width = (ui.available_width() - icon_size - gap).max(0.0);
    let parts = [(text, theme.body(12.0), theme.warn_text)];
    let text_height = spans_height(ui, &parts, text_width);
    icon_line(
        ui,
        (Icon::Warn, icon_size, theme.warn),
        gap,
        text_height,
        None,
        |ui, _width| {
            labelled(ui, text, theme.body(12.0), theme.warn_text);
        },
    );
}

/// How high [`pen::spans`] makes some text at a width.
///
/// @param ui where it will be drawn.
/// @param parts the text, font and colour of each part.
/// @param width the width it wraps at.
/// @return the height in points.
fn spans_height(ui: &Ui, parts: &[(&str, egui::FontId, egui::Color32)], width: f32) -> f32 {
    let mut job = egui::text::LayoutJob::default();
    for (part, font, color) in parts {
        job.append(
            part,
            0.0,
            egui::TextFormat {
                font_id: font.clone(),
                color: *color,
                ..Default::default()
            },
        );
    }
    job.wrap.max_width = width;
    ui.painter().layout_job(job).size().y
}

/// Draws the section "Other programs": the two rows, what went wrong under them and the hint.
///
/// @param ui the Settings dialog's body.
/// @param view what the rows show.
/// @param covered a confirmation is open over the dialog: the notes that belong to it are left
///   out here (screens 1.7d and 1.7e).
/// @return what was clicked.
pub(super) fn section(ui: &mut Ui, view: &RowsView, covered: bool) -> SectionClicks {
    let theme = theme();
    let mut clicks = SectionClicks::default();
    let idle = view.busy.is_none();
    let (state, ok) = include_state(view.include);
    let add_include = match view.include {
        IncludeRow::NotSetUp { .. } => {
            Some(Button::new("Add to ~/.ssh/config…").size(ButtonSize::Small))
        }
        _ => None,
    };
    clicks.add_include = row(
        ui,
        Icon::Terminal,
        "ssh <host> with the ssh of Windows",
        state,
        ok,
        add_include.map(|button| button.enabled(idle)),
    );
    if !covered {
        if view.old_copy_left {
            error_line(ui, OLD_COPY_LEFT);
        }
        if let Some(text) = error_of(view, &[RowAction::AddInclude]) {
            error_line(ui, text);
        }
    }
    let (state, ok) = path_state(view.path);
    let path_button = match view.path {
        PathRow::NotOnPath => Some(Button::new("Add to PATH…")),
        PathRow::OnPath => Some(Button::new("Remove from PATH")),
        PathRow::Checking | PathRow::NotAvailable(_) => None,
    };
    let clicked = row(
        ui,
        Icon::File,
        "The penssh command on PATH",
        &state,
        ok,
        path_button.map(|button| button.size(ButtonSize::Small).enabled(idle)),
    );
    match view.path {
        PathRow::NotOnPath => clicks.add_to_path = clicked,
        PathRow::OnPath => clicks.remove_from_path = clicked,
        PathRow::Checking | PathRow::NotAvailable(_) => {}
    }
    if !covered {
        // The row's own errors right under it, then the moved-folder line with its error.
        let row_actions = [
            RowAction::AddToPath,
            RowAction::RemoveFromPath,
            RowAction::RecordPathFolder,
        ];
        if let Some(text) = error_of(view, &row_actions) {
            error_line(ui, text);
        }
        command_problem_line(ui, view);
        clicks.remove_old = old_folder_line(ui, view);
    }
    pen::spans(
        ui,
        &[
            (
                "Programs ask before they use a profile's key or password. Run ",
                theme.body(12.0),
                theme.muted,
            ),
            ("penssh --help", theme.mono(12.0), theme.muted),
            (
                " in a terminal to see the commands.",
                theme.body(12.0),
                theme.muted,
            ),
        ],
    );
    clicks
}

/// Draws "Add PenSSH's hosts to ~/.ssh/config?" (screen 1.7d).
///
/// @param ctx the egui context.
/// @param view what the rows show.
/// @return what the user did, if anything.
fn include_dialog(ctx: &egui::Context, view: &RowsView) -> Option<ConfirmAnswer> {
    let theme = theme();
    let file_exists = matches!(view.include, IncludeRow::NotSetUp { file_exists: true });
    let file = view.ssh_config_file.as_ref().map_or_else(
        || "~/.ssh/config".to_owned(),
        |path| path.display().to_string(),
    );
    let (before, after) = if file_exists {
        (
            "PenSSH adds these two lines at the top of ",
            " and changes nothing else:",
        )
    } else {
        ("PenSSH creates ", " with these two lines:")
    };
    let working = view.busy.is_some();
    let mut answer = None;
    let head = Head {
        badge: Badge::Icon(Icon::Settings, theme.primary, theme.primary_tint),
        title: "Add PenSSH's hosts to ~/.ssh/config?",
        subtitle: &[],
    };
    let escape = dialog::show(
        ctx,
        pen::id("settings-add-include"),
        500.0,
        &head,
        |ui| {
            let first = pen::spans(
                ui,
                &[
                    (before, theme.body(13.0), theme.ink),
                    (&file, theme.mono(12.0), theme.ink),
                    (after, theme.body(13.0), theme.ink),
                ],
            );
            let first_text = format!("{before}{file}{after}");
            first.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &first_text));
            if let Some(lines) = view.include_lines.as_ref() {
                pen::code_box(ui, &lines.join("\n"));
            }
            pen::spans(
                ui,
                &[
                    (
                        "Then the ssh, scp and sftp of Windows know every PenSSH profile by its name \
                         (cmd, PowerShell, Windows Terminal). Git Bash runs its own ssh, which cannot \
                         use PenSSH: use ",
                        theme.body(12.0),
                        theme.muted,
                    ),
                    ("penssh ssh", theme.mono(12.0), theme.muted),
                    (
                        " there. A profile wins over a host of the same name further down. Delete \
                         the two lines to undo.",
                        theme.body(12.0),
                        theme.muted,
                    ),
                ],
            );
            if let Some(text) = error_of(view, &[RowAction::AddInclude]) {
                error_line(ui, text);
            }
        },
        |ui| {
            dialog::right_side(ui, |ui| {
                if Button::primary("Add").enabled(!working).show(ui).clicked() {
                    answer = Some(ConfirmAnswer::Confirm);
                }
                if Button::new("Cancel").enabled(!working).show(ui).clicked() {
                    answer = Some(ConfirmAnswer::Cancel);
                }
            });
        },
    );
    if escape && !working {
        answer = Some(ConfirmAnswer::Cancel);
    }
    answer
}

/// Draws "Add the penssh command to PATH?" (screen 1.7e).
///
/// @param ctx the egui context.
/// @param view what the rows show.
/// @param remove_old set to true when "Remove old folder" was clicked.
/// @return what the user did, if anything.
fn path_dialog(
    ctx: &egui::Context,
    view: &RowsView,
    remove_old: &mut bool,
) -> Option<ConfirmAnswer> {
    let theme = theme();
    let folder = view
        .copy_folder
        .as_ref()
        .map(|folder| folder.display().to_string())
        .unwrap_or_default();
    let working = view.busy.is_some();
    let mut answer = None;
    let head = Head {
        badge: Badge::Icon(Icon::Settings, theme.primary, theme.primary_tint),
        title: "Add the penssh command to PATH?",
        subtitle: &[],
    };
    let escape = dialog::show(
        ctx,
        pen::id("settings-add-to-path"),
        460.0,
        &head,
        |ui| {
            pen::wrapped(
                ui,
                "PenSSH copies the penssh command into this folder and adds the folder to your \
                 user PATH (HKCU\\Environment):",
                theme.body(13.0),
                theme.ink,
            );
            pen::code_box(ui, &folder);
            pen::wrapped(
                ui,
                "Terminals and programs started after this find the penssh command. PenSSH updates the \
                 copy each time it starts. Nothing else changes.",
                theme.body(12.0),
                theme.muted,
            );
            if old_folder_line(ui, view) {
                *remove_old = true;
            }
            if let Some(text) = error_of(view, &[RowAction::AddToPath]) {
                error_line(ui, text);
            }
        },
        |ui| {
            dialog::right_side(ui, |ui| {
                if Button::primary("Add to PATH")
                    .enabled(!working)
                    .show(ui)
                    .clicked()
                {
                    answer = Some(ConfirmAnswer::Confirm);
                }
                if Button::new("Cancel").enabled(!working).show(ui).clicked() {
                    answer = Some(ConfirmAnswer::Cancel);
                }
            });
        },
    );
    if escape && !working {
        answer = Some(ConfirmAnswer::Cancel);
    }
    answer
}

impl MainWindow {
    /// Carries out the clicks of the section: a row button opens its confirmation or sends its
    /// edit.
    ///
    /// @param clicks what the section reported.
    pub(super) fn act_on_section(&mut self, clicks: SectionClicks) {
        if clicks.add_include {
            self.open_confirm(Confirm::AddInclude);
        }
        if clicks.add_to_path {
            self.open_confirm(Confirm::AddToPath);
        }
        if clicks.remove_from_path {
            self.programs
                .send_settings_rows(RowsCommand::RemoveFromPath);
        }
        if clicks.remove_old {
            self.programs
                .send_settings_rows(RowsCommand::RemoveOldFromPath);
        }
    }

    /// Opens a confirmation over Settings. An error of an earlier try is forgotten.
    ///
    /// @param confirm which one.
    fn open_confirm(&mut self, confirm: Confirm) {
        self.programs.send_settings_rows(RowsCommand::ClearError);
        self.settings_dialog.confirm = Some(confirm);
    }

    /// Closes the confirmation when its row is done and no error is left.
    ///
    /// @param view what the rows show.
    pub(super) fn close_done_confirm(&mut self, view: &RowsView) {
        if let Some(confirm) = self.settings_dialog.confirm
            && confirm.row_is_done(view)
            && view
                .error
                .as_ref()
                .is_none_or(|error| error.action != confirm.action())
        {
            self.settings_dialog.confirm = None;
        }
    }

    /// Draws the confirmation that is open and carries out the answer.
    ///
    /// @param ctx the egui context.
    /// @param view what the rows show.
    pub(super) fn show_confirm(&mut self, ctx: &egui::Context, view: &RowsView) {
        let Some(confirm) = self.settings_dialog.confirm else {
            return;
        };
        let mut remove_old = false;
        let answer = match confirm {
            Confirm::AddInclude => include_dialog(ctx, view),
            Confirm::AddToPath => path_dialog(ctx, view, &mut remove_old),
        };
        if remove_old {
            self.programs
                .send_settings_rows(RowsCommand::RemoveOldFromPath);
        }
        match answer {
            Some(ConfirmAnswer::Confirm) => self.programs.send_settings_rows(confirm.command()),
            Some(ConfirmAnswer::Cancel) => {
                self.settings_dialog.confirm = None;
                self.programs.send_settings_rows(RowsCommand::ClearError);
            }
            None => {}
        }
    }
}
