//! Unit tests of this module.

use std::collections::HashMap;

use super::{
    ClashAnswer, ClashKind, DestEntry, FILE_EXISTS, FOLDER_EXISTS, FileExistsQuestion, Resolution,
    clash_kind, free_name, is_newer, plan, resolve, same_size_and_time, windows_name_problem,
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
