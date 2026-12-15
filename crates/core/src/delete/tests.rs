//! Unit tests of the safety rules of a delete on the server, the quick-or-job choice and the
//! texts.

use super::remote::checked_delete;
use super::{
    NOT_CONNECTED, ROOT_FOLDER, check_named_path, check_paths, check_real_paths, check_targets,
    connection_lost, failure_line, needs_job, under_item_folder,
};
use crate::entry::{Entry, EntryKind};
use crate::jobs::progress::JobProgress;
use crate::sftp::Folder;
use crate::sftp::fake_fs::{FakeFs, REFUSED};

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
}

/// Owned names.
///
/// @param list the names.
/// @return the names.
fn names(list: &[&str]) -> Vec<String> {
    list.iter().map(|name| (*name).to_owned()).collect()
}

/// The login folder `/home/me`.
fn home() -> Folder {
    Folder::from_remote_path("/home/me")
}

/// The refusal of one name, or its path.
///
/// @param folder the pane's folder.
/// @param name the name.
/// @return the path, or the sentence.
fn one(folder: &str, name: &str) -> Result<String, String> {
    let home = home();
    match check_targets(
        &Folder::from_remote_path(folder),
        &names(&[name]),
        Some(&home),
    ) {
        Ok(mut paths) => Ok(paths.remove(0)),
        Err(mut refused) => Err(refused.remove(0).1),
    }
}

#[test]
fn names_that_are_not_plain_names_are_refused() {
    for name in ["", ".", "..", "a/b", "/", "../etc", "a\0b"] {
        assert_eq!(
            one("/home/me/site", name),
            Err(format!("{name} is not a name PenSSH can delete.")),
            "{name:?}"
        );
    }
    // Odd but plain names pass; the script never parses them.
    for name in [
        "a'b",
        "-rf",
        "x; rm -rf ~",
        "$(touch pwned)",
        "*",
        "--",
        "a\\",
        "Ảnh",
    ] {
        assert_eq!(
            one("/home/me/site", name),
            Ok(format!("/home/me/site/{name}"))
        );
    }
    // A line break goes over SFTP: the rules allow it.
    assert_eq!(one("/home/me", "a\nb"), Ok("/home/me/a\nb".to_owned()));
}

#[test]
fn the_root_and_top_level_folders_are_refused() {
    assert_eq!(
        one("/", "usr"),
        Err("usr is a top-level item of the server. PenSSH does not delete it.".to_owned())
    );
    assert_eq!(
        one("/", "swapfile"),
        Err("swapfile is a top-level item of the server. PenSSH does not delete it.".to_owned())
    );
    // A folder whose parts would name the root or end with `/`.
    let odd = Folder::remote(names(&["", "srv"]));
    assert_eq!(
        check_targets(&odd, &names(&["x"]), Some(&home())),
        Err(vec![(
            "x".to_owned(),
            "x is not a name PenSSH can delete.".to_owned()
        )])
    );
    let above = Folder::remote(names(&["home", "me", ".."]));
    assert_eq!(
        check_targets(&above, &names(&["other"]), Some(&home())),
        Err(vec![(
            "other".to_owned(),
            "other is not a name PenSSH can delete.".to_owned()
        )])
    );
    // A local folder never reaches the server's delete.
    let local = Folder::local("C:", names(&["Users"]));
    assert_eq!(
        check_targets(&local, &names(&["me"]), Some(&home())),
        Err(vec![("me".to_owned(), ROOT_FOLDER.to_owned())])
    );
}

#[test]
fn the_root_folder_and_a_trailing_slash_are_refused_by_path() {
    assert_eq!(
        super::path_problem("/", "x", Some(&home())),
        Some(ROOT_FOLDER.to_owned())
    );
    assert_eq!(
        super::path_problem("/srv/link/", "link", Some(&home())),
        Some(ROOT_FOLDER.to_owned())
    );
    assert_eq!(
        super::path_problem("srv/www", "www", Some(&home())),
        Some(ROOT_FOLDER.to_owned())
    );
    assert_eq!(super::path_problem("/srv/www", "www", Some(&home())), None);
}

