//! Clashes between what is sent and what the destination already has (docs/spec.md, Milestone
//! 7, "Checking, clashes and the file-exists dialog"): the clash kinds, the file-exists question
//! and its answers, free names for Keep both, the same-size-and-time rule and the names Windows
//! does not allow.

use std::collections::{HashMap, HashSet};

use super::Direction;
use super::walk::{WalkEntry, WalkKind};

/// The sentence for a file sent onto a folder of the same name.
pub const FOLDER_EXISTS: &str = "A folder with this name exists.";
/// The sentence for a folder sent onto a file of the same name.
pub const FILE_EXISTS: &str = "A file with this name exists.";

/// One entry of a destination folder, from one `read_dir`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DestEntry {
    pub name: String,
    /// A folder (or a link to one on the local disk).
    pub folder: bool,
    pub size: u64,
    /// Seconds since 1970, or None when unknown.
    pub modified: Option<i64>,
    /// The permission bits on the server (an upload's destination), or None when unknown.
    pub permissions: Option<u32>,
}

/// What happens to a file or folder whose name the destination already has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClashKind {
    /// Nothing of that name: sent as it is.
    None,
    /// A file onto a file: the file-exists dialog asks.
    Ask,
    /// A file onto a folder: the file fails with [`FOLDER_EXISTS`].
    FileOntoFolder,
    /// A folder onto a file: the whole subtree fails with [`FILE_EXISTS`].
    FolderOntoFile,
    /// A folder onto a folder: merged, its files clash one by one.
    Merge,
}

/// Tells what a source entry meets in the destination.
///
/// @param source_is_folder true when a folder is sent.
/// @param existing the destination entry of the same name, if any.
/// @return the clash kind.
pub fn clash_kind(source_is_folder: bool, existing: Option<&DestEntry>) -> ClashKind {
    match (source_is_folder, existing) {
        (_, None) => ClashKind::None,
        (false, Some(entry)) if entry.folder => ClashKind::FileOntoFolder,
        (false, Some(_)) => ClashKind::Ask,
        (true, Some(entry)) if entry.folder => ClashKind::Merge,
        (true, Some(_)) => ClashKind::FolderOntoFile,
    }
}

/// An answer of the file-exists dialog (screen 2.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClashAnswer {
    Overwrite,
    OverwriteIfNewer,
    Skip,
    KeepBoth,
}

/// What an answer does to one file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resolution {
    /// Send it and replace the destination file.
    Overwrite,
    /// Leave it; it counts as done.
    Skip,
    /// Overwrite if newer, and it was not newer: skipped with a Log line.
    SkipNotNewer,
    /// Send it under the first free name.
    KeepBoth,
}

/// Applies an answer to one file.
///
/// @param answer the answer.
/// @param source_modified the modified time of the file that is sent.
/// @param existing_modified the modified time of the file already there.
/// @return what to do.
pub fn resolve(
    answer: ClashAnswer,
    source_modified: Option<i64>,
    existing_modified: Option<i64>,
) -> Resolution {
    match answer {
        ClashAnswer::Overwrite => Resolution::Overwrite,
        ClashAnswer::Skip => Resolution::Skip,
        ClashAnswer::KeepBoth => Resolution::KeepBoth,
        ClashAnswer::OverwriteIfNewer => {
            if is_newer(source_modified, existing_modified) {
                Resolution::Overwrite
            } else {
                Resolution::SkipNotNewer
            }
        }
    }
}

/// Tells whether the source is newer than the file already there, in whole seconds. A source
/// without a time is never newer; a source with a time is newer than a file without one.
///
/// @param source the source's modified time.
/// @param existing the existing file's modified time.
/// @return true when the source is later.
pub fn is_newer(source: Option<i64>, existing: Option<i64>) -> bool {
    match (source, existing) {
        (Some(source), Some(existing)) => source > existing,
        (Some(_), None) => true,
        (None, _) => false,
    }
}

/// The rule for retries and restarts: a destination file with the same size and modified time
/// (whole seconds) as its source counts as done without asking.
///
/// @param source_size the source's size.
/// @param source_modified the source's modified time.
/// @param existing the destination file.
/// @return true when the file counts as done.
pub fn same_size_and_time(
    source_size: u64,
    source_modified: Option<i64>,
    existing: &DestEntry,
) -> bool {
    !existing.folder
        && existing.size == source_size
        && source_modified.is_some()
        && existing.modified == source_modified
}

