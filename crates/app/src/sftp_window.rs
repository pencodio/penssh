//! Connects the SFTP window (`ui/sftp-window.slint`) to its data.
//! Design screens: 2.1, 2.1b, 2.1c, 2.2, 2.3, 2.3b, 2.4, 2.5, 2.5b.
//!
//! For now the window shows the fixture listings from `penssh_core::fixtures`; the real
//! connection comes with the SFTP milestone.

use std::cell::RefCell;
use std::rc::Rc;

use penssh_core::entry::{Entry, EntryKind};
use penssh_core::fixtures;
use penssh_core::time::format_minutes;
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

#[cfg(feature = "design-preview")]
use penssh_core::fixtures::TransferState;

use crate::ui::{ConnectionState, FileRow, LogLine, RowKind, SftpWindow};
#[cfg(feature = "design-preview")]
use crate::ui::{ConflictInfo, HostKeyInfo, QueueItem, QueueState, SftpDialog};

/// Fills the Queue tab with the fixture transfers (screen 2.1b).
///
/// @param window the SFTP window.
/// @param paused true to show running transfers as paused (screens 2.5 and 2.5b).
#[cfg(feature = "design-preview")]
pub fn show_fixture_queue(window: &SftpWindow, paused: bool) {
    let mut items = Vec::new();
    let mut size_sum: u64 = 0;
    let mut done_sum: u64 = 0;
    let mut speed_sum: u64 = 0;
    let mut finished = 0;
    let mut failed = 0;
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
                (format!("{}/s", format_size(transfer.speed)), format!("{} s", transfer.seconds_left))
            }
            QueueState::Done => {
                finished += 1;
                (String::new(), "Done".to_owned())
            }
            QueueState::Failed => {
                failed += 1;
                (String::new(), "Failed".to_owned())
            }
            QueueState::Paused => (String::new(), "Paused".to_owned()),
            QueueState::Waiting => (String::new(), "Waiting".to_owned()),
        };
        items.push(QueueItem {
            name: transfer.name.into(),
            note: transfer.note.into(),
            upload: true,
            progress: fraction(transfer.done, transfer.size),
            size: format_size(transfer.size).into(),
            speed: speed.into(),
            status: status.into(),
            state,
        });
    }
    let count = items.len();
    let percent = (done_sum * 100 + size_sum / 2) / size_sum.max(1);
    window.set_queue_summary(format!("{finished} of {count} done · {failed} failed").into());
    window.set_queue_progress(fraction(done_sum, size_sum));
    let rate = if paused {
        format!("{percent} % · paused")
    } else {
        format!("{percent} % · {}/s · about 1 min left", format_size(speed_sum))
    };
    window.set_queue_rate(rate.into());
    window.set_queue(ModelRc::new(VecModel::from(items)));
}

/// Puts the window in one of the states of the design screens, with fixture data.
///
/// @param window the SFTP window from `open_fixture_window`.
/// @param screen the design screen number: 2.1, 2.1b, 2.1c, 2.2, 2.3, 2.3b, 2.4, 2.5 or 2.5b.
/// @return false when the screen is not an SFTP window screen.
#[cfg(feature = "design-preview")]
pub fn show_screen(window: &SftpWindow, screen: &str) -> bool {
    window.set_lost_at("12:41".into());
    window.set_lost_reason("Connection reset by peer.".into());
    window.set_paused_transfers(2);
    window.set_host_key(HostKeyInfo {
        host: "web-01.example.com:22".into(),
        key_type: "ED25519".into(),
        fingerprint: "SHA256:q3VtR0hN6l1yW8cKsB2fJ5eD0aTgUu4oMiPz8X9w".into(),
        saved_fingerprint: "SHA256:q3VtR0hN6l1yW8cKsB2fJ5eD0aTgUu4oMiPz8X9w".into(),
    });
    match screen {
        "2.1" => {}
        "2.1b" => show_fixture_queue(window, false),
        "2.1c" => {
            show_fixture_queue(window, false);
            window.set_bottom_tab(1);
        }
        "2.2" => {
            show_fixture_queue(window, false);
            window.set_conflict(ConflictInfo {
                name: "IMG_20261124_181744.jpg".into(),
                folder: "/var/www/shop/uploads".into(),
                existing_size: "5.0 MB".into(),
                existing_modified: "2026-11-20 09:02".into(),
                incoming_size: "5.3 MB".into(),
                incoming_modified: "2026-11-24 18:17".into(),
                incoming_is_newer: true,
                renamed: "IMG_20261124_181744 (1).jpg".into(),
                others: 6,
            });
            window.set_dialog(SftpDialog::FileExists);
        }
        "2.3" => {
            window.set_state(ConnectionState::Connecting);
            window.set_dialog(SftpDialog::HostKeyNew);
        }
        "2.3b" => {
            window.set_state(ConnectionState::Connecting);
            window.set_host_key(HostKeyInfo {
                host: "web-01.example.com:22".into(),
                key_type: "ED25519".into(),
                fingerprint: "SHA256:H7nLw2QeR9sTzY0vXc3bK8pMaJ1uGd6fE4iO5lNq".into(),
                saved_fingerprint: "SHA256:q3VtR0hN6l1yW8cKsB2fJ5eD0aTgUu4oMiPz8X9w".into(),
            });
            window.set_dialog(SftpDialog::HostKeyChanged);
        }
        "2.4" => {
            window.set_state(ConnectionState::Connecting);
            window.set_address("backup@10.0.4.17:22".into());
            window.set_password_target("backup@10.0.4.17".into());
            window.set_dialog(SftpDialog::Password);
        }
        "2.5" => {
            show_fixture_queue(window, true);
            window.set_remote_footer(format!("{} · as of 12:41", window.get_remote_footer()).into());
            window.set_state(ConnectionState::Disconnected);
            window.set_attempts(5);
        }
        "2.5b" => {
            show_fixture_queue(window, true);
            window.set_remote_footer(format!("{} · as of 12:41", window.get_remote_footer()).into());
            window.set_state(ConnectionState::Reconnecting);
            window.set_attempt(2);
            window.set_attempts(5);
            window.set_next_attempt_in(4);
        }
        _ => return false,
    }
    let weak = window.as_weak();
    window.on_dialog_closed(move || {
        if let Some(window) = weak.upgrade() {
            window.set_dialog(SftpDialog::None);
        }
    });
    true
}

