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
    /// The permission bits `& 0o7777` (remote entries only), or None when unknown.
    pub permissions: Option<u32>,
    /// The owner's name from the listing's long name (remote entries only), or None.
    pub owner: Option<String>,
    /// The group's name from the listing's long name (remote entries only), or None.
    pub group: Option<String>,
    /// The owner's user ID (remote entries only), or None when the server sent none.
    pub uid: Option<u32>,
    /// The group ID (remote entries only), or None when the server sent none.
    pub gid: Option<u32>,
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
            owner: None,
            group: None,
            uid: None,
            gid: None,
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

    /// The Permissions column's text: nine characters as `ls -l` shows them after the type
    /// letter (`rwxr-xr-x`), or "" when the permissions are unknown.
    ///
    /// @return the text.
    pub fn permissions_text(&self) -> String {
        crate::sftp::permissions::mode_text(self.permissions)
    }

    /// The Owner column's text: the owner's name, else the uid number, else "".
    ///
    /// @return the text.
    pub fn owner_text(&self) -> String {
        match (&self.owner, self.uid) {
            (Some(name), _) => name.clone(),
            (None, Some(uid)) => uid.to_string(),
            (None, None) => String::new(),
        }
    }

    /// The tooltip over the Permissions and Owner cells: "Owner deploy (1000) · group www-data
    /// (33) · 0644", leaving out what is unknown ("Owner 1000 · group 33 · 0644").
    ///
    /// @return the text, or "" when nothing is known.
    pub fn rights_tooltip(&self) -> String {
        crate::sftp::permissions::tooltip_text(self)
    }
}

/// The column a pane is sorted by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortColumn {
    /// By name in natural order: without regard to case, numbers by value.
    #[default]
    Name,
    /// By size in bytes.
    Size,
    /// By modification time; unknown times come first.
    Modified,
    /// By the permission bits as a number; unknown permissions come first (remote pane).
    Permissions,
    /// By the Owner column's text in natural order; empty text comes first (remote pane).
    Owner,
}

/// Sorts a listing the way both panes show it by default: folders first, then links, then
/// files, each group by natural name order (see [`sort_entries`]).
///
/// @param entries the listing to sort in place.
pub fn sort_by_name(entries: &mut [Entry]) {
    sort_entries(entries, SortColumn::Name, false);
}

/// Sorts a listing by a column. Folders stay first, then links, then files, whatever the
/// column and direction (as in Explorer); the column orders entries inside each group, and the
/// name breaks ties. Names are in natural order: case is ignored and runs of digits compare as
/// numbers, so `IMG_2` comes before `IMG_10`. The sort keys are built once per entry.
///
/// @param entries the listing to sort in place.
/// @param column the column to sort by.
/// @param descending true for largest, newest or Z first.
pub fn sort_entries(entries: &mut [Entry], column: SortColumn, descending: bool) {
    entries.sort_by_cached_key(|entry| SortKey::new(entry, column, descending));
}

/// The order [`sort_entries`] would put a listing in, as indices into the listing, without
/// moving or copying the entries. Equal entries keep their listing order, as in
/// [`sort_entries`].
///
/// @param entries the listing.
/// @param column the column to sort by.
/// @param descending true for largest, newest or Z first.
/// @return every index of the listing once, in sorted order.
pub fn sorted_order(entries: &[Entry], column: SortColumn, descending: bool) -> Vec<usize> {
    let mut keyed: Vec<(SortKey, usize)> = entries
        .iter()
        .enumerate()
        .map(|(index, entry)| (SortKey::new(entry, column, descending), index))
        .collect();
    keyed.sort_by(|left, right| left.0.cmp(&right.0));
    keyed.into_iter().map(|(_, index)| index).collect()
}

/// Tells whether an entry name matches the filter box: the filter text appears anywhere in the
/// name, without regard to case. An empty filter matches everything.
///
/// @param name the entry name.
/// @param filter the text typed in the filter box.
/// @return true when the entry should be shown.
pub fn matches_filter(name: &str, filter: &str) -> bool {
    matches_filter_key(&name.to_lowercase(), &filter_key(filter))
}

/// The filter box text as [`matches_filter_key`] compares it: trimmed and lower-cased. Made
/// once per change of the filter, not once per entry.
///
/// @param filter the text typed in the filter box.
/// @return the key; empty when the filter is blank.
pub fn filter_key(filter: &str) -> String {
    filter.trim().to_lowercase()
}

