//! Unit tests of the path suggestions.

use std::sync::Arc;

use super::*;

/// The remote place /var/www with home /home/deploy.
fn remote() -> Place {
    Place {
        side: Side::Remote,
        current: Folder::from_remote_path("/var/www"),
        home: Some(Folder::from_remote_path("/home/deploy")),
    }
}

/// An answer for a folder.
fn answer(serial: u64, path: &str, names: &[&str]) -> FolderNames {
    FolderNames {
        serial,
        folder: Folder::from_remote_path(path),
        names: Some(Arc::new(
            names.iter().map(|name| (*name).to_owned()).collect(),
        )),
    }
}

/// Suggestions being edited with the names of /var/www.
fn editing() -> Suggestions {
    let mut suggestions = Suggestions::default();
    suggestions.begin();
    suggestions.take_answers(&[answer(
        1,
        "/var/www",
        &["shop", "shop-old", "shopping", "static"],
    )]);
    suggestions
}

#[test]
fn each_folder_is_asked_for_once_while_editing() {
    let mut suggestions = Suggestions::default();
    suggestions.begin();
    let place = remote();
    assert_eq!(
        suggestions.folder_to_ask("/var/log/n", &place),
        Some(Folder::from_remote_path("/var/log"))
    );
    assert_eq!(suggestions.folder_to_ask("/var/log/ng", &place), None);
    suggestions.take_answers(&[answer(3, "/var/log", &["nginx"])]);
    assert_eq!(suggestions.folder_to_ask("/var/log/x", &place), None);
    // Editing again forgets the names; answers already taken stay taken.
    suggestions.end();
    suggestions.begin();
    assert!(suggestions.folder_to_ask("/var/log/", &place).is_some());
    suggestions.take_answers(&[answer(3, "/var/log", &["nginx"])]);
    assert_eq!(suggestions.offer("/var/log/", &place), None);
}

#[test]
fn answers_for_another_folder_are_kept_but_not_shown() {
    let mut suggestions = editing();
    let place = remote();
    suggestions.take_answers(&[answer(2, "/etc", &["nginx"])]);
    suggestions.typed();
    let offer = suggestions.offer("/var/www/st", &place).unwrap();
    assert_eq!(offer.names, ["static"]);
    assert_eq!(
        suggestions.offer("/etc/n", &place).unwrap().names,
        ["nginx"]
    );
}

#[test]
fn tab_completes_one_match_with_the_separator() {
    let mut suggestions = editing();
    let place = remote();
    let mut text = "/var/www/sta".to_owned();
    assert!(suggestions.tab(&mut text, &place, false));
    assert_eq!(text, "/var/www/static/");
}

#[test]
fn tab_completes_the_common_start_then_walks_the_matches() {
    let mut suggestions = editing();
    let place = remote();
    let mut text = "/var/www/s".to_owned();
    assert!(!suggestions.tab(&mut text, &place, false));
    assert_eq!(text, "/var/www/s");
    // "s" has no longer common start; the list opens with the four matches.
    assert!(suggestions.visible(&text, &place));
    text = "/var/www/sh".to_owned();
    suggestions.typed();
    assert!(suggestions.tab(&mut text, &place, false));
    assert_eq!(text, "/var/www/shop");
    assert_eq!(suggestions.selected(), None);
    assert!(suggestions.tab(&mut text, &place, false));
    assert_eq!(text, "/var/www/shop");
    assert_eq!(suggestions.selected(), Some(0));
    assert!(suggestions.tab(&mut text, &place, false));
    assert_eq!(text, "/var/www/shop-old");
    assert!(suggestions.tab(&mut text, &place, false));
    assert_eq!(text, "/var/www/shopping");
    assert!(suggestions.tab(&mut text, &place, false));
    assert_eq!(text, "/var/www/shop");
    assert!(suggestions.tab(&mut text, &place, true));
    assert_eq!(text, "/var/www/shopping");
    // The list keeps all three matches while walking.
    assert_eq!(suggestions.offer(&text, &place).unwrap().names.len(), 3);
}

