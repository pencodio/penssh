// Design screens: 2.1b, 2.1f, 2.5, 2.5b (the Queue tab and its summary line).

//! The Queue tab of the SFTP window: the summary next to the tabs, the Clear finished and Retry
//! failed buttons, and the list of transfers (`.job`).
//!
//! The rows and the summary texts come from core (the window's snapshot). The functions here
//! only draw them and turn a click into the command to send; only the visible rows are drawn.

use eframe::egui::{self, Color32, Pos2, Rect, ScrollArea, Sense, Ui, Vec2};
use penssh_core::sftp::SftpCommand;
use penssh_core::transfer::queue::{QueueRow, QueueSummary, RowButton, RowIcon, RowId, RowState};

use crate::ui::icons::Icon;
use crate::ui::pen::{self, Button, ButtonSize};
use crate::ui::theme::theme;

/// A button of the Queue tab's header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueTool {
    ClearFinished,
    RetryFailed,
}

/// A button on one row of the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowAction {
    /// Cancel on the row with this id.
    Cancel(RowId),
    /// Retry on the row with this id.
    Retry(RowId),
    /// Stop on an opened file's row.
    Stop(RowId),
}

impl QueueTool {
    /// The command for the header button.
    ///
    /// @return the command to send to core.
    pub fn command(self) -> SftpCommand {
        match self {
            QueueTool::ClearFinished => SftpCommand::ClearFinished,
            QueueTool::RetryFailed => SftpCommand::RetryFailed,
        }
    }
}

impl RowAction {
    /// The command for the row button.
    ///
    /// @return the command to send to core.
    pub fn command(self) -> SftpCommand {
        match self {
            RowAction::Cancel(row) => SftpCommand::CancelRow { row },
            RowAction::Stop(row) => SftpCommand::StopEditing { row },
            RowAction::Retry(row) => SftpCommand::RetryRow { row },
        }
    }
}

/// Counts the paused rows, which the lost-connection banners (screens 2.5 and 2.5b) mention.
///
/// @param rows the transfers.
/// @return how many rows are Paused.
pub fn paused_count(rows: &[QueueRow]) -> usize {
    rows.iter()
        .filter(|row| row.state == RowState::Paused)
        .count()
}

/// Draws the summary of the queue next to the tabs: counts, a bar and the speed.
///
/// @param ui the tab row.
/// @param summary the texts and the bar from core.
pub fn summary(ui: &mut Ui, summary: &QueueSummary) {
    let theme = theme();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let text = format!("{} ·", summary.counts);
        pen::text(ui, &text, theme.body(12.0), theme.muted);
        let (bar, _) = ui.allocate_exact_size(Vec2::new(90.0, 6.0), Sense::hover());
        progress_bar(ui, bar, summary.progress, theme.primary);
        pen::text(ui, &summary.rate, theme.body(12.0), theme.muted);
    });
}

/// Draws Clear finished and Retry failed at the right end of the tab row, which the caller lays
/// out from right to left.
///
/// @param ui the tab row.
/// @param rows the transfers.
/// @return the button that was clicked, if any.
pub fn header_buttons(ui: &mut Ui, rows: &[QueueRow]) -> Option<QueueTool> {
    let mut tool = None;
    let finished = rows.iter().any(|row| row.state == RowState::Done);
    let failed = rows.iter().any(|row| row.state == RowState::Failed);
    if Button::new("Clear finished")
        .size(ButtonSize::Small)
        .enabled(finished)
        .show(ui)
        .clicked()
    {
        tool = Some(QueueTool::ClearFinished);
    }
    if !rows.is_empty()
        && Button::new("Retry failed")
            .size(ButtonSize::Small)
            .enabled(failed)
            .show(ui)
            .clicked()
    {
        tool = Some(QueueTool::RetryFailed);
    }
    tool
}