/// [`matches_filter`] for a name and a filter that were already lower-cased: the name
/// lower-cased once per listing, the filter by [`filter_key`].
///
/// @param lowered_name the entry name, lower-cased.
/// @param key the filter key.
/// @return true when the entry should be shown.
pub fn matches_filter_key(lowered_name: &str, key: &str) -> bool {
    key.is_empty() || lowered_name.contains(key)
}

/// A piece of a name in natural order: one character, or a whole run of digits.
#[derive(Debug, Clone, PartialEq, Eq)]
enum NamePart {
    /// A lower-cased character that is not an ASCII digit.
    Char(char),
    /// A number: the length of its digits without leading zeros (shorter is smaller), then
    /// the digits.
    Number(usize, String),
}

impl Ord for NamePart {
    /// Orders characters in plain text order and numbers by value. A number against a
    /// character compares as its first digit would in text order, so punctuation comes before
    /// digits and digits before letters.
    fn cmp(&self, other: &NamePart) -> Ordering {
        match (self, other) {
            (NamePart::Char(left), NamePart::Char(right)) => left.cmp(right),
            (NamePart::Number(left_len, left), NamePart::Number(right_len, right)) => {
                left_len.cmp(right_len).then_with(|| left.cmp(right))
            }
            // Every non-digit character is below '0' or above '9', so '0' stands for any digit.
            (NamePart::Number(..), NamePart::Char(right)) => '0'.cmp(right),
            (NamePart::Char(left), NamePart::Number(..)) => left.cmp(&'0'),
        }
    }
}

impl PartialOrd for NamePart {
    fn partial_cmp(&self, other: &NamePart) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// The natural order key of one name.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct NameKey {
    /// The pieces, compared first.
    parts: Vec<NamePart>,
    /// The leading zeros of each number: fewer first when the numbers are equal.
    zeros: Vec<usize>,
    /// The name as it is: the last tie-break, so the order is total.
    plain: String,
}

impl NameKey {
    /// Builds the key of a name.
    ///
    /// @param name the entry name.
    /// @return the key.
    fn new(name: &str) -> NameKey {
        #[cfg(test)]
        KEYS_BUILT.with(|built| built.set(built.get() + 1));
        let mut parts = Vec::new();
        let mut zeros = Vec::new();
        let mut digits = String::new();
        for character in name.chars() {
            if character.is_ascii_digit() {
                digits.push(character);
            } else {
                if !digits.is_empty() {
                    push_number(&mut parts, &mut zeros, &std::mem::take(&mut digits));
                }
                parts.extend(character.to_lowercase().map(NamePart::Char));
            }
        }
        if !digits.is_empty() {
            push_number(&mut parts, &mut zeros, &digits);
        }
        NameKey {
            parts,
            zeros,
            plain: name.to_owned(),
        }
    }
}

#[cfg(test)]
thread_local! {
    /// How many name keys this thread built (the timing test checks one per entry).
    static KEYS_BUILT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Adds a run of digits to a key.
///
/// @param parts the pieces so far.
/// @param zeros the leading zeros so far.
/// @param digits the run of digits.
fn push_number(parts: &mut Vec<NamePart>, zeros: &mut Vec<usize>, digits: &str) {
    let trimmed = digits.trim_start_matches('0');
    zeros.push(digits.len() - trimmed.len());
    parts.push(NamePart::Number(trimmed.len(), trimmed.to_owned()));
}

/// What `sort_entries` compares: the group, then the column and the name, which a descending
/// sort reverses.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SortKey {
    /// 0 for folders, 1 for links, 2 for files.
    group: u8,
    /// The size, the modified time or the permission bits (None for the text columns and for
    /// unknown values).
    column: Option<i128>,
    /// The owner text in natural order (None for the other columns).
    text: Option<NameKey>,
    name: NameKey,
    descending: bool,
}

impl SortKey {
    /// Builds the key of an entry.
    ///
    /// @param entry the entry.
    /// @param column the column to sort by.
    /// @param descending true to reverse the order inside each group.
    /// @return the key.
    fn new(entry: &Entry, column: SortColumn, descending: bool) -> SortKey {
        let column_value = match column {
            SortColumn::Name => None,
            SortColumn::Size => Some(i128::from(entry.size)),
            SortColumn::Modified => entry.modified.map(i128::from),
            SortColumn::Permissions => entry.permissions.map(i128::from),
            SortColumn::Owner => None,
        };
        let text = match column {
            SortColumn::Owner => Some(NameKey::new(&entry.owner_text())),
            _ => None,
        };
        SortKey {
            group: group_rank(entry.kind),
            column: column_value,
            text,
            name: NameKey::new(&entry.name),
            descending,
        }
    }
}

