//! The state behind one file pane of the SFTP window: the open folder and its listing, the
//! filter, the sort order, the selection, the keyboard cursor and the Back history. Drawn by
//! `pane_view.rs`.
//! Design screens: 2.1, 2.1d, 2.6, 2.6b, 2.6c, 2.7, 2.8, 2.9.
//!
//! Listings come from core (`penssh_core::sftp`) in one piece; moving to another folder asks
//! core for it and the pane changes when the listing arrives.

use std::collections::HashSet;

use penssh_core::entry::{Entry, EntryKind, SortColumn, matches_filter, sort_entries};
use penssh_core::sftp::{Folder, ListKind, Listing, completion};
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

/// What a key press in the list asks the window to do, after the pane handled what it can.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyOutcome {
    /// Nothing more to do (the cursor moved or the selection changed).
    Done,
    /// Open the row under the cursor.
    Open(usize),
    /// Go to the parent folder.
    Parent,
    /// Show the Rename dialog.
    Rename,
    /// Show the Delete dialog.
    Delete,
    /// Reload the listing.
    Refresh,
}

/// What opening a row asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Opened {
    /// List this folder.
    Folder(Folder),
    /// The row is a file: it opens in its app (local) or for editing (remote).
    File(String),
    /// Nothing (no such row).
    Nothing,
}

/// One file pane.
pub struct Pane {
    /// True for the local pane (left), false for the remote pane (right).
    pub local: bool,
    /// The drive of the local pane: "D:". Empty for the remote pane.
    pub drive: String,
    /// The folder, as path parts after the drive or after `/`.
    pub path: Vec<String>,
    /// A listing has arrived; before that the pane has no folder.
    pub loaded: bool,
    /// Modified times in the local time zone (false: UTC, for the fixed design screens).
    pub local_times: bool,
    /// Hidden files are listed.
    pub show_hidden: bool,
    /// The text of the filter box.
    pub filter: String,
    /// The sort column and direction.
    pub sort: SortColumn,
    pub descending: bool,
    /// The rows the list shows.
    pub rows: Vec<FileRow>,
    /// The keyboard cursor row.
    pub cursor: Option<usize>,
    /// A message for the footer until the next change.
    pub notice: Option<String>,
    /// The serial of the listing shown.
    serial: u64,
    /// The whole listing of the folder.
    all: Vec<Entry>,
    /// The listed entries after the hidden-file and name filters, sorted; same order as the
    /// rows.
    shown: Vec<Entry>,
    /// The row a Shift+click or Shift+arrow extends from.
    anchor: Option<usize>,
    /// A plain press on a row that was already selected: the selection becomes that row on
    /// release, unless the press started a drag (so a drag carries the whole selection).
    pending: Option<usize>,
    /// Folders to go Back to.
    history: Vec<Folder>,
    /// The home folder that `~` names in a typed path, from core; None while unknown.
    pub home: Option<Folder>,
    /// The name of the row the cursor was last on in this folder: a filter that hides it and is
    /// cleared again brings the cursor back to it.
    remembered: Option<String>,
    /// A folder asked for that has not listed yet: the address bar shows it meanwhile.
    requested: Option<Folder>,
    /// Core was seen loading the requested folder.
    requested_loading: bool,
    /// The count of failed listings seen in core's snapshot.
    failed_seen: u64,
}

impl Pane {
    /// Makes an empty pane; it shows a folder once a listing is applied.
    ///
    /// @param local true for the local pane.
    /// @return the pane.
    pub fn new(local: bool) -> Self {
        Self {
            local,
            drive: String::new(),
            path: Vec::new(),
            loaded: false,
            local_times: true,
            show_hidden: true,
            filter: String::new(),
            sort: SortColumn::Name,
            descending: false,
            rows: Vec::new(),
            cursor: None,
            notice: None,
            serial: 0,
            all: Vec::new(),
            shown: Vec::new(),
            anchor: None,
            pending: None,
            history: Vec::new(),
            home: None,
            remembered: None,
            requested: None,
            requested_loading: false,
            failed_seen: 0,
        }
    }

    // ------------------------------------------------------------------ folders

    /// The folder shown.
    ///
    /// @return the folder.
    pub fn folder(&self) -> Folder {
        Folder {
            drive: self.drive.clone(),
            parts: self.path.clone(),
        }
    }