/// Draws the transfers of the Queue tab (`.job`); only the rows in view are laid out.
///
/// @param ui the window.
/// @param rect the tab body.
/// @param rows the transfers.
/// @return the row button that was clicked, if any.
pub fn tab(ui: &mut Ui, rect: Rect, rows: &[QueueRow]) -> Option<RowAction> {
    let theme = theme();
    // Each row has a 1-point line on top of its 30 points (`.job` border-top).
    let height = theme.queue_row_height + 1.0;
    let mut action = None;
    pen::place(
        ui,
        rect,
        egui::Layout::top_down(egui::Align::Min),
        "queue",
        |ui| {
            ScrollArea::vertical()
                .id_salt("queue-rows")
                .auto_shrink(false)
                .show_rows(ui, height, rows.len(), |ui, range| {
                    ui.spacing_mut().item_spacing = Vec2::ZERO;
                    for index in range {
                        let Some(row) = rows.get(index) else {
                            continue;
                        };
                        let (line, _) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width(), height),
                            Sense::hover(),
                        );
                        if let Some(clicked) = queue_row(ui, line, row, index) {
                            action = Some(clicked);
                        }
                    }
                });
        },
    );
    action
}

/// Draws a progress bar (`.bar`): 6 points high, round ends.
///
/// @param ui where to draw.
/// @param rect the bar.
/// @param progress from 0 to 1.
/// @param color the colour of the done part.
fn progress_bar(ui: &Ui, rect: Rect, progress: f32, color: Color32) {
    let theme = theme();
    ui.painter().rect_filled(rect, 3.0, theme.divider);
    if progress > 0.0 {
        let done = Rect::from_min_size(
            rect.min,
            Vec2::new(rect.width() * progress.clamp(0.0, 1.0), rect.height()),
        );
        ui.painter()
            .with_clip_rect(done)
            .rect_filled(rect, 3.0, color);
    }
}

/// The icon at the start of a row: upload, download or the eye of an opened file.
///
/// @param icon the row's icon from core.
/// @return the drawing icon.
fn direction_icon(icon: RowIcon) -> Icon {
    match icon {
        RowIcon::Upload => Icon::Upload,
        RowIcon::Download => Icon::Download,
        RowIcon::Edit => Icon::Eye,
    }
}

/// The label of a row's button.
///
/// @param button the button from core.
/// @return the label.
fn button_label(button: RowButton) -> &'static str {
    match button {
        RowButton::Pause => "Pause",
        RowButton::Resume => "Resume",
        RowButton::Cancel => "Cancel",
        RowButton::Retry => "Retry",
        RowButton::Stop => "Stop",
    }
}

