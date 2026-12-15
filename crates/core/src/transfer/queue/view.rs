//! What the queue shows: the row buttons, the summary line and the size, speed and time texts.

use super::{
    AllButton, BusyCounts, Direction, Duration, Instant, ItemState, Phase, Queue, QueueRow,
    QueueSummary, Row, RowButton, RowIcon, RowLabel, RowState, removal,
};

impl Queue {
    /// One row as the Queue tab shows it.
    ///
    /// @param row the row.
    /// @param now the time.
    /// @return the row.
    pub(super) fn view(&self, row: &Row, now: Instant) -> QueueRow {
        let (bytes_done, bytes_total) = row.bytes();
        let resumed = row.running_resumed();
        let note = if row.finished() {
            failure_note(row).unwrap_or_default()
        } else if let Some(on_disk) = row.interrupted {
            if on_disk > 0 {
                format!(
                    "interrupted, {} {}",
                    format_size(on_disk),
                    row.request.direction.destination_place()
                )
            } else {
                "interrupted".to_owned()
            }
        } else if resumed > 0 {
            format!("resumed at {}", format_size(resumed))
        } else {
            String::new()
        };
        let note = match removal::removal_note(row) {
            Some(moved) if note.is_empty() => moved,
            Some(moved) if row.finished() => format!("{note} · {moved}"),
            Some(moved) => format!("{moved} · {note}"),
            None => note,
        };
        let state = if row.finished() {
            if failure_note(row).is_some() {
                RowState::Failed
            } else {
                RowState::Done
            }
        } else if row.paused || row.user_paused {
            RowState::Paused
        } else {
            match row.phase {
                Phase::NeedsCheck => RowState::Waiting,
                Phase::Checking => RowState::Checking,
                Phase::Ready => {
                    if row.running() {
                        RowState::Running
                    } else if self.question.is_some_and(|(_, owner, _)| owner == row.id)
                        || row.tally.needs_answer > 0
                    {
                        RowState::Asking
                    } else {
                        RowState::Waiting
                    }
                }
            }
        };
        let speed_bytes = if state == RowState::Running {
            row.speed(now)
        } else {
            0
        };
        let status = match state {
            RowState::Checking => "Checking…".to_owned(),
            RowState::Waiting => "Waiting".to_owned(),
            RowState::Asking => "Asking…".to_owned(),
            RowState::Paused => "Paused".to_owned(),
            RowState::Done => "Done".to_owned(),
            RowState::Failed => "Failed".to_owned(),
            RowState::Cancelled => "Cancelled".to_owned(),
            RowState::Editing => "Watching".to_owned(),
            RowState::Running => {
                match seconds_left(bytes_total.saturating_sub(bytes_done), speed_bytes) {
                    Some(seconds) => format_time_left(seconds),
                    None => "Running".to_owned(),
                }
            }
        };
        let known = row.phase == Phase::Ready;
        let (files_total, files_known) = row.files_total();
        let counting = files_known
            && matches!(
                state,
                RowState::Running | RowState::Asking | RowState::Paused
            );
        QueueRow {
            id: row.id,
            icon: match row.request.direction {
                Direction::Upload => RowIcon::Upload,
                Direction::Download => RowIcon::Download,
            },
            name: row.label(counting),
            note,
            state,
            status,
            progress: fraction(bytes_done, bytes_total, state == RowState::Done),
            size: if known {
                format_size(bytes_total)
            } else {
                String::new()
            },
            speed: if speed_bytes > 0 {
                format_speed(speed_bytes)
            } else {
                String::new()
            },
            buttons: buttons_for(state),
            bytes_done,
            bytes_total,
            speed_bytes,
            files_done: if files_known { row.files_done() } else { 0 },
            files_total: if files_known { files_total } else { 0 },
            files_known,
            waiting_for_connection: state == RowState::Paused && !row.user_paused,
            hatched: false,
        }
    }
}