    /// Remembers a folder asked for (opened, Back, a part of the bar, a typed path): the
    /// address bar shows it until its listing arrives or fails.
    ///
    /// @param folder the folder asked for.
    pub fn request(&mut self, folder: Folder) {
        self.requested = Some(folder);
        self.requested_loading = false;
    }

    /// The folder the address bar shows: the one asked for while it loads, else the pane's.
    ///
    /// @return the folder.
    pub fn bar_folder(&self) -> Folder {
        self.requested.clone().unwrap_or_else(|| self.folder())
    }

    /// Follows core's loading state: a listing that failed (or ended without a listing) puts
    /// the pane's own folder back in the address bar.
    ///
    /// @param loading core is loading a listing of the pane.
    /// @param failed_lists core's count of failed listings of the pane.
    pub fn follow_request(&mut self, loading: bool, failed_lists: u64) {
        if failed_lists != self.failed_seen {
            self.failed_seen = failed_lists;
            self.requested = None;
        }
        if self.requested.is_none() {
            return;
        }
        if loading {
            self.requested_loading = true;
        } else if self.requested_loading {
            self.requested = None;
        }
    }

    /// Shows the start folder core tries in the address bar while the pane has no listing yet,
    /// so the bar does not look like the root and its parts can be clicked. A pane that shows a
    /// listing keeps its folder.
    ///
    /// @param folder the folder being tried.
    pub fn show_opening(&mut self, folder: &Folder) {
        if self.loaded {
            return;
        }
        self.drive.clone_from(&folder.drive);
        self.path.clone_from(&folder.parts);
    }

    /// Shows a listing from core, once. Opening another folder clears the filter and the
    /// selection and remembers the folder before for Back; going up selects the folder left;
    /// a refresh keeps the selection by name.
    ///
    /// @param listing the listing.
    /// @return true when the pane changed.
    pub fn apply(&mut self, listing: &Listing) -> bool {
        if listing.serial <= self.serial {
            return false;
        }
        self.serial = listing.serial;
        if listing.kind != ListKind::Refresh {
            self.requested = None;
        }
        let same =
            self.loaded && listing.folder.drive == self.drive && listing.folder.parts == self.path;
        let old = self.folder();
        self.all = listing.entries.as_ref().clone();
        if same {
            self.rebuild();
        } else {
            if self.loaded && listing.kind == ListKind::Open {
                self.history.push(old.clone());
            }
            self.drive.clone_from(&listing.folder.drive);
            self.path.clone_from(&listing.folder.parts);
            self.filter.clear();
            self.cursor = None;
            self.remembered = None;
            self.anchor = None;
            self.pending = None;
            self.rebuild_keeping(&HashSet::new(), None);
            // Going up: the folder left gets the selection.
            let went_up = self.loaded
                && old.drive == self.drive
                && old.parts.len() == self.path.len() + 1
                && old.parts.starts_with(&self.path);
            if went_up && let Some(child) = old.parts.last() {
                self.select_name(child);
            }
        }
        self.loaded = true;
        self.notice = None;
        if let Some(name) = listing.select.as_deref() {
            self.select_name(name);
        }
        true
    }

    /// The folder Back goes to; it leaves the history.
    ///
    /// @return the folder, or None when there is nothing to go back to.
    pub fn back_target(&mut self) -> Option<Folder> {
        self.history.pop()
    }

    /// The parent folder.
    ///
    /// @return the folder, or None at the root.
    pub fn parent_target(&self) -> Option<Folder> {
        let (_, parent) = self.path.split_last()?;
        Some(Folder {
            drive: self.drive.clone(),
            parts: parent.to_vec(),
        })
    }

    /// A part of the path, as clicked in the path box.
    ///
    /// @param index -1 for the root, else the index of the path part.
    /// @return the folder.
    pub fn part_target(&self, index: i32) -> Folder {
        let shown = self.bar_folder();
        let keep = usize::try_from(index.saturating_add(1))
            .unwrap_or(0)
            .min(shown.parts.len());
        Folder {
            drive: shown.drive,
            parts: shown.parts.get(..keep).unwrap_or_default().to_vec(),
        }
    }