/// Draws one transfer of the Queue tab (`.job`).
///
/// @param ui the list.
/// @param line the row.
/// @param row the transfer.
/// @param index its place in the list, for the divider.
/// @return the button that was clicked, if any.
fn queue_row(ui: &mut Ui, line: Rect, row: &QueueRow, index: usize) -> Option<RowAction> {
    let theme = theme();
    if index > 0 {
        pen::hline(ui, line.left(), line.right(), line.top(), theme.divider);
    }
    // The row sits under the 1-point line.
    let line = Rect::from_min_max(
        Pos2::new(line.left(), line.bottom() - theme.queue_row_height),
        line.max,
    );
    if row.state == RowState::Failed {
        ui.painter().rect_filled(line, 0.0, theme.error_row);
    }
    // grid-template-columns: 18px 1fr 150px 64px 74px 60px 64px, gap 10, padding 0 12.
    let action_x = line.right() - 12.0 - 64.0;
    let status_x = action_x - 10.0 - 60.0;
    let speed_x = status_x - 10.0 - 74.0;
    let size_x = speed_x - 10.0 - 64.0;
    let bar_x = size_x - 10.0 - 150.0;
    let name_x = line.left() + 12.0 + 18.0 + 10.0;
    let y = line.center().y;
    direction_icon(row.icon).paint(
        ui,
        Rect::from_center_size(Pos2::new(line.left() + 12.0 + 8.0, y), Vec2::splat(16.0)),
        theme.muted,
    );
    let mut job = egui::text::LayoutJob::default();
    job.append(
        &row.name,
        0.0,
        egui::TextFormat {
            font_id: theme.body(13.0),
            color: theme.ink,
            ..Default::default()
        },
    );
    if !row.note.is_empty() {
        let note_color = if row.state == RowState::Failed {
            theme.error_text
        } else {
            theme.muted
        };
        job.append(
            &format!(" · {}", row.note),
            0.0,
            egui::TextFormat {
                font_id: theme.body(12.0),
                color: note_color,
                ..Default::default()
            },
        );
    }
    job.wrap.max_width = bar_x - 10.0 - name_x;
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(
        Pos2::new(name_x, y - galley.size().y / 2.0),
        galley,
        theme.ink,
    );
    let bar_color = match row.state {
        RowState::Done | RowState::Editing => theme.ok,
        RowState::Failed => theme.error_dot,
        _ => theme.primary,
    };
    progress_bar(
        ui,
        Rect::from_min_size(Pos2::new(bar_x, y - 3.0), Vec2::new(150.0, 6.0)),
        row.progress,
        bar_color,
    );
    pen::paint_text(
        ui,
        Pos2::new(size_x, y),
        &row.size,
        theme.body(12.0),
        theme.muted,
    );
    pen::paint_text(
        ui,
        Pos2::new(speed_x, y),
        &row.speed,
        theme.body(12.0),
        theme.muted,
    );
    let status_color = match row.state {
        RowState::Done => theme.ok,
        RowState::Failed => theme.error_text,
        RowState::Paused => theme.warn_text,
        _ => theme.muted,
    };
    pen::paint_text(
        ui,
        Pos2::new(status_x, y),
        &row.status,
        theme.body(12.0),
        status_color,
    );
    // The Pause and Resume icon buttons of screen 2.1g are not drawn yet: the row shows its
    // Cancel, Retry or Stop button as before.
    let button = row
        .buttons
        .iter()
        .copied()
        .rfind(|button| !matches!(button, RowButton::Pause | RowButton::Resume))?;
    let place = Rect::from_min_max(
        Pos2::new(action_x, line.top()),
        Pos2::new(line.right() - 12.0, line.bottom()),
    );
    let clicked = pen::place(
        ui,
        place,
        pen::row_from_right(),
        ("queue-action", row.id),
        |ui| {
            Button::new(button_label(button))
                .size(ButtonSize::Tiny)
                .show(ui)
                .clicked()
        },
    );
    if !clicked {
        return None;
    }
    match button {
        RowButton::Cancel => Some(RowAction::Cancel(row.id)),
        RowButton::Retry => Some(RowAction::Retry(row.id)),
        RowButton::Stop => Some(RowAction::Stop(row.id)),
        RowButton::Pause | RowButton::Resume => None,
    }
}

#[cfg(test)]
mod tests {
    use penssh_core::sftp::SftpCommand;

    use super::{QueueTool, RowAction};

    #[test]
    fn header_buttons_send_their_commands() {
        assert!(matches!(
            QueueTool::ClearFinished.command(),
            SftpCommand::ClearFinished
        ));
        assert!(matches!(
            QueueTool::RetryFailed.command(),
            SftpCommand::RetryFailed
        ));
    }

    #[test]
    fn row_buttons_send_the_row_id() {
        assert!(matches!(
            RowAction::Cancel(7).command(),
            SftpCommand::CancelRow { row: 7 }
        ));
        assert!(matches!(
            RowAction::Stop(8).command(),
            SftpCommand::StopEditing { row: 8 }
        ));
        assert!(matches!(
            RowAction::Retry(9).command(),
            SftpCommand::RetryRow { row: 9 }
        ));
    }
}
