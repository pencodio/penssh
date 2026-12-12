//! Unit tests of the pane state.

use super::{KeyOutcome, Opened, Pane, format_size, group_thousands};
use penssh_core::fixtures;
use penssh_core::sftp::{Folder, ListKind, Listing};
use std::sync::Arc;

#[test]
fn format_size_does_not_overflow_for_huge_sizes() {
    assert_eq!(format_size(u64::MAX), "16777216.0 TB");
    assert_eq!(format_size(5_242_880), "5.0 MB");
}

/// A listing of a local fixture folder.
fn listing(serial: u64, parts: &[&str], kind: ListKind, select: Option<&str>) -> Listing {
    Listing {
        serial,
        folder: Folder::local("D:", parts.iter().map(|part| (*part).to_owned()).collect()),
        entries: Arc::new(fixtures::local_folder("D:", parts).unwrap()),
        kind,
        select: select.map(str::to_owned),
    }
}

#[test]
fn the_bar_shows_the_folder_asked_for_until_it_lists_or_fails() {
    let mut pane = photos();
    let wanted = Folder::local("D:", vec!["Backups".to_owned()]);
    pane.request(wanted.clone());
    assert_eq!(pane.bar_folder(), wanted);
    // Core loads it, then the listing arrives.
    pane.follow_request(true, 0);
    assert_eq!(pane.bar_folder(), wanted);
    pane.apply(&Listing {
        serial: 100,
        folder: wanted.clone(),
        entries: Arc::new(Vec::new()),
        kind: ListKind::Open,
        select: None,
    });
    pane.follow_request(false, 0);
    assert_eq!(pane.bar_folder().text(), r"D:\Backups");

    // A refresh of the old folder does not hide the folder asked for.
    let other = Folder::local("D:", vec!["Projects".to_owned()]);
    pane.request(other.clone());
    pane.apply(&Listing {
        serial: 101,
        folder: wanted,
        entries: Arc::new(Vec::new()),
        kind: ListKind::Refresh,
        select: None,
    });
    assert_eq!(pane.bar_folder(), other);
    // It failed: the pane's own folder is back.
    pane.follow_request(false, 1);
    assert_eq!(pane.bar_folder().text(), r"D:\Backups");

    // Loading ended without a listing (the connection dropped): the same.
    pane.request(other);
    pane.follow_request(true, 1);
    pane.follow_request(false, 1);
    assert_eq!(pane.bar_folder().text(), r"D:\Backups");
    // A part clicked while a folder loads is a part of that folder.
    pane.request(Folder::local(
        "D:",
        vec!["Photos".to_owned(), "2025".to_owned()],
    ));
    assert_eq!(pane.part_target(0).text(), r"D:\Photos");
}

#[test]
fn a_filter_that_hid_the_cursor_row_gives_it_back_when_cleared() {
    let mut pane = photos();
    let other = pane.rows[2].name.clone();
    pane.press(1, false, false);
    pane.release(1, false);
    assert_eq!(pane.cursor, Some(1));
    pane.set_filter(&other);
    assert_eq!(pane.cursor, None);
    pane.set_filter("");
    assert_eq!(pane.cursor, Some(1));
    // Without a cursor, the list gets one on its first row.
    pane.set_filter(&other);
    pane.cursor_or_first();
    assert_eq!(pane.cursor, Some(0));
}

#[test]
fn the_remote_list_has_no_parent_row() {
    let mut remote = Pane::new(false);
    remote.apply(&Listing {
        serial: 1,
        folder: Folder::from_remote_path("/var/www/shop"),
        entries: Arc::new(fixtures::remote_listing()),
        kind: ListKind::Open,
        select: None,
    });
    assert_eq!(remote.rows.len(), 12);
    assert_eq!(remote.rows[0].name, "html");
    assert!(remote.rows.iter().all(|row| row.name != ".."));
    // Row 0 opens html, not the parent folder.
    assert_eq!(
        remote.open_row(0),
        Opened::Folder(Folder::from_remote_path("/var/www/shop/html"))
    );
    // Ctrl+A selects every row, the first one included.
    remote.key("select-all", false);
    assert_eq!(remote.selected_entries().len(), 12);
    assert!(remote.rows[0].selected);
    // A right-click on the first row is a menu of that row.
    assert!(remote.select_for_menu(0));
    assert_eq!(remote.selected_entries()[0].name, "html");
    // The parent folder stays one key away.
    assert_eq!(remote.key("parent", false), KeyOutcome::Parent);
    assert_eq!(remote.parent_target().unwrap().text(), "/var/www");
}