/// The first free name for Keep both: "IMG_1 (1).jpg", "(2)"…, before the last extension;
/// ".env (1)" for a name that starts with a dot; "logs (1)" without an extension.
///
/// @param name the name that is taken.
/// @param taken tells whether a name is taken in the destination.
/// @return the free name.
pub fn free_name(name: &str, taken: &dyn Fn(&str) -> bool) -> String {
    let (stem, extension) = match name.rfind('.') {
        Some(dot) if dot > 0 => (
            name.get(..dot).unwrap_or(name),
            name.get(dot..).unwrap_or(""),
        ),
        _ => (name, ""),
    };
    let mut number: u64 = 1;
    loop {
        let candidate = format!("{stem} ({number}){extension}");
        if !taken(&candidate) {
            return candidate;
        }
        number += 1;
    }
}

/// Tells why Windows does not allow a name: `\ / : * ? " < > |`, a control character, a
/// trailing dot or space, or a reserved device name (`CON`, `NUL`, `COM1`…, also with an
/// extension).
///
/// @param name a remote name.
/// @return the sentence, or None when Windows allows the name.
pub fn windows_name_problem(name: &str) -> Option<String> {
    let bad_character = name
        .chars()
        .any(|character| "\\/:*?\"<>|".contains(character) || u32::from(character) < 32);
    let reserved = {
        let stem = name.split('.').next().unwrap_or(name).trim_end();
        let upper = stem.to_ascii_uppercase();
        matches!(
            upper.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        ) || ((upper.starts_with("COM") || upper.starts_with("LPT"))
            && upper.len() == 4
            && upper
                .chars()
                .nth(3)
                .is_some_and(|digit| matches!(digit, '1'..='9' | '¹' | '²' | '³')))
    };
    if name.is_empty() || bad_character || reserved || name.ends_with(['.', ' ']) {
        Some(format!("The name {name} is not allowed on Windows."))
    } else {
        None
    }
}

/// A file of a row after Checking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedFile {
    /// The path parts below the row's destination folder; the last one is the name.
    pub relative: Vec<String>,
    /// The full source path (local or remote).
    pub source: String,
    pub size: u64,
    pub modified: Option<i64>,
    /// The file of the same name in the destination: the dialog asks.
    pub existing: Option<DestEntry>,
    /// Why this file fails before it is sent.
    pub failed: Option<String>,
}

/// A folder of a row after Checking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedFolder {
    /// The path parts below the row's destination folder.
    pub relative: Vec<String>,
    pub modified: Option<i64>,
    /// True when the folder does not exist yet and is created.
    pub create: bool,
}

/// A row's files and folders after Checking.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Planned {
    pub files: Vec<PlannedFile>,
    pub folders: Vec<PlannedFolder>,
    /// The names in each listed destination folder (by relative path), for Keep both.
    pub taken: HashMap<Vec<String>, HashSet<String>>,
}

