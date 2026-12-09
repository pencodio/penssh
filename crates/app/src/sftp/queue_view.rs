// Design screens: 2.1b, 2.5, 2.5b (the Queue tab and its summary line).

//! The Queue tab of the SFTP window: the summary next to the tabs, the Clear finished and Retry
//! failed buttons, and the list of transfers (`.job`).
//!
//! The rows are the app's own `QueueItem` list for now; the transfer milestone replaces them
//! with rows from core. The functions here only draw and change that list, so the window keeps
//! its tab strip and nothing else of the queue.

use eframe::egui::{self, Color32, Pos2, Rect, ScrollArea, Sense, Ui, Vec2};
#[cfg(any(test, feature = "design-preview"))]
use penssh_core::fixtures::{self, TransferState};
#[cfg(any(test, feature = "design-preview"))]
use penssh_core::transfer::queue::format_size;

use crate::ui::icons::Icon;
use crate::ui::pen::{self, Button, ButtonSize};
use crate::ui::theme::theme;

/// The state of a transfer in the Queue tab.
#[cfg_attr(
    not(any(test, feature = "design-preview")),
    allow(
        dead_code,
        reason = "only the design preview shows transfers until the transfer milestone"
    )
)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueState {
    Waiting,
    Running,
    Done,
    Failed,
    Paused,
}

/// One line of the Queue tab.
#[derive(Debug, Clone)]
pub struct QueueItem {
    pub name: String,
    /// Why it failed, or "".
    pub note: String,
    pub upload: bool,
    /// From 0 to 1.
    pub progress: f32,
    pub size: String,
    pub speed: String,
    pub status: String,
    pub state: QueueState,
}

/// A button of the Queue tab's header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueTool {
    ClearFinished,
    RetryFailed,
}

/// A button on one row of the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowAction {
    /// Cancel on the row at this index.
    Cancel(usize),
    /// Retry on the row at this index.
    Retry(usize),
}

/// The fixture queue of the design screens.
#[cfg(any(test, feature = "design-preview"))]
pub struct FixtureQueue {
    pub items: Vec<QueueItem>,
    /// The bar of the summary, from 0 to 1.
    pub progress: f32,
    /// The text after the bar: "38 % · 14.6 MB/s · about 1 min left".
    pub rate: String,
}

/// Draws the summary of the queue next to the tabs: counts, a bar and the speed.
///
/// @param ui the tab row.
/// @param items the transfers.
/// @param progress the bar, from 0 to 1.
/// @param rate the text after the bar; empty shows "waiting".
pub fn summary(ui: &mut Ui, items: &[QueueItem], progress: f32, rate: &str) {
    let theme = theme();
    let done = items
        .iter()
        .filter(|item| item.state == QueueState::Done)
        .count();
    let failed = items
        .iter()
        .filter(|item| item.state == QueueState::Failed)
        .count();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let text = format!("{done} of {} done · {failed} failed ·", items.len());
        pen::text(ui, &text, theme.body(12.0), theme.muted);
        let (bar, _) = ui.allocate_exact_size(Vec2::new(90.0, 6.0), Sense::hover());
        progress_bar(ui, bar, progress, theme.primary);
        let rate = if rate.is_empty() { "waiting" } else { rate };
        pen::text(ui, rate, theme.body(12.0), theme.muted);
    });
}