    /// A path typed in the path box (`completion::resolve_typed`). Local paths may use `\` or
    /// `/`, any letter case, and a drive or not (then they start from the current folder); remote
    /// paths are relative unless they start with `/`. `~` is the home folder. `..` goes up.
    ///
    /// @param typed the text of the path box.
    /// @return the folder, or None for an empty text (or `~` while the home folder is unknown).
    pub fn typed_target(&self, typed: &str) -> Option<Folder> {
        completion::resolve_typed(typed, self.local, &self.folder(), self.home.as_ref())
    }

    /// What opening a row asks for: a folder (or link to one) is listed.
    ///
    /// @param row the row index.
    /// @return what to do.
    pub fn open_row(&self, row: usize) -> Opened {
        let Some(entry) = self.entry_at_row(row) else {
            return Opened::Nothing;
        };
        if !entry.opens_as_folder() {
            return Opened::File(entry.name.clone());
        }
        let mut parts = self.path.clone();
        parts.push(entry.name.clone());
        Opened::Folder(Folder {
            drive: self.drive.clone(),
            parts,
        })
    }

    // ------------------------------------------------------------------ filter and sort

    /// Changes the filter text.
    ///
    /// @param filter the text of the filter box.
    pub fn set_filter(&mut self, filter: &str) {
        filter.clone_into(&mut self.filter);
        self.rebuild();
    }

    /// Sorts by a column; the same column again flips the direction.
    ///
    /// @param column 0 name, 1 size, 2 modified, 3 permissions, 4 owner.
    pub fn sort_by(&mut self, column: i32) {
        let column = match column {
            1 => SortColumn::Size,
            2 => SortColumn::Modified,
            3 => SortColumn::Permissions,
            4 => SortColumn::Owner,
            _ => SortColumn::Name,
        };
        if column == self.sort {
            self.descending = !self.descending;
        } else {
            self.sort = column;
            self.descending = false;
        }
        self.rebuild();
    }

    /// Shows or hides hidden files.
    ///
    /// @param show true to list them.
    pub fn set_show_hidden(&mut self, show: bool) {
        self.show_hidden = show;
        self.rebuild();
    }

    /// Rebuilds the rows from the listing, keeping the selection and cursor by name.
    pub fn rebuild(&mut self) {
        let selected: HashSet<String> = self
            .selected_entries()
            .into_iter()
            .map(|entry| entry.name.clone())
            .collect();
        let current = self
            .cursor
            .and_then(|row| self.entry_at_row(row))
            .map(|entry| entry.name.clone());
        if current.is_some() {
            self.remembered.clone_from(&current);
        }
        let cursor = current.or_else(|| self.remembered.clone());
        self.rebuild_keeping(&selected, cursor.as_deref());
    }

    /// Gives the list the keyboard cursor: the row it was on, else the first row.
    pub fn cursor_or_first(&mut self) {
        if self.cursor.is_none() && !self.rows.is_empty() {
            self.cursor = Some(0);
            self.anchor = Some(0);
        }
    }

    /// Rebuilds the rows and selects the given names.
    ///
    /// @param selected the names to select.
    /// @param cursor the name to put the cursor on.
    fn rebuild_keeping(&mut self, selected: &HashSet<String>, cursor: Option<&str>) {
        let mut shown: Vec<Entry> = self
            .all
            .iter()
            .filter(|entry| {
                (self.show_hidden || !entry.is_hidden())
                    && matches_filter(&entry.name, &self.filter)
            })
            .cloned()
            .collect();
        sort_entries(&mut shown, self.sort, self.descending);
        self.shown = shown;

        let mut rows = Vec::with_capacity(self.shown.len());
        for entry in &self.shown {
            let mut row = file_row(entry, self.local_times);
            row.selected = selected.contains(&entry.name);
            rows.push(row);
        }
        self.rows = rows;
        self.cursor = cursor.and_then(|name| self.row_of(name));
        if self.cursor.is_some() {
            self.remembered = cursor.map(str::to_owned);
        }
        self.anchor = self.cursor;
        self.pending = None;
    }

    // ------------------------------------------------------------------ selection

