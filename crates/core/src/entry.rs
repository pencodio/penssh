//! One row of a folder listing, local or remote, and the order the panes show rows in.

use std::cmp::Ordering;

/// What a listing entry is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    /// A folder (directory).
    Folder,
    /// A symbolic link; `Entry::link_target` says where it points.
    Symlink,
    /// A regular file.
    File,
}

/// One file, folder or link in a listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The name without its folder.
    pub name: String,
    /// File, folder or link.
    pub kind: EntryKind,
    /// Size in bytes; 0 for folders and links.
    pub size: u64,
    /// Last modification time in seconds since 1970-01-01 UTC, or None when unknown.
    pub modified: Option<i64>,
    /// Where a symlink points, as the server reports it.
    pub link_target: Option<String>,
    /// A symlink whose target is a folder: it opens as a folder.
    pub link_to_folder: bool,
    /// The Windows Hidden attribute is set (local files only).
    pub hidden_attribute: bool,
    /// The permission bits (remote entries only), or None when unknown.
    pub permissions: Option<u32>,
}

impl Entry {
    /// Makes an entry that is not a link and has no Hidden attribute.
    ///
    /// @param name the name.
    /// @param kind file or folder.
    /// @param size the size in bytes; 0 for folders.
    /// @param modified the modification time, or None.
    /// @return the entry.
    pub fn new(name: &str, kind: EntryKind, size: u64, modified: Option<i64>) -> Entry {
        Entry {
            name: name.to_owned(),
            kind,
            size,
            modified,
            link_target: None,
            link_to_folder: false,
            hidden_attribute: false,
            permissions: None,
        }
    }

    /// Tells whether the entry is hidden: its name starts with a dot (the Unix convention) or,
    /// for local files, the Windows Hidden attribute is set.
    ///
    /// @return true for hidden entries.
    pub fn is_hidden(&self) -> bool {
        self.hidden_attribute || self.name.starts_with('.')
    }

    /// Tells whether opening the entry enters it: a folder, or a link to a folder.
    ///
    /// @return true when it opens as a folder.
    pub fn opens_as_folder(&self) -> bool {
        match self.kind {
            EntryKind::Folder => true,
            EntryKind::Symlink => self.link_to_folder,
            EntryKind::File => false,
        }
    }
}

/// The column a pane is sorted by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortColumn {
    /// By name, without regard to case.
    #[default]
    Name,
    /// By size in bytes.
    Size,
    /// By modification time; unknown times come first.
    Modified,
}

/// Sorts a listing the way both panes show it by default: folders first, then links, then
/// files, each group by name without regard to case.
///
/// @param entries the listing to sort in place.
pub fn sort_by_name(entries: &mut [Entry]) {
    sort_entries(entries, SortColumn::Name, false);
}

/// Sorts a listing by a column. Folders stay first, then links, then files, whatever the
/// column and direction (as in Explorer); the column orders entries inside each group, and the
/// name breaks ties.
///
/// @param entries the listing to sort in place.
/// @param column the column to sort by.
/// @param descending true for largest, newest or Z first.
pub fn sort_entries(entries: &mut [Entry], column: SortColumn, descending: bool) {
    entries.sort_by(|left, right| compare(left, right, column, descending));
}

/// Tells whether an entry name matches the filter box: the filter text appears anywhere in the
/// name, without regard to case. An empty filter matches everything.
///
/// @param name the entry name.
/// @param filter the text typed in the filter box.
/// @return true when the entry should be shown.
pub fn matches_filter(name: &str, filter: &str) -> bool {
    let filter = filter.trim();
    filter.is_empty() || name.to_lowercase().contains(&filter.to_lowercase())
}

/// Compares two entries for `sort_entries`.
///
/// @param left the first entry.
/// @param right the second entry.
/// @param column the column to sort by.
/// @param descending true to reverse the order inside each group.
/// @return the order of the two entries.
fn compare(left: &Entry, right: &Entry, column: SortColumn, descending: bool) -> Ordering {
    let left_group = group_rank(left.kind);
    let right_group = group_rank(right.kind);
    if left_group != right_group {
        return left_group.cmp(&right_group);
    }
    let by_name = left.name.to_lowercase().cmp(&right.name.to_lowercase());
    let by_column = match column {
        SortColumn::Name => by_name,
        SortColumn::Size => left.size.cmp(&right.size).then(by_name),
        SortColumn::Modified => left.modified.cmp(&right.modified).then(by_name),
    };
    if descending {
        by_column.reverse()
    } else {
        by_column
    }
}

/// Gives the place of each kind in the sorted list.
///
/// @param kind the entry kind.
/// @return 0 for folders, 1 for links, 2 for files.
fn group_rank(kind: EntryKind) -> u8 {
    match kind {
        EntryKind::Folder => 0,
        EntryKind::Symlink => 1,
        EntryKind::File => 2,
    }
}

#[cfg(test)]
mod tests {
    use super::{Entry, EntryKind, SortColumn, matches_filter, sort_by_name, sort_entries};

    fn entry(name: &str, kind: EntryKind) -> Entry {
        Entry::new(name, kind, 0, None)
    }

    fn sized(name: &str, size: u64) -> Entry {
        Entry::new(name, EntryKind::File, size, None)
    }

    #[test]
    fn size_descending_keeps_folders_first() {
        let mut entries = vec![
            sized("small", 1),
            entry("logs", EntryKind::Folder),
            sized("big", 9),
            sized("mid", 5),
        ];
        sort_entries(&mut entries, SortColumn::Size, true);
        let names: Vec<&str> = entries.iter().map(|item| item.name.as_str()).collect();
        assert_eq!(names, ["logs", "big", "mid", "small"]);
    }

    #[test]
    fn filter_ignores_case_and_blank_text() {
        assert!(matches_filter("IMG_2026.jpg", "img"));
        assert!(matches_filter("anything", "  "));
        assert!(!matches_filter("composer.json", "php"));
    }

    #[test]
    fn folders_then_links_then_files_by_name() {
        let mut entries = vec![
            entry("b.txt", EntryKind::File),
            entry("current", EntryKind::Symlink),
            entry("Logs", EntryKind::Folder),
            entry("A.txt", EntryKind::File),
            entry("html", EntryKind::Folder),
        ];
        sort_by_name(&mut entries);
        let names: Vec<&str> = entries.iter().map(|item| item.name.as_str()).collect();
        assert_eq!(names, ["html", "Logs", "current", "A.txt", "b.txt"]);
    }
}
