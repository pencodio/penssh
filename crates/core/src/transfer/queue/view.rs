//! What the queue shows: the row buttons, the summary line and the size, speed and time texts.

use super::{
    AllButton, BusyCounts, Direction, Duration, Instant, ItemState, Ordering, Phase, Queue,
    QueueRow, QueueSummary, Row, RowButton, RowIcon, RowLabel, RowState, removal,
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
        let found = if state == RowState::Checking {
            row.found.load(Ordering::Relaxed)
        } else {
            0
        };
        let single = matches!(row.request.label, RowLabel::One { folder: false, .. });
        let status = match state {
            RowState::Checking if found == 0 || single => "Counting…".to_owned(),
            RowState::Checking => format!("{} found", group_thousands(found)),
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
        let known = row.phase == Phase::Ready && row.count_failed.is_none();
        let (files_total, files_known) = row.files_total();
        let counted = files_known && row.count_failed.is_none();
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
            files_done: if counted { row.files_done() } else { 0 },
            files_total: if counted { files_total } else { 0 },
            files_known,
            files_skipped: if counted { row.tally.skipped } else { 0 },
            files_failed: if counted { row.tally.failed.len() } else { 0 },
            files_progress: if counted { row.files_progress() } else { 0 },
            files_found: found,
            // Set by `Queue::rows`, which knows the current batch.
            in_batch: false,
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
/// files failed: <first reason>" for more, "can't read folder: <reason>" when its counting
/// failed.
///
/// @param row the row.
/// @return the note, or None when nothing failed.
pub(super) fn failure_note(row: &Row) -> Option<String> {
    if let Some(reason) = &row.count_failed {
        return Some(format!("can't read folder: {}", without_full_stop(reason)));
    }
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

/// The summary next to the Queue tab (docs/spec.md, "Batches and the summary"): the files of the
/// current batch and the percent by file count; a queue without transfers keeps its row count.
///
/// @param rows the rows.
/// @param paused the window is disconnected: "paused" replaces the speed.
/// @return the summary, or None for an empty queue.
pub fn summarize(rows: &[QueueRow], paused: bool) -> Option<QueueSummary> {
    if rows.is_empty() {
        return None;
    }
    let batch: Vec<&QueueRow> = rows.iter().filter(|row| row.in_batch).collect();
    let mut summary = if batch.is_empty() {
        summarize_jobs(rows, paused)
    } else if batch.iter().any(|row| counting(row)) {
        summarize_counting(&batch, paused)
    } else if batch.iter().all(|row| paused_uncounted(row)) {
        summarize_paused(&batch)
    } else {
        summarize_batch(&batch, paused)
    };
    let editing = rows
        .iter()
        .filter(|row| row.state == RowState::Editing)
        .count();
    if editing > 0 {
        summary
            .counts
            .push_str(&format!(" · {editing} open for editing"));
    }
    Some(summary)
}

/// Tells whether a row of the batch is still to be counted: it waits for or is in its
/// Checking and is not paused by the user (a lost connection counts it again later).
///
/// @param row the row.
/// @return true while its files are not known.
fn counting(row: &QueueRow) -> bool {
    !row.files_known && !(row.state == RowState::Paused && !row.waiting_for_connection)
}

/// Tells whether a row was paused by the user before its files were counted (a row taken back
/// from an earlier run, until Resume).
///
/// @param row the row.
/// @return true for a paused row without a count.
fn paused_uncounted(row: &QueueRow) -> bool {
    !row.files_known && row.state == RowState::Paused && !row.waiting_for_connection
}

/// The summary of a batch whose rows were all paused before they were counted: only "3
/// paused", without a bar or a percent (an empty rate, screen 2.1h).
///
/// @param batch the rows of the current batch.
/// @return the summary.
fn summarize_paused(batch: &[&QueueRow]) -> QueueSummary {
    QueueSummary {
        counts: format!("{} paused", batch.len()),
        progress: 0.0,
        counting: false,
        rate: String::new(),
    }
}

/// The summary while the batch is counted: "Counting files… · 1 240 files found", a sliding
/// bar, and the speed of the rows that already run.
///
/// @param batch the rows of the current batch.
/// @param paused the window is disconnected.
/// @return the summary.
fn summarize_counting(batch: &[&QueueRow], paused: bool) -> QueueSummary {
    let found = count_sum(batch.iter().map(|row| {
        if row.files_known {
            row.files_total
        } else {
            row.files_found
        }
    }));
    let counts = if found == 0 {
        "Counting files…".to_owned()
    } else {
        format!("Counting files… · {} found", files_text_grouped(found))
    };
    let speed = saturating_sum(batch.iter().map(|row| row.speed_bytes));
    let rate = if paused {
        "paused".to_owned()
    } else if speed > 0 {
        format_speed(speed)
    } else {
        String::new()
    };
    QueueSummary {
        counts,
        progress: 0.0,
        counting: true,
        rate,
    }
}

/// The summary of a counted batch: "2 480 of 12 400 files · 20 failed · 2 paused" and "20 % ·
/// 12 MB/s" while it runs, "12 400 files uploaded · 100 skipped" and "100 %" once every row
/// finished. Skipped and failed files count as done; a row whose counting failed counts as
/// failed and adds no files.
///
/// @param batch the rows of the current batch.
/// @param paused the window is disconnected.
/// @return the summary.
fn summarize_batch(batch: &[&QueueRow], paused: bool) -> QueueSummary {
    let total = count_sum(batch.iter().map(|row| row.files_total));
    let finished = count_sum(
        batch
            .iter()
            .map(|row| row.files_done.saturating_add(row.files_failed)),
    );
    let skipped = count_sum(batch.iter().map(|row| row.files_skipped));
    let unread = batch
        .iter()
        .filter(|row| row.state == RowState::Failed && row.files_total == 0)
        .count();
    let failed = count_sum(batch.iter().map(|row| row.files_failed)).saturating_add(unread);
    let ended = batch
        .iter()
        .all(|row| matches!(row.state, RowState::Done | RowState::Failed));
    let whole = u64::try_from(total)
        .unwrap_or(u64::MAX)
        .saturating_mul(1000);
    let progress = saturating_sum(batch.iter().map(|row| row.files_progress)).min(whole);
    let percent = match (u128::from(progress) * 100).checked_div(u128::from(whole)) {
        Some(percent) => percent,
        None if ended => 100,
        None => 0,
    };
    let mut counts = if ended {
        let sent = count_sum(
            batch
                .iter()
                .map(|row| row.files_done.saturating_sub(row.files_skipped)),
        );
        format!("{} {}", files_text_grouped(sent), batch_verb(batch))
    } else {
        format!(
            "{} of {}",
            group_thousands(finished),
            files_text_grouped(total)
        )
    };
    if ended && skipped > 0 {
        counts.push_str(&format!(" · {} skipped", group_thousands(skipped)));
    }
    if failed > 0 {
        counts.push_str(&format!(" · {} failed", group_thousands(failed)));
    }
    let paused_rows = batch
        .iter()
        .filter(|row| row.state == RowState::Paused)
        .count();
    // While the connection is lost the rate says "paused" instead (screen 2.5).
    if paused_rows > 0 && !paused {
        counts.push_str(&format!(" · {paused_rows} paused"));
    }
    if batch.iter().any(|row| row.state == RowState::Asking) {
        counts.push_str(" · waiting for your answer");
    }
    let speed = saturating_sum(batch.iter().map(|row| row.speed_bytes));
    let rate = if paused {
        format!("{percent} % · paused")
    } else if speed > 0 {
        format!("{percent} % · {}", format_speed(speed))
    } else {
        format!("{percent} %")
    };
    QueueSummary {
        counts,
        progress: fraction(progress, whole, ended),
        counting: false,
        rate,
    }
}

/// The verb of a finished batch: "uploaded", "downloaded", or "transferred" for both.
///
/// @param batch the rows of the batch.
/// @return the verb.
fn batch_verb(batch: &[&QueueRow]) -> &'static str {
    let uploads = batch.iter().any(|row| row.icon == RowIcon::Upload);
    let downloads = batch.iter().any(|row| row.icon == RowIcon::Download);
    match (uploads, downloads) {
        (true, true) => "transferred",
        (false, true) => "downloaded",
        _ => "uploaded",
    }
}

/// The summary of a queue without transfers (archive, paste and delete jobs, opened files):
/// "1 of 6 done · 1 failed" and the percent of finished rows (screen 2.22).
///
/// @param rows the rows.
/// @param paused the window is disconnected.
/// @return the summary.
fn summarize_jobs(rows: &[QueueRow], paused: bool) -> QueueSummary {
    // A cancelled delete counts as a row, neither done nor failed (screen 2.22).
    let jobs: Vec<&QueueRow> = rows
        .iter()
        .filter(|row| row.state != RowState::Editing)
        .collect();
    let done = jobs
        .iter()
        .filter(|row| row.state == RowState::Done)
        .count();
    let failed = jobs
        .iter()
        .filter(|row| row.state == RowState::Failed)
        .count();
    let mut counts = format!("{done} of {} done", jobs.len());
    if failed > 0 {
        counts.push_str(&format!(" · {failed} failed"));
    }
    let all_done = !jobs.is_empty() && done == jobs.len();
    let percent = if all_done { 100 } else { 0 };
    let rate = if paused {
        format!("{percent} % · paused")
    } else {
        format!("{percent} %")
    };
    QueueSummary {
        counts,
        progress: fraction(0, 0, all_done),
        counting: false,
        rate,
    }
}

/// Adds file counts without overflowing: the sum stops at `usize::MAX`.
///
/// @param values the counts.
/// @return the sum.
fn count_sum(values: impl Iterator<Item = usize>) -> usize {
    values.fold(0, usize::saturating_add)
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