impl Ord for SortKey {
    fn cmp(&self, other: &SortKey) -> Ordering {
        let inside = self
            .column
            .cmp(&other.column)
            .then_with(|| self.text.cmp(&other.text))
            .then_with(|| self.name.cmp(&other.name));
        let inside = if self.descending {
            inside.reverse()
        } else {
            inside
        };
        self.group.cmp(&other.group).then(inside)
    }
}

impl PartialOrd for SortKey {
    fn partial_cmp(&self, other: &SortKey) -> Option<Ordering> {
        Some(self.cmp(other))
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
    use super::{
        Entry, EntryKind, SortColumn, filter_key, matches_filter, matches_filter_key, sort_by_name,
        sort_entries, sorted_order,
    };

    fn entry(name: &str, kind: EntryKind) -> Entry {
        Entry::new(name, kind, 0, None)
    }

    fn sized(name: &str, size: u64) -> Entry {
        Entry::new(name, EntryKind::File, size, None)
    }

    fn names_of(entries: &[Entry]) -> Vec<&str> {
        entries.iter().map(|item| item.name.as_str()).collect()
    }

    fn sorted_files(names: &[&str]) -> Vec<String> {
        let mut entries: Vec<Entry> = names
            .iter()
            .map(|name| entry(name, EntryKind::File))
            .collect();
        sort_by_name(&mut entries);
        entries.into_iter().map(|item| item.name).collect()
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
        assert_eq!(names_of(&entries), ["logs", "big", "mid", "small"]);
    }

    fn with_rights(name: &str, kind: EntryKind, mode: Option<u32>, owner: Option<&str>) -> Entry {
        let mut made = entry(name, kind);
        made.permissions = mode;
        made.owner = owner.map(str::to_owned);
        made
    }

    #[test]
    fn permissions_sort_by_the_mode_number_with_folders_first() {
        let mut entries = vec![
            with_rights("b.php", EntryKind::File, Some(0o644), None),
            with_rights("html", EntryKind::Folder, Some(0o755), None),
            with_rights(".env", EntryKind::File, Some(0o600), None),
            with_rights("a.sh", EntryKind::File, Some(0o755), None),
            with_rights("unknown", EntryKind::File, None, None),
            with_rights("a.php", EntryKind::File, Some(0o644), None),
        ];
        sort_entries(&mut entries, SortColumn::Permissions, false);
        assert_eq!(
            names_of(&entries),
            ["html", "unknown", ".env", "a.php", "b.php", "a.sh"]
        );
        sort_entries(&mut entries, SortColumn::Permissions, true);
        assert_eq!(
            names_of(&entries),
            ["html", "a.sh", "b.php", "a.php", ".env", "unknown"]
        );
    }

    #[test]
    fn owners_sort_by_the_shown_text_in_natural_order() {
        let mut by_uid = with_rights("by-uid", EntryKind::File, None, None);
        by_uid.uid = Some(1001);
        let mut entries = vec![
            with_rights("x", EntryKind::File, None, Some("www-data")),
            with_rights("y", EntryKind::File, None, Some("user10")),
            with_rights("z", EntryKind::File, None, Some("user9")),
            with_rights("logs", EntryKind::Folder, None, Some("zed")),
            with_rights("nobody-known", EntryKind::File, None, None),
            by_uid,
            with_rights("w", EntryKind::File, None, Some("Deploy")),
        ];
        sort_entries(&mut entries, SortColumn::Owner, false);
        assert_eq!(
            names_of(&entries),
            ["logs", "nobody-known", "by-uid", "w", "z", "y", "x"]
        );
        sort_entries(&mut entries, SortColumn::Owner, true);
        assert_eq!(
            names_of(&entries),
            ["logs", "x", "y", "z", "w", "by-uid", "nobody-known"]
        );
    }

    #[test]
    fn the_owner_text_falls_back_to_the_uid() {
        let mut item = entry("a", EntryKind::File);
        assert_eq!(item.owner_text(), "");
        item.uid = Some(33);
        assert_eq!(item.owner_text(), "33");
        item.owner = Some("www-data".to_owned());
        assert_eq!(item.owner_text(), "www-data");
        item.permissions = Some(0o4755);
        assert_eq!(item.permissions_text(), "rwsr-xr-x");
    }

    #[test]
    fn filter_ignores_case_and_blank_text() {
        assert!(matches_filter("IMG_2026.jpg", "img"));
        assert!(matches_filter("anything", "  "));
        assert!(!matches_filter("composer.json", "php"));
    }

    #[test]
    fn the_filter_key_matches_like_the_filter() {
        let key = filter_key("  ImG ");
        assert_eq!(key, "img");
        assert!(matches_filter_key(&"IMG_2026.jpg".to_lowercase(), &key));
        assert!(!matches_filter_key("composer.json", &key));
        assert!(matches_filter_key("anything", &filter_key("   ")));
    }

    #[test]
    fn the_sorted_order_is_the_order_of_sort_entries() {
        let mut entries = vec![
            sized("b.txt", 5),
            entry("Zeta", EntryKind::Folder),
            sized("a10.txt", 5),
            sized("A2.txt", 9),
            entry("link", EntryKind::Symlink),
            sized("a2.txt", 5),
        ];
        entries[1].modified = Some(4);
        for column in [SortColumn::Name, SortColumn::Size, SortColumn::Modified] {
            for descending in [false, true] {
                let order = sorted_order(&entries, column, descending);
                let by_index: Vec<&str> = order
                    .iter()
                    .map(|index| entries[*index].name.as_str())
                    .collect();
                let mut sorted = entries.clone();
                sort_entries(&mut sorted, column, descending);
                assert_eq!(by_index, names_of(&sorted), "{column:?} {descending}");
            }
        }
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
        assert_eq!(
            names_of(&entries),
            ["html", "Logs", "current", "A.txt", "b.txt"]
        );
    }

    #[test]
    fn digits_compare_as_numbers() {
        assert_eq!(
            sorted_files(&["IMG_10.jpg", "IMG_2.jpg", "IMG_1.jpg", "IMG_100.jpg"]),
            ["IMG_1.jpg", "IMG_2.jpg", "IMG_10.jpg", "IMG_100.jpg"]
        );
    }

    #[test]
    fn leading_zeros_do_not_change_the_number_but_break_ties() {
        assert_eq!(
            sorted_files(&["file010", "file9", "file10", "file09"]),
            ["file9", "file09", "file10", "file010"]
        );
    }

    #[test]
    fn digits_come_before_letters_and_after_punctuation() {
        assert_eq!(
            sorted_files(&["archive", "2024", "-x", "x1", "xa", "file9", "file-1", "_a"]),
            ["-x", "2024", "_a", "archive", "file-1", "file9", "x1", "xa"]
        );
    }

    #[test]
    fn a_number_inside_a_name_beats_a_letter_in_the_same_place() {
        assert_eq!(
            sorted_files(&["xa", "x10", "x2", "x-1"]),
            ["x-1", "x2", "x10", "xa"]
        );
        assert_eq!(sorted_files(&["10 b", "9 z", "a"]), ["9 z", "10 b", "a"]);
    }

    #[test]
    fn case_is_ignored_with_a_stable_tie_break() {
        assert_eq!(sorted_files(&["b", "B", "a", "A"]), ["A", "a", "B", "b"]);
    }

    #[test]
    fn folders_come_first_with_natural_order_inside() {
        let mut entries = vec![
            entry("p10.txt", EntryKind::File),
            entry("dir10", EntryKind::Folder),
            entry("p2.txt", EntryKind::File),
            entry("dir9", EntryKind::Folder),
        ];
        sort_by_name(&mut entries);
        assert_eq!(names_of(&entries), ["dir9", "dir10", "p2.txt", "p10.txt"]);
    }

    #[test]
    fn descending_name_reverses_inside_groups() {
        let mut entries = vec![
            entry("p2", EntryKind::File),
            entry("d1", EntryKind::Folder),
            entry("p10", EntryKind::File),
        ];
        sort_entries(&mut entries, SortColumn::Name, true);
        assert_eq!(names_of(&entries), ["d1", "p10", "p2"]);
    }

    #[test]
    fn ten_thousand_entries_sort_well_within_a_frame() {
        let mut entries: Vec<Entry> = (0..10_000_u32)
            .map(|number| {
                let name = format!("IMG_{:05}_{}.jpg", (number * 7919) % 10_000, number % 13);
                entry(&name, EntryKind::File)
            })
            .collect();
        let started = std::time::Instant::now();
        super::KEYS_BUILT.with(|built| built.set(0));
        sort_by_name(&mut entries);
        // One key per entry, not one per comparison.
        assert_eq!(super::KEYS_BUILT.with(std::cell::Cell::get), 10_000);
        let elapsed = started.elapsed();
        assert!(
            elapsed < std::time::Duration::from_millis(500),
            "sorting took {elapsed:?}"
        );
        assert_eq!(names_of(&entries).first(), Some(&"IMG_00000_0.jpg"));
    }
}
