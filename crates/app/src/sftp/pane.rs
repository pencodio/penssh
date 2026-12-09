//! The state behind one file pane of the SFTP window: the open folder and its listing, the
//! filter, the sort order, the selection, the keyboard cursor and the Back history. Drawn by
//! `pane_view.rs`.
//! Design screens: 2.1, 2.6, 2.6b, 2.6c, 2.7, 2.8, 2.9.
//!
//! The listings come from `penssh_core::fixtures` until the local file code and SFTP exist.
//! Delete, Rename and New folder change only the listing in memory.

use std::collections::HashSet;
use std::time::{SystemTime, UNIX_EPOCH};

use penssh_core::entry::{Entry, EntryKind, SortColumn, matches_filter, sort_entries};
use penssh_core::fixtures;
use penssh_core::time::format_minutes;

/// What a list row shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowKind {
    /// The ".." row of remote folders.
    Parent,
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
    /// Names starting with a dot: drawn grey.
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

/// What opening a row did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Opened {
    /// The pane now shows another folder.
    Folder,
    /// The row is a file; the name is given so the window can say what would happen.
    File(String),
    /// Nothing (no such row, or a folder missing from the fixtures).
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
    /// Hidden files (names starting with a dot) are listed.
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
    /// A message for the footer until the next change: "Folder not found: D:\x".
    pub notice: Option<String>,
    /// The whole listing of the folder.
    all: Vec<Entry>,
    /// The listed entries after the hidden-file and name filters, sorted; same order as the
    /// rows after the ".." row.
    shown: Vec<Entry>,
    /// The row a Shift+click or Shift+arrow extends from.
    anchor: Option<usize>,
    /// A plain press on a row that was already selected: the selection becomes that row on
    /// release, unless the press started a drag (so a drag carries the whole selection).
    pending: Option<usize>,
    /// Folders to go Back to: drive and path.
    history: Vec<(String, Vec<String>)>,
}

impl Pane {
    /// Makes an empty pane; call `load` to show a folder.
    ///
    /// @param local true for the local pane.
    /// @return the pane.
    pub fn new(local: bool) -> Self {
        Self {
            local,
            drive: String::new(),
            path: Vec::new(),
            show_hidden: true,
            filter: String::new(),
            sort: SortColumn::Name,
            descending: false,
            rows: Vec::new(),
            cursor: None,
            notice: None,
            all: Vec::new(),
            shown: Vec::new(),
            anchor: None,
            pending: None,
            history: Vec::new(),
        }
    }

    // ------------------------------------------------------------------ folders

    /// Shows a folder without touching the Back history. The filter and selection are cleared.
    ///
    /// @param drive the drive for the local pane ("D:"), ignored for the remote pane.
    /// @param path the path parts.
    /// @return false when the folder does not exist; the pane is then unchanged.
    pub fn load(&mut self, drive: &str, path: Vec<String>) -> bool {
        let parts: Vec<&str> = path.iter().map(String::as_str).collect();
        let listing = if self.local {
            fixtures::local_folder(drive, &parts)
        } else {
            fixtures::remote_folder(&parts)
        };
        let Some(listing) = listing else {
            return false;
        };
        drive.clone_into(&mut self.drive);
        self.path = path;
        self.all = listing;
        self.filter.clear();
        self.cursor = None;
        self.anchor = None;
        self.pending = None;
        self.notice = None;
        self.rebuild_keeping(&HashSet::new(), None);
        true
    }

    /// Goes to a folder and remembers the current one for Back.
    ///
    /// @param drive the drive (local pane only).
    /// @param path the path parts.
    /// @return false when the folder does not exist.
    pub fn go_to(&mut self, drive: &str, path: Vec<String>) -> bool {
        if self.drive == drive && self.path == path {
            return true;
        }
        let previous = (self.drive.clone(), self.path.clone());
        if self.load(drive, path) {
            self.history.push(previous);
            return true;
        }
        false
    }