    /// Handles a press on a row, like Explorer: a plain click selects only that row, Ctrl+click
    /// toggles it, Shift+click selects the range from the anchor. A plain press on a selected
    /// row waits for the release, so a drag can carry the whole selection.
    ///
    /// @param row the row index, or -1 for the free space below the rows.
    /// @param control true when Ctrl was held.
    /// @param shift true when Shift was held.
    pub fn press(&mut self, row: i32, control: bool, shift: bool) {
        self.notice = None;
        let count = self.rows.len();
        let Some(row) = usize::try_from(row).ok().filter(|row| *row < count) else {
            if !control && !shift {
                self.select_only(None);
            }
            return;
        };
        self.cursor = Some(row);
        if shift {
            let anchor = self.anchor.unwrap_or(row);
            self.select_range(anchor, row);
            return;
        }
        if control {
            let selected = self.is_selected(row);
            self.set_selected(row, !selected);
            self.anchor = Some(row);
            return;
        }
        if self.is_selected(row) {
            self.pending = Some(row);
            return;
        }
        self.select_only(Some(row));
        self.anchor = Some(row);
    }

    /// Handles the release after `press`.
    ///
    /// @param row the row the press was on.
    /// @param dragged true when the press became a drag.
    pub fn release(&mut self, row: i32, dragged: bool) {
        let Some(pending) = self.pending.take() else {
            return;
        };
        if !dragged && usize::try_from(row).ok() == Some(pending) {
            self.select_only(Some(pending));
            self.anchor = Some(pending);
        }
    }

    /// Prepares the selection for a right-click, like Explorer: a click on an unselected row
    /// selects only that row, a click on a selected row keeps the selection.
    ///
    /// @param row the row, or -1 for the free space.
    /// @return true for the menu of the selected files, false for the menu of the folder.
    pub fn select_for_menu(&mut self, row: i32) -> bool {
        let Some(row) = usize::try_from(row)
            .ok()
            .filter(|row| *row < self.rows.len())
        else {
            self.select_only(None);
            return false;
        };
        if !self.is_selected(row) {
            self.select_only(Some(row));
            self.anchor = Some(row);
        }
        self.cursor = Some(row);
        true
    }

    /// Handles a key of the list.
    ///
    /// @param action up, down, home, end, open, parent, rename, delete, refresh or select-all.
    /// @param shift true when Shift was held (extends the selection with the cursor keys).
    /// @return what the window still has to do.
    pub fn key(&mut self, action: &str, shift: bool) -> KeyOutcome {
        let count = self.rows.len();
        let last = count.saturating_sub(1);
        let target = match action {
            "up" => Some(self.cursor.map_or(0, |row| row.saturating_sub(1))),
            "down" => Some(self.cursor.map_or(0, |row| (row + 1).min(last))),
            "home" => Some(0),
            "end" => Some(last),
            "open" => return self.cursor.map_or(KeyOutcome::Done, KeyOutcome::Open),
            "parent" => return KeyOutcome::Parent,
            "rename" => return KeyOutcome::Rename,
            "delete" => return KeyOutcome::Delete,
            "refresh" => return KeyOutcome::Refresh,
            "select-all" => {
                self.select_all();
                return KeyOutcome::Done;
            }
            _ => None,
        };
        if let Some(row) = target.filter(|_| count > 0) {
            self.cursor = Some(row);
            if shift {
                let anchor = self.anchor.unwrap_or(row);
                self.select_range(anchor, row);
            } else {
                self.select_only(Some(row));
                self.anchor = Some(row);
            }
        }
        KeyOutcome::Done
    }

    /// Selects every row.
    pub fn select_all(&mut self) {
        self.notice = None;
        for row in 0..self.rows.len() {
            self.set_selected(row, true);
        }
    }

    /// Selects only one row, or nothing.
    ///
    /// @param row the row to select, or None.
    pub fn select_only(&mut self, row: Option<usize>) {
        for index in 0..self.rows.len() {
            self.set_selected(index, Some(index) == row);
        }
    }

    /// Selects one entry by name and puts the cursor on it.
    ///
    /// @param name the entry name.
    pub fn select_name(&mut self, name: &str) {
        let row = self.row_of(name);
        self.select_only(row);
        self.cursor = row;
        self.anchor = row;
    }

    /// Gives the selected entries.
    ///
    /// @return the entries in list order.
    pub fn selected_entries(&self) -> Vec<&Entry> {
        self.rows
            .iter()
            .enumerate()
            .filter(|(_, item)| item.selected)
            .filter_map(|(row, _)| self.shown.get(row))
            .collect()
    }

