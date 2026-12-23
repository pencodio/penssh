// Design screens: 2.1b (also the Follow button), 2.1f, 2.1g, 2.1h, 2.1i, 2.5, 2.5b, 2.19, 2.21, 2.22 (the delete rows, the Queue tab, its summary line, the
// Pause and Resume buttons of the rows and the Pause all / Resume all button of the header).

//! The Queue tab of the SFTP window: the summary next to the tabs, the Pause all / Resume all,
//! Retry failed and Clear finished buttons, and the list of transfers (`.job`).
//!
//! The rows and the summary texts come from core (the window's snapshot). The functions here
//! only draw them and turn a click into the command to send; only the visible rows are drawn.

use eframe::egui::{self, Color32, Pos2, Rect, ScrollArea, Sense, Stroke, Ui, Vec2};
use penssh_core::delete::DELETE_TOOLTIP;
use penssh_core::sftp::SftpCommand;
use penssh_core::transfer::queue::{
    AllButton, QueueRow, QueueSummary, RowButton, RowIcon, RowId, RowState, all_button,
};

use crate::sftp::queue_follow::{QueueFollow, follow_target, offset_of};
use crate::ui::icons::Icon;
use crate::ui::pen::{self, Button, ButtonSize};
use crate::ui::theme::theme;

/// The tooltip of a Resume button that cannot be used yet: the row stopped because the
/// connection was lost, and it goes on by itself once the connection is back.
pub const WAITING_FOR_CONNECTION: &str = "Waiting for the connection";

/// The width of the Follow button, in points.
const FOLLOW_WIDTH: f32 = 60.0;

/// How far the Follow button is from the right edge of the list: over the speed column, so the
/// status and the buttons of the last row stay visible.
const FOLLOW_RIGHT: f32 = 148.0;

/// A button of the Queue tab's header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueTool {
    ClearFinished,
    RetryFailed,
    /// Pause all, while some row can be paused.
    PauseAll,
    /// Resume all, while no row can be paused and some row is paused.
    ResumeAll,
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
    /// Pause on the row with this id.
    Pause(RowId),
    /// Resume on the row with this id.
    Resume(RowId),
}

impl QueueTool {
    /// The command for the header button.
    ///
    /// @return the command to send to core.
    pub fn command(self) -> SftpCommand {
        match self {
            QueueTool::ClearFinished => SftpCommand::ClearFinished,
            QueueTool::RetryFailed => SftpCommand::RetryFailed,
            QueueTool::PauseAll => SftpCommand::PauseAll,
            QueueTool::ResumeAll => SftpCommand::ResumeAll,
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
            RowAction::Pause(row) => SftpCommand::PauseRow { row },
            RowAction::Resume(row) => SftpCommand::ResumeRow { row },
        }
    }
}

/// Tells whether some paused row can be resumed by the user. A row that stopped because the
/// connection was lost goes on by itself, so Resume all has nothing to do for it.
///
/// @param rows the transfers.
/// @return true when a Paused row is not waiting for the connection.
pub fn can_resume_any(rows: &[QueueRow]) -> bool {
    rows.iter()
        .any(|row| row.state == RowState::Paused && !row.waiting_for_connection)
}

/// Tells whether Clear finished has a row to remove: a Done or Cancelled row, or a Failed
/// delete row (it has no Retry, so Clear finished is how it goes).
///
/// @param rows the transfers.
/// @return true when some row can be cleared.
pub fn can_clear_any(rows: &[QueueRow]) -> bool {
    rows.iter().any(|row| match row.state {
        RowState::Done | RowState::Cancelled => true,
        RowState::Failed => row.icon == RowIcon::Delete,
        _ => false,
    })
}

/// Tells whether Retry failed has a row to retry: a Failed row that is not a delete row (a
/// failed delete is done again from the pane).
///
/// @param rows the transfers.
/// @return true when some row can be retried.
pub fn can_retry_any(rows: &[QueueRow]) -> bool {
    rows.iter()
        .any(|row| row.state == RowState::Failed && row.icon != RowIcon::Delete)
}