    /// Goes back to the folder shown before.
    ///
    /// @return false when there is nothing to go back to.
    pub fn back(&mut self) -> bool {
        while let Some((drive, path)) = self.history.pop() {
            if self.load(&drive, path) {
                return true;
            }
        }
        false
    }

    /// Goes to the parent folder and puts the cursor on the folder it came from.
    ///
    /// @return false at the root.
    pub fn parent(&mut self) -> bool {
        let Some((child, parent)) = self.path.split_last() else {
            return false;
        };
        let child = child.clone();
        let parent = parent.to_vec();
        let drive = self.drive.clone();
        if !self.go_to(&drive, parent) {
            return false;
        }
        if let Some(row) = self.row_of(&child) {
            self.select_only(Some(row));
            self.cursor = Some(row);
            self.anchor = Some(row);
        }
        true
    }

    /// Goes to a part of the path, as clicked in the path box.
    ///
    /// @param index -1 for the root, else the index of the path part.
    /// @return false when the folder does not exist.
    pub fn go_to_part(&mut self, index: i32) -> bool {
        let keep = usize::try_from(index.saturating_add(1))
            .unwrap_or(0)
            .min(self.path.len());
        let path = self.path[..keep].to_vec();
        let drive = self.drive.clone();
        self.go_to(&drive, path)
    }

    /// Goes to a path typed in the path box. Local paths may use `\` or `/`, any letter case,
    /// and a drive or not (then they start from the current folder); remote paths are relative
    /// unless they start with `/`. `..` goes up.
    ///
    /// @param typed the text of the path box.
    /// @return Err with a message for the footer when the folder does not exist.
    pub fn go_to_typed(&mut self, typed: &str) -> Result<(), String> {
        let text = typed.trim().trim_matches('"');
        let resolved = if self.local {
            self.resolve_local(text)
        } else {
            self.resolve_remote(text)
        };
        if let Some((drive, path)) = resolved
            && self.go_to(&drive, path)
        {
            return Ok(());
        }
        Err(format!("Folder not found: {text}"))
    }

    /// Opens a row: a folder (or link to one) is entered, ".." goes up.
    ///
    /// @param row the row index.
    /// @return what happened.
    pub fn open_row(&mut self, row: usize) -> Opened {
        if self.has_parent_row() && row == 0 {
            return if self.parent() {
                Opened::Folder
            } else {
                Opened::Nothing
            };
        }
        let Some(entry) = self.entry_at_row(row) else {
            return Opened::Nothing;
        };
        if entry.kind == EntryKind::File {
            return Opened::File(entry.name.clone());
        }
        let mut path = self.path.clone();
        path.push(entry.name.clone());
        let drive = self.drive.clone();
        if self.go_to(&drive, path) {
            Opened::Folder
        } else {
            Opened::Nothing
        }
    }

    /// Builds the local folder for a typed path.
    ///
    /// @param text the typed path.
    /// @return the drive and the path parts with the real letter case, or None.
    fn resolve_local(&self, text: &str) -> Option<(String, Vec<String>)> {
        let text = text.replace('/', "\\");
        let mut chars = text.chars();
        let (drive, rest, mut parts) = match (chars.next(), chars.next()) {
            (Some(letter), Some(':')) if letter.is_ascii_alphabetic() => (
                format!("{}:", letter.to_ascii_uppercase()),
                text.get(2..).unwrap_or(""),
                Vec::new(),
            ),
            _ => (self.drive.clone(), text.as_str(), self.path.clone()),
        };
        if !fixtures::DRIVES.iter().any(|(letter, _)| *letter == drive) {
            return None;
        }
        apply_parts(&mut parts, rest.split('\\'));
        let mut real = Vec::with_capacity(parts.len());
        for part in parts {
            let parent: Vec<&str> = real.iter().map(String::as_str).collect();
            let listing = fixtures::local_folder(&drive, &parent)?;
            let found = listing.into_iter().find(|entry| {
                entry.kind != EntryKind::File && entry.name.eq_ignore_ascii_case(&part)
            })?;
            real.push(found.name);
        }
        Some((drive, real))
    }

