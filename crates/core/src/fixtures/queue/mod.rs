//! The fixture rows of the Queue tab for transfers (screens 2.1b, 2.1f, 2.1g, 2.1h, 2.1i); the
//! job rows of 2.19, 2.21 and 2.22 are in `jobs`.

use crate::transfer::queue::{self, QueueRow, QueueSummary, RowIcon, RowState};

mod jobs;
pub use jobs::{queue_2_19, queue_2_21, queue_2_22};

/// The state of a fixture transfer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferState {
    /// Not started yet.
    Waiting,
    /// Sending or receiving.
    Running,
    /// Finished.
    Done,
    /// Stopped with an error.
    Failed,
    /// Waiting for the connection to come back.
    Paused,
}

/// One transfer of the fixture Queue tab (screen 2.1b).
pub struct TransferFixture {
    /// File or folder name.
    pub name: &'static str,
    /// Why it failed, empty otherwise.
    pub note: &'static str,
    /// Bytes in all.
    pub size: u64,
    /// Bytes done.
    pub done: u64,
    /// Bytes per second while running.
    pub speed: u64,
    /// Seconds left while running.
    pub seconds_left: u64,
    /// The state.
    pub state: TransferState,
}

/// Builds the fixture Queue tab: one done, two running, one failed, one waiting.
///
/// @return the transfers in queue order.
pub fn transfers() -> Vec<TransferFixture> {
    vec![
        TransferFixture {
            name: "IMG_20261124_181530.jpg",
            note: "",
            size: 5_347_738,
            done: 5_347_738,
            speed: 0,
            seconds_left: 0,
            state: TransferState::Done,
        },
        TransferFixture {
            name: "IMG_20261124_181611.jpg",
            note: "",
            size: 5_138_022,
            done: 3_288_334,
            speed: 3_355_443,
            seconds_left: 1,
            state: TransferState::Running,
        },
        TransferFixture {
            name: "Holiday/ (37 of 128 files, tar stream)",
            note: "",
            size: 641_728_512,
            done: 198_935_839,
            speed: 11_953_766,
            seconds_left: 37,
            state: TransferState::Running,
        },
        TransferFixture {
            name: "IMG_20261124_181744.jpg",
            note: "Permission denied (uploads/ is read-only)",
            size: 5_557_453,
            done: 666_894,
            speed: 0,
            seconds_left: 0,
            state: TransferState::Failed,
        },
        TransferFixture {
            name: "VID_20261124_183001.mp4",
            note: "",
            size: 222_717_542,
            done: 0,
            speed: 0,
            seconds_left: 0,
            state: TransferState::Waiting,
        },
    ]
}

/// Builds one fixture queue row.
///
/// @param id the row id.
/// @param icon upload, download or edit.
/// @param name the name.
/// @param state the state.
/// @param bytes (done, total).
/// @param speed bytes per second while running.
/// @param status the status text.
/// @return the row.
fn queue_row(
    id: u64,
    icon: RowIcon,
    name: &str,
    state: RowState,
    bytes: (u64, u64),
    speed: u64,
    status: &str,
) -> QueueRow {
    let (done, total) = bytes;
    QueueRow {
        id,
        icon,
        name: name.to_owned(),
        note: String::new(),
        state,
        status: status.to_owned(),
        progress: queue::fraction(
            done,
            total,
            matches!(state, RowState::Done | RowState::Editing),
        ),
        size: queue::format_size(total),
        speed: if speed > 0 {
            queue::format_speed(speed)
        } else {
            String::new()
        },
        buttons: queue::buttons_for(state),
        bytes_done: done,
        bytes_total: total,
        speed_bytes: speed,
        files_done: usize::from(matches!(state, RowState::Done | RowState::Editing)),
        files_total: 1,
        files_known: true,
        files_skipped: 0,
        files_failed: usize::from(state == RowState::Failed),
        files_progress: match state {
            RowState::Done | RowState::Failed => 1000,
            RowState::Running | RowState::Paused => thousandths(done, total),
            _ => 0,
        },
        files_found: 0,
        in_batch: !icon.is_job() && icon != RowIcon::Edit,
        waiting_for_connection: false,
        hatched: false,
    }
}