/// Tells whether the queue holds delete rows and nothing else.
///
/// @param rows the transfers.
/// @return true when every row is a delete row (and there is one).
pub fn only_deletes(rows: &[QueueRow]) -> bool {
    !rows.is_empty() && rows.iter().all(|row| row.icon == RowIcon::Delete)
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
/// @param rows the transfers; with only delete rows there are no bytes, so the bar and the
///   speed stay out (screen 2.22), as they do when core gives no rate outside counting.
pub fn summary(ui: &mut Ui, summary: &QueueSummary, rows: &[QueueRow]) {
    let theme = theme();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let text = format!("{} ·", summary.counts);
        // Rows paused before their count have no percent: "3 paused" alone (screen 2.1h).
        let no_bar = !summary.counting && summary.rate.is_empty();
        if only_deletes(rows) || no_bar {
            pen::text(ui, &summary.counts, theme.body(12.0), theme.muted);
            return;
        }
        pen::text(ui, &text, theme.body(12.0), theme.muted);
        let (bar, _) = ui.allocate_exact_size(Vec2::new(90.0, 6.0), Sense::hover());
        if summary.counting {
            pen::busy_bar(ui, bar, theme.divider, theme.primary);
        } else {
            progress_bar(ui, bar, summary.progress, theme.primary);
        }
        if !summary.rate.is_empty() {
            pen::text(ui, &summary.rate, theme.body(12.0), theme.muted);
        }
    });
}

/// Draws Pause all or Resume all, Retry failed and Clear finished at the right end of the tab
/// row, which the caller lays out from right to left (so the first one drawn is the last in
/// reading order).
///
/// @param ui the tab row.
/// @param rows the transfers.
/// @return the button that was clicked, if any.
pub fn header_buttons(ui: &mut Ui, rows: &[QueueRow]) -> Option<QueueTool> {
    let mut tool = None;
    let finished = can_clear_any(rows);
    let failed = can_retry_any(rows);
    if Button::new("Clear finished")
        .size(ButtonSize::Small)
        .enabled(finished)
        .show(ui)
        .clicked()
    {
        tool = Some(QueueTool::ClearFinished);
    }
    // Delete rows have no Retry, so a queue of only those has no Retry failed (screen 2.22).
    if !rows.is_empty()
        && !only_deletes(rows)
        && Button::new("Retry failed")
            .size(ButtonSize::Small)
            .enabled(failed)
            .show(ui)
            .clicked()
    {
        tool = Some(QueueTool::RetryFailed);
    }
    match all_button(rows) {
        Some(AllButton::PauseAll) => {
            if Button::new("Pause all")
                .icon(Icon::Pause)
                .icon_size(14.0)
                .size(ButtonSize::Small)
                .show(ui)
                .clicked()
            {
                tool = Some(QueueTool::PauseAll);
            }
        }
        Some(AllButton::ResumeAll) => {
            let usable = can_resume_any(rows);
            let response = Button::new("Resume all")
                .icon(Icon::Play)
                .icon_size(14.0)
                .size(ButtonSize::Small)
                .enabled(usable)
                .show(ui);
            if !usable {
                response.on_hover_text(WAITING_FOR_CONNECTION);
            } else if response.clicked() {
                tool = Some(QueueTool::ResumeAll);
            }
        }
        None => {}
    }
    tool
}

