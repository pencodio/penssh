//! Cut, copy and paste (docs/spec.md, Milestone 13): what was cut or copied, which command a
//! paste becomes, and the plan of a paste in one pane: the names the items get (Keep both
//! takes free names, as `index (1).php`), the names that clash, and the checks the window
//! makes before it offers Paste.
//!
//! These are pure rules without I/O, shared by the window (the Paste menu line and the
//! "items already exist" dialog, screen 2.20) and the window's task. `local.rs` runs a paste on
//! this PC: moves by rename and the copy job; `remote.rs` a paste on the server: moves by SFTP
//! rename, and the server's `cp` and `mv` in a script.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::sftp::{Folder, SftpCommand, Side};
use crate::transfer::conflict::free_name;

pub mod local;
pub mod remote;

/// Why Paste is off for a folder pasted into itself, and why core refuses it.
pub const INTO_ITSELF: &str = "A folder cannot be pasted into itself.";
/// Why a moved item's source stayed when links inside it were not copied.
pub const LINKS_SKIPPED: &str = "Links inside it were skipped.";

/// What was cut or copied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PasteItems {
    /// Files and folders on this PC (the local pane, or Explorer): their full paths.
    Local(Vec<PathBuf>),
    /// Server items: the folder they were cut or copied in, and their names.
    Remote { folder: Folder, names: Vec<String> },
}

impl PasteItems {
    /// The pane the items belong to.
    ///
    /// @return Local for paths on this PC, Remote for server items.
    pub fn side(&self) -> Side {
        match self {
            PasteItems::Local(_) => Side::Local,
            PasteItems::Remote { .. } => Side::Remote,
        }
    }

    /// The items' names (the last part of each path).
    ///
    /// @return the names in order.
    pub fn names(&self) -> Vec<String> {
        match self {
            PasteItems::Local(paths) => paths.iter().map(|path| local_name(path)).collect(),
            PasteItems::Remote { names, .. } => names.clone(),
        }
    }

    /// Tells whether there is nothing to paste.
    ///
    /// @return true without items.
    pub fn is_empty(&self) -> bool {
        match self {
            PasteItems::Local(paths) => paths.is_empty(),
            PasteItems::Remote { names, .. } => names.is_empty(),
        }
    }

    /// Each item as a folder of its pane (the item itself, folder or not), for the "into
    /// itself" check.
    ///
    /// @return the folders; a local path without a drive letter is left out.
    fn as_folders(&self) -> Vec<Folder> {
        match self {
            PasteItems::Local(paths) => paths
                .iter()
                .filter_map(|path| Folder::from_local_path(path))
                .collect(),
            PasteItems::Remote { folder, names } => names
                .iter()
                .map(|name| {
                    let mut item = folder.clone();
                    item.parts.push(name.clone());
                    item
                })
                .collect(),
        }
    }

    /// The folders the items are in.
    ///
    /// @return one folder per item; a local path without a drive letter gives None.
    fn parents(&self) -> Vec<Option<Folder>> {
        match self {
            PasteItems::Local(paths) => paths
                .iter()
                .map(|path| path.parent().and_then(Folder::from_local_path))
                .collect(),
            PasteItems::Remote { folder, names } => {
                names.iter().map(|_| Some(folder.clone())).collect()
            }
        }
    }
}

/// What a paste does with the names that exist in the destination folder (screen 2.20).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ClashChoice {
    /// Paste them under free names (`index (1).php`).
    #[default]
    KeepBoth,
    /// Leave them out.
    Skip,
}

/// Whether a paste copies or moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasteKind {
    /// Copy: the sources stay.
    Copy,
    /// Cut: the sources are removed once they arrived.
    Move,
}

impl PasteKind {
    /// The kind of a paste.
    ///
    /// @param cut the items were cut.
    /// @return Move for a cut, Copy otherwise.
    pub fn of(cut: bool) -> PasteKind {
        if cut {
            PasteKind::Move
        } else {
            PasteKind::Copy
        }
    }

    /// The verb that starts the row's name and the Log line: "Copy" or "Move".
    ///
    /// @return the verb.
    pub fn verb(self) -> &'static str {
        match self {
            PasteKind::Copy => "Copy",
            PasteKind::Move => "Move",
        }
    }
}

/// One item of a paste in one pane: where it is and the name it gets in the destination.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PasteEntry {
    /// The item's full path (on this PC, or on the server).
    pub source: String,
    /// The item's own name.
    pub original: String,
    /// The name it gets in the destination folder (a free name after Keep both).
    pub name: String,
    /// The item is a folder (or a link to one).
    pub folder: bool,
    /// The item is in the destination folder already (a copy there takes a free name).
    pub here: bool,
}

