//! The state behind one file pane of the SFTP window: the open folder and its listing, the
//! filter, the sort order, the selection, the keyboard cursor and the Back history. Drawn by
//! `pane_view.rs`.
//! Design screens: 2.1, 2.1d, 2.6, 2.6b, 2.6c, 2.7, 2.8, 2.9.
//!
//! Listings come from core (`penssh_core::sftp`) in one piece; moving to another folder asks
//! core for it and the pane changes when the listing arrives.

use std::cell::OnceCell;
use std::collections::HashSet;

mod rows;
mod shown;

use penssh_core::entry::{Entry, SortColumn};
use penssh_core::sftp::{Folder, ListKind, Listing, Side, completion};

pub use rows::{FileRow, RowKind, format_size, group_thousands};
use shown::ShownList;

/// A key of the list, as `Pane::key` handles it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListKey {
    /// The cursor goes one row up.
    Up,
    /// The cursor goes one row down.
    Down,
    /// The cursor goes to the first row.
    Home,
    /// The cursor goes to the last row.
    End,
    /// Opens the row under the cursor.
    Open,
    /// Goes to the parent folder.
    Parent,
    /// Renames the selection.
    Rename,
    /// Deletes the selection.
    Delete,
    /// Reloads the listing.
    Refresh,
    /// Selects every row.
    SelectAll,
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
    /// The local pane (left) or the remote pane (right).
    pub side: Side,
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
    /// The keyboard cursor row.
    pub cursor: Option<usize>,
    /// A message for the footer until the next change.
    pub notice: Option<String>,
    /// The names of the rows cut for a paste, drawn faded (screen 2.21).
    cut: HashSet<String>,
    /// The serial of the listing shown.
    serial: u64,
    /// The listing, its row texts, the rows shown and the selection.
    list: ShownList,
    /// The footer text without a notice, made again only after the rows or the selection
    /// changed.
    footer_text: OnceCell<String>,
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
    /// @param side the pane.
    /// @return the pane.
    pub fn new(side: Side) -> Self {
        Self {
            side,
            drive: String::new(),
            path: Vec::new(),
            loaded: false,
            local_times: true,
            show_hidden: true,
            filter: String::new(),
            sort: SortColumn::Name,
            descending: false,
            cursor: None,
            notice: None,
            cut: HashSet::new(),
            serial: 0,
            list: ShownList::empty(),
            footer_text: OnceCell::new(),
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
        if same {
            // A refresh: the selection and the cursor stay on their names.
            let selected = self.list.selected_names();
            let cursor = self.cursor_name();
            self.set_listing(listing);
            self.list.select_names(&selected);
            self.place_cursor(cursor);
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
            self.set_listing(listing);
            self.place_cursor(None);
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
    /// @param index the index of the path part, or None for the root (the drive or `/`).
    /// @return the folder.
    pub fn part_target(&self, index: Option<usize>) -> Folder {
        let shown = self.bar_folder();
        let keep = index
            .map_or(0, |index| index.saturating_add(1))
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
        completion::resolve_typed(typed, self.side, &self.folder(), self.home.as_ref())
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
    /// @param column the column whose head was clicked.
    pub fn sort_by(&mut self, column: SortColumn) {
        if column == self.sort {
            self.descending = !self.descending;
        } else {
            self.sort = column;
            self.descending = false;
        }
        self.list.sort(self.sort, self.descending);
        self.rebuild();
    }

    /// Shows or hides hidden files.
    ///
    /// @param show true to list them.
    pub fn set_show_hidden(&mut self, show: bool) {
        self.show_hidden = show;
        self.rebuild();
    }

    /// Shows the rows again after the filter, the sort or the hidden-file setting changed,
    /// keeping the selection of the rows still shown and the cursor by name.
    pub fn rebuild(&mut self) {
        let cursor = self.cursor_name();
        self.list.filter(self.show_hidden, &self.filter);
        self.place_cursor(cursor);
    }

    /// Gives the list the keyboard cursor: the row it was on, else the first row.
    pub fn cursor_or_first(&mut self) {
        if self.cursor.is_none() && self.list.len() > 0 {
            self.cursor = Some(0);
            self.anchor = Some(0);
        }
    }

    /// Takes a new listing: its rows are made once, sorted and filtered; nothing is selected.
    ///
    /// @param listing the listing; its entries stay shared with core.
    fn set_listing(&mut self, listing: &Listing) {
        self.list = ShownList::new(listing.clone(), self.local_times);
        self.list.sort(self.sort, self.descending);
        self.list.filter(self.show_hidden, &self.filter);
    }

    /// The name the cursor should go back to after the rows change: the row under the cursor
    /// (which becomes the remembered one), else the one remembered.
    ///
    /// @return the name, or None.
    fn cursor_name(&mut self) -> Option<String> {
        let current = self
            .cursor
            .and_then(|row| self.list.entry(row))
            .map(|entry| entry.name.clone());
        if current.is_some() {
            self.remembered.clone_from(&current);
        }
        current.or_else(|| self.remembered.clone())
    }

    /// Puts the cursor on a name after the rows changed, if it is shown.
    ///
    /// @param cursor the name to put the cursor on.
    fn place_cursor(&mut self, cursor: Option<String>) {
        self.cursor = cursor.as_deref().and_then(|name| self.list.row_of(name));
        if self.cursor.is_some() {
            self.remembered = cursor;
        }
        self.anchor = self.cursor;
        self.pending = None;
        self.footer_text.take();
    }

    // ------------------------------------------------------------------ selection

    /// Handles a press on a row, like Explorer: a plain click selects only that row, Ctrl+click
    /// toggles it, Shift+click selects the range from the anchor. A plain press on a selected
    /// row waits for the release, so a drag can carry the whole selection.
    ///
    /// @param row the row index, or None for the free space below the rows.
    /// @param control true when Ctrl was held.
    /// @param shift true when Shift was held.
    pub fn press(&mut self, row: Option<usize>, control: bool, shift: bool) {
        self.notice = None;
        let count = self.list.len();
        let Some(row) = row.filter(|row| *row < count) else {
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
    /// @param row the row the press was on, or None for the free space.
    /// @param dragged true when the press became a drag.
    pub fn release(&mut self, row: Option<usize>, dragged: bool) {
        let Some(pending) = self.pending.take() else {
            return;
        };
        if !dragged && row == Some(pending) {
            self.select_only(Some(pending));
            self.anchor = Some(pending);
        }
    }

    /// Prepares the selection for a right-click, like Explorer: a click on an unselected row
    /// selects only that row, a click on a selected row keeps the selection.
    ///
    /// @param row the row, or None for the free space.
    /// @return true for the menu of the selected files, false for the menu of the folder.
    pub fn select_for_menu(&mut self, row: Option<usize>) -> bool {
        let Some(row) = row.filter(|row| *row < self.list.len()) else {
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
    /// @param key the key.
    /// @param shift true when Shift was held (extends the selection with the cursor keys).
    /// @return what the window still has to do.
    pub fn key(&mut self, key: ListKey, shift: bool) -> KeyOutcome {
        let count = self.list.len();
        let last = count.saturating_sub(1);
        let row = match key {
            ListKey::Up => self.cursor.map_or(0, |row| row.saturating_sub(1)),
            ListKey::Down => self.cursor.map_or(0, |row| (row + 1).min(last)),
            ListKey::Home => 0,
            ListKey::End => last,
            ListKey::Open => return self.cursor.map_or(KeyOutcome::Done, KeyOutcome::Open),
            ListKey::Parent => return KeyOutcome::Parent,
            ListKey::Rename => return KeyOutcome::Rename,
            ListKey::Delete => return KeyOutcome::Delete,
            ListKey::Refresh => return KeyOutcome::Refresh,
            ListKey::SelectAll => {
                self.select_all();
                return KeyOutcome::Done;
            }
        };
        if count == 0 {
            return KeyOutcome::Done;
        }
        self.cursor = Some(row);
        if shift {
            let anchor = self.anchor.unwrap_or(row);
            self.select_range(anchor, row);
        } else {
            self.select_only(Some(row));
            self.anchor = Some(row);
        }
        KeyOutcome::Done
    }

    /// Selects every row.
    pub fn select_all(&mut self) {
        self.notice = None;
        for row in 0..self.list.len() {
            self.set_selected(row, true);
        }
    }

    /// Selects only one row, or nothing.
    ///
    /// @param row the row to select, or None.
    pub fn select_only(&mut self, row: Option<usize>) {
        for index in 0..self.list.len() {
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
        self.list.selected_entries()
    }

    /// Selects the rows between two rows, both included, and nothing else.
    ///
    /// @param from one end.
    /// @param to the other end.
    fn select_range(&mut self, from: usize, to: usize) {
        let (first, last) = if from <= to { (from, to) } else { (to, from) };
        for row in 0..self.list.len() {
            self.set_selected(row, row >= first && row <= last);
        }
    }

    /// Tells whether a row is selected.
    ///
    /// @param row the row.
    /// @return true when selected.
    pub fn is_selected(&self, row: usize) -> bool {
        self.list.is_selected(row)
    }

    /// Selects or unselects one row; the footer is made again when the value changed.
    ///
    /// @param row the row.
    /// @param selected the new value.
    fn set_selected(&mut self, row: usize, selected: bool) {
        if self.list.set_selected(row, selected) {
            self.footer_text.take();
        }
    }

    // ------------------------------------------------------------------ names

    /// The checks of 2.8 that do not look at the listing: empty, reserved and forbidden
    /// characters.
    ///
    /// @param name the name, trimmed.
    /// @return the message for the dialog, or None when the name is fine so far.
    pub fn name_problem(&self, name: &str) -> Option<String> {
        if name.is_empty() {
            return Some("Type a name.".to_owned());
        }
        if name == "." || name == ".." {
            return Some("This name is reserved.".to_owned());
        }
        let forbidden: &[char] = if self.side.is_local() {
            &['\\', '/', ':', '*', '?', '"', '<', '>', '|']
        } else {
            &['/']
        };
        if name.contains(forbidden) {
            let list: Vec<String> = forbidden.iter().map(char::to_string).collect();
            return Some(format!("A name cannot contain {}", list.join(" ")));
        }
        None
    }

    /// Tells whether the listing has an entry with a name, in any letter case (the Compress
    /// dialog's "already exists" check).
    ///
    /// @param name the name.
    /// @return true when an entry has it.
    pub fn has_name_ignoring_case(&self, name: &str) -> bool {
        self.list
            .entries()
            .iter()
            .any(|entry| entry.name.eq_ignore_ascii_case(name))
    }

    /// Finds an entry of the listing by name: in any letter case in the local pane, exactly in
    /// the remote one.
    ///
    /// @param name the name.
    /// @return the entry, or None.
    pub fn entry_named(&self, name: &str) -> Option<&Entry> {
        self.list.entries().iter().find(|entry| {
            if self.side.is_local() {
                entry.name.eq_ignore_ascii_case(name)
            } else {
                entry.name == name
            }
        })
    }

    /// Checks a new name for a file or folder in this folder (screen 2.8).
    ///
    /// @param name the name, trimmed.
    /// @param except the entry being renamed, which may keep its own name in another case.
    /// @return Err with a message for the dialog.
    pub fn check_name(&self, name: &str, except: Option<&str>) -> Result<(), String> {
        if let Some(problem) = self.name_problem(name) {
            return Err(problem);
        }
        let taken = self.list.entries().iter().any(|entry| {
            Some(entry.name.as_str()) != except
                && if self.side.is_local() {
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
        if self.side.is_local() {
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
        let separator = if self.side.is_local() { '\\' } else { '/' };
        if folder.ends_with(separator) {
            format!("{folder}{name}")
        } else {
            format!("{folder}{separator}{name}")
        }
    }

    /// The pane footer: "10 512 items · 3 selected (15.3 MB)", or the notice. The text is made
    /// once after the rows or the selection changed, not every frame.
    ///
    /// @return the footer text.
    pub fn footer(&self) -> &str {
        if let Some(notice) = &self.notice {
            return notice;
        }
        self.footer_text.get_or_init(|| self.footer_now())
    }

    /// Makes the footer text without a notice.
    ///
    /// @return the text.
    fn footer_now(&self) -> String {
        let shown = self.list.len();
        let total = self.list.entries().len();
        let items = if self.filter.trim().is_empty() || shown == total {
            format!("{} items", group_thousands(shown))
        } else {
            format!(
                "{} of {} items",
                group_thousands(shown),
                group_thousands(total)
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
        if self.list.entries().is_empty() {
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
        self.list.entry(row)
    }

    /// Gives the texts of a row.
    ///
    /// @param row the row.
    /// @return the row, or None for rows past the end.
    pub fn row(&self, row: usize) -> Option<&FileRow> {
        self.list.row(row)
    }

    /// How many rows the list shows.
    ///
    /// @return the count.
    pub fn row_count(&self) -> usize {
        self.list.len()
    }

    /// The texts of the rows shown, in list order (tests).
    ///
    /// @return the rows.
    #[cfg(test)]
    pub fn rows(&self) -> impl Iterator<Item = &FileRow> {
        (0..self.list.len()).filter_map(|row| self.list.row(row))
    }

    /// The names of every entry of the listing, shown or hidden by the filter (what a paste
    /// checks its names against).
    ///
    /// @return the names.
    pub fn entry_names(&self) -> Vec<String> {
        self.list
            .entries()
            .iter()
            .map(|entry| entry.name.clone())
            .collect()
    }

    /// Sets which rows are drawn faded because they were cut.
    ///
    /// @param names the names of the cut rows in this folder; empty for none.
    pub fn set_cut(&mut self, names: &[String]) {
        if self.cut.len() != names.len() || !names.iter().all(|name| self.cut.contains(name)) {
            self.cut = names.iter().cloned().collect();
        }
    }

    /// Tells whether a row was cut.
    ///
    /// @param name the row's name.
    /// @return true when it waits for a paste as cut.
    pub fn is_cut(&self, name: &str) -> bool {
        !self.cut.is_empty() && self.cut.contains(name)
    }

    /// Finds the row of an entry.
    ///
    /// @param name the entry name.
    /// @return the row, or None when the entry is not shown.
    fn row_of(&self, name: &str) -> Option<usize> {
        self.list.row_of(name)
    }
}

#[cfg(test)]
mod tests;