#[test]
fn the_home_folder_and_folders_above_it_are_refused() {
    assert_eq!(
        one("/home", "me"),
        Err("me is your home folder on the server. PenSSH does not delete it.".to_owned())
    );
    assert_eq!(
        one("/", "home"),
        Err("home holds your home folder on the server. PenSSH does not delete it.".to_owned())
    );
    let deep = Folder::from_remote_path("/srv/users/me");
    let refused = check_targets(
        &Folder::from_remote_path("/srv"),
        &names(&["users"]),
        Some(&deep),
    );
    assert_eq!(
        refused,
        Err(vec![(
            "users".to_owned(),
            "users holds your home folder on the server. PenSSH does not delete it.".to_owned()
        )])
    );
    // A sibling whose name starts like the home folder's is not it.
    assert_eq!(one("/home", "me2"), Ok("/home/me2".to_owned()));
    // Inside the home folder is fine.
    assert_eq!(one("/home/me", "old"), Ok("/home/me/old".to_owned()));
}

#[test]
fn without_a_home_folder_nothing_is_deleted() {
    assert_eq!(
        check_targets(
            &Folder::from_remote_path("/srv/www"),
            &names(&["a", "b"]),
            None
        ),
        Err(vec![
            ("a".to_owned(), NOT_CONNECTED.to_owned()),
            ("b".to_owned(), NOT_CONNECTED.to_owned()),
        ])
    );
}

#[test]
fn one_refused_item_refuses_the_whole_delete() {
    let home = home();
    let result = check_targets(
        &Folder::from_remote_path("/home/me"),
        &names(&["a.txt", "..", "b"]),
        Some(&home),
    );
    assert_eq!(
        result,
        Err(vec![(
            "..".to_owned(),
            ".. is not a name PenSSH can delete.".to_owned()
        )])
    );
    assert_eq!(
        check_targets(
            &Folder::from_remote_path("/home/me"),
            &names(&["a.txt", "b"]),
            Some(&home)
        ),
        Ok(names(&["/home/me/a.txt", "/home/me/b"]))
    );
}

/// A server where `/data` is a link to `/home`, with a link named like the home folder.
fn linked_home() -> FakeFs {
    FakeFs::default()
        .folder("/home", 1)
        .folder("/home/me", 1)
        .folder("/home/me/site", 1)
        .link("/data", "/home")
        .folder("/srv", 1)
        .folder("/srv/www", 1)
        .link("/srv/www/me", "/home/me")
        .link("/srv/www/top", "/usr")
        .folder("/usr", 1)
        .folder("/srv/www/old", 1)
        .failing("/srv/www/locked")
}

#[test]
fn a_real_path_that_is_the_home_folder_is_refused() {
    let tree = linked_home();
    let home = home();
    let refused = runtime().block_on(check_real_paths(
        &tree,
        &names(&["/data/me", "/srv/www/old"]),
        Some(&home),
    ));
    assert_eq!(
        refused,
        vec![(
            "me".to_owned(),
            "me is your home folder on the server. PenSSH does not delete it.".to_owned()
        )]
    );
    // The home folder's parent through the link.
    let refused = runtime().block_on(check_real_paths(&tree, &names(&["/data"]), Some(&home)));
    // `/data` itself is a link: only the link is deleted, it is not resolved.
    assert_eq!(refused, Vec::new());
}

#[test]
fn an_item_of_unknown_kind_is_resolved_so_the_rule_fails_closed() {
    // A server that sends no permissions: every folder looks like a file.
    let tree = linked_home().without_kinds();
    let home = home();
    let refused = runtime().block_on(check_real_paths(
        &tree,
        &names(&["/data/me", "/srv/www/old"]),
        Some(&home),
    ));
    assert_eq!(
        refused,
        vec![(
            "me".to_owned(),
            "me is your home folder on the server. PenSSH does not delete it.".to_owned()
        )]
    );
    // A file through the link to the root's folder is a top-level item.
    let tree = FakeFs::default()
        .link("/data", "/")
        .file("/swapfile", 1)
        .without_kinds();
    let refused = runtime().block_on(check_real_paths(
        &tree,
        &names(&["/data/swapfile"]),
        Some(&home),
    ));
    assert_eq!(
        refused,
        vec![(
            "swapfile".to_owned(),
            "swapfile is a top-level item of the server. PenSSH does not delete it.".to_owned()
        )]
    );
}