#[test]
fn a_tab_before_the_names_arrive_is_done_when_they_arrive() {
    let mut suggestions = Suggestions::default();
    suggestions.begin();
    let place = remote();
    let mut text = "/var/log/ng".to_owned();
    assert!(!suggestions.tab(&mut text, &place, false));
    assert!(!suggestions.after_answers(&mut text, &place));
    suggestions.take_answers(&[answer(1, "/var/log", &["nginx", "mysql"])]);
    assert!(suggestions.after_answers(&mut text, &place));
    assert_eq!(text, "/var/log/nginx/");
}

#[test]
fn local_tab_ignores_case_and_keeps_the_typed_slash() {
    let mut suggestions = Suggestions::default();
    suggestions.begin();
    let place = Place {
        side: Side::Local,
        current: Folder::local("D:", Vec::new()),
        home: None,
    };
    // The answer is for the folder as asked, in the letter case typed.
    let asked = suggestions.folder_to_ask("c:/users/pu", &place).unwrap();
    assert_eq!(asked, Folder::local("C:", vec!["users".to_owned()]));
    suggestions.take_answers(&[FolderNames {
        serial: 1,
        folder: asked,
        names: Some(Arc::new(vec!["Admin".to_owned(), "Public".to_owned()])),
    }]);
    let mut text = "c:/users/pu".to_owned();
    assert!(suggestions.tab(&mut text, &place, false));
    assert_eq!(text, "c:/users/Public/");
    // The same folder in another letter case is not read again and offers the same names.
    assert_eq!(suggestions.folder_to_ask("C:\\Users\\", &place), None);
    suggestions.typed();
    assert_eq!(
        suggestions.offer("C:\\USERS\\a", &place).unwrap().names,
        ["Admin"]
    );
}

#[test]
fn remote_folders_keep_their_letter_case() {
    let mut suggestions = editing();
    let place = remote();
    assert_eq!(
        suggestions.folder_to_ask("/VAR/WWW/", &place),
        Some(Folder::from_remote_path("/VAR/WWW"))
    );
}

#[test]
fn a_folder_not_answered_is_asked_again_after_connecting() {
    let mut suggestions = Suggestions::default();
    suggestions.begin();
    let place = remote();
    assert!(suggestions.folder_to_ask("/var/log/", &place).is_some());
    // While connecting core gives no answer; the bar does not ask twice by itself.
    assert_eq!(suggestions.folder_to_ask("/var/log/", &place), None);
    suggestions.ask_again();
    assert_eq!(
        suggestions.folder_to_ask("/var/log/", &place),
        Some(Folder::from_remote_path("/var/log"))
    );
    // A folder already answered is not asked again.
    suggestions.take_answers(&[answer(1, "/var/log", &["nginx"])]);
    suggestions.ask_again();
    assert_eq!(suggestions.folder_to_ask("/var/log/", &place), None);
}

#[test]
fn arrows_fill_the_bar_and_keep_the_lines() {
    let mut suggestions = editing();
    let place = remote();
    let mut text = "/var/www/sh".to_owned();
    suggestions.typed();
    assert_eq!(suggestions.chosen_path(&text, &place), None);
    assert!(suggestions.step(&mut text, &place, true));
    assert_eq!(text, "/var/www/shop");
    assert_eq!(suggestions.selected(), Some(0));
    // The lines stay those of "sh", not of the filled "shop".
    let lines = ["shop", "shop-old", "shopping"];
    assert_eq!(suggestions.offer(&text, &place).unwrap().names, lines);
    assert!(suggestions.step(&mut text, &place, true));
    assert_eq!(text, "/var/www/shop-old");
    assert_eq!(suggestions.offer(&text, &place).unwrap().names, lines);
    assert!(suggestions.step(&mut text, &place, false));
    assert!(suggestions.step(&mut text, &place, false));
    assert_eq!(text, "/var/www/shopping");
    assert_eq!(
        suggestions.chosen_path(&text, &place).as_deref(),
        Some("/var/www/shopping")
    );
    // Tab goes on from the line the arrows chose.
    assert!(suggestions.tab(&mut text, &place, false));
    assert_eq!(text, "/var/www/shop");
    assert_eq!(suggestions.selected(), Some(0));
    // No matches: the keys are not used and the text stays.
    let mut other = "/var/www/x".to_owned();
    suggestions.typed();
    assert!(!suggestions.step(&mut other, &place, true));
    assert_eq!(other, "/var/www/x");
}