/// A part of a whole in thousandths, as core counts a running file.
///
/// @param part the part.
/// @param whole the whole.
/// @return from 0 to 1000.
fn thousandths(part: u64, whole: u64) -> u64 {
    (u128::from(part.min(whole)) * 1000)
        .checked_div(u128::from(whole))
        .map_or(0, |value| u64::try_from(value).unwrap_or(1000))
}

/// Puts a folder's file counts on a fixture row: files done of all, nothing running.
///
/// @param row the row.
/// @param done the files done.
/// @param total the files in all.
fn set_files(row: &mut QueueRow, done: usize, total: usize) {
    row.files_done = done;
    row.files_total = total;
    row.files_known = true;
    row.files_progress = u64::try_from(done).unwrap_or(0) * 1000;
}

/// The summary core makes of fixture rows.
///
/// @param rows the rows.
/// @param paused the window is disconnected.
/// @return the summary.
fn summary_of(rows: &[QueueRow], paused: bool) -> QueueSummary {
    queue::summarize(rows, paused).unwrap_or(QueueSummary {
        counts: String::new(),
        progress: 0.0,
        counting: false,
        rate: String::new(),
    })
}

/// The Queue tab of screen 2.1b (and, paused, of 2.5 and 2.5b): one done, two running, one
/// failed, one waiting.
///
/// @param paused true to show the running rows as paused (the window is disconnected).
/// @return the rows and the summary as the mockup shows them.
pub fn queue_2_1b(paused: bool) -> (Vec<QueueRow>, QueueSummary) {
    let mut rows = Vec::new();
    for (index, transfer) in transfers().into_iter().enumerate() {
        let id = u64::try_from(index).unwrap_or(0) + 1;
        let mut state = match transfer.state {
            TransferState::Waiting => RowState::Waiting,
            TransferState::Running => RowState::Running,
            TransferState::Done => RowState::Done,
            TransferState::Failed => RowState::Failed,
            TransferState::Paused => RowState::Paused,
        };
        if paused && state == RowState::Running {
            state = RowState::Paused;
        }
        let status = match state {
            RowState::Running => queue::format_time_left(transfer.seconds_left),
            RowState::Done => "Done".to_owned(),
            RowState::Failed => "Failed".to_owned(),
            RowState::Paused => "Paused".to_owned(),
            _ => "Waiting".to_owned(),
        };
        let speed = if state == RowState::Running {
            transfer.speed
        } else {
            0
        };
        let mut row = queue_row(
            id,
            RowIcon::Upload,
            transfer.name,
            state,
            (transfer.done, transfer.size),
            speed,
            &status,
        );
        transfer.note.clone_into(&mut row.note);
        row.waiting_for_connection = paused && state == RowState::Paused;
        if transfer.name.starts_with("Holiday/") {
            set_files(&mut row, 37, 128);
        }
        rows.push(row);
    }
    let summary = summary_of(&rows, paused);
    (rows, summary)
}

/// The Queue tab of screen 2.1f: a file open for editing, a download, selected files sent as
/// one tar stream, a folder added to the running batch being counted and a running download.
///
/// @return the rows and the summary as the mockup shows them.
pub fn queue_2_1f() -> (Vec<QueueRow>, QueueSummary) {
    let mut edited = queue_row(
        1,
        RowIcon::Edit,
        "config.php",
        RowState::Editing,
        (3_482, 3_482),
        0,
        "Saved 12:47",
    );
    crate::transfer::edit::NOTE.clone_into(&mut edited.note);
    let checking = counting_row(4, "Holiday/", 64);
    let mut tar_row = queue_row(
        3,
        RowIcon::Upload,
        "412 files (226 of 412, tar stream)",
        RowState::Running,
        (55_538_073, 100_978_688),
        8_598_323,
        "5 s",
    );
    set_files(&mut tar_row, 226, 412);
    let rows = vec![
        edited,
        queue_row(
            2,
            RowIcon::Download,
            "invoice-2026-11.pdf",
            RowState::Done,
            (186_368, 186_368),
            0,
            "Done",
        ),
        tar_row,
        checking,
        queue_row(
            5,
            RowIcon::Download,
            "backup-2026-12-08.sql.gz",
            RowState::Running,
            (283_467_841, 1_288_490_189),
            6_396_314,
            "2 min",
        ),
    ];
    let summary = summary_of(&rows, false);
    (rows, summary)
}