#[test]
fn links_are_never_resolved_and_failures_refuse() {
    let tree = linked_home();
    let home = home();
    // Links named like the home folder or leading to a top-level folder are deleted as links.
    let refused = runtime().block_on(check_real_paths(
        &tree,
        &names(&["/srv/www/me", "/srv/www/top", "/srv/www/gone"]),
        Some(&home),
    ));
    assert_eq!(refused, Vec::new());
    assert!(
        tree.requests()
            .iter()
            .all(|request| !request.starts_with("realpath")),
        "{:?}",
        tree.requests()
    );
    // An item that cannot be looked at is refused with its sentence.
    let refused = runtime().block_on(check_real_paths(
        &tree,
        &names(&["/srv/www/locked"]),
        Some(&home),
    ));
    assert_eq!(refused, vec![("locked".to_owned(), REFUSED.to_owned())]);
}

/// An entry of a listing.
///
/// @param name its name.
/// @param kind its kind.
/// @return the entry.
fn entry(name: &str, kind: EntryKind) -> Entry {
    Entry::new(name, kind, 0, None)
}

#[test]
fn a_folder_or_more_than_a_hundred_items_need_a_job() {
    let files: Vec<Entry> = (0..100)
        .map(|index| entry(&format!("f{index}"), EntryKind::File))
        .collect();
    assert!(!needs_job(&files));
    let mut more = files;
    more.push(entry("f100", EntryKind::File));
    assert!(needs_job(&more));
    let link = {
        let mut link = entry("to-folder", EntryKind::Symlink);
        link.link_to_folder = true;
        link
    };
    // A link to a folder is deleted as a link: still quick.
    assert!(!needs_job(&[link, entry("a", EntryKind::File)]));
    assert!(needs_job(&[entry("logs", EntryKind::Folder)]));
    assert!(!needs_job(&Vec::<Entry>::new()));
}

#[test]
fn texts_of_a_lost_connection_and_paths_under_the_item_folder() {
    assert_eq!(
        connection_lost(Some(4210), true),
        "Connection lost after 4 210 items. rm may still be running on the server; delete \
         again to finish."
    );
    assert_eq!(
        connection_lost(None, true),
        "Connection lost. rm may still be running on the server; delete again to finish."
    );
    assert_eq!(
        connection_lost(Some(4210), false),
        "Connection lost after 4 210 items."
    );
    assert_eq!(
        connection_lost(Some(1), false),
        "Connection lost after 1 item."
    );
    assert_eq!(
        under_item_folder("/srv/www/uploads", "/srv/www/uploads/2026/a.jpg"),
        "uploads/2026/a.jpg"
    );
    assert_eq!(
        under_item_folder("/srv/www/a.txt", "/srv/www/a.txt"),
        "a.txt"
    );
    assert_eq!(under_item_folder("/srv/www/a", "/other/b"), "/other/b");
}

#[test]
fn full_paths_of_cut_sources_and_half_copies_meet_the_same_rules() {
    let home = home();
    let check = |path: &str| check_paths(&names(&[path]), Some(&home));
    assert_eq!(
        check("/srv/www/logs"),
        Ok(names(&["/srv/www/logs"])),
        "a plain path"
    );
    let refused = |path: &str| {
        check(path)
            .expect_err(path)
            .into_iter()
            .next()
            .map(|(_, reason)| reason)
            .unwrap_or_default()
    };
    assert_eq!(refused("/"), ROOT_FOLDER);
    assert_eq!(refused("/srv/www/"), ROOT_FOLDER);
    assert_eq!(refused("srv/www"), ROOT_FOLDER);
    assert_eq!(
        refused("/srv/../home"),
        "home is not a name PenSSH can delete."
    );
    assert_eq!(refused("/srv//x"), "x is not a name PenSSH can delete.");
    assert_eq!(
        refused("/home/me"),
        "me is your home folder on the server. PenSSH does not delete it."
    );
    assert_eq!(
        refused("/home"),
        "home holds your home folder on the server. PenSSH does not delete it."
    );
    assert_eq!(
        refused("/var"),
        "var is a top-level item of the server. PenSSH does not delete it."
    );
    assert_eq!(
        check_paths(&names(&["/srv/a"]), None),
        Err(vec![("a".to_owned(), NOT_CONNECTED.to_owned())])
    );
    // One refused path refuses them all.
    assert!(check_paths(&names(&["/srv/a", "/home/me"]), Some(&home)).is_err());
}

