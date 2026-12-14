//! The fixture rows of the Queue tab (screens 2.1b, 2.1f, 2.1g, 2.1h).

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
        waiting_for_connection: false,
    }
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
            row.files_done = 37;
            row.files_total = 128;
        }
        rows.push(row);
    }
    let rate = if paused {
        "38 % · paused"
    } else {
        "38 % · 14.6 MB/s · about 1 min left"
    };
    let summary = QueueSummary {
        counts: "1 of 5 done · 38 of 132 files · 1 failed".to_owned(),
        progress: 0.38,
        rate: rate.to_owned(),
    };
    (rows, summary)
}

/// The Queue tab of screen 2.1f: a file open for editing, a download, selected files sent as
/// one tar stream, a folder being checked and a running download.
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
    let mut checking = queue_row(
        4,
        RowIcon::Upload,
        "Holiday/ (128 files)",
        RowState::Checking,
        (0, 641_728_512),
        0,
        "Checking…",
    );
    checking.progress = 0.0;
    checking.files_done = 0;
    checking.files_total = 0;
    checking.files_known = false;
    let mut tar_row = queue_row(
        3,
        RowIcon::Upload,
        "412 files (226 of 412, tar stream)",
        RowState::Running,
        (55_538_073, 100_978_688),
        8_598_323,
        "5 s",
    );
    tar_row.files_done = 226;
    tar_row.files_total = 412;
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
    let summary = QueueSummary {
        counts: "1 of 4 done · 227 of 414+ files · 1 open for editing".to_owned(),
        progress: 0.21,
        rate: "21 % · 14.3 MB/s · about 3 min left".to_owned(),
    };
    (rows, summary)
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
    tar_row.files_done = 37;
    tar_row.files_total = 128;
    let mut screenshots = queue_row(
        5,
        RowIcon::Upload,
        "Screenshots/ (42 files)",
        RowState::Waiting,
        (0, 19_293_798),
        0,
        "Waiting",
    );
    screenshots.files_total = 42;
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
    let summary = QueueSummary {
        counts: "1 of 5 done · 38 of 172 files · 2 paused".to_owned(),
        progress: 0.27,
        rate: "27 % · 9.8 MB/s".to_owned(),
    };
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
    folder.files_done = 37;
    folder.files_total = 128;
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
    let summary = QueueSummary {
        counts: "0 of 3 done · 37 of 130 files · 3 paused".to_owned(),
        progress: 0.24,
        rate: "24 %".to_owned(),
    };
    (vec![video, folder, backup], summary)
}