/// Compares a walked source tree with the destination listings.
///
/// @param entries the source tree, folders before their content.
/// @param listings each destination folder that exists, by its path below the row's
///   destination (the destination itself is the empty path).
/// @param direction an upload compares names exactly; a download compares them in any case
///   (Windows) and checks that Windows allows them.
/// @return the files and folders to send.
pub fn plan(
    entries: &[WalkEntry],
    listings: &HashMap<Vec<String>, Vec<DestEntry>>,
    direction: Direction,
) -> Planned {
    let any_case = direction == Direction::Download;
    let key = |name: &str| {
        if any_case {
            name.to_lowercase()
        } else {
            name.to_owned()
        }
    };
    // The entries of each destination folder by compared name, plus the names this row claims.
    let mut folders_seen: HashMap<Vec<String>, HashMap<String, DestEntry>> = HashMap::new();
    for (folder, list) in listings {
        let map = list
            .iter()
            .map(|entry| (key(&entry.name), entry.clone()))
            .collect();
        folders_seen.insert(folder.clone(), map);
    }
    let mut failed_folders: Vec<(Vec<String>, String)> = Vec::new();
    let mut planned = Planned::default();
    let mut folders_with_files: HashSet<Vec<String>> = HashSet::new();
    for entry in entries {
        let Some((name, parent)) = entry.relative.split_last() else {
            continue;
        };
        let inherited = failed_folders
            .iter()
            .find(|(folder, _)| entry.relative.starts_with(folder))
            .map(|(_, reason)| reason.clone());
        let windows = if any_case {
            windows_name_problem(name)
        } else {
            None
        };
        let existing = folders_seen
            .get(parent)
            .and_then(|map| map.get(&key(name)))
            .cloned();
        match &entry.kind {
            WalkKind::Folder { modified } => {
                if let Some(reason) = inherited.or(windows) {
                    failed_folders.push((entry.relative.clone(), reason));
                    continue;
                }
                match clash_kind(true, existing.as_ref()) {
                    ClashKind::FolderOntoFile => {
                        failed_folders.push((entry.relative.clone(), FILE_EXISTS.to_owned()));
                    }
                    kind => {
                        planned.folders.push(PlannedFolder {
                            relative: entry.relative.clone(),
                            modified: *modified,
                            create: kind != ClashKind::Merge,
                        });
                        if let Some(map) = folders_seen.get_mut(parent) {
                            map.entry(key(name)).or_insert(DestEntry {
                                name: name.clone(),
                                folder: true,
                                size: 0,
                                modified: None,
                                permissions: None,
                            });
                        }
                    }
                }
            }
            WalkKind::File {
                source,
                size,
                modified,
            } => {
                mark_parents(&mut folders_with_files, parent);
                let mut file = PlannedFile {
                    relative: entry.relative.clone(),
                    source: source.clone(),
                    size: *size,
                    modified: *modified,
                    existing: None,
                    failed: inherited.or(windows),
                };
                if file.failed.is_none() {
                    match clash_kind(false, existing.as_ref()) {
                        ClashKind::FileOntoFolder => file.failed = Some(FOLDER_EXISTS.to_owned()),
                        ClashKind::Ask => file.existing = existing,
                        _ => {}
                    }
                }
                if file.failed.is_none()
                    && file.existing.is_none()
                    && let Some(map) = folders_seen.get_mut(parent)
                {
                    // A second source of the same name (letter case on Windows) meets the
                    // first one like a file that is already there.
                    map.insert(
                        key(name),
                        DestEntry {
                            name: name.clone(),
                            folder: false,
                            size: *size,
                            modified: *modified,
                            permissions: None,
                        },
                    );
                }
                planned.files.push(file);
            }
            WalkKind::Failed { source, reason } => {
                mark_parents(&mut folders_with_files, parent);
                planned.files.push(PlannedFile {
                    relative: entry.relative.clone(),
                    source: source.clone(),
                    size: 0,
                    modified: None,
                    existing: None,
                    failed: Some(inherited.unwrap_or_else(|| reason.clone())),
                });
            }
        }
    }
    // A failed folder with no file under it still counts as one failed file.
    for (folder, reason) in &failed_folders {
        let has_files = planned
            .files
            .iter()
            .any(|file| file.relative.starts_with(folder));
        if !has_files && !folders_with_files.contains(folder) {
            planned.files.push(PlannedFile {
                relative: folder.clone(),
                source: String::new(),
                size: 0,
                modified: None,
                existing: None,
                failed: Some(reason.clone()),
            });
        }
    }
    for (folder, list) in listings {
        planned.taken.insert(
            folder.clone(),
            list.iter().map(|entry| entry.name.clone()).collect(),
        );
    }
    // The names the row itself will create are taken too, so Keep both never picks one.
    let created = planned
        .files
        .iter()
        .map(|file| &file.relative)
        .chain(planned.folders.iter().map(|folder| &folder.relative));
    for relative in created {
        if let Some((name, parent)) = relative.split_last() {
            match planned.taken.get_mut(parent) {
                Some(names) => {
                    if !names.contains(name) {
                        names.insert(name.clone());
                    }
                }
                None => {
                    planned
                        .taken
                        .insert(parent.to_vec(), HashSet::from([name.clone()]));
                }
            }
        }
    }
    planned
}

/// Remembers that a folder and its parents hold a file.
///
/// @param set the folders with files.
/// @param parent the file's folder.
fn mark_parents(set: &mut HashSet<Vec<String>>, parent: &[String]) {
    for length in 0..=parent.len() {
        if let Some(part) = parent.get(..length)
            && !set.contains(part)
        {
            set.insert(part.to_vec());
        }
    }
}