/// The buttons of a transfer row in a state (screen 2.1g); archive rows have their own
/// (`jobs::job_buttons_for`).
///
/// @param state the state.
/// @return the buttons in order; none for Done.
pub fn buttons_for(state: RowState) -> Vec<RowButton> {
    match state {
        RowState::Checking | RowState::Waiting | RowState::Asking | RowState::Running => {
            vec![RowButton::Pause, RowButton::Cancel]
        }
        RowState::Paused => vec![RowButton::Resume, RowButton::Cancel],
        RowState::Done | RowState::Cancelled => Vec::new(),
        RowState::Failed => vec![RowButton::Retry],
        RowState::Editing => vec![RowButton::Stop],
    }
}

/// The pause or resume button of the Queue tab's header: Pause all while any row can be
/// paused, otherwise Resume all while any row is paused.
///
/// @param rows the rows.
/// @return the button, or None.
pub fn all_button(rows: &[QueueRow]) -> Option<AllButton> {
    if rows
        .iter()
        .any(|row| row.buttons.contains(&RowButton::Pause))
    {
        Some(AllButton::PauseAll)
    } else if rows.iter().any(|row| row.state == RowState::Paused) {
        Some(AllButton::ResumeAll)
    } else {
        None
    }
}

/// The red note of a finished row with failed files: the reason for a single file, "2 of 128
/// files failed: <first reason>" for more.
///
/// @param row the row.
/// @return the note, or None when nothing failed.
pub(super) fn failure_note(row: &Row) -> Option<String> {
    let first_index = row.tally.failed.first()?;
    let first = match row.items.get(*first_index).map(|item| &item.state) {
        Some(ItemState::Failed(reason)) => without_full_stop(reason),
        _ => return None,
    };
    let failed = &row.tally.failed;
    let single =
        matches!(row.request.label, RowLabel::One { folder: false, .. }) && row.items.len() == 1;
    if single {
        Some(first)
    } else {
        Some(format!(
            "{} of {} failed: {first}",
            failed.len(),
            files_text(row.items.len())
        ))
    }
}

/// Drops the full stop at the end of a sentence for the note after a name.
///
/// @param text the sentence.
/// @return the text without its final full stop.
pub fn without_full_stop(text: &str) -> String {
    text.strip_suffix('.').unwrap_or(text).to_owned()
}

/// Writes a count with a space between thousands: 2100 becomes "2 100".
///
/// @param value the count.
/// @return the text.
pub fn group_thousands(value: usize) -> String {
    let digits = value.to_string();
    let mut grouped = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(' ');
        }
        grouped.push(digit);
    }
    grouped
}

/// "1 file", "1 280 files": like `files_text` with a space between thousands, for row texts.
///
/// @param count the count.
/// @return the text.
pub fn files_text_grouped(count: usize) -> String {
    if count == 1 {
        "1 file".to_owned()
    } else {
        format!("{} files", group_thousands(count))
    }
}

/// "1 file", "128 files".
///
/// @param count the count.
/// @return the text.
pub fn files_text(count: usize) -> String {
    if count == 1 {
        "1 file".to_owned()
    } else {
        format!("{count} files")
    }
}

/// "1 tar batch", "3 tar batches".
///
/// @param count the number of batches.
/// @return the text.
pub(super) fn batches_text(count: usize) -> String {
    if count == 1 {
        "1 tar batch".to_owned()
    } else {
        format!("{count} tar batches")
    }
}

/// The seconds left at a speed.
///
/// @param remaining bytes left.
/// @param speed bytes per second.
/// @return the seconds (at least 1), or None without a speed.
pub fn seconds_left(remaining: u64, speed: u64) -> Option<u64> {
    if speed == 0 {
        return None;
    }
    Some(remaining.div_ceil(speed).max(1))
}