/// Divides two byte counts for a progress bar.
///
/// @param done bytes done.
/// @param total bytes in all.
/// @return done / total from 0 to 1, or 0 when total is 0.
#[cfg(feature = "design-preview")]
fn fraction(done: u64, total: u64) -> f32 {
    if total == 0 {
        return 0.0;
    }
    // Per-mille in integers keeps the value small enough for an exact f32.
    let per_mille = u16::try_from(done.min(total) * 1000 / total).unwrap_or(1000);
    f32::from(per_mille) / 1000.0
}

/// The rows of one pane and what the selection needs to remember.
struct PaneState {
    /// The entries behind the rows, in the same order (without the ".." row).
    entries: Vec<Entry>,
    /// The rows the list shows.
    rows: Rc<VecModel<FileRow>>,
    /// 1 when the first row is "..", else 0.
    offset: usize,
    /// The row a Shift+click extends from.
    anchor: Option<usize>,
    /// The footer before the selection part: "10 512 items".
    item_count: String,
}

/// Opens an SFTP window filled with fixture data, as on screen 2.1.
///
/// @return the window, not yet shown.
pub fn open_fixture_window() -> Result<SftpWindow, slint::PlatformError> {
    let window = SftpWindow::new()?;
    window.set_address(fixtures::REMOTE_ADDRESS.into());
    window.set_state(ConnectionState::Connected);
    window.set_local_path(string_model(&fixtures::LOCAL_PATH));
    window.set_remote_path(string_model(&fixtures::REMOTE_PATH));

    let local = Rc::new(RefCell::new(pane_state(fixtures::local_listing(), false)));
    let remote = Rc::new(RefCell::new(pane_state(fixtures::remote_listing(), true)));

    // Screen 2.1 shows three photos selected in the local pane.
    for index in 3..=5 {
        set_selected(&local.borrow(), index, true);
    }
    local.borrow_mut().anchor = Some(3);

    window.set_local_rows(ModelRc::from(local.borrow().rows.clone()));
    window.set_remote_rows(ModelRc::from(remote.borrow().rows.clone()));
    window.set_local_footer(footer(&local.borrow()).into());
    window.set_remote_footer(footer(&remote.borrow()).into());

    let lines: Vec<LogLine> = fixtures::log_lines()
        .into_iter()
        .map(|line| LogLine { time: line.time.into(), text: line.text.into(), level: i32::from(line.level) })
        .collect();
    window.set_log_lines(ModelRc::new(VecModel::from(lines)));

    let weak = window.as_weak();
    let local_for_click = local;
    window.on_local_row_pressed(move |index, control, shift| {
        let Some(window) = weak.upgrade() else { return };
        let Ok(index) = usize::try_from(index) else { return };
        let mut pane = local_for_click.borrow_mut();
        press_row(&mut pane, index, control, shift);
        window.set_local_footer(footer(&pane).into());
    });

    let weak = window.as_weak();
    let remote_for_click = remote;
    window.on_remote_row_pressed(move |index, control, shift| {
        let Some(window) = weak.upgrade() else { return };
        let Ok(index) = usize::try_from(index) else { return };
        let mut pane = remote_for_click.borrow_mut();
        press_row(&mut pane, index, control, shift);
        window.set_remote_footer(footer(&pane).into());
    });

    let weak = window.as_weak();
    window.on_toggle_hidden(move || {
        if let Some(window) = weak.upgrade() {
            window.set_show_hidden(!window.get_show_hidden());
        }
    });

    Ok(window)
}