#[test]
fn a_named_path_needs_a_plain_name_that_is_its_last_part() {
    assert_eq!(check_named_path("/srv/www/logs", "logs"), Ok(()));
    assert_eq!(
        check_named_path("/srv/www/a/b", "a/b"),
        Err("a/b is not a name PenSSH can delete.".to_owned())
    );
    assert_eq!(
        check_named_path("/srv/www/..", ".."),
        Err(".. is not a name PenSSH can delete.".to_owned())
    );
    assert_eq!(
        check_named_path("/srv/www/other", "logs"),
        Err("logs is not a name PenSSH can delete.".to_owned())
    );
}

/// Runs the delete of `delete_paths` on a tree in memory: the safety rules, then the SFTP
/// delete when they pass.
///
/// @param tree the tree.
/// @param paths the full paths.
/// @param home the login folder.
/// @return the result, and whether the delete ran.
fn delete_on_tree(
    tree: &FakeFs,
    paths: &[&str],
    home: Option<&Folder>,
) -> (Result<(), String>, bool) {
    let progress = JobProgress::default();
    let ran = std::cell::Cell::new(false);
    let result = runtime().block_on(checked_delete(tree, &names(paths), home, |checked| {
        ran.set(true);
        let progress = &progress;
        async move { super::sftp::delete(tree, &checked, progress).await }
    }));
    (result, ran.get())
}

#[test]
fn cut_sources_and_half_copies_are_refused_by_the_rules_and_nothing_is_deleted() {
    let home = home();
    // A path that is home by its real path, beside one that may go: neither goes.
    let tree = linked_home();
    let (result, ran) = delete_on_tree(&tree, &["/srv/www/old", "/data/me"], Some(&home));
    assert_eq!(
        result,
        Err("me is your home folder on the server. PenSSH does not delete it.".to_owned())
    );
    assert!(!ran);
    assert!(tree.has("/home/me/site") && tree.has("/srv/www/old"));
    // The root folder and a top-level item.
    let (result, ran) = delete_on_tree(&tree, &["/"], Some(&home));
    assert_eq!((result, ran), (Err(ROOT_FOLDER.to_owned()), false));
    let (result, ran) = delete_on_tree(&tree, &["/srv/www/old", "/usr"], Some(&home));
    assert_eq!(
        (result, ran),
        (
            Err("usr is a top-level item of the server. PenSSH does not delete it.".to_owned()),
            false
        )
    );
    // Without a known home folder.
    let (result, ran) = delete_on_tree(&tree, &["/srv/www/old"], None);
    assert_eq!((result, ran), (Err(NOT_CONNECTED.to_owned()), false));
    assert!(tree.has("/usr") && tree.has("/srv/www/old"));
    // A path that may go goes.
    let (result, ran) = delete_on_tree(&tree, &["/srv/www/old"], Some(&home));
    assert_eq!((result, ran), (Ok(()), true));
    assert!(!tree.has("/srv/www/old"));
    assert!(tree.has("/home/me/site"));
}

#[test]
fn a_failure_line_names_the_path_once() {
    assert_eq!(
        failure_line("/srv/www/uploads", "uploads/2026/a.jpg: Permission denied"),
        "/srv/www/uploads/2026/a.jpg: Permission denied"
    );
    assert_eq!(
        failure_line("/srv/www/a.txt", "a.txt: Permission denied"),
        "/srv/www/a.txt: Permission denied"
    );
    // A reason that does not start with the item's path, nor with a longer name.
    assert_eq!(
        failure_line("/srv/www/up", "uploads/a.jpg: Permission denied"),
        "/srv/www/up: uploads/a.jpg: Permission denied"
    );
    assert_eq!(
        failure_line("/srv/www/logs", "The connection was lost."),
        "/srv/www/logs: The connection was lost."
    );
}