impl PasteEntry {
    /// The item's name as the Log and the row notes show it: "Holiday/" for a folder.
    ///
    /// @return the text.
    pub fn shown_name(&self) -> String {
        if self.folder {
            format!("{}/", self.original)
        } else {
            self.original.clone()
        }
    }
}

/// What a paste in one pane does at once, before any job.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Prepared {
    /// Items moved with one rename each.
    pub moved: Vec<PasteEntry>,
    /// Items that could not be moved or copied: (name, reason), for the banner "Could not move
    /// <name>." (or "Could not copy <name>.").
    pub failed: Vec<(String, String)>,
    /// Items for the job: copies, or moves to another drive (on the server: moves whose rename
    /// failed).
    pub job: Vec<PasteEntry>,
    /// Names left out: they existed and the user chose Skip.
    pub skipped: Vec<String>,
}

/// A finished paste job.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PasteDone {
    /// The files of the job (copied, found whole from an earlier try, or failed); a job on the
    /// server counts its top-level items instead.
    pub files: u64,
    /// The job counts top-level items, not files (a job on the server).
    pub items: bool,
    /// Their bytes.
    pub bytes: u64,
    /// The files and folders that failed: (full path, reason), in order.
    pub failures: Vec<(String, String)>,
    /// Moved items whose source stayed: (shown name, why), in order.
    pub not_removed: Vec<(String, String)>,
    /// Moved items whose source went to the Recycle Bin: their source paths.
    pub removed: Vec<String>,
}

impl PasteDone {
    /// The red note of a job whose files failed: "2 of 128 files failed: <first reason>". A job
    /// on the server counts items ("1 of 3 items failed: <first reason>"), and a job of one item
    /// gives the reason alone.
    ///
    /// @return the note, or None when nothing failed.
    pub fn failure_note(&self) -> Option<String> {
        let (_, first) = self.failures.first()?;
        let reason = first.strip_suffix('.').unwrap_or(first);
        let total = usize::try_from(self.files)
            .unwrap_or(usize::MAX)
            .max(self.failures.len());
        if self.items && total == 1 {
            return Some(reason.to_owned());
        }
        Some(format!(
            "{} of {} failed: {reason}",
            crate::transfer::queue::group_thousands(self.failures.len()),
            self.count_text(total)
        ))
    }

    /// The count of the job as its texts say it: "3 files", or "3 items" on the server.
    ///
    /// @param count the count.
    /// @return the text.
    pub fn count_text(&self, count: usize) -> String {
        if self.items {
            items_text(count)
        } else {
            crate::transfer::queue::files_text(count)
        }
    }
}

/// "1 item", "3 items", "1,204 items".
///
/// @param count the count.
/// @return the text.
pub fn items_text(count: usize) -> String {
    if count == 1 {
        "1 item".to_owned()
    } else {
        format!("{} items", crate::transfer::queue::group_thousands(count))
    }
}

/// Why a moved item's source stays (docs/spec.md, "A cut source is removed only after it
/// arrived"), or None when it can go.
///
/// @param failed the item's files that failed.
/// @param folders_failed its folders that could not be made.
/// @param skipped its files skipped (they existed and the user chose Skip).
/// @param links_skipped links inside it were skipped.
/// @return the sentence ("2 files failed.", "1 folder could not be made.", "1 file was
///   skipped.", [`LINKS_SKIPPED`]), or None.
pub fn kept_reason(
    failed: usize,
    folders_failed: usize,
    skipped: usize,
    links_skipped: bool,
) -> Option<String> {
    if failed > 0 {
        Some(format!(
            "{} failed.",
            crate::transfer::queue::files_text(failed)
        ))
    } else if folders_failed == 1 {
        Some("1 folder could not be made.".to_owned())
    } else if folders_failed > 1 {
        Some(format!(
            "{} folders could not be made.",
            crate::transfer::queue::group_thousands(folders_failed)
        ))
    } else if skipped == 1 {
        Some("1 file was skipped.".to_owned())
    } else if skipped > 1 {
        Some(format!(
            "{} were skipped.",
            crate::transfer::queue::files_text(skipped)
        ))
    } else if links_skipped {
        Some(LINKS_SKIPPED.to_owned())
    } else {
        None
    }
}