/// Builds the rows of a pane from a listing.
///
/// @param entries the sorted listing.
/// @param with_parent true to put a ".." row first (remote folders below the root).
/// @return the pane state with nothing selected.
fn pane_state(entries: Vec<Entry>, with_parent: bool) -> PaneState {
    let mut rows = Vec::with_capacity(entries.len() + 1);
    if with_parent {
        rows.push(FileRow {
            name: "..".into(),
            kind: RowKind::Parent,
            size: SharedString::new(),
            modified: SharedString::new(),
            link_target: SharedString::new(),
            hidden: false,
            selected: false,
        });
    }
    for entry in &entries {
        rows.push(file_row(entry));
    }
    let item_count = format!("{} items", group_thousands(entries.len()));
    PaneState {
        entries,
        rows: Rc::new(VecModel::from(rows)),
        offset: usize::from(with_parent),
        anchor: None,
        item_count,
    }
}

/// Formats one listing entry as a list row.
///
/// @param entry the entry.
/// @return the row, not selected.
fn file_row(entry: &Entry) -> FileRow {
    let kind = match entry.kind {
        EntryKind::Folder => RowKind::Folder,
        EntryKind::Symlink => RowKind::Symlink,
        EntryKind::File => RowKind::File,
    };
    let size = if entry.kind == EntryKind::File { format_size(entry.size) } else { String::new() };
    let modified = entry.modified.map(format_minutes).unwrap_or_default();
    FileRow {
        name: entry.name.as_str().into(),
        kind,
        size: size.into(),
        modified: modified.into(),
        link_target: entry.link_target.clone().unwrap_or_default().into(),
        hidden: entry.is_hidden(),
        selected: false,
    }
}

/// Changes the selection after a click on a row, like Explorer: a plain click selects only that
/// row, Ctrl+click toggles it, Shift+click selects the range from the anchor.
///
/// @param pane the pane that was clicked.
/// @param index the clicked row.
/// @param control true when Ctrl was held.
/// @param shift true when Shift was held.
fn press_row(pane: &mut PaneState, index: usize, control: bool, shift: bool) {
    let count = pane.rows.row_count();
    if index >= count {
        return;
    }
    if shift {
        let anchor = pane.anchor.unwrap_or(index);
        let (first, last) = if anchor <= index { (anchor, index) } else { (index, anchor) };
        for row in 0..count {
            set_selected(pane, row, row >= first && row <= last);
        }
        return;
    }
    if control {
        let selected = pane.rows.row_data(index).is_some_and(|row| row.selected);
        set_selected(pane, index, !selected);
        pane.anchor = Some(index);
        return;
    }
    for row in 0..count {
        set_selected(pane, row, row == index);
    }
    pane.anchor = Some(index);
}

/// Selects or unselects one row, touching the model only when the value changes.
///
/// @param pane the pane.
/// @param index the row.
/// @param selected the new value.
fn set_selected(pane: &PaneState, index: usize, selected: bool) {
    if let Some(mut row) = pane.rows.row_data(index)
        && row.selected != selected
    {
        row.selected = selected;
        pane.rows.set_row_data(index, row);
    }
}

/// Builds the pane footer: "10 512 items · 3 selected (15.3 MB)".
///
/// @param pane the pane.
/// @return the footer text.
fn footer(pane: &PaneState) -> String {
    let mut count = 0_usize;
    let mut bytes = 0_u64;
    for (index, row) in pane.rows.iter().enumerate() {
        if !row.selected || index < pane.offset {
            continue;
        }
        count += 1;
        if let Some(entry) = pane.entries.get(index - pane.offset) {
            bytes += entry.size;
        }
    }
    if count == 0 {
        return pane.item_count.clone();
    }
    format!("{} · {} selected ({})", pane.item_count, group_thousands(count), format_size(bytes))
}

/// Formats a size the way the panes show it: "612 B", "2.1 KB", "4.7 MB", "1.2 GB".
///
/// @param bytes the size in bytes.
/// @return the formatted size.
fn format_size(bytes: u64) -> String {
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
    let tenths = (bytes * 10 + divisor / 2) / divisor;
    format!("{}.{} {}", tenths / 10, tenths % 10, UNITS[unit])
}

/// Writes a count with a space between thousands: 10512 → "10 512".
///
/// @param value the count.
/// @return the formatted count.
fn group_thousands(value: usize) -> String {
    let digits = value.to_string();
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (position, digit) in digits.chars().enumerate() {
        if position > 0 && (digits.len() - position).is_multiple_of(3) {
            grouped.push(' ');
        }
        grouped.push(digit);
    }
    grouped
}

/// Turns a list of strings into a Slint model.
///
/// @param parts the strings.
/// @return the model.
fn string_model(parts: &[&str]) -> ModelRc<SharedString> {
    let strings: Vec<SharedString> = parts.iter().map(|part| SharedString::from(*part)).collect();
    ModelRc::new(VecModel::from(strings))
}

#[cfg(test)]
mod tests {
    use super::{format_size, group_thousands};

    #[test]
    fn sizes_and_counts() {
        assert_eq!(format_size(612), "612 B");
        assert_eq!(format_size(2_150), "2.1 KB");
        assert_eq!(format_size(5_347_738), "5.1 MB");
        assert_eq!(format_size(16_043_213), "15.3 MB");
        assert_eq!(group_thousands(10_512), "10 512");
        assert_eq!(group_thousands(12), "12");
        assert_eq!(group_thousands(1_000_000), "1 000 000");
    }
}
