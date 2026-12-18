//! The fixture rows of the Queue tab (screens 2.1b, 2.1f, 2.1g, 2.1h, 2.1i, 2.19, 2.21, 2.22).

use crate::jobs::{ON_THE_SERVER, job_buttons_for};
use crate::transfer::queue::{self, QueueRow, QueueSummary, RowIcon, RowState};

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
    let status = format!("Counting… {}", queue::group_thousands(found));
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
/// notes start with "interrupted", which the fixture window's Discard looks for.
///
/// @return the rows and the summary as the mockup shows them.
pub fn queue_2_1h() -> (Vec<QueueRow>, QueueSummary) {
    let mut video = queue_row(
        1,
        RowIcon::Upload,
        "VID_20261124_183001.mp4",
        RowState::Paused,
        (66_815_262, 222_717_542),
        0,
        "Paused",
    );
    "interrupted, 64.0 MB on the server".clone_into(&mut video.note);
    let mut folder = queue_row(
        2,
        RowIcon::Upload,
        "Holiday/ (37 of 128 files)",
        RowState::Paused,
        (198_935_839, 641_728_512),
        0,
        "Paused",
    );
    "interrupted".clone_into(&mut folder.note);
    set_files(&mut folder, 37, 128);
    let mut backup = queue_row(
        3,
        RowIcon::Download,
        "backup-2026-12-08.sql.gz",
        RowState::Paused,
        (283_467_841, 1_288_490_189),
        0,
        "Paused",
    );
    "interrupted, 264 MB on this PC".clone_into(&mut backup.note);
    let rows = vec![video, folder, backup];
    let summary = summary_of(&rows, false);
    (rows, summary)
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

/// Builds one fixture archive row (screen 2.19): a queue row with the archive icon and the
/// buttons of archive rows.
///
/// @param id the row id.
/// @param name the name.
/// @param state the state.
/// @param bytes (done, total).
/// @param status the status text.
/// @return the row.
fn archive_row(id: u64, name: &str, state: RowState, bytes: (u64, u64), status: &str) -> QueueRow {
    let mut row = queue_row(id, RowIcon::Archive, name, state, bytes, 0, status);
    row.buttons = job_buttons_for(state);
    row.files_done = 0;
    row.files_total = 0;
    row.files_known = false;
    row
}

/// The Queue tab of screen 2.19: a local compress with its time left, an extract on the server
/// whose end is not known (hatched bar), a done extract that kept existing files, a failed
/// compress on the server, and an upload.
///
/// @return the rows and the summary as the mockup shows them.
pub fn queue_2_19() -> (Vec<QueueRow>, QueueSummary) {
    let mut compress = archive_row(
        1,
        "Compress to Holiday.zip (37 of 128 files)",
        RowState::Running,
        (198_935_839, 641_728_512),
        "10 s",
    );
    compress.speed_bytes = 44_040_192;
    compress.speed = queue::format_speed(compress.speed_bytes);
    set_files(&mut compress, 37, 128);
    let mut extracting = archive_row(
        2,
        "Extract backup-2026-12-08.tar.gz (1 204 files)",
        RowState::Running,
        (0, 50_541_363),
        "Extracting…",
    );
    ON_THE_SERVER.clone_into(&mut extracting.note);
    extracting.hatched = true;
    extracting.files_done = 1204;
    let mut extracted = archive_row(
        3,
        "Extract site.zip (86 files)",
        RowState::Done,
        (3_565_158, 3_565_158),
        "Done",
    );
    "kept 3 files that already existed".clone_into(&mut extracted.note);
    set_files(&mut extracted, 86, 86);
    let mut failed = archive_row(
        4,
        "Compress to logs.tar.gz",
        RowState::Failed,
        (472_446_402, 1_181_116_006),
        "Failed",
    );
    failed.note = format!("{ON_THE_SERVER} · No space left on device");
    let upload = queue_row(
        5,
        RowIcon::Upload,
        "IMG_20261124_181611.jpg",
        RowState::Running,
        (3_288_335, 5_138_022),
        3_355_443,
        "1 s",
    );
    let rows = vec![compress, extracting, extracted, failed, upload];
    let summary = summary_of(&rows, false);
    (rows, summary)
}

/// Builds one fixture copy or move row (screen 2.21): a job row with its icon and the buttons
/// of job rows.
///
/// @param id the row id.
/// @param icon the copy or move icon.
/// @param name the name.
/// @param state the state.
/// @param bytes (done, total).
/// @param speed bytes per second while running.
/// @param status the status text.
/// @return the row.
fn paste_row(
    id: u64,
    icon: RowIcon,
    name: &str,
    state: RowState,
    bytes: (u64, u64),
    speed: u64,
    status: &str,
) -> QueueRow {
    let mut row = queue_row(id, icon, name, state, bytes, speed, status);
    row.buttons = job_buttons_for(state);
    row.files_done = 0;
    row.files_total = 0;
    row.files_known = false;
    row
}

/// The Queue tab of screen 2.21: a copy on the server counted by items, a move between two
/// drives of this PC, a done copy under a free name, a failed move on the server, and an
/// upload of a cut whose sources are removed when it is done.
///
/// @return the rows and the summary as the mockup shows them.
pub fn queue_2_21() -> (Vec<QueueRow>, QueueSummary) {
    let mut copy = paste_row(
        1,
        RowIcon::Copy,
        "Copy 3 items to /var/www/backup (1 of 3 items)",
        RowState::Running,
        (879, 2_662),
        0,
        "Copying…",
    );
    ON_THE_SERVER.clone_into(&mut copy.note);
    let mut moving = paste_row(
        2,
        RowIcon::Move,
        "Move Holiday/ to E:\\Backup (37 of 128 files)",
        RowState::Running,
        (186_000_000, 641_728_512),
        92_274_688,
        "5 s",
    );
    set_files(&mut moving, 37, 128);
    let mut copied = paste_row(
        3,
        RowIcon::Copy,
        "Copy IMG_20261124_181530.jpg to D:\\Photos\\2026",
        RowState::Done,
        (5_347_738, 5_347_738),
        0,
        "Done",
    );
    "pasted as IMG_20261124_181530 (1).jpg".clone_into(&mut copied.note);
    let mut failed = paste_row(
        4,
        RowIcon::Move,
        "Move logs/ to /srv/archive",
        RowState::Failed,
        (0, 0),
        0,
        "Failed",
    );
    failed.size.clear();
    failed.note = format!("{ON_THE_SERVER} · Permission denied · logs/ was not removed");
    let mut upload = queue_row(
        5,
        RowIcon::Upload,
        "IMG_20261124_181744.jpg",
        RowState::Running,
        (3_570_000, 5_557_452),
        3_355_443,
        "1 s",
    );
    "moved: removed from this PC when done".clone_into(&mut upload.note);
    let rows = vec![copy, moving, copied, failed, upload];
    let summary = summary_of(&rows, false);
    (rows, summary)
}

/// Builds one fixture delete row (screen 2.22): the trash icon, no size or speed, Cancel
/// while it runs and no button once it ended.
///
/// @param id the row id.
/// @param name the name.
/// @param state the state.
/// @param counts (deleted, total) for the bar; a total of 0 is a hatched bar while it runs.
/// @param status the status text.
/// @param note the note after "on the server", if any.
/// @return the row.
fn delete_row(
    id: u64,
    name: &str,
    state: RowState,
    counts: (usize, usize),
    status: &str,
    note: &str,
) -> QueueRow {
    let (done, total) = counts;
    let as_u64 = |value: usize| u64::try_from(value).unwrap_or(u64::MAX);
    QueueRow {
        id,
        icon: RowIcon::Delete,
        name: name.to_owned(),
        note: if note.is_empty() {
            ON_THE_SERVER.to_owned()
        } else {
            format!("{ON_THE_SERVER} · {note}")
        },
        state,
        status: status.to_owned(),
        progress: queue::fraction(as_u64(done), as_u64(total), state == RowState::Done),
        size: String::new(),
        speed: String::new(),
        buttons: match state {
            RowState::Checking | RowState::Waiting | RowState::Running => job_buttons_for(state),
            _ => Vec::new(),
        },
        bytes_done: 0,
        bytes_total: 0,
        speed_bytes: 0,
        files_done: done,
        files_total: total,
        files_known: total > 0,
        files_skipped: 0,
        files_failed: 0,
        files_progress: 0,
        files_found: 0,
        in_batch: false,
        waiting_for_connection: false,
        hatched: state == RowState::Running && total == 0,
    }
}

/// The Queue tab of screen 2.22: a delete counted against its total, a failed one with its
/// item, a cancelled one, one over SFTP (hatched), one checking and a done one.
///
/// @return the rows and the summary as the mockup shows them.
pub fn queue_2_22() -> (Vec<QueueRow>, QueueSummary) {
    let rows = vec![
        delete_row(
            1,
            "Delete logs/ in /var/www/shop (4 210 of 10 312 items)",
            RowState::Running,
            (4_210, 10_312),
            "Deleting…",
            "",
        ),
        delete_row(
            2,
            "Delete uploads/ in /var/www/shop (6 402 of 10 340 items)",
            RowState::Failed,
            (6_402, 10_340),
            "Failed",
            "uploads/2026/a.jpg: Permission denied",
        ),
        delete_row(
            3,
            "Delete releases/ in /var/www/shop (3 870 of 10 455 items)",
            RowState::Cancelled,
            (3_870, 10_455),
            "Cancelled",
            "stopped after 3 870 items; what was deleted stays deleted",
        ),
        delete_row(
            4,
            "Delete cache/ in /srv/app (1 980 items deleted)",
            RowState::Running,
            (1_980, 0),
            "Deleting…",
            "over SFTP",
        ),
        delete_row(
            5,
            "Delete 3 items in /var/www/shop",
            RowState::Checking,
            (0, 0),
            "Checking…",
            "",
        ),
        delete_row(
            6,
            "Delete old-backups/ in /var/www/shop (52 118 items)",
            RowState::Done,
            (52_118, 52_118),
            "Done",
            "",
        ),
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
            text("37 of 130 files · 3 paused", "28 %", false)
        );
        assert_eq!(
            texts(queue_2_1i().1),
            text("Counting files… · 9 352 files found", "", true)
        );
        let (rows, _) = queue_2_1i();
        assert_eq!(rows[3].status, "Counting… 1 240");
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
