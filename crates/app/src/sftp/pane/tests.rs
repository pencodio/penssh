//! Unit tests of the pane state.

use super::{KeyOutcome, ListKey, Opened, Pane, format_size, group_thousands};
use penssh_core::entry::SortColumn;
use penssh_core::fixtures;
use penssh_core::sftp::{Folder, ListKind, Listing, Side};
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
    assert_eq!(pane.part_target(Some(0)).text(), r"D:\Photos");
    // The drive itself is the root part.
    assert_eq!(pane.part_target(None).text(), r"D:\");
}

#[test]
fn a_filter_that_hid_the_cursor_row_gives_it_back_when_cleared() {
    let mut pane = photos();
    let other = pane.row(2).unwrap().name.clone();
    pane.press(Some(1), false, false);
    pane.release(Some(1), false);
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
    let mut remote = Pane::new(Side::Remote);
    remote.apply(&Listing {
        serial: 1,
        folder: Folder::from_remote_path("/var/www/shop"),
        entries: Arc::new(fixtures::remote_listing()),
        kind: ListKind::Open,
        select: None,
    });
    assert_eq!(remote.row_count(), 12);
    assert_eq!(remote.row(0).unwrap().name, "html");
    assert!(remote.rows().all(|row| row.name != ".."));
    // Row 0 opens html, not the parent folder.
    assert_eq!(
        remote.open_row(0),
        Opened::Folder(Folder::from_remote_path("/var/www/shop/html"))
    );
    // Ctrl+A selects every row, the first one included.
    remote.key(ListKey::SelectAll, false);
    assert_eq!(remote.selected_entries().len(), 12);
    assert!(remote.is_selected(0));
    // A right-click on the first row is a menu of that row.
    assert!(remote.select_for_menu(Some(0)));
    assert_eq!(remote.selected_entries()[0].name, "html");
    // The parent folder stays one key away.
    assert_eq!(remote.key(ListKey::Parent, false), KeyOutcome::Parent);
    assert_eq!(remote.parent_target().unwrap().text(), "/var/www");
}

fn photos() -> Pane {
    let mut pane = Pane::new(Side::Local);
    assert!(pane.apply(&listing(1, &["Photos", "2026"], ListKind::Open, None)));
    pane
}