    /// Builds the remote folder for a typed path.
    ///
    /// @param text the typed path.
    /// @return an empty drive and the path parts, or None.
    fn resolve_remote(&self, text: &str) -> Option<(String, Vec<String>)> {
        let mut parts = if text.starts_with('/') {
            Vec::new()
        } else {
            self.path.clone()
        };
        apply_parts(&mut parts, text.split('/'));
        let names: Vec<&str> = parts.iter().map(String::as_str).collect();
        fixtures::remote_folder(&names)?;
        Some((String::new(), parts))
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
    /// @param column 0 name, 1 size, 2 modified.
    pub fn sort_by(&mut self, column: i32) {
        let column = match column {
            1 => SortColumn::Size,
            2 => SortColumn::Modified,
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
        let cursor = self
            .cursor
            .and_then(|row| self.entry_at_row(row))
            .map(|entry| entry.name.clone());
        self.rebuild_keeping(&selected, cursor.as_deref());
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

        let mut rows = Vec::with_capacity(self.shown.len() + 1);
        if self.has_parent_row() {
            rows.push(parent_row());
        }
        for entry in &self.shown {
            let mut row = file_row(entry);
            row.selected = selected.contains(&entry.name);
            rows.push(row);
        }
        self.rows = rows;
        self.cursor = cursor.and_then(|name| self.row_of(name));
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
        if self.has_parent_row() && row == 0 {
            self.select_only(None);
            return false;
        }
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

    /// Selects every row except "..".
    pub fn select_all(&mut self) {
        self.notice = None;
        let first = usize::from(self.has_parent_row());
        for row in 0..self.rows.len() {
            self.set_selected(row, row >= first);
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

    /// Gives the selected entries, without "..".
    ///
    /// @return the entries in list order.
    pub fn selected_entries(&self) -> Vec<&Entry> {
        let offset = usize::from(self.has_parent_row());
        self.rows
            .iter()
            .enumerate()
            .filter(|(row, item)| item.selected && *row >= offset)
            .filter_map(|(row, _)| self.shown.get(row - offset))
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

    // ------------------------------------------------------------------ changes

    /// Removes the selected entries from the listing (the prototype deletes nothing on disk).
    ///
    /// @return how many entries were removed.
    pub fn delete_selected(&mut self) -> usize {
        let names: HashSet<String> = self
            .selected_entries()
            .into_iter()
            .map(|entry| entry.name.clone())
            .collect();
        self.all.retain(|entry| !names.contains(&entry.name));
        self.cursor = None;
        self.rebuild_keeping(&HashSet::new(), None);
        names.len()
    }

    /// Renames an entry in the listing.
    ///
    /// @param old the current name.
    /// @param new the new name.
    /// @return Err with the reason when the name cannot be used.
    pub fn rename(&mut self, old: &str, new: &str) -> Result<(), String> {
        let new = new.trim();
        if new == old {
            return Ok(());
        }
        self.check_name(new, Some(old))?;
        if let Some(entry) = self.all.iter_mut().find(|entry| entry.name == old) {
            new.clone_into(&mut entry.name);
        }
        self.rebuild();
        self.select_name(new);
        Ok(())
    }

    /// Adds a folder to the listing.
    ///
    /// @param name the folder name.
    /// @return Err with the reason when the name cannot be used.
    pub fn create_folder(&mut self, name: &str) -> Result<(), String> {
        let name = name.trim();
        self.check_name(name, None)?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|age| i64::try_from(age.as_secs()).ok());
        self.all.push(Entry {
            name: name.to_owned(),
            kind: EntryKind::Folder,
            size: 0,
            modified: now,
            link_target: None,
        });
        self.rebuild();
        self.select_name(name);
        Ok(())
    }

    /// Checks a new name for a file or folder in this folder.
    ///
    /// @param name the name.
    /// @param except the entry being renamed, which may keep its own name in another case.
    /// @return Err with a message for the dialog.
    fn check_name(&self, name: &str, except: Option<&str>) -> Result<(), String> {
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

    /// Tells whether the first row is "..": remote folders below `/`.
    ///
    /// @return true when the ".." row is shown.
    fn has_parent_row(&self) -> bool {
        !self.local && !self.path.is_empty()
    }

    /// Gives the entry a row shows.
    ///
    /// @param row the row.
    /// @return the entry, or None for ".." and rows past the end.
    pub fn entry_at_row(&self, row: usize) -> Option<&Entry> {
        let offset = usize::from(self.has_parent_row());
        row.checked_sub(offset)
            .and_then(|index| self.shown.get(index))
    }

    /// Finds the row of an entry.
    ///
    /// @param name the entry name.
    /// @return the row, or None when the entry is not shown.
    fn row_of(&self, name: &str) -> Option<usize> {
        let offset = usize::from(self.has_parent_row());
        self.shown
            .iter()
            .position(|entry| entry.name == name)
            .map(|index| index + offset)
    }
}

/// Applies typed path parts to a path: empty parts and "." are skipped, ".." goes up.
///
/// @param path the path to change.
/// @param parts the typed parts.
fn apply_parts<'a>(path: &mut Vec<String>, parts: impl Iterator<Item = &'a str>) {
    for part in parts {
        match part.trim() {
            "" | "." => {}
            ".." => {
                path.pop();
            }
            name => path.push(name.to_owned()),
        }
    }
}

/// The ".." row of remote folders.
///
/// @return the row.
fn parent_row() -> FileRow {
    FileRow {
        name: "..".to_owned(),
        kind: RowKind::Parent,
        size: String::new(),
        modified: String::new(),
        link_target: String::new(),
        hidden: false,
        selected: false,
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
    let size = if entry.kind == EntryKind::File {
        format_size(entry.size)
    } else {
        String::new()
    };
    let modified = entry.modified.map(format_minutes).unwrap_or_default();
    FileRow {
        name: entry.name.clone(),
        kind,
        size,
        modified,
        link_target: entry.link_target.clone().unwrap_or_default(),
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
pub fn group_thousands(value: usize) -> String {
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

#[cfg(test)]
mod tests {
    use super::{KeyOutcome, Pane, format_size, group_thousands};

    fn photos() -> Pane {
        let mut pane = Pane::new(true);
        assert!(pane.load("D:", vec!["Photos".to_owned(), "2026".to_owned()]));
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
    fn typed_paths_ignore_case_and_slashes() {
        let mut pane = photos();
        assert!(pane.go_to_typed("d:/photos").is_ok());
        assert_eq!(pane.path_text(), "D:\\Photos");
        assert!(pane.go_to_typed("2026\\..\\2025").is_ok());
        assert_eq!(pane.path_text(), "D:\\Photos\\2025");
        assert!(pane.go_to_typed("D:\\Nowhere").is_err());
        assert_eq!(pane.path_text(), "D:\\Photos\\2025");
        assert!(pane.back());
        assert_eq!(pane.path_text(), "D:\\Photos");
    }

    #[test]
    fn going_up_selects_the_folder_left() {
        let mut pane = photos();
        assert!(pane.parent());
        let names: Vec<&str> = pane
            .selected_entries()
            .iter()
            .map(|entry| entry.name.as_str())
            .collect();
        assert_eq!(names, ["2026"]);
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
    fn filter_rename_and_new_folder() {
        let mut pane = photos();
        pane.set_filter("holi");
        assert_eq!(pane.footer(), "1 of 10 512 items");
        pane.set_filter("");
        assert!(pane.rename("Holiday", "Screenshots").is_err());
        assert!(pane.rename("Holiday", "Trip").is_ok());
        assert!(pane.create_folder("bad:name").is_err());
        assert!(pane.create_folder("New folder").is_ok());
        assert_eq!(
            pane.selected_entries()
                .first()
                .map(|entry| entry.name.as_str()),
            Some("New folder")
        );
    }
}