/// Divides bytes done by bytes in all for a bar.
///
/// @param done bytes done.
/// @param total bytes in all.
/// @param finished a finished row shows a full bar even with 0 bytes.
/// @return from 0 to 1.
pub fn fraction(done: u64, total: u64, finished: bool) -> f32 {
    if total == 0 {
        return if finished { 1.0 } else { 0.0 };
    }
    // Per-mille in integers keeps the value small enough for an exact f32; u128 cannot overflow.
    let per_mille = u128::from(done.min(total)) * 1000 / u128::from(total);
    let per_mille = u16::try_from(per_mille).unwrap_or(1000);
    f32::from(per_mille) / 1000.0
}

/// A size as the queue shows it: "512 B", "5.1 MB", "612 MB" (a whole number drops its ".0").
///
/// @param bytes the size.
/// @return the text.
pub fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    // Tenths of a unit in integers, so no float casts are needed.
    let mut unit = 0;
    let mut divisor: u64 = 1024;
    while unit + 1 < UNITS.len() && bytes >= divisor * 1024 {
        divisor *= 1024;
        unit += 1;
    }
    // u128 so that sizes near u64::MAX from a server cannot overflow.
    let tenths = (u128::from(bytes) * 10 + u128::from(divisor / 2)) / u128::from(divisor);
    let unit = UNITS.get(unit).copied().unwrap_or("TB");
    if tenths % 10 == 0 {
        format!("{} {unit}", tenths / 10)
    } else {
        format!("{}.{} {unit}", tenths / 10, tenths % 10)
    }
}

/// A speed: "11.4 MB/s".
///
/// @param bytes_per_second the speed.
/// @return the text.
pub fn format_speed(bytes_per_second: u64) -> String {
    format!("{}/s", format_size(bytes_per_second))
}

/// The time left of a row: "37 s", "2 min", "1 h 5 min".
///
/// @param seconds the seconds left.
/// @return the text.
pub fn format_time_left(seconds: u64) -> String {
    if seconds < 60 {
        return format!("{} s", seconds.max(1));
    }
    let minutes = seconds.div_ceil(60);
    if minutes < 60 {
        return format!("{minutes} min");
    }
    let hours = minutes / 60;
    let rest = minutes % 60;
    if rest == 0 {
        format!("{hours} h")
    } else {
        format!("{hours} h {rest} min")
    }
}

/// The time left of the whole queue: "12 s left", "about 3 min left".
///
/// @param seconds the seconds left.
/// @return the text.
pub fn format_queue_time_left(seconds: u64) -> String {
    if seconds < 60 {
        format!("{} left", format_time_left(seconds))
    } else {
        format!("about {} left", format_time_left(seconds))
    }
}

/// How long a finished row took: "54 s", "2 min 5 s", "1 h 3 min".
///
/// @param elapsed the time.
/// @return the text (at least "1 s").
pub fn format_duration(elapsed: Duration) -> String {
    let seconds = elapsed.as_secs().max(1);
    if seconds < 60 {
        format!("{seconds} s")
    } else if seconds < 3600 {
        let rest = seconds % 60;
        if rest == 0 {
            format!("{} min", seconds / 60)
        } else {
            format!("{} min {rest} s", seconds / 60)
        }
    } else {
        format!("{} h {} min", seconds / 3600, seconds % 3600 / 60)
    }
}

