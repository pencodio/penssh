//! The fixture rows of the Queue tab for archive, paste and delete jobs (screens 2.19, 2.21, 2.22).

use super::{queue_row, set_files, summary_of};
use crate::jobs::{ON_THE_SERVER, job_buttons_for};
use crate::transfer::queue::{self, QueueRow, QueueSummary, RowIcon, RowState};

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
        "Extract backup-2026-12-08.tar.gz (1,204 files)",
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
            "Delete logs/ in /var/www/shop (4,210 of 10,312 items)",
            RowState::Running,
            (4_210, 10_312),
            "Deleting…",
            "",
        ),
        delete_row(
            2,
            "Delete uploads/ in /var/www/shop (6,402 of 10,340 items)",
            RowState::Failed,
            (6_402, 10_340),
            "Failed",
            "uploads/2026/a.jpg: Permission denied",
        ),
        delete_row(
            3,
            "Delete releases/ in /var/www/shop (3,870 of 10,455 items)",
            RowState::Cancelled,
            (3_870, 10_455),
            "Cancelled",
            "stopped after 3,870 items; what was deleted stays deleted",
        ),
        delete_row(
            4,
            "Delete cache/ in /srv/app (1,980 items deleted)",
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
            "Delete old-backups/ in /var/www/shop (52,118 items)",
            RowState::Done,
            (52_118, 52_118),
            "Done",
            "",
        ),
    ];
    let summary = summary_of(&rows, false);
    (rows, summary)
}