/// A folder row that is being counted: no size yet, a sliding bar, the files found so far.
///
/// @param id the row id.
/// @param name the name.
/// @param found the files found so far.
/// @return the row.
fn counting_row(id: u64, name: &str, found: usize) -> QueueRow {
    let status = format!("{} found", queue::group_thousands(found));
    let mut row = queue_row(
        id,
        RowIcon::Upload,
        name,
        RowState::Checking,
        (0, 0),
        0,
        &status,
    );
    row.size.clear();
    row.files_total = 0;
    row.files_known = false;
    row.files_found = found;
    row
}

/// A folder row of a batch that is not counted yet: it waits for its turn.
///
/// @param id the row id.
/// @param name the name.
/// @return the row.
fn uncounted_row(id: u64, name: &str) -> QueueRow {
    let mut row = queue_row(
        id,
        RowIcon::Upload,
        name,
        RowState::Waiting,
        (0, 0),
        0,
        "Waiting",
    );
    row.size.clear();
    row.files_total = 0;
    row.files_known = false;
    row
}

/// The Queue tab of screen 2.1g: a file that went on from where it stopped, two rows the user
/// paused and one waiting.
///
/// @return the rows and the summary as the mockup shows them.
pub fn queue_2_1g() -> (Vec<QueueRow>, QueueSummary) {
    let mut resumed = queue_row(
        2,
        RowIcon::Upload,
        "VID_20261124_183001.mp4",
        RowState::Running,
        (104_677_244, 222_717_542),
        10_276_659,
        "11 s",
    );
    "resumed at 64.0 MB".clone_into(&mut resumed.note);
    let mut tar_row = queue_row(
        3,
        RowIcon::Upload,
        "Holiday/ (37 of 128 files, tar stream)",
        RowState::Paused,
        (198_935_839, 641_728_512),
        0,
        "Paused",
    );
    set_files(&mut tar_row, 37, 128);
    let mut screenshots = queue_row(
        5,
        RowIcon::Upload,
        "Screenshots/ (42 files)",
        RowState::Waiting,
        (0, 19_293_798),
        0,
        "Waiting",
    );
    set_files(&mut screenshots, 0, 42);
    let rows = vec![
        queue_row(
            1,
            RowIcon::Upload,
            "IMG_20261124_181530.jpg",
            RowState::Done,
            (5_347_738, 5_347_738),
            0,
            "Done",
        ),
        resumed,
        tar_row,
        queue_row(
            4,
            RowIcon::Download,
            "backup-2026-12-08.sql.gz",
            RowState::Paused,
            (283_467_841, 1_288_490_189),
            0,
            "Paused",
        ),
        screenshots,
    ];
    let summary = summary_of(&rows, false);
    (rows, summary)
}