fn photos() -> Pane {
    let mut pane = Pane::new(true);
    assert!(pane.apply(&listing(1, &["Photos", "2026"], ListKind::Open, None)));
    pane
}

#[test]
fn sizes_and_counts() {
    assert_eq!(format_size(612), "612 B");
    assert_eq!(format_size(2_150), "2.1 KB");
    assert_eq!(format_size(5_347_738), "5.1 MB");
    assert_eq!(format_size(16_043_213), "15.3 MB");
    assert_eq!(group_thousands(10_512), "10 512");
    assert_eq!(group_thousands(12), "12");
    assert_eq!(group_thousands(1_000_000), "1 000 000");
}

#[test]
fn typed_paths_ignore_slashes_and_go_up() {
    let pane = photos();
    assert_eq!(pane.typed_target("d:/photos").unwrap().text(), "D:\\photos");
    assert_eq!(
        pane.typed_target("..\\2025").unwrap().text(),
        "D:\\Photos\\2025"
    );
    assert_eq!(pane.typed_target("  "), None);
    let mut remote = Pane::new(false);
    remote.apply(&Listing {
        serial: 1,
        folder: Folder::from_remote_path("/var/www"),
        entries: Arc::new(Vec::new()),
        kind: ListKind::Open,
        select: None,
    });
    assert_eq!(
        remote.typed_target("shop/../log").unwrap().text(),
        "/var/www/log"
    );
    assert_eq!(remote.typed_target("/etc").unwrap().text(), "/etc");
}

#[test]
fn opening_and_going_back_and_up() {
    let mut pane = photos();
    let Opened::Folder(holiday) = pane.open_row(0) else {
        panic!("the first row is a folder");
    };
    assert_eq!(holiday.text(), "D:\\Photos\\2026\\Holiday");
    assert!(pane.apply(&listing(2, &["Photos"], ListKind::Open, None)));
    let names: Vec<&str> = pane
        .selected_entries()
        .iter()
        .map(|entry| entry.name.as_str())
        .collect();
    assert_eq!(names, ["2026"], "going up selects the folder left");
    assert_eq!(pane.back_target().unwrap().text(), "D:\\Photos\\2026");
    assert_eq!(pane.back_target(), None);
    // An old listing changes nothing.
    assert!(!pane.apply(&listing(1, &["Photos", "2026"], ListKind::Open, None)));
}

#[test]
fn a_refresh_keeps_the_selection_and_selects_a_new_name() {
    let mut pane = photos();
    pane.press(3, false, false);
    pane.press(4, false, true);
    assert!(pane.apply(&listing(2, &["Photos", "2026"], ListKind::Refresh, None)));
    assert_eq!(pane.selected_entries().len(), 2);
    assert!(pane.apply(&listing(
        3,
        &["Photos", "2026"],
        ListKind::Refresh,
        Some("Holiday")
    )));
    assert_eq!(pane.selected_entries()[0].name, "Holiday");
}

#[test]
fn shift_arrows_extend_and_press_on_selection_waits_for_release() {
    let mut pane = photos();
    pane.press(3, false, false);
    assert_eq!(pane.key("down", true), KeyOutcome::Done);
    assert_eq!(pane.key("down", true), KeyOutcome::Done);
    assert_eq!(pane.selected_entries().len(), 3);
    pane.press(4, false, false);
    assert_eq!(
        pane.selected_entries().len(),
        3,
        "a press on the selection keeps it for a drag"
    );
    pane.release(4, false);
    assert_eq!(pane.selected_entries().len(), 1);
}

#[test]
fn filter_and_name_checks() {
    let mut pane = photos();
    pane.set_filter("holi");
    assert_eq!(pane.footer(), "1 of 10 512 items");
    pane.set_filter("");
    assert!(pane.check_name("screenshots", None).is_err());
    assert!(pane.check_name("Holiday", Some("Holiday")).is_ok());
    assert!(pane.check_name("bad:name", None).is_err());
    assert!(pane.check_name("New folder", None).is_ok());
}