    /// Selects the rows between two rows, both included, and nothing else.
    ///
    /// @param from one end.
    /// @param to the other end.
    fn select_range(&mut self, from: usize, to: usize) {
        let (first, last) = if from <= to { (from, to) } else { (to, from) };
        for row in 0..self.rows.len() {
            self.set_selected(row, row >= first && row <= last);
        }
    }

    /// Tells whether a row is selected.
    ///
    /// @param row the row.
    /// @return true when selected.
    fn is_selected(&self, row: usize) -> bool {
        self.rows.get(row).is_some_and(|item| item.selected)
    }

    /// Selects or unselects one row, touching the model only when the value changes.
    ///
    /// @param row the row.
    /// @param selected the new value.
    fn set_selected(&mut self, row: usize, selected: bool) {
        if let Some(item) = self.rows.get_mut(row) {
            item.selected = selected;
        }
    }

    // ------------------------------------------------------------------ names

    /// Checks a new name for a file or folder in this folder (screen 2.8).
    ///
    /// @param name the name, trimmed.
    /// @param except the entry being renamed, which may keep its own name in another case.
    /// @return Err with a message for the dialog.
    pub fn check_name(&self, name: &str, except: Option<&str>) -> Result<(), String> {
        if name.is_empty() {
            return Err("Type a name.".to_owned());
        }
        if name == "." || name == ".." {
            return Err("This name is reserved.".to_owned());
        }
        let forbidden: &[char] = if self.local {
            &['\\', '/', ':', '*', '?', '"', '<', '>', '|']
        } else {
            &['/']
        };
        if name.contains(forbidden) {
            let list: Vec<String> = forbidden.iter().map(char::to_string).collect();
            return Err(format!("A name cannot contain {}", list.join(" ")));
        }
        let taken = self.all.iter().any(|entry| {
            Some(entry.name.as_str()) != except
                && if self.local {
                    entry.name.eq_ignore_ascii_case(name)
                } else {
                    entry.name == name
                }
        });
        if taken {
            return Err(format!(
                "There is already a file or folder named {name} here."
            ));
        }
        Ok(())
    }

    // ------------------------------------------------------------------ texts

    /// The folder as typed in the path box: "D:\Photos\2026" or "/var/www/shop".
    ///
    /// @return the path.
    pub fn path_text(&self) -> String {
        if self.local {
            format!("{}\\{}", self.drive, self.path.join("\\"))
        } else {
            format!("/{}", self.path.join("/"))
        }
    }

    /// The full path of an entry of this folder.
    ///
    /// @param name the entry name.
    /// @return the path.
    pub fn path_of(&self, name: &str) -> String {
        let folder = self.path_text();
        let separator = if self.local { '\\' } else { '/' };
        if folder.ends_with(separator) {
            format!("{folder}{name}")
        } else {
            format!("{folder}{separator}{name}")
        }
    }

    /// The pane footer: "10 512 items · 3 selected (15.3 MB)", or the notice.
    ///
    /// @return the footer text.
    pub fn footer(&self) -> String {
        if let Some(notice) = &self.notice {
            return notice.clone();
        }
        let items = if self.filter.trim().is_empty() || self.shown.len() == self.all.len() {
            format!("{} items", group_thousands(self.shown.len()))
        } else {
            format!(
                "{} of {} items",
                group_thousands(self.shown.len()),
                group_thousands(self.all.len())
            )
        };
        let selected = self.selected_entries();
        if selected.is_empty() {
            return items;
        }
        let bytes: u64 = selected.iter().map(|entry| entry.size).sum();
        if bytes == 0 {
            // Only folders (their size is not known): no "(0 B)".
            return format!("{items} · {} selected", group_thousands(selected.len()));
        }
        format!(
            "{items} · {} selected ({})",
            group_thousands(selected.len()),
            format_size(bytes)
        )
    }

    /// The text shown instead of an empty list.
    ///
    /// @return the message.
    pub fn empty_message(&self) -> String {
        if self.all.is_empty() {
            "This folder is empty.".to_owned()
        } else if !self.filter.trim().is_empty() {
            format!("No names contain \"{}\".", self.filter.trim())
        } else {
            "Only hidden files here. Show them with the eye button.".to_owned()
        }
    }

    // ------------------------------------------------------------------ rows

    /// Gives the entry a row shows.
    ///
    /// @param row the row.
    /// @return the entry, or None for rows past the end.
    pub fn entry_at_row(&self, row: usize) -> Option<&Entry> {
        self.shown.get(row)
    }