/// The Log line of a moved item whose source stayed: "<name> was not removed: <why>".
///
/// @param name the item's shown name ("logs/").
/// @param why the sentence.
/// @return the line.
pub fn not_removed_line(name: &str, why: &str) -> String {
    format!("{name} was not removed: {why}")
}

/// The row note of moved items whose sources stayed: "logs/ was not removed", or "3 items were
/// not removed".
///
/// @param names the items' shown names.
/// @return the note, or None without any.
pub fn not_removed_note(names: &[String]) -> Option<String> {
    match names {
        [] => None,
        [one] => Some(format!("{one} was not removed")),
        many => Some(format!("{} were not removed", items_text(many.len()))),
    }
}

/// Which command a paste becomes (docs/spec.md, "What a paste does"): a paste in the pane the
/// items came from is [`SftpCommand::Paste`]; local items pasted into the remote pane are an
/// Upload, server items pasted into the local pane a Download, both with `remove_sources` for
/// a cut.
///
/// @param into the pane pasted into.
/// @param to the folder that pane shows.
/// @param items what was cut or copied.
/// @param cut the items were cut.
/// @param clash what to do with names that exist (a same-pane paste).
/// @return the command to send.
pub fn paste_command(
    into: Side,
    to: Folder,
    items: PasteItems,
    cut: bool,
    clash: ClashChoice,
) -> SftpCommand {
    match (into, items) {
        (Side::Remote, PasteItems::Local(paths)) => SftpCommand::Upload {
            paths,
            to,
            remove_sources: cut,
        },
        (Side::Local, PasteItems::Remote { folder, names }) => SftpCommand::Download {
            from: folder,
            names,
            to,
            remove_sources: cut,
        },
        (side, items) => SftpCommand::Paste {
            side,
            to,
            items,
            cut,
            clash,
        },
    }
}

/// The form a name is compared in: any letter case on this PC, exact on the server.
///
/// @param side the pane.
/// @param name the name.
/// @return the compared form.
fn name_key(side: Side, name: &str) -> String {
    match side {
        Side::Local => name.to_lowercase(),
        Side::Remote => name.to_owned(),
    }
}

/// The pasted names that exist in the destination folder (the names 2.20 lists).
///
/// @param side the pane pasted into.
/// @param names the items' names.
/// @param existing the names in the destination folder (its listing).
/// @return the clashing names, in the items' order.
pub fn clashing_names(side: Side, names: &[String], existing: &[String]) -> Vec<String> {
    let taken: HashSet<String> = existing.iter().map(|name| name_key(side, name)).collect();
    names
        .iter()
        .filter(|name| taken.contains(&name_key(side, name)))
        .cloned()
        .collect()
}

/// The free names Keep both gives the clashing items (2.20's "paste them as …").
///
/// @param side the pane pasted into.
/// @param names the items' names.
/// @param existing the names in the destination folder.
/// @return (name, pasted as) for each clashing item, in the items' order.
pub fn free_names(side: Side, names: &[String], existing: &[String]) -> Vec<(String, String)> {
    let entries: Vec<PasteEntry> = names
        .iter()
        .map(|name| PasteEntry {
            source: name.clone(),
            original: name.clone(),
            name: name.clone(),
            folder: false,
            here: false,
        })
        .collect();
    let (planned, _) = plan(side, entries, existing, ClashChoice::KeepBoth);
    planned
        .into_iter()
        .filter(|entry| entry.name != entry.original)
        .map(|entry| (entry.original, entry.name))
        .collect()
}

/// Tells whether a folder would be pasted into itself or into a folder under it.
///
/// @param items what was cut or copied.
/// @param to the destination folder (of the items' own pane).
/// @return true when the destination is one of the items or lies inside one ("a/b" is inside
///   "a"; "ab" is not).
pub fn pasted_into_itself(items: &PasteItems, to: &Folder) -> bool {
    let side = items.side();
    let destination: Vec<String> = to.parts.iter().map(|part| name_key(side, part)).collect();
    items.as_folders().iter().any(|item| {
        let item_parts: Vec<String> = item.parts.iter().map(|part| name_key(side, part)).collect();
        name_key(side, &item.drive) == name_key(side, &to.drive)
            && destination.starts_with(&item_parts)
    })
}

/// Tells whether two folders of a pane are the same (any letter case on this PC).
///
/// @param side the pane.
/// @param first a folder.
/// @param second another folder.
/// @return true when they are the same.
pub fn same_folder(side: Side, first: &Folder, second: &Folder) -> bool {
    name_key(side, &first.text()) == name_key(side, &second.text())
}