#[test]
fn typing_after_an_arrow_works_on_the_filled_text() {
    let mut suggestions = editing();
    let place = remote();
    let mut text = "/var/www/st".to_owned();
    suggestions.typed();
    assert!(suggestions.step(&mut text, &place, true));
    assert_eq!(text, "/var/www/static");
    // A separator makes the filled folder the one whose folders are offered.
    text.push('/');
    suggestions.typed();
    assert_eq!(
        suggestions.folder_to_ask(&text, &place),
        Some(Folder::from_remote_path("/var/www/static"))
    );
    // Escape after an arrow keeps the filled text.
    let mut text = "/var/www/sh".to_owned();
    suggestions.typed();
    assert!(suggestions.step(&mut text, &place, true));
    assert!(suggestions.escape(&text, &place));
    assert_eq!(text, "/var/www/shop");
    assert!(!suggestions.visible(&text, &place));
}

#[test]
fn escape_closes_the_list_first() {
    let mut suggestions = editing();
    let place = remote();
    suggestions.typed();
    assert!(suggestions.visible("/var/www/", &place));
    assert!(suggestions.escape("/var/www/", &place));
    assert!(!suggestions.visible("/var/www/", &place));
    assert!(!suggestions.escape("/var/www/", &place));
    // Typing opens it again.
    suggestions.typed();
    assert!(suggestions.visible("/var/www/s", &place));
}

#[test]
fn an_unreadable_folder_offers_nothing() {
    let mut suggestions = Suggestions::default();
    suggestions.begin();
    let place = remote();
    suggestions.take_answers(&[FolderNames {
        serial: 1,
        folder: Folder::from_remote_path("/root"),
        names: None,
    }]);
    suggestions.typed();
    let mut text = "/root/".to_owned();
    assert!(!suggestions.visible(&text, &place));
    assert!(!suggestions.tab(&mut text, &place, false));
    assert_eq!(text, "/root/");
}

#[test]
fn the_lines_of_a_text_are_worked_out_once_until_something_changes() {
    let mut suggestions = editing();
    suggestions.typed();
    let place = remote();
    let first = suggestions.offer("/var/www/sh", &place).unwrap();
    let again = suggestions.offer("/var/www/sh", &place).unwrap();
    assert!(
        Arc::ptr_eq(&first, &again),
        "the same text reuses its lines"
    );
    assert!(suggestions.visible("/var/www/sh", &place));
    assert!(Arc::ptr_eq(
        &first,
        &suggestions.offer("/var/www/sh", &place).unwrap()
    ));
    // Another text, another place or new names work the lines out again.
    let other = suggestions.offer("/var/www/st", &place).unwrap();
    assert_eq!(other.names, ["static"]);
    let elsewhere = Place {
        current: Folder::from_remote_path("/var"),
        ..remote()
    };
    assert_eq!(
        suggestions.offer("www/sh", &elsewhere).unwrap().names,
        ["shop", "shop-old", "shopping"]
    );
    let before = suggestions.offer("/var/www/sh", &place).unwrap();
    suggestions.take_answers(&[answer(2, "/var/www", &["shell"])]);
    assert_eq!(
        suggestions.offer("/var/www/sh", &place).unwrap().names,
        ["shell"]
    );
    assert_eq!(before.names, ["shop", "shop-old", "shopping"]);
    // Down puts a line in the text: the walk's lines are offered for it.
    let mut text = "/var/www/sh".to_owned();
    assert!(suggestions.step(&mut text, &place, true));
    assert_eq!(text, "/var/www/shell");
    assert_eq!(suggestions.offer(&text, &place).unwrap().names, ["shell"]);
}

#[test]
fn the_answers_share_the_names_core_read() {
    let mut suggestions = Suggestions::default();
    suggestions.begin();
    let names = Arc::new(vec!["shop".to_owned()]);
    suggestions.take_answers(&[FolderNames {
        serial: 1,
        folder: Folder::from_remote_path("/var/www"),
        names: Some(Arc::clone(&names)),
    }]);
    assert_eq!(Arc::strong_count(&names), 2);
}