    /// Finds the row of an entry.
    ///
    /// @param name the entry name.
    /// @return the row, or None when the entry is not shown.
    fn row_of(&self, name: &str) -> Option<usize> {
        self.shown.iter().position(|entry| entry.name == name)
    }
}

/// Formats one listing entry as a list row.
///
/// @param entry the entry.
/// @param local_times true for times in the local time zone, false for UTC.
/// @return the row, not selected.
fn file_row(entry: &Entry, local_times: bool) -> FileRow {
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

#[cfg(test)]
mod tests {
    use super::{KeyOutcome, Opened, Pane, format_size, group_thousands};
    use penssh_core::fixtures;
    use penssh_core::sftp::{Folder, ListKind, Listing};
    use std::sync::Arc;

    #[test]
    fn format_size_does_not_overflow_for_huge_sizes() {
        assert_eq!(format_size(u64::MAX), "16777216.0 TB");
        assert_eq!(format_size(5_242_880), "5.0 MB");
    }

    /// A listing of a local fixture folder.
    fn listing(serial: u64, parts: &[&str], kind: ListKind, select: Option<&str>) -> Listing {
        Listing {
            serial,
            folder: Folder::local("D:", parts.iter().map(|part| (*part).to_owned()).collect()),
            entries: Arc::new(fixtures::local_folder("D:", parts).unwrap()),
            kind,
            select: select.map(str::to_owned),
        }
    }

    #[test]
    fn the_bar_shows_the_folder_asked_for_until_it_lists_or_fails() {
        let mut pane = photos();
        let wanted = Folder::local("D:", vec!["Backups".to_owned()]);
        pane.request(wanted.clone());
        assert_eq!(pane.bar_folder(), wanted);
        // Core loads it, then the listing arrives.
        pane.follow_request(true, 0);
        assert_eq!(pane.bar_folder(), wanted);
        pane.apply(&Listing {
            serial: 100,
            folder: wanted.clone(),
            entries: Arc::new(Vec::new()),
            kind: ListKind::Open,
            select: None,
        });
        pane.follow_request(false, 0);
        assert_eq!(pane.bar_folder().text(), r"D:\Backups");

        // A refresh of the old folder does not hide the folder asked for.
        let other = Folder::local("D:", vec!["Projects".to_owned()]);
        pane.request(other.clone());
        pane.apply(&Listing {
            serial: 101,
            folder: wanted,
            entries: Arc::new(Vec::new()),
            kind: ListKind::Refresh,
            select: None,
        });
        assert_eq!(pane.bar_folder(), other);
        // It failed: the pane's own folder is back.
        pane.follow_request(false, 1);
        assert_eq!(pane.bar_folder().text(), r"D:\Backups");

        // Loading ended without a listing (the connection dropped): the same.
        pane.request(other);
        pane.follow_request(true, 1);
        pane.follow_request(false, 1);
        assert_eq!(pane.bar_folder().text(), r"D:\Backups");
        // A part clicked while a folder loads is a part of that folder.
        pane.request(Folder::local(
            "D:",
            vec!["Photos".to_owned(), "2025".to_owned()],
        ));
        assert_eq!(pane.part_target(0).text(), r"D:\Photos");
    }

    #[test]
    fn a_filter_that_hid_the_cursor_row_gives_it_back_when_cleared() {
        let mut pane = photos();
        let other = pane.rows[2].name.clone();
        pane.press(1, false, false);
        pane.release(1, false);
        assert_eq!(pane.cursor, Some(1));
        pane.set_filter(&other);
        assert_eq!(pane.cursor, None);
        pane.set_filter("");
        assert_eq!(pane.cursor, Some(1));
        // Without a cursor, the list gets one on its first row.
        pane.set_filter(&other);
        pane.cursor_or_first();
        assert_eq!(pane.cursor, Some(0));
    }

    #[test]
    fn the_remote_list_has_no_parent_row() {
        let mut remote = Pane::new(false);
        remote.apply(&Listing {
            serial: 1,
            folder: Folder::from_remote_path("/var/www/shop"),
            entries: Arc::new(fixtures::remote_listing()),
            kind: ListKind::Open,
            select: None,
        });
        assert_eq!(remote.rows.len(), 12);
        assert_eq!(remote.rows[0].name, "html");
        assert!(remote.rows.iter().all(|row| row.name != ".."));
        // Row 0 opens html, not the parent folder.
        assert_eq!(
            remote.open_row(0),
            Opened::Folder(Folder::from_remote_path("/var/www/shop/html"))
        );
        // Ctrl+A selects every row, the first one included.
        remote.key("select-all", false);
        assert_eq!(remote.selected_entries().len(), 12);
        assert!(remote.rows[0].selected);
        // A right-click on the first row is a menu of that row.
        assert!(remote.select_for_menu(0));
        assert_eq!(remote.selected_entries()[0].name, "html");
        // The parent folder stays one key away.
        assert_eq!(remote.key("parent", false), KeyOutcome::Parent);
        assert_eq!(remote.parent_target().unwrap().text(), "/var/www");
    }

    fn photos() -> Pane {
        let mut pane = Pane::new(true);
        assert!(pane.apply(&listing(1, &["Photos", "2026"], ListKind::Open, None)));
        pane
    }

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

    #[test]
    fn typed_paths_ignore_slashes_and_go_up() {
        let pane = photos();
        assert_eq!(pane.typed_target("d:/photos").unwrap().text(), "D:\\photos");
        assert_eq!(
            pane.typed_target("..\\2025").unwrap().text(),
            "D:\\Photos\\2025"
        );
        assert_eq!(pane.typed_target("  "), None);
        let mut remote = Pane::new(false);
        remote.apply(&Listing {
            serial: 1,
            folder: Folder::from_remote_path("/var/www"),
            entries: Arc::new(Vec::new()),
            kind: ListKind::Open,
            select: None,
        });
        assert_eq!(
            remote.typed_target("shop/../log").unwrap().text(),
            "/var/www/log"
        );
        assert_eq!(remote.typed_target("/etc").unwrap().text(), "/etc");
    }

    #[test]
    fn opening_and_going_back_and_up() {
        let mut pane = photos();
        let Opened::Folder(holiday) = pane.open_row(0) else {
            panic!("the first row is a folder");
        };
        assert_eq!(holiday.text(), "D:\\Photos\\2026\\Holiday");
        assert!(pane.apply(&listing(2, &["Photos"], ListKind::Open, None)));
        let names: Vec<&str> = pane
            .selected_entries()
            .iter()
            .map(|entry| entry.name.as_str())
            .collect();
        assert_eq!(names, ["2026"], "going up selects the folder left");
        assert_eq!(pane.back_target().unwrap().text(), "D:\\Photos\\2026");
        assert_eq!(pane.back_target(), None);
        // An old listing changes nothing.
        assert!(!pane.apply(&listing(1, &["Photos", "2026"], ListKind::Open, None)));
    }

    #[test]
    fn a_refresh_keeps_the_selection_and_selects_a_new_name() {
        let mut pane = photos();
        pane.press(3, false, false);
        pane.press(4, false, true);
        assert!(pane.apply(&listing(2, &["Photos", "2026"], ListKind::Refresh, None)));
        assert_eq!(pane.selected_entries().len(), 2);
        assert!(pane.apply(&listing(
            3,
            &["Photos", "2026"],
            ListKind::Refresh,
            Some("Holiday")
        )));
        assert_eq!(pane.selected_entries()[0].name, "Holiday");
    }

    #[test]
    fn shift_arrows_extend_and_press_on_selection_waits_for_release() {
        let mut pane = photos();
        pane.press(3, false, false);
        assert_eq!(pane.key("down", true), KeyOutcome::Done);
        assert_eq!(pane.key("down", true), KeyOutcome::Done);
        assert_eq!(pane.selected_entries().len(), 3);
        pane.press(4, false, false);
        assert_eq!(
            pane.selected_entries().len(),
            3,
            "a press on the selection keeps it for a drag"
        );
        pane.release(4, false);
        assert_eq!(pane.selected_entries().len(), 1);
    }

    #[test]
    fn filter_and_name_checks() {
        let mut pane = photos();
        pane.set_filter("holi");
        assert_eq!(pane.footer(), "1 of 10 512 items");
        pane.set_filter("");
        assert!(pane.check_name("screenshots", None).is_err());
        assert!(pane.check_name("Holiday", Some("Holiday")).is_ok());
        assert!(pane.check_name("bad:name", None).is_err());
        assert!(pane.check_name("New folder", None).is_ok());
    }
}