/// Tells whether every item is in the destination folder already: a copy there takes free
/// names without a question, and a cut there does nothing.
///
/// @param items what was cut or copied.
/// @param to the destination folder.
/// @return true when all items are in it.
pub fn comes_from(items: &PasteItems, to: &Folder) -> bool {
    let side = items.side();
    let parents = items.parents();
    !parents.is_empty()
        && parents.iter().all(|parent| {
            parent
                .as_ref()
                .is_some_and(|parent| same_folder(side, parent, to))
        })
}

/// The plan of a paste in one pane: the name each item gets. An item in the destination
/// folder already always takes a free name; another item whose name exists takes a free name
/// (Keep both) or is left out (Skip). Of two items with the same name (from different folders),
/// the later one takes a free name. Free names never take a name that exists or that another
/// pasted item has.
///
/// @param side the pane.
/// @param entries the items, each named as its source.
/// @param existing the names in the destination folder.
/// @param clash Keep both or Skip.
/// @return the items to paste with their names, and the names left out.
pub fn plan(
    side: Side,
    entries: Vec<PasteEntry>,
    existing: &[String],
    clash: ClashChoice,
) -> (Vec<PasteEntry>, Vec<String>) {
    let existing_keys: HashSet<String> = existing.iter().map(|name| name_key(side, name)).collect();
    let mut taken = existing_keys.clone();
    taken.extend(entries.iter().map(|entry| name_key(side, &entry.original)));
    let mut planned: Vec<PasteEntry> = Vec::new();
    let mut skipped = Vec::new();
    for mut entry in entries {
        let key = name_key(side, &entry.original);
        let clashes = entry.here || existing_keys.contains(&key);
        // Two items of the same name from different folders: the later one takes a free name.
        let twin = planned
            .iter()
            .any(|earlier| name_key(side, &earlier.name) == key);
        if !clashes && !twin {
            planned.push(entry);
            continue;
        }
        if clashes && !entry.here && clash == ClashChoice::Skip {
            skipped.push(entry.original);
            continue;
        }
        entry.name = free_name(&entry.original, &|candidate| {
            taken.contains(&name_key(side, candidate))
        });
        taken.insert(name_key(side, &entry.name));
        planned.push(entry);
    }
    (planned, skipped)
}

/// The check when a job starts: an item whose name was taken since the paste gets the next free
/// name.
///
/// @param side the pane.
/// @param entries the items with their planned names.
/// @param existing the names in the destination folder now.
/// @return true when a name changed.
pub fn settle_names(side: Side, entries: &mut [PasteEntry], existing: &[String]) -> bool {
    let existing_keys: HashSet<String> = existing.iter().map(|name| name_key(side, name)).collect();
    let mut taken = existing_keys.clone();
    taken.extend(entries.iter().map(|entry| name_key(side, &entry.name)));
    let mut changed = false;
    for entry in entries.iter_mut() {
        if !existing_keys.contains(&name_key(side, &entry.name)) {
            continue;
        }
        entry.name = free_name(&entry.original, &|candidate| {
            taken.contains(&name_key(side, candidate))
        });
        taken.insert(name_key(side, &entry.name));
        changed = true;
    }
    changed
}

/// The text of the pasted items for the row and the Log: "index.php", "Holiday/", "3 files",
/// "4 items".
///
/// @param entries the items.
/// @return the text.
pub fn what_text(entries: &[PasteEntry]) -> String {
    match entries {
        [one] => one.shown_name(),
        many if many.iter().all(|entry| !entry.folder) => {
            crate::transfer::queue::files_text(many.len())
        }
        many => items_text(many.len()),
    }
}

/// The note of a paste whose items took other names: "pasted as index (1).php", or "3 pasted
/// under new names".
///
/// @param entries the items.
/// @return the note, or None when every item kept its name.
pub fn renamed_note(entries: &[PasteEntry]) -> Option<String> {
    let renamed: Vec<&PasteEntry> = entries
        .iter()
        .filter(|entry| entry.name != entry.original)
        .collect();
    match renamed.as_slice() {
        [] => None,
        [one] => Some(format!("pasted as {}", one.name)),
        many => Some(format!("{} pasted under new names", many.len())),
    }
}

/// The name of the last part of a local path ("D:\" gives "D").
///
/// @param path the path.
/// @return the name.
fn local_name(path: &Path) -> String {
    match path.file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        None => path
            .to_string_lossy()
            .trim_end_matches(['\\', '/', ':'])
            .to_owned(),
    }
}

#[cfg(test)]
mod tests;
