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
}

impl Entry {
    /// Tells whether the entry is hidden: its name starts with a dot (the Unix convention, also
    /// used for local files until the Windows hidden attribute is read).
    ///
    /// @return true for hidden entries.
    pub fn is_hidden(&self) -> bool {
        self.name.starts_with('.')
    }
}

/// Sorts a listing the way both panes show it: folders first, then links, then files, each group
/// by name without regard to case.
///
/// @param entries the listing to sort in place.
pub fn sort_by_name(entries: &mut [Entry]) {
    entries.sort_by(compare_by_name);
}

/// Compares two entries for `sort_by_name`.
///
/// @param left the first entry.
/// @param right the second entry.
/// @return the order of the two entries.
fn compare_by_name(left: &Entry, right: &Entry) -> Ordering {
    let left_group = group_rank(left.kind);
    let right_group = group_rank(right.kind);
    if left_group != right_group {
        return left_group.cmp(&right_group);
    }
    let left_name = left.name.to_lowercase();
    let right_name = right.name.to_lowercase();
    left_name.cmp(&right_name)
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
    use super::{Entry, EntryKind, sort_by_name};

    fn entry(name: &str, kind: EntryKind) -> Entry {
        Entry { name: name.to_owned(), kind, size: 0, modified: None, link_target: None }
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