/// Draws Clear finished and Retry failed at the right end of the tab row, which the caller lays
/// out from right to left.
///
/// @param ui the tab row.
/// @param items the transfers.
/// @return the button that was clicked, if any.
pub fn header_buttons(ui: &mut Ui, items: &[QueueItem]) -> Option<QueueTool> {
    let mut tool = None;
    let finished = items.iter().any(|item| item.state == QueueState::Done);
    let failed = items.iter().any(|item| item.state == QueueState::Failed);
    if Button::new("Clear finished")
        .size(ButtonSize::Small)
        .enabled(finished)
        .show(ui)
        .clicked()
    {
        tool = Some(QueueTool::ClearFinished);
    }
    if !items.is_empty()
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

/// Carries out a header button.
///
/// @param items the transfers.
/// @param tool the button that was clicked.
pub fn apply_tool(items: &mut Vec<QueueItem>, tool: QueueTool) {
    match tool {
        QueueTool::ClearFinished => items.retain(|item| item.state != QueueState::Done),
        QueueTool::RetryFailed => {
            for item in items
                .iter_mut()
                .filter(|item| item.state == QueueState::Failed)
            {
                back_to_waiting(item);
            }
        }
    }
}

/// Carries out a button of a row.
///
/// @param items the transfers.
/// @param action the button that was clicked.
pub fn apply_row_action(items: &mut Vec<QueueItem>, action: RowAction) {
    match action {
        RowAction::Cancel(index) => {
            if index < items.len() {
                items.remove(index);
            }
        }
        RowAction::Retry(index) => {
            if let Some(item) = items.get_mut(index) {
                back_to_waiting(item);
            }
        }
    }
}

/// Puts a failed transfer back in line.
///
/// @param item the transfer.
fn back_to_waiting(item: &mut QueueItem) {
    item.state = QueueState::Waiting;
    "Waiting".clone_into(&mut item.status);
    item.note.clear();
}

/// Draws the transfers of the Queue tab (`.job`).
///
/// @param ui the window.
/// @param rect the tab body.
/// @param items the transfers.
/// @return the row button that was clicked, if any.
pub fn tab(ui: &mut Ui, rect: Rect, items: &[QueueItem]) -> Option<RowAction> {
    let theme = theme();
    let height = theme.queue_row_height;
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
                .show_rows(ui, height, items.len(), |ui, range| {
                    ui.spacing_mut().item_spacing = Vec2::ZERO;
                    for index in range {
                        let Some(item) = items.get(index) else {
                            continue;
                        };
                        let (line, _) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width(), height),
                            Sense::hover(),
                        );
                        if let Some(clicked) = queue_row(ui, line, item, index) {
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

/// Draws one transfer of the Queue tab (`.job`).
///
/// @param ui the list.
/// @param line the row.
/// @param item the transfer.
/// @param index its index, for button ids.
/// @return the button that was clicked, if any.
fn queue_row(ui: &mut Ui, line: Rect, item: &QueueItem, index: usize) -> Option<RowAction> {
    let theme = theme();
    if item.state == QueueState::Failed {
        ui.painter().rect_filled(line, 0.0, theme.error_row);
    }
    if index > 0 {
        pen::hline(ui, line.left(), line.right(), line.top(), theme.divider);
    }
    // grid-template-columns: 18px 1fr 150px 64px 74px 60px 64px, gap 10, padding 0 12.
    let action_x = line.right() - 12.0 - 64.0;
    let status_x = action_x - 10.0 - 60.0;
    let speed_x = status_x - 10.0 - 74.0;
    let size_x = speed_x - 10.0 - 64.0;
    let bar_x = size_x - 10.0 - 150.0;
    let name_x = line.left() + 12.0 + 18.0 + 10.0;
    let y = line.center().y;
    let direction = if item.upload {
        Icon::Upload
    } else {
        Icon::Download
    };
    direction.paint(
        ui,
        Rect::from_center_size(Pos2::new(line.left() + 12.0 + 8.0, y), Vec2::splat(16.0)),
        theme.muted,
    );
    let mut job = egui::text::LayoutJob::default();
    job.append(
        &item.name,
        0.0,
        egui::TextFormat {
            font_id: theme.body(13.0),
            color: theme.ink,
            ..Default::default()
        },
    );
    if !item.note.is_empty() {
        job.append(
            &format!(" · {}", item.note),
            0.0,
            egui::TextFormat {
                font_id: theme.body(12.0),
                color: theme.error_text,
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
    let bar_color = match item.state {
        QueueState::Done => theme.ok,
        QueueState::Failed => theme.error_dot,
        _ => theme.primary,
    };
    progress_bar(
        ui,
        Rect::from_min_size(Pos2::new(bar_x, y - 3.0), Vec2::new(150.0, 6.0)),
        item.progress,
        bar_color,
    );
    pen::paint_text(
        ui,
        Pos2::new(size_x, y),
        &item.size,
        theme.body(12.0),
        theme.muted,
    );
    pen::paint_text(
        ui,
        Pos2::new(speed_x, y),
        &item.speed,
        theme.body(12.0),
        theme.muted,
    );
    let status_color = match item.state {
        QueueState::Done => theme.ok,
        QueueState::Failed => theme.error_text,
        QueueState::Paused => theme.warn_text,
        _ => theme.muted,
    };
    pen::paint_text(
        ui,
        Pos2::new(status_x, y),
        &item.status,
        theme.body(12.0),
        status_color,
    );
    let label = match item.state {
        QueueState::Failed => "Retry",
        QueueState::Running | QueueState::Waiting => "Cancel",
        QueueState::Done | QueueState::Paused => return None,
    };
    let place = Rect::from_min_max(
        Pos2::new(action_x, line.top()),
        Pos2::new(line.right() - 12.0, line.bottom()),
    );
    let clicked = pen::place(
        ui,
        place,
        pen::row_from_right(),
        ("queue-action", index),
        |ui| Button::new(label).size(ButtonSize::Tiny).show(ui).clicked(),
    );
    if !clicked {
        return None;
    }
    if item.state == QueueState::Failed {
        Some(RowAction::Retry(index))
    } else {
        Some(RowAction::Cancel(index))
    }
}

/// Builds the fixture transfers of the design screens (2.1b, 2.5, 2.5b).
///
/// @param paused true to show running transfers as paused.
/// @return the rows, the summary bar and the summary text.
#[cfg(any(test, feature = "design-preview"))]
pub fn fixture_queue(paused: bool) -> FixtureQueue {
    let mut size_sum: u64 = 0;
    let mut done_sum: u64 = 0;
    let mut speed_sum: u64 = 0;
    let mut items = Vec::new();
    for transfer in fixtures::transfers() {
        size_sum += transfer.size;
        done_sum += transfer.done;
        let mut state = match transfer.state {
            TransferState::Waiting => QueueState::Waiting,
            TransferState::Running => QueueState::Running,
            TransferState::Done => QueueState::Done,
            TransferState::Failed => QueueState::Failed,
            TransferState::Paused => QueueState::Paused,
        };
        if paused && state == QueueState::Running {
            state = QueueState::Paused;
        }
        let (speed, status) = match state {
            QueueState::Running => {
                speed_sum += transfer.speed;
                (
                    format!("{}/s", format_size(transfer.speed)),
                    format!("{} s", transfer.seconds_left),
                )
            }
            QueueState::Done => (String::new(), "Done".to_owned()),
            QueueState::Failed => (String::new(), "Failed".to_owned()),
            QueueState::Paused => (String::new(), "Paused".to_owned()),
            QueueState::Waiting => (String::new(), "Waiting".to_owned()),
        };
        items.push(QueueItem {
            name: transfer.name.to_owned(),
            note: transfer.note.to_owned(),
            upload: true,
            progress: fraction(transfer.done, transfer.size),
            size: format_size(transfer.size),
            speed,
            status,
            state,
        });
    }
    let percent = (done_sum * 100 + size_sum / 2) / size_sum.max(1);
    let rate = if paused {
        format!("{percent} % · paused")
    } else {
        format!(
            "{percent} % · {}/s · about 1 min left",
            format_size(speed_sum)
        )
    };
    FixtureQueue {
        items,
        progress: fraction(done_sum, size_sum),
        rate,
    }
}

/// Divides bytes done by bytes in all.
///
/// @param done bytes done.
/// @param total bytes in all.
/// @return done / total from 0 to 1, or 0 when total is 0.
#[cfg(any(test, feature = "design-preview"))]
fn fraction(done: u64, total: u64) -> f32 {
    if total == 0 {
        return 0.0;
    }
    // Per-mille in integers keeps the value small enough for an exact f32.
    let per_mille = u16::try_from(done.min(total) * 1000 / total).unwrap_or(1000);
    f32::from(per_mille) / 1000.0
}

#[cfg(test)]
mod tests {
    use super::{
        QueueItem, QueueState, QueueTool, RowAction, apply_row_action, apply_tool, fixture_queue,
        fraction,
    };

    #[test]
    fn fractions_stay_between_zero_and_one() {
        assert!((fraction(1, 2) - 0.5).abs() < f32::EPSILON);
        assert!(fraction(0, 0).abs() < f32::EPSILON);
        assert!((fraction(5, 2) - 1.0).abs() < f32::EPSILON);
    }

    /// The fixture queue of screen 2.1b.
    ///
    /// @return the rows.
    fn rows() -> Vec<QueueItem> {
        fixture_queue(false).items
    }

    #[test]
    fn clear_finished_removes_only_done_rows() {
        let mut items = rows();
        let done = items
            .iter()
            .filter(|item| item.state == QueueState::Done)
            .count();
        assert!(done > 0);
        let before = items.len();
        apply_tool(&mut items, QueueTool::ClearFinished);
        assert_eq!(items.len(), before - done);
        assert!(items.iter().all(|item| item.state != QueueState::Done));
    }

    #[test]
    fn retry_failed_puts_failed_rows_back_to_waiting() {
        let mut items = rows();
        let failed: Vec<usize> = items
            .iter()
            .enumerate()
            .filter(|(_, item)| item.state == QueueState::Failed)
            .map(|(index, _)| index)
            .collect();
        assert!(!failed.is_empty());
        apply_tool(&mut items, QueueTool::RetryFailed);
        for index in failed {
            assert_eq!(items[index].state, QueueState::Waiting);
            assert_eq!(items[index].status, "Waiting");
            assert!(items[index].note.is_empty());
        }
        assert!(items.iter().all(|item| item.state != QueueState::Failed));
    }

    #[test]
    fn row_buttons_cancel_and_retry() {
        let mut items = rows();
        let failed = items
            .iter()
            .position(|item| item.state == QueueState::Failed);
        let Some(failed) = failed else {
            panic!("the fixture queue has a failed row");
        };
        apply_row_action(&mut items, RowAction::Retry(failed));
        assert_eq!(items[failed].state, QueueState::Waiting);
        assert_eq!(items[failed].status, "Waiting");
        assert!(items[failed].note.is_empty());

        let name = items[0].name.clone();
        let before = items.len();
        apply_row_action(&mut items, RowAction::Cancel(0));
        assert_eq!(items.len(), before - 1);
        assert_ne!(items[0].name, name);
        // An index past the end changes nothing.
        apply_row_action(&mut items, RowAction::Cancel(999));
        assert_eq!(items.len(), before - 1);
    }
}
