//! The rows a file pane shows: what one row holds and how an entry, a size and a count are
//! written for the list.

use penssh_core::entry::{Entry, EntryKind};
use penssh_core::time::{format_local_minutes, format_minutes};

/// What a list row shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowKind {
    Folder,
    Symlink,
    File,
}

/// One row of the list, ready to draw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileRow {
    pub name: String,
    pub kind: RowKind,
    /// "4.7 MB", or "" for folders.
    pub size: String,
    /// "2026-11-24 18:15", or "".
    pub modified: String,
    /// Where a symlink points, or "".
    pub link_target: String,
    /// The Permissions column text ("rwxr-xr-x"), or "" (local rows, unknown bits). Made
    /// once per listing, not per frame.
    pub permissions: String,
    /// The Owner column text (the owner's name, else the uid number), or "".
    pub owner: String,
    /// Hidden files (Hidden attribute or a name starting with a dot): drawn grey.
    pub hidden: bool,
    pub selected: bool,
}

/// Formats one listing entry as a list row.
///
/// @param entry the entry.
/// @param local_times true for times in the local time zone, false for UTC.
/// @return the row, not selected.
pub(super) fn file_row(entry: &Entry, local_times: bool) -> FileRow {
    let kind = match entry.kind {
        EntryKind::Folder => RowKind::Folder,
        EntryKind::Symlink => RowKind::Symlink,
        EntryKind::File => RowKind::File,
    };
    let size = if entry.kind == EntryKind::File {
        format_size(entry.size)
    } else {
        String::new()
    };
    let format = if local_times {
        format_local_minutes
    } else {
        format_minutes
    };
    let modified = entry.modified.map(format).unwrap_or_default();
    FileRow {
        name: entry.name.clone(),
        kind,
        size,
        modified,
        link_target: entry.link_target.clone().unwrap_or_default(),
        permissions: entry.permissions_text(),
        owner: entry.owner_text(),
        hidden: entry.is_hidden(),
        selected: false,
    }
}

/// Formats a size the way the panes show it: "612 B", "2.1 KB", "4.7 MB", "1.2 GB".
///
/// @param bytes the size in bytes.
/// @return the formatted size.
pub fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    // Tenths of a unit in integers, so no float casts are needed.
    let mut unit = 0;
    let mut divisor: u128 = 1024;
    while unit + 1 < UNITS.len() && u128::from(bytes) >= divisor * 1024 {
        divisor *= 1024;
        unit += 1;
    }
    // u128 so a size near u64::MAX cannot overflow.
    let tenths = (u128::from(bytes) * 10 + divisor / 2) / divisor;
    format!("{}.{} {}", tenths / 10, tenths % 10, UNITS[unit])
}

/// Writes a count with a space between thousands: 10512 → "10 512".
///
/// @param value the count.
/// @return the formatted count.
pub fn group_thousands(value: usize) -> String {
    penssh_core::transfer::queue::group_thousands(value)
}