/// Draws the transfers of the Queue tab (`.job`); only the rows in view are laid out. While
/// `follow` follows, the list scrolls so the first row with work left is at the top; the
/// user's own scrolling stops that and shows the Follow button.
///
/// @param ui the window.
/// @param rect the tab body.
/// @param rows the transfers.
/// @param follow whether the list follows the work; updated from this frame's scrolling.
/// @return the row button that was clicked, if any.
pub fn tab(
    ui: &mut Ui,
    rect: Rect,
    rows: &[QueueRow],
    follow: &mut QueueFollow,
) -> Option<RowAction> {
    let theme = theme();
    // Each row has a 1-point line on top of its 30 points (`.job` border-top).
    let height = theme.queue_row_height + 1.0;
    let target =
        follow_target(rows).map(|index| offset_of(index, height, rows.len(), rect.height()));
    let mut action = None;
    pen::place(
        ui,
        rect,
        egui::Layout::top_down(egui::Align::Min),
        "queue",
        |ui| {
            // show_rows counts the item spacing of this ui into every row, so it must be zero
            // here too; otherwise a row steps more than `height` and the target is not drawn.
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            let mut area = ScrollArea::vertical()
                .id_salt("queue-rows")
                .auto_shrink(false);
            if let (true, Some(target)) = (follow.following(), target) {
                area = area.vertical_scroll_offset(target);
            }
            let output = area.show_rows(ui, height, rows.len(), |ui, range| {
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
            follow.after_frame(target, output.state.clamped_offset().y);
        },
    );
    if !follow.following() {
        let button = Rect::from_min_size(
            Pos2::new(
                rect.right() - FOLLOW_RIGHT - FOLLOW_WIDTH,
                rect.bottom() - 30.0,
            ),
            Vec2::new(FOLLOW_WIDTH, theme.tiny_button_height),
        );
        let clicked = pen::place(ui, button, pen::row(), "queue-follow", |ui| {
            Button::new("Follow")
                .size(ButtonSize::Tiny)
                .show(ui)
                .on_hover_text("Scroll to the work in progress")
                .clicked()
        });
        if clicked {
            follow.resume();
        }
    }
    action
}

/// Draws a progress bar (`.bar`): 6 points high, round ends.
///
/// @param ui where to draw.
/// @param rect the bar.
/// @param progress from 0 to 1.
/// @param color the colour of the done part.
pub(crate) fn progress_bar(ui: &Ui, rect: Rect, progress: f32, color: Color32) {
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

/// Draws the bar of a row whose end is not known (a remote extract): the track with hatching
/// over it, in place of a done part.
///
/// @param ui where to draw.
/// @param rect the bar.
fn hatched_bar(ui: &Ui, rect: Rect) {
    let theme = theme();
    ui.painter().rect_filled(rect, 3.0, theme.divider);
    pen::hatch_with(
        ui.painter(),
        rect,
        Stroke::new(theme.bar_hatch_width, theme.control),
    );
}

/// The icon at the start of a row: upload, download, the eye of an opened file, the box of an
/// archive job, or the copy and arrow icons of a copy and a move job.
///
/// @param icon the row's icon from core.
/// @return the drawing icon.
fn direction_icon(icon: RowIcon) -> Icon {
    match icon {
        RowIcon::Upload => Icon::Upload,
        RowIcon::Download => Icon::Download,
        RowIcon::Edit => Icon::Eye,
        RowIcon::Archive => Icon::Archive,
        RowIcon::Copy => Icon::Copy,
        RowIcon::Move => Icon::ArrowRight,
        RowIcon::Delete => Icon::Trash,
    }
}

/// The label and tooltip of a row's button.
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

/// The tooltip of a row's button: its label, except Cancel on a delete row, which says what
/// stays deleted.
///
/// @param row the transfer.
/// @param button the button from core.
/// @return the tooltip.
fn button_tooltip(row: &QueueRow, button: RowButton) -> &'static str {
    if button == RowButton::Cancel && row.icon == RowIcon::Delete {
        DELETE_TOOLTIP
    } else {
        button_label(button)
    }
}

/// The icon of a row's icon button.
///
/// @param button the button from core.
/// @return the icon, or None for the buttons that show their label (Retry and Stop).
fn button_icon(button: RowButton) -> Option<Icon> {
    match button {
        RowButton::Pause => Some(Icon::Pause),
        RowButton::Resume => Some(Icon::Play),
        RowButton::Cancel => Some(Icon::X),
        RowButton::Retry | RowButton::Stop => None,
    }
}

/// Draws one button of a row: a small icon button with a tooltip for Pause, Resume and Cancel,
/// a button with its label for Retry and Stop. Resume is off, with a tooltip, while the row
/// waits for the connection.
///
/// @param ui the action cell, laid out from right to left.
/// @param row the transfer.
/// @param button the button to draw.
/// @return true when it was clicked.
fn row_button(ui: &mut Ui, row: &QueueRow, button: RowButton) -> bool {
    let label = button_label(button);
    let enabled = !(button == RowButton::Resume && row.waiting_for_connection);
    let widget = match button_icon(button) {
        Some(icon) => Button::new("").icon(icon).size(ButtonSize::Tiny),
        None => Button::new(label).size(ButtonSize::Tiny),
    };
    let response = widget.enabled(enabled).show(ui);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, label));
    if enabled {
        return response
            .on_hover_text(button_tooltip(row, button))
            .clicked();
    }
    response.on_hover_text(WAITING_FOR_CONNECTION);
    false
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
        // A stopped delete keeps its fill in grey (screen 2.22).
        RowState::Cancelled => theme.control,
        _ => theme.primary,
    };
    let bar = Rect::from_min_size(Pos2::new(bar_x, y - 3.0), Vec2::new(150.0, 6.0));
    if row.hatched {
        hatched_bar(ui, bar);
    } else if row.state == RowState::Checking && !row.icon.is_job() {
        pen::busy_bar(ui, bar, theme.divider, theme.primary);
    } else {
        progress_bar(ui, bar, row.progress, bar_color);
    }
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
        // Paused by the lost connection is a warning; paused by the user is plain (2.1g).
        RowState::Paused if row.waiting_for_connection => theme.warn_text,
        _ => theme.muted,
    };
    pen::paint_text(
        ui,
        Pos2::new(status_x, y),
        &row.status,
        theme.body(12.0),
        status_color,
    );
    if row.buttons.is_empty() {
        return None;
    }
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
            ui.spacing_mut().item_spacing.x = 4.0;
            // The list is in reading order and the cell fills from the right.
            let mut clicked = None;
            for button in row.buttons.iter().rev().copied() {
                if row_button(ui, row, button) {
                    clicked = Some(button);
                }
            }
            clicked
        },
    )?;
    Some(match clicked {
        RowButton::Pause => RowAction::Pause(row.id),
        RowButton::Resume => RowAction::Resume(row.id),
        RowButton::Cancel => RowAction::Cancel(row.id),
        RowButton::Retry => RowAction::Retry(row.id),
        RowButton::Stop => RowAction::Stop(row.id),
    })
}

#[cfg(test)]
mod tests {
    use penssh_core::sftp::SftpCommand;

    use penssh_core::transfer::queue::RowIcon;

    use super::{QueueTool, RowAction, direction_icon};
    use crate::ui::icons::Icon;

    #[test]
    fn archive_rows_are_drawn_with_the_archive_icon() {
        assert_eq!(direction_icon(RowIcon::Archive), Icon::Archive);
        assert_ne!(direction_icon(RowIcon::Upload), Icon::Archive);
    }

    #[test]
    fn copy_and_move_rows_get_their_own_icons() {
        assert_eq!(direction_icon(RowIcon::Copy), Icon::Copy);
        assert_eq!(direction_icon(RowIcon::Move), Icon::ArrowRight);
    }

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
        assert!(matches!(
            QueueTool::PauseAll.command(),
            SftpCommand::PauseAll
        ));
        assert!(matches!(
            QueueTool::ResumeAll.command(),
            SftpCommand::ResumeAll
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
        assert!(matches!(
            RowAction::Pause(10).command(),
            SftpCommand::PauseRow { row: 10 }
        ));
        assert!(matches!(
            RowAction::Resume(11).command(),
            SftpCommand::ResumeRow { row: 11 }
        ));
    }
}