/// The Queue tab of screen 2.1h: three rows taken back from an earlier run, all paused. Their
/// notes start with "interrupted", which the fixture window's Discard looks for. Like the rows
/// core restores, they are not counted until resumed: no size, no file count, an empty bar.
///
/// @return the rows and the summary as the mockup shows them.
pub fn queue_2_1h() -> (Vec<QueueRow>, QueueSummary) {
    let video = restored_row(
        1,
        RowIcon::Upload,
        "VID_20261124_183001.mp4",
        "interrupted, 64.0 MB on the server",
    );
    let folder = restored_row(2, RowIcon::Upload, "Holiday/", "interrupted");
    let backup = restored_row(
        3,
        RowIcon::Download,
        "backup-2026-12-08.sql.gz",
        "interrupted, 264 MB on this PC",
    );
    let rows = vec![video, folder, backup];
    let summary = summary_of(&rows, false);
    (rows, summary)
}

/// Builds a row taken back from an earlier run and not resumed yet (screen 2.1h).
///
/// @param id the row id.
/// @param icon upload or download.
/// @param name the name.
/// @param note the "interrupted" note.
/// @return the row.
fn restored_row(id: u64, icon: RowIcon, name: &str, note: &str) -> QueueRow {
    let mut row = queue_row(id, icon, name, RowState::Paused, (0, 0), 0, "Paused");
    note.clone_into(&mut row.note);
    row.size.clear();
    row.files_total = 0;
    row.files_known = false;
    row
}
/// The Queue tab of screen 2.1i: a done row of an earlier batch, then a new batch of four
/// folders being counted: one counted and waiting, one that could not be read, one counting
/// and one waiting for its turn.
///
/// @return the rows and the summary as the mockup shows them.
pub fn queue_2_1i() -> (Vec<QueueRow>, QueueSummary) {
    let mut earlier = queue_row(
        1,
        RowIcon::Upload,
        "IMG_20261124_181530.jpg",
        RowState::Done,
        (5_347_738, 5_347_738),
        0,
        "Done",
    );
    earlier.in_batch = false;
    let mut photos = queue_row(
        2,
        RowIcon::Upload,
        "Photos 2025/ (8 112 files)",
        RowState::Waiting,
        (0, 15_247_133_491),
        0,
        "Waiting",
    );
    set_files(&mut photos, 0, 8_112);
    let mut private = queue_row(
        3,
        RowIcon::Upload,
        "Private/",
        RowState::Failed,
        (0, 0),
        0,
        "Failed",
    );
    "can't read folder: Permission denied".clone_into(&mut private.note);
    private.size.clear();
    private.files_total = 0;
    private.files_failed = 0;
    private.files_progress = 0;
    let rows = vec![
        earlier,
        photos,
        private,
        counting_row(4, "Holiday/", 1_240),
        uncounted_row(5, "Screenshots/"),
    ];
    let summary = summary_of(&rows, false);
    (rows, summary)
}

#[cfg(test)]
mod tests {
    use super::{
        queue_2_1b, queue_2_1f, queue_2_1g, queue_2_1h, queue_2_1i, queue_2_19, queue_2_21,
        queue_2_22,
    };
    use crate::transfer::queue::{RowButton, RowIcon, RowState};

    /// The summary texts as the mockups show them (design/build-screens.js).
    #[test]
    fn the_fixture_summaries_match_the_mockups() {
        let texts = |summary: super::QueueSummary| (summary.counts, summary.rate, summary.counting);
        let text = |counts: &str, rate: &str, counting: bool| {
            (counts.to_owned(), rate.to_owned(), counting)
        };
        assert_eq!(
            texts(queue_2_1b(false).1),
            text("39 of 132 files · 1 failed", "30 % · 14.6 MB/s", false)
        );
        assert_eq!(
            texts(queue_2_1b(true).1),
            text("39 of 132 files · 1 failed", "30 % · paused", false)
        );
        assert_eq!(
            texts(queue_2_1f().1),
            text(
                "Counting files… · 478 files found · 1 open for editing",
                "14.3 MB/s",
                true
            )
        );
        assert_eq!(
            texts(queue_2_1g().1),
            text("38 of 173 files · 2 paused", "22 % · 9.8 MB/s", false)
        );
        assert_eq!(
            texts(queue_2_1h().1),
            text("0 of 0 files · 3 paused", "0 %", false)
        );
        assert_eq!(
            texts(queue_2_1i().1),
            text("Counting files… · 9 352 files found", "", true)
        );
        let (rows, _) = queue_2_1i();
        assert_eq!(rows[3].status, "1 240 found");
        assert!(!rows[0].in_batch, "the done row of the earlier batch");
    }

