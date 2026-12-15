//! Unit tests of the paste rules: which command a paste becomes, clashes, free names, the "into
//! itself" check and the texts of a paste.

use std::path::PathBuf;

use super::{
    ClashChoice, PasteDone, PasteEntry, PasteItems, clashing_names, comes_from, free_names,
    kept_reason, not_removed_note, paste_command, pasted_into_itself, plan, renamed_note,
    settle_names, what_text,
};
use crate::sftp::{Folder, SftpCommand, Side};

fn owned(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

fn entry(name: &str, folder: bool, here: bool) -> PasteEntry {
    PasteEntry {
        source: format!("D:\\Photos\\{name}"),
        original: name.to_owned(),
        name: name.to_owned(),
        folder,
        here,
    }
}

#[test]
fn a_paste_becomes_a_paste_an_upload_or_a_download() {
    let local_folder = Folder::local("D:", owned(&["Photos"]));
    let remote_folder = Folder::from_remote_path("/var/www");
    let local_items = PasteItems::Local(vec![PathBuf::from(r"D:\Photos\a.jpg")]);
    let remote_items = PasteItems::Remote {
        folder: remote_folder.clone(),
        names: owned(&["index.php"]),
    };
    let upload = paste_command(
        Side::Remote,
        remote_folder.clone(),
        local_items.clone(),
        true,
        ClashChoice::KeepBoth,
    );
    assert!(matches!(
        upload,
        SftpCommand::Upload {
            remove_sources: true,
            ..
        }
    ));
    let download = paste_command(
        Side::Local,
        local_folder.clone(),
        remote_items.clone(),
        false,
        ClashChoice::KeepBoth,
    );
    match download {
        SftpCommand::Download {
            from,
            names,
            remove_sources,
            ..
        } => {
            assert_eq!(from, remote_folder);
            assert_eq!(names, owned(&["index.php"]));
            assert!(!remove_sources);
        }
        other => panic!("expected a download, got {other:?}"),
    }
    for (side, items) in [(Side::Local, local_items), (Side::Remote, remote_items)] {
        let command = paste_command(side, local_folder.clone(), items, true, ClashChoice::Skip);
        assert!(matches!(
            command,
            SftpCommand::Paste {
                cut: true,
                clash: ClashChoice::Skip,
                ..
            }
        ));
    }
}

#[test]
fn clashes_ignore_letter_case_on_this_pc_only() {
    let names = owned(&["Index.PHP", "new.txt"]);
    let existing = owned(&["index.php", "Other"]);
    assert_eq!(
        clashing_names(Side::Local, &names, &existing),
        owned(&["Index.PHP"])
    );
    assert!(clashing_names(Side::Remote, &names, &existing).is_empty());
}

#[test]
fn free_names_skip_names_that_exist_or_another_item_takes() {
    // "a (1).txt" exists and "a (2).txt" is pasted too: "a.txt" becomes "a (3).txt".
    let names = owned(&["a.txt", "a (2).txt", "logs"]);
    let existing = owned(&["A.TXT", "a (1).txt", "logs"]);
    assert_eq!(
        free_names(Side::Local, &names, &existing),
        vec![
            ("a.txt".to_owned(), "a (3).txt".to_owned()),
            ("logs".to_owned(), "logs (1)".to_owned()),
        ]
    );
}

#[test]
fn a_copy_in_its_own_folder_takes_free_names_and_skip_leaves_clashes_out() {
    let existing = owned(&["index.php", "css"]);
    let (planned, skipped) = plan(
        Side::Local,
        vec![entry("index.php", false, true), entry("css", true, true)],
        &existing,
        ClashChoice::Skip,
    );
    assert!(
        skipped.is_empty(),
        "items from the folder are never skipped"
    );
    let names: Vec<&str> = planned.iter().map(|entry| entry.name.as_str()).collect();
    assert_eq!(names, ["index (1).php", "css (1)"]);
    let (planned, skipped) = plan(
        Side::Local,
        vec![
            entry("index.php", false, false),
            entry("new.php", false, false),
        ],
        &existing,
        ClashChoice::Skip,
    );
    assert_eq!(skipped, owned(&["index.php"]));
    assert_eq!(planned.len(), 1);
    assert_eq!(planned[0].name, "new.php");
}

#[test]
fn two_items_of_the_same_name_from_different_folders_get_two_names() {
    let (planned, skipped) = plan(
        Side::Local,
        vec![
            entry("x.txt", false, false),
            entry("X.txt", false, false),
            entry("y.txt", false, false),
        ],
        &owned(&["y.txt"]),
        ClashChoice::Skip,
    );
    assert_eq!(skipped, owned(&["y.txt"]));
    let names: Vec<&str> = planned.iter().map(|entry| entry.name.as_str()).collect();
    assert_eq!(names, ["x.txt", "X (1).txt"]);
}

#[test]
fn a_name_taken_since_the_paste_gets_the_next_free_name() {
    let mut entries = vec![entry("a.txt", false, false), entry("b.txt", false, false)];
    entries[0].name = "a (1).txt".to_owned();
    entries[0].original = "a.txt".to_owned();
    assert!(settle_names(
        Side::Local,
        &mut entries,
        &owned(&["a.txt", "a (1).txt"])
    ));
    assert_eq!(entries[0].name, "a (2).txt");
    assert_eq!(entries[1].name, "b.txt");
    assert!(!settle_names(Side::Local, &mut entries, &owned(&["c.txt"])));
}

#[test]
fn a_folder_cannot_be_pasted_into_itself_or_under_it() {
    let items = PasteItems::Remote {
        folder: Folder::from_remote_path("/srv"),
        names: owned(&["a"]),
    };
    assert!(pasted_into_itself(
        &items,
        &Folder::from_remote_path("/srv/a")
    ));
    assert!(pasted_into_itself(
        &items,
        &Folder::from_remote_path("/srv/a/b")
    ));
    assert!(!pasted_into_itself(
        &items,
        &Folder::from_remote_path("/srv/ab")
    ));
    assert!(!pasted_into_itself(
        &items,
        &Folder::from_remote_path("/srv")
    ));
    let local = PasteItems::Local(vec![PathBuf::from(r"D:\Photos\a")]);
    assert!(pasted_into_itself(
        &local,
        &Folder::local("d:", owned(&["PHOTOS", "A", "b"]))
    ));
    assert!(!pasted_into_itself(
        &local,
        &Folder::local("D:", owned(&["Photos", "ab"]))
    ));
    assert!(!pasted_into_itself(
        &local,
        &Folder::local("E:", owned(&["Photos", "a"]))
    ));
}

#[test]
fn items_come_from_a_folder_when_all_of_them_are_in_it() {
    let photos = Folder::local("D:", owned(&["Photos"]));
    let items = PasteItems::Local(vec![
        PathBuf::from(r"d:\photos\a.jpg"),
        PathBuf::from(r"D:\Photos\b.jpg"),
    ]);
    assert!(comes_from(&items, &photos));
    let mixed = PasteItems::Local(vec![
        PathBuf::from(r"D:\Photos\a.jpg"),
        PathBuf::from(r"D:\Other\b.jpg"),
    ]);
    assert!(!comes_from(&mixed, &photos));
}

#[test]
fn the_texts_of_a_paste() {
    assert_eq!(what_text(&[entry("Holiday", true, false)]), "Holiday/");
    assert_eq!(
        what_text(&[entry("a.jpg", false, false), entry("b.jpg", false, false)]),
        "2 files"
    );
    assert_eq!(
        what_text(&[entry("a.jpg", false, false), entry("c", true, false)]),
        "2 items"
    );
    let mut renamed = entry("index.php", false, true);
    renamed.name = "index (1).php".to_owned();
    assert_eq!(
        renamed_note(std::slice::from_ref(&renamed)).as_deref(),
        Some("pasted as index (1).php")
    );
    assert_eq!(
        renamed_note(&[renamed.clone(), renamed]).as_deref(),
        Some("2 pasted under new names")
    );
    assert_eq!(renamed_note(&[entry("a", false, false)]), None);
    assert_eq!(
        not_removed_note(&owned(&["logs/"])).as_deref(),
        Some("logs/ was not removed")
    );
    assert_eq!(
        not_removed_note(&owned(&["a", "b", "c"])).as_deref(),
        Some("3 items were not removed")
    );
    assert_eq!(
        kept_reason(2, 1, 1, true).as_deref(),
        Some("2 files failed.")
    );
    assert_eq!(
        kept_reason(0, 0, 1, true).as_deref(),
        Some("1 file was skipped.")
    );
    assert_eq!(
        kept_reason(0, 0, 0, true).as_deref(),
        Some("Links inside it were skipped.")
    );
    assert_eq!(kept_reason(0, 0, 0, false), None);
    assert_eq!(
        kept_reason(0, 2, 1, false).as_deref(),
        Some("2 folders could not be made.")
    );
    let done = PasteDone {
        files: 128,
        failures: vec![
            ("D:\\a".to_owned(), "Permission denied.".to_owned()),
            ("D:\\b".to_owned(), "Disk full.".to_owned()),
        ],
        ..PasteDone::default()
    };
    assert_eq!(
        done.failure_note().as_deref(),
        Some("2 of 128 files failed: Permission denied")
    );
    // A job on the server counts items; one item gives the reason alone.
    let items = PasteDone {
        files: 3,
        items: true,
        failures: vec![("/srv/a".to_owned(), "Permission denied.".to_owned())],
        ..PasteDone::default()
    };
    assert_eq!(
        items.failure_note().as_deref(),
        Some("1 of 3 items failed: Permission denied")
    );
    let one = PasteDone { files: 1, ..items };
    assert_eq!(one.failure_note().as_deref(), Some("Permission denied"));
}
