// Design screens: 2.7, 2.9, 2.17 (the words that name a selection: "3 files", "1 folder").

//! The words the SFTP window uses for a selection in its dialogs and drag chips.

use std::path::PathBuf;

use penssh_core::entry::{Entry, EntryKind};

use crate::sftp::pane::group_thousands;

/// Describes a selection: "3 files", "1 folder", "4 items".
///
/// @param entries the entries.
/// @return the text.
pub(super) fn describe(entries: &[&Entry]) -> String {
    let folders = entries
        .iter()
        .filter(|entry| entry.kind != EntryKind::File)
        .count();
    describe_counts(entries.len(), folders)
}

/// Describes local paths, such as files dragged in from Explorer: "3 files", "1 folder",
/// "4 items". It looks at the disk once (core's `count_folders`).
///
/// @param paths the paths.
/// @return the text.
pub(super) fn describe_paths(paths: &[PathBuf]) -> String {
    describe_counts(paths.len(), penssh_core::local::count_folders(paths))
}

/// Writes "3 files", "1 folder" or "4 items".
///
/// @param count how many entries.
/// @param folders how many of them are folders.
/// @return the text.
fn describe_counts(count: usize, folders: usize) -> String {
    match (folders, count) {
        (0, 1) => "1 file".to_owned(),
        (0, _) => format!("{} files", group_thousands(count)),
        (1, 1) => "1 folder".to_owned(),
        _ if folders == count => format!("{} folders", group_thousands(count)),
        _ => items_word(count),
    }
}

/// Writes "1 item" or "12 items".
///
/// @param count the count.
/// @return the text.
fn items_word(count: usize) -> String {
    if count == 1 {
        "1 item".to_owned()
    } else {
        format!("{} items", group_thousands(count))
    }
}

#[cfg(test)]
mod tests {
    use super::describe_counts;

    #[test]
    fn describes_selections() {
        assert_eq!(describe_counts(1, 0), "1 file");
        assert_eq!(describe_counts(3, 0), "3 files");
        assert_eq!(describe_counts(1, 1), "1 folder");
        assert_eq!(describe_counts(2, 2), "2 folders");
        assert_eq!(describe_counts(4, 1), "4 items");
    }
}
