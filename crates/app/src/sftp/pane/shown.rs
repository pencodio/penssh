//! The listing a pane shows, kept by index: the entries stay in core's shared list; each
//! entry's row texts and lower-cased name are made once per listing, the sorted order once per
//! sort change, and a filter change only walks the sorted order again. The selection is kept
//! per entry.

use std::collections::HashSet;

use penssh_core::entry::{Entry, SortColumn, filter_key, matches_filter_key, sorted_order};
use penssh_core::sftp::{Folder, ListKind, Listing};

use super::rows::{FileRow, file_row};

/// One listing, its sorted order and the rows the filter lets through.
pub(super) struct ShownList {
    /// The listing as core handed it over; its entries are shared with core's snapshot, not
    /// copied.
    listing: Listing,
    /// The row texts of each entry, by entry index.
    rows: Vec<FileRow>,
    /// The lower-cased name of each entry, by entry index, for the filter.
    lowered: Vec<String>,
    /// Every entry index in sorted order.
    order: Vec<usize>,
    /// The entry indices the list shows, in list order: the sorted order after the hidden-file
    /// and name filters.
    shown: Vec<usize>,
    /// Whether each entry is selected, by entry index. Only shown entries are selected.
    selected: Vec<bool>,
}

impl ShownList {
    /// A list of no listing.
    ///
    /// @return the empty list.
    pub(super) fn empty() -> ShownList {
        let listing = Listing {
            serial: 0,
            folder: Folder::default(),
            entries: std::sync::Arc::default(),
            kind: ListKind::Open,
            select: None,
        };
        ShownList::new(listing, true)
    }

    /// Makes the row texts and lower-cased names of a listing. Nothing shows until it is
    /// sorted and filtered.
    ///
    /// @param listing the listing.
    /// @param local_times true for times in the local time zone, false for UTC.
    /// @return the list.
    pub(super) fn new(listing: Listing, local_times: bool) -> ShownList {
        let entries = &listing.entries;
        let rows = entries
            .iter()
            .map(|entry| file_row(entry, local_times))
            .collect();
        let lowered = entries
            .iter()
            .map(|entry| entry.name.to_lowercase())
            .collect();
        let selected = vec![false; entries.len()];
        ShownList {
            listing,
            rows,
            lowered,
            order: Vec::new(),
            shown: Vec::new(),
            selected,
        }
    }

    /// Sorts the listing by a column. Call [`Self::filter`] after it to show the new order.
    ///
    /// @param column the column.
    /// @param descending true for largest, newest or Z first.
    pub(super) fn sort(&mut self, column: SortColumn, descending: bool) {
        self.order = sorted_order(&self.listing.entries, column, descending);
    }

    /// Picks the rows to show from the sorted order. Entries that no longer show lose their
    /// selection.
    ///
    /// @param show_hidden true to list hidden files.
    /// @param filter the text of the filter box.
    pub(super) fn filter(&mut self, show_hidden: bool, filter: &str) {
        let key = filter_key(filter);
        let mut shown = Vec::with_capacity(self.order.len());
        for index in &self.order {
            let Some(entry) = self.listing.entries.get(*index) else {
                continue;
            };
            let name = self.lowered.get(*index).map_or("", String::as_str);
            if (show_hidden || !entry.is_hidden()) && matches_filter_key(name, &key) {
                shown.push(*index);
            }
        }
        let mut selected = vec![false; self.listing.entries.len()];
        for index in &shown {
            if self.selected.get(*index).copied().unwrap_or(false)
                && let Some(flag) = selected.get_mut(*index)
            {
                *flag = true;
            }
        }
        self.shown = shown;
        self.selected = selected;
    }

    /// The whole listing.
    ///
    /// @return the entries in listing order.
    pub(super) fn entries(&self) -> &[Entry] {
        &self.listing.entries
    }

    /// How many rows the list shows.
    ///
    /// @return the count.
    pub(super) fn len(&self) -> usize {
        self.shown.len()
    }

    /// Gives the entry a row shows.
    ///
    /// @param row the row.
    /// @return the entry, or None for rows past the end.
    pub(super) fn entry(&self, row: usize) -> Option<&Entry> {
        self.listing.entries.get(*self.shown.get(row)?)
    }

    /// Gives the texts of a row.
    ///
    /// @param row the row.
    /// @return the row, or None for rows past the end.
    pub(super) fn row(&self, row: usize) -> Option<&FileRow> {
        self.rows.get(*self.shown.get(row)?)
    }

    /// Tells whether a row is selected.
    ///
    /// @param row the row.
    /// @return true when selected.
    pub(super) fn is_selected(&self, row: usize) -> bool {
        self.shown
            .get(row)
            .and_then(|index| self.selected.get(*index))
            .copied()
            .unwrap_or(false)
    }

    /// Selects or unselects a row.
    ///
    /// @param row the row.
    /// @param selected the new value.
    /// @return true when the value changed.
    pub(super) fn set_selected(&mut self, row: usize, selected: bool) -> bool {
        let Some(index) = self.shown.get(row) else {
            return false;
        };
        let Some(flag) = self.selected.get_mut(*index) else {
            return false;
        };
        let changed = *flag != selected;
        *flag = selected;
        changed
    }

    /// Finds the row of an entry.
    ///
    /// @param name the entry name.
    /// @return the row, or None when the entry is not shown.
    pub(super) fn row_of(&self, name: &str) -> Option<usize> {
        self.shown.iter().position(|index| {
            self.listing
                .entries
                .get(*index)
                .is_some_and(|entry| entry.name == name)
        })
    }

    /// Gives the selected entries.
    ///
    /// @return the entries in list order.
    pub(super) fn selected_entries(&self) -> Vec<&Entry> {
        self.shown
            .iter()
            .filter(|index| self.selected.get(**index).copied().unwrap_or(false))
            .filter_map(|index| self.listing.entries.get(*index))
            .collect()
    }

    /// The names of the selected entries, to select them again in a new listing.
    ///
    /// @return the names.
    pub(super) fn selected_names(&self) -> HashSet<String> {
        self.selected_entries()
            .into_iter()
            .map(|entry| entry.name.clone())
            .collect()
    }

    /// Selects the shown entries with the given names, and nothing else.
    ///
    /// @param names the names to select.
    pub(super) fn select_names(&mut self, names: &HashSet<String>) {
        for row in 0..self.shown.len() {
            let wanted = self
                .entry(row)
                .is_some_and(|entry| names.contains(&entry.name));
            self.set_selected(row, wanted);
        }
    }
}