/// The summary next to the Queue tab.
///
/// @param rows the rows.
/// @param paused the window is disconnected: "paused" replaces the speed and time.
/// @return the summary, or None for an empty queue.
pub fn summarize(rows: &[QueueRow], paused: bool) -> Option<QueueSummary> {
    if rows.is_empty() {
        return None;
    }
    // A cancelled delete counts as a row, neither done nor failed (screen 2.22).
    let transfers: Vec<&QueueRow> = rows
        .iter()
        .filter(|row| row.state != RowState::Editing)
        .collect();
    let done = transfers
        .iter()
        .filter(|row| row.state == RowState::Done)
        .count();
    let failed = transfers
        .iter()
        .filter(|row| row.state == RowState::Failed)
        .count();
    let editing = rows.len() - transfers.len();
    let mut counts = format!("{done} of {} done", transfers.len());
    // Archive rows count as done or failed; their files, bytes and speed stay out.
    let moving: Vec<&QueueRow> = transfers
        .iter()
        .copied()
        .filter(|row| !row.icon.is_job())
        .collect();
    let files_done: usize = moving.iter().map(|row| row.files_done).sum();
    let files_total: usize = moving.iter().map(|row| row.files_total).sum();
    let uncounted = moving.iter().any(|row| !row.files_known);
    if files_total > 0 || uncounted {
        counts.push_str(&format!(
            " · {} of {}{} {}",
            group_thousands(files_done),
            group_thousands(files_total),
            if uncounted { "+" } else { "" },
            if files_total == 1 && !uncounted {
                "file"
            } else {
                "files"
            }
        ));
    }
    if failed > 0 {
        counts.push_str(&format!(" · {failed} failed"));
    }
    let paused_rows = moving
        .iter()
        .filter(|row| row.state == RowState::Paused)
        .count();
    // While the connection is lost the rate says "paused" instead (screen 2.5).
    if paused_rows > 0 && !paused {
        counts.push_str(&format!(" · {paused_rows} paused"));
    }
    if editing > 0 {
        counts.push_str(&format!(" · {editing} open for editing"));
    }
    let bytes_done = saturating_sum(moving.iter().map(|row| row.bytes_done));
    let bytes_total = saturating_sum(moving.iter().map(|row| row.bytes_total));
    let all_done = !transfers.is_empty() && done == transfers.len();
    let percent = match (u128::from(bytes_done.min(bytes_total)) * 100)
        .checked_div(u128::from(bytes_total))
    {
        Some(percent) => percent,
        None if all_done => 100,
        None => 0,
    };
    let speed = saturating_sum(moving.iter().map(|row| row.speed_bytes));
    let remaining = saturating_sum(
        moving
            .iter()
            .filter(|row| !matches!(row.state, RowState::Done | RowState::Failed))
            .map(|row| row.bytes_total.saturating_sub(row.bytes_done)),
    );
    let rate = if paused {
        format!("{percent} % · paused")
    } else if paused_rows > 0 {
        // Paused rows do not move: no time left, only the speed while something runs.
        if speed > 0 {
            format!("{percent} % · {}", format_speed(speed))
        } else {
            format!("{percent} %")
        }
    } else {
        match seconds_left(remaining, speed) {
            Some(seconds) => format!(
                "{percent} % · {} · {}",
                format_speed(speed),
                format_queue_time_left(seconds)
            ),
            None => format!("{percent} %"),
        }
    };
    Some(QueueSummary {
        counts,
        progress: fraction(bytes_done, bytes_total, all_done),
        rate,
    })
}

/// Adds numbers from a server without overflowing: the sum stops at `u64::MAX`.
///
/// @param values the numbers.
/// @return the sum.
pub(super) fn saturating_sum(values: impl Iterator<Item = u64>) -> u64 {
    values.fold(0, u64::saturating_add)
}

/// What closing the window would stop.
///
/// @param rows the rows.
/// @return the counts.
pub fn busy_counts(rows: &[QueueRow]) -> BusyCounts {
    let mut counts = BusyCounts::default();
    for row in rows {
        if row.icon.is_job() {
            if !matches!(
                row.state,
                RowState::Done | RowState::Failed | RowState::Cancelled
            ) {
                counts.archives += 1;
            }
            continue;
        }
        match row.state {
            RowState::Running => counts.running += 1,
            RowState::Checking | RowState::Waiting | RowState::Asking | RowState::Paused => {
                counts.waiting += 1;
            }
            RowState::Editing => counts.editing.push(row.name.clone()),
            RowState::Done | RowState::Failed | RowState::Cancelled => {}
        }
    }
    counts
}