#[test]
fn sizes_and_counts() {
    assert_eq!(format_size(612), "612 B");
    assert_eq!(format_size(2_150), "2.1 KB");
    assert_eq!(format_size(5_347_738), "5.1 MB");
    assert_eq!(format_size(16_043_213), "15.3 MB");
    assert_eq!(group_thousands(10_512), "10,512");
    assert_eq!(group_thousands(12), "12");
    assert_eq!(group_thousands(1_000_000), "1,000,000");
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
    let mut remote = Pane::new(Side::Remote);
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
    pane.press(Some(3), false, false);
    pane.press(Some(4), false, true);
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
fn a_changed_listing_keeps_the_selection_and_the_address_bar_request() {
    let mut pane = photos();
    pane.press(Some(3), false, false);
    let wanted = Folder::local("D:", vec!["Backups".to_owned()]);
    pane.request(wanted.clone());
    assert!(pane.apply(&listing(2, &["Photos", "2026"], ListKind::Changed, None)));
    assert_eq!(pane.selected_entries().len(), 1);
    assert_eq!(
        pane.bar_folder(),
        wanted,
        "only a listing of another kind answers the request"
    );
}

#[test]
fn shift_arrows_extend_and_press_on_selection_waits_for_release() {
    let mut pane = photos();
    pane.press(Some(3), false, false);
    assert_eq!(pane.key(ListKey::Down, true), KeyOutcome::Done);
    assert_eq!(pane.key(ListKey::Down, true), KeyOutcome::Done);
    assert_eq!(pane.selected_entries().len(), 3);
    pane.press(Some(4), false, false);
    assert_eq!(
        pane.selected_entries().len(),
        3,
        "a press on the selection keeps it for a drag"
    );
    pane.release(Some(4), false);
    assert_eq!(pane.selected_entries().len(), 1);
}

#[test]
fn filter_and_name_checks() {
    let mut pane = photos();
    pane.set_filter("holi");
    assert_eq!(pane.footer(), "1 of 10,512 items");
    pane.set_filter("");
    assert!(pane.check_name("screenshots", None).is_err());
    assert!(pane.check_name("Holiday", Some("Holiday")).is_ok());
    assert!(pane.check_name("bad:name", None).is_err());
    assert!(pane.check_name("New folder", None).is_ok());
}

/// The names of the selected entries, in list order.
fn selected_names(pane: &Pane) -> Vec<String> {
    pane.selected_entries()
        .iter()
        .map(|entry| entry.name.clone())
        .collect()
}

/// The name of the row under the cursor.
fn cursor_name(pane: &Pane) -> Option<String> {
    pane.cursor
        .and_then(|row| pane.entry_at_row(row))
        .map(|entry| entry.name.clone())
}

#[test]
fn a_filter_keeps_the_selection_it_shows_and_clearing_it_brings_the_cursor_back() {
    let mut pane = photos();
    // Two photos selected, the cursor on the second.
    pane.press(Some(3), false, false);
    pane.press(Some(5), true, false);
    let first = pane.row(3).unwrap().name.clone();
    let second = pane.row(5).unwrap().name.clone();
    assert_eq!(selected_names(&pane), [first, second.clone()]);
    // A filter that shows only the second (typed in another case) keeps it selected and under
    // the cursor.
    pane.set_filter(&second.to_uppercase());
    assert_eq!(pane.row_count(), 1);
    assert_eq!(selected_names(&pane), std::slice::from_ref(&second));
    assert_eq!(cursor_name(&pane), Some(second.clone()));
    // Cleared: the row hidden meanwhile lost its selection, the cursor row is found again.
    pane.set_filter("");
    assert_eq!(pane.row_count(), 10_512);
    assert_eq!(selected_names(&pane), [second]);
    assert_eq!(pane.cursor, Some(5));
    let size = format_size(pane.entry_at_row(5).unwrap().size);
    assert_eq!(pane.footer(), format!("10,512 items · 1 selected ({size})"));
}

#[test]
fn a_sort_change_keeps_the_selection_and_the_cursor_on_their_entries() {
    let mut pane = photos();
    pane.press(Some(3), false, false);
    pane.press(Some(4), false, true);
    let mut before = selected_names(&pane);
    let cursor = cursor_name(&pane);
    pane.sort_by(SortColumn::Size);
    pane.sort_by(SortColumn::Size);
    assert!(pane.descending);
    let mut after = selected_names(&pane);
    before.sort();
    after.sort();
    assert_eq!(after, before);
    assert_eq!(cursor_name(&pane), cursor);
    // The rows follow the new order: folders first, then the largest files.
    let sizes: Vec<u64> = (2..6)
        .map(|row| pane.entry_at_row(row).unwrap().size)
        .collect();
    assert!(sizes.windows(2).all(|pair| pair[0] >= pair[1]), "{sizes:?}");
    // Each row's texts belong to the entry it shows.
    for row in 0..pane.row_count() {
        assert_eq!(
            pane.row(row).unwrap().name,
            pane.entry_at_row(row).unwrap().name
        );
    }
}

#[test]
fn a_refresh_under_a_filter_keeps_the_selection_and_cursor_by_name() {
    let mut pane = photos();
    pane.set_filter("holi");
    pane.press(Some(0), false, false);
    assert_eq!(selected_names(&pane), ["Holiday"]);
    // The new listing has one more match, sorted before Holiday: the names find their rows.
    let mut entries = fixtures::local_folder("D:", &["Photos", "2026"]).unwrap();
    let mut added = entries[0].clone();
    added.name = "A holiday plan".to_owned();
    entries.insert(0, added);
    assert!(pane.apply(&Listing {
        serial: 2,
        folder: Folder::local("D:", vec!["Photos".to_owned(), "2026".to_owned()]),
        entries: Arc::new(entries),
        kind: ListKind::Refresh,
        select: None,
    }));
    assert_eq!(pane.filter, "holi");
    assert_eq!(pane.row_count(), 2);
    assert_eq!(selected_names(&pane), ["Holiday"]);
    assert_eq!(cursor_name(&pane), Some("Holiday".to_owned()));
    assert_eq!(pane.cursor, Some(1));
    assert_eq!(pane.footer(), "2 of 10,513 items · 1 selected");
}

#[test]
fn the_pane_shares_the_listing_instead_of_copying_it() {
    let entries = Arc::new(fixtures::local_folder("D:", &["Photos", "2026"]).unwrap());
    let mut pane = Pane::new(Side::Local);
    pane.apply(&Listing {
        serial: 1,
        folder: Folder::local("D:", vec!["Photos".to_owned(), "2026".to_owned()]),
        entries: Arc::clone(&entries),
        kind: ListKind::Open,
        select: None,
    });
    assert_eq!(Arc::strong_count(&entries), 2);
    pane.set_filter("img");
    pane.sort_by(SortColumn::Modified);
    assert_eq!(Arc::strong_count(&entries), 2);
}

#[test]
fn the_footer_follows_selection_changes() {
    let mut pane = photos();
    assert_eq!(pane.footer(), "10,512 items");
    pane.press(Some(0), false, false);
    assert_eq!(pane.footer(), "10,512 items · 1 selected");
    pane.key(ListKey::SelectAll, false);
    assert!(
        pane.footer()
            .starts_with("10,512 items · 10,512 selected (")
    );
    pane.press(None, false, false);
    assert_eq!(pane.footer(), "10,512 items");
    pane.notice = Some("Copied.".to_owned());
    assert_eq!(pane.footer(), "Copied.");
}