/// The open file-exists question of a window (screen 2.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileExistsQuestion {
    /// Sent back with the answer, so a late answer to an older question is ignored.
    pub serial: u64,
    /// The queue row the file belongs to (Cancel upload cancels it).
    pub row: u64,
    pub direction: Direction,
    /// The file name.
    pub name: String,
    /// The destination folder as the path box shows it.
    pub folder: String,
    pub existing_size: u64,
    pub existing_modified: Option<i64>,
    pub incoming_size: u64,
    pub incoming_modified: Option<i64>,
    /// The file that is sent is newer: its card says "(newer)".
    pub incoming_newer: bool,
    /// The name Keep both sends the file as.
    pub free_name: String,
    /// The other files of the row that already exist and have no answer yet.
    pub others: usize,
    /// The option to show selected: the last answer in this window, or Overwrite if newer.
    pub suggested: ClashAnswer,
}

impl FileExistsQuestion {
    /// The dialog's title: "IMG_1.jpg already exists".
    ///
    /// @return the title.
    pub fn title(&self) -> String {
        format!("{} already exists", self.name)
    }

    /// The label of the card of the file already there.
    ///
    /// @return "On the server" or "On this PC".
    pub fn existing_label(&self) -> &'static str {
        match self.direction {
            Direction::Upload => "On the server",
            Direction::Download => "On this PC",
        }
    }

    /// The label of the card of the file that is sent.
    ///
    /// @return "Uploading", "Uploading (newer)", "Downloading" or "Downloading (newer)".
    pub fn incoming_label(&self) -> &'static str {
        match (self.direction, self.incoming_newer) {
            (Direction::Upload, false) => "Uploading",
            (Direction::Upload, true) => "Uploading (newer)",
            (Direction::Download, false) => "Downloading",
            (Direction::Download, true) => "Downloading (newer)",
        }
    }

    /// The grey part of the Keep both option.
    ///
    /// @return "(upload as IMG_1 (1).jpg)" or "(download as …)".
    pub fn keep_both_note(&self) -> String {
        match self.direction {
            Direction::Upload => format!("(upload as {})", self.free_name),
            Direction::Download => format!("(download as {})", self.free_name),
        }
    }

    /// The text of the "do the same" checkbox.
    ///
    /// @return the text, or None when the row has no other clash left (the box is hidden).
    pub fn others_text(&self) -> Option<String> {
        match self.others {
            0 => None,
            1 => Some("Do the same for the other file that already exists".to_owned()),
            many => Some(format!(
                "Do the same for the other {many} files that already exist"
            )),
        }
    }

    /// The label of the button that cancels the whole row.
    ///
    /// @return "Cancel upload" or "Cancel download".
    pub fn cancel_label(&self) -> &'static str {
        match self.direction {
            Direction::Upload => "Cancel upload",
            Direction::Download => "Cancel download",
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::{
        ClashAnswer, ClashKind, DestEntry, FILE_EXISTS, FOLDER_EXISTS, FileExistsQuestion,
        Resolution, clash_kind, free_name, is_newer, plan, resolve, same_size_and_time,
        windows_name_problem,
    };
    use crate::transfer::Direction;
    use crate::transfer::walk::{WalkEntry, WalkKind};

    fn dest(name: &str, folder: bool, size: u64, modified: Option<i64>) -> DestEntry {
        DestEntry {
            name: name.to_owned(),
            folder,
            size,
            modified,
            permissions: None,
        }
    }

    fn file(relative: &[&str], size: u64, modified: i64) -> WalkEntry {
        WalkEntry {
            relative: relative.iter().map(|part| (*part).to_owned()).collect(),
            kind: WalkKind::File {
                source: relative.join("/"),
                size,
                modified: Some(modified),
            },
        }
    }

    fn folder(relative: &[&str]) -> WalkEntry {
        WalkEntry {
            relative: relative.iter().map(|part| (*part).to_owned()).collect(),
            kind: WalkKind::Folder { modified: Some(1) },
        }
    }

    fn path(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|part| (*part).to_owned()).collect()
    }

    #[test]
    fn keep_both_takes_the_first_free_name() {
        let taken = |names: &'static [&'static str]| move |name: &str| names.contains(&name);
        assert_eq!(
            free_name("IMG_1.jpg", &taken(&["IMG_1.jpg"])),
            "IMG_1 (1).jpg"
        );
        assert_eq!(
            free_name("IMG_1.jpg", &taken(&["IMG_1.jpg", "IMG_1 (1).jpg"])),
            "IMG_1 (2).jpg"
        );
        assert_eq!(
            free_name("backup.tar.gz", &taken(&["backup.tar.gz"])),
            "backup.tar (1).gz"
        );
        assert_eq!(free_name(".env", &taken(&[".env"])), ".env (1)");
        assert_eq!(free_name("logs", &taken(&["logs"])), "logs (1)");
    }

    #[test]
    fn clash_kinds_follow_what_meets_what() {
        let a_file = dest("a", false, 1, None);
        let a_folder = dest("a", true, 0, None);
        assert_eq!(clash_kind(false, None), ClashKind::None);
        assert_eq!(clash_kind(true, None), ClashKind::None);
        assert_eq!(clash_kind(false, Some(&a_file)), ClashKind::Ask);
        assert_eq!(
            clash_kind(false, Some(&a_folder)),
            ClashKind::FileOntoFolder
        );
        assert_eq!(clash_kind(true, Some(&a_file)), ClashKind::FolderOntoFile);
        assert_eq!(clash_kind(true, Some(&a_folder)), ClashKind::Merge);
    }

    #[test]
    fn the_plan_merges_folders_and_fails_the_clashes_that_cannot_ask() {
        let entries = vec![
            folder(&["site"]),
            file(&["site", "index.php"], 10, 100),
            file(&["site", "new.php"], 20, 100),
            file(&["site", "logs"], 5, 100),
            folder(&["site", "cache"]),
            file(&["site", "cache", "a.bin"], 1, 100),
            file(&["site", "cache", "b.bin"], 1, 100),
            folder(&["site", "empty"]),
            folder(&["site", "fresh"]),
            file(&["site", "fresh", "c.txt"], 3, 100),
        ];
        let mut listings = HashMap::new();
        listings.insert(Vec::new(), vec![dest("site", true, 0, None)]);
        listings.insert(
            path(&["site"]),
            vec![
                dest("index.php", false, 9, Some(50)),
                dest("logs", true, 0, None),
                dest("cache", false, 4, None),
                dest("empty", true, 0, None),
            ],
        );
        let planned = plan(&entries, &listings, Direction::Upload);
        let find = |name: &[&str]| {
            planned
                .files
                .iter()
                .find(|file| file.relative == path(name))
                .cloned()
                .unwrap()
        };
        // A file onto a file asks.
        assert_eq!(
            find(&["site", "index.php"]).existing,
            Some(dest("index.php", false, 9, Some(50)))
        );
        // A new file just goes.
        let new = find(&["site", "new.php"]);
        assert_eq!((new.existing, new.failed), (None, None));
        // A file onto a folder fails.
        assert_eq!(
            find(&["site", "logs"]).failed.as_deref(),
            Some(FOLDER_EXISTS)
        );
        // A folder onto a file fails its whole subtree.
        assert_eq!(
            find(&["site", "cache", "a.bin"]).failed.as_deref(),
            Some(FILE_EXISTS)
        );
        assert_eq!(
            find(&["site", "cache", "b.bin"]).failed.as_deref(),
            Some(FILE_EXISTS)
        );
        // Merged folders are not created again; new ones are.
        let creates: Vec<(Vec<String>, bool)> = planned
            .folders
            .iter()
            .map(|folder| (folder.relative.clone(), folder.create))
            .collect();
        assert_eq!(
            creates,
            vec![
                (path(&["site"]), false),
                (path(&["site", "empty"]), false),
                (path(&["site", "fresh"]), true),
            ]
        );
        assert_eq!(planned.files.len(), 6);
    }

    #[test]
    fn the_other_clashes_are_counted_for_the_checkbox() {
        let entries = vec![
            file(&["a.jpg"], 1, 1),
            file(&["b.jpg"], 1, 1),
            file(&["c.jpg"], 1, 1),
        ];
        let mut listings = HashMap::new();
        listings.insert(
            Vec::new(),
            vec![dest("a.jpg", false, 2, None), dest("c.jpg", false, 2, None)],
        );
        let planned = plan(&entries, &listings, Direction::Upload);
        let clashes = planned
            .files
            .iter()
            .filter(|file| file.existing.is_some())
            .count();
        assert_eq!(clashes, 2);
        let mut question = FileExistsQuestion {
            serial: 1,
            row: 1,
            direction: Direction::Upload,
            name: "a.jpg".to_owned(),
            folder: "/srv".to_owned(),
            existing_size: 2,
            existing_modified: None,
            incoming_size: 1,
            incoming_modified: Some(1),
            incoming_newer: true,
            free_name: "a (1).jpg".to_owned(),
            others: clashes - 1,
            suggested: ClashAnswer::OverwriteIfNewer,
        };
        assert_eq!(
            question.others_text().as_deref(),
            Some("Do the same for the other file that already exists")
        );
        question.others = 6;
        assert_eq!(
            question.others_text().as_deref(),
            Some("Do the same for the other 6 files that already exist")
        );
        question.others = 0;
        assert_eq!(question.others_text(), None);
        assert_eq!(question.title(), "a.jpg already exists");
        assert_eq!(question.incoming_label(), "Uploading (newer)");
        assert_eq!(question.keep_both_note(), "(upload as a (1).jpg)");
        question.direction = Direction::Download;
        question.incoming_newer = false;
        assert_eq!(question.existing_label(), "On this PC");
        assert_eq!(question.incoming_label(), "Downloading");
        assert_eq!(question.cancel_label(), "Cancel download");
    }

    #[test]
    fn downloads_compare_names_in_any_case_and_check_windows_names() {
        let entries = vec![
            file(&["Photo.JPG"], 1, 1),
            file(&["photo.jpg"], 1, 1),
            file(&["con.txt"], 1, 1),
            folder(&["bad."]),
            file(&["bad.", "inside"], 1, 1),
        ];
        let mut listings = HashMap::new();
        listings.insert(Vec::new(), vec![]);
        let planned = plan(&entries, &listings, Direction::Download);
        let first = &planned.files[0];
        assert_eq!(
            (first.existing.is_some(), first.failed.is_some()),
            (false, false)
        );
        // The second name differs only in case: it meets the first like an existing file.
        assert!(planned.files[1].existing.is_some());
        assert_eq!(
            planned.files[2].failed.as_deref(),
            Some("The name con.txt is not allowed on Windows.")
        );
        assert_eq!(
            planned.files[3].failed.as_deref(),
            Some("The name bad. is not allowed on Windows.")
        );
        // An upload keeps both names apart.
        let upload = plan(&entries[..2], &listings, Direction::Upload);
        assert!(upload.files.iter().all(|file| file.existing.is_none()));
    }

    #[test]
    fn overwrite_if_newer_compares_whole_seconds() {
        assert_eq!(
            resolve(ClashAnswer::OverwriteIfNewer, Some(100), Some(100)),
            Resolution::SkipNotNewer
        );
        assert_eq!(
            resolve(ClashAnswer::OverwriteIfNewer, Some(99), Some(100)),
            Resolution::SkipNotNewer
        );
        assert_eq!(
            resolve(ClashAnswer::OverwriteIfNewer, Some(101), Some(100)),
            Resolution::Overwrite
        );
        assert_eq!(
            resolve(ClashAnswer::Overwrite, Some(1), Some(100)),
            Resolution::Overwrite
        );
        assert_eq!(resolve(ClashAnswer::Skip, Some(1), None), Resolution::Skip);
        assert_eq!(
            resolve(ClashAnswer::KeepBoth, Some(1), None),
            Resolution::KeepBoth
        );
        assert!(is_newer(Some(1), None));
        assert!(!is_newer(None, Some(1)));
    }

    #[test]
    fn same_size_and_time_counts_as_done() {
        let there = dest("a", false, 10, Some(100));
        assert!(same_size_and_time(10, Some(100), &there));
        assert!(!same_size_and_time(11, Some(100), &there));
        assert!(!same_size_and_time(10, Some(101), &there));
        assert!(!same_size_and_time(10, None, &dest("a", false, 10, None)));
        assert!(!same_size_and_time(
            0,
            Some(100),
            &dest("a", true, 0, Some(100))
        ));
    }

    #[test]
    fn windows_names_are_checked() {
        for bad in [
            "a:b",
            "a*b",
            "a?b",
            "a\"b",
            "a<b",
            "a>b",
            "a|b",
            "a\\b",
            "end.",
            "end ",
            "CON",
            "nul",
            "Com1",
            "LPT9.txt",
            "aux.tar.gz",
            "",
        ] {
            assert_eq!(
                windows_name_problem(bad),
                Some(format!("The name {bad} is not allowed on Windows.")),
                "{bad}"
            );
        }
        for good in [
            "config.php",
            ".env",
            "COM10",
            "console",
            "CONFIG",
            "Ảnh.jpg",
        ] {
            assert_eq!(windows_name_problem(good), None, "{good}");
        }
    }
}