    #[test]
    fn the_rows_of_screen_2_22_are_delete_rows_with_cancel_only() {
        let (rows, summary) = queue_2_22();
        assert_eq!(summary.counts, "1 of 6 done · 1 failed");
        assert!(rows.iter().all(|row| row.icon == RowIcon::Delete));
        let buttons: Vec<bool> = rows.iter().map(|row| row.buttons.is_empty()).collect();
        assert_eq!(buttons, [false, true, true, false, false, true]);
        assert!(
            rows.iter()
                .all(|row| !row.buttons.contains(&RowButton::Retry))
        );
        let hatched: Vec<bool> = rows.iter().map(|row| row.hatched).collect();
        assert_eq!(hatched, [false, false, false, true, false, false]);
        assert_eq!(rows[2].state, RowState::Cancelled);
        assert!(
            rows.iter()
                .all(|row| row.size.is_empty() && row.speed.is_empty())
        );
        assert_eq!(crate::transfer::queue::busy_counts(&rows).archives, 3);
    }

    #[test]
    fn the_rows_of_screen_2_21_have_the_copy_and_move_kinds() {
        let (rows, summary) = queue_2_21();
        assert_eq!(summary.counts, "0 of 1 file");
        assert_eq!(summary.rate, "64 % · 3.2 MB/s");
        assert_eq!(rows[2].size, "5.1 MB");
        // Only the upload counts as a running transfer when the window is closed.
        assert_eq!(crate::transfer::queue::busy_counts(&rows).running, 1);
        let icons: Vec<RowIcon> = rows.iter().map(|row| row.icon).collect();
        assert_eq!(
            icons,
            [
                RowIcon::Copy,
                RowIcon::Move,
                RowIcon::Copy,
                RowIcon::Move,
                RowIcon::Upload
            ]
        );
        assert_eq!(rows[0].buttons, vec![RowButton::Cancel]);
        assert!(rows[2].buttons.is_empty());
        assert_eq!(rows[3].buttons, vec![RowButton::Retry]);
        assert_eq!(rows[4].buttons, vec![RowButton::Pause, RowButton::Cancel]);
    }

    #[test]
    fn the_rows_of_screen_2_19() {
        let (rows, summary) = queue_2_19();
        let icons: Vec<RowIcon> = rows.iter().map(|row| row.icon).collect();
        assert_eq!(
            icons,
            [
                RowIcon::Archive,
                RowIcon::Archive,
                RowIcon::Archive,
                RowIcon::Archive,
                RowIcon::Upload
            ]
        );
        let hatched: Vec<bool> = rows.iter().map(|row| row.hatched).collect();
        assert_eq!(hatched, [false, true, false, false, false]);
        assert_eq!(rows[0].buttons, vec![RowButton::Cancel]);
        assert_eq!(rows[1].buttons, vec![RowButton::Cancel]);
        assert!(rows[2].buttons.is_empty());
        assert_eq!(rows[3].buttons, vec![RowButton::Retry]);
        assert_eq!(rows[4].buttons, vec![RowButton::Pause, RowButton::Cancel]);
        assert_eq!(rows[1].note, "on the server");
        assert_eq!(rows[3].note, "on the server · No space left on device");
        assert_eq!(rows[3].state, RowState::Failed);
        assert_eq!(rows[1].size, "48.2 MB");
        assert_eq!(rows[3].size, "1.1 GB");
        assert_eq!(rows[1].speed, "");
        assert_eq!(summary.counts, "0 of 1 file");
        assert_eq!(rows[0].speed, "42 MB/s");
        assert_eq!(summary.rate, "64 % · 3.2 MB/s");
    }
}
