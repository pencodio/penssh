//! Unit tests of the remote Delete in the task: quick delete or job row, and the quick delete
//! with the safety rules on a tree in memory.

use super::{delete_needs_job, delete_quickly};
use crate::entry::{Entry, EntryKind};
use crate::sftp::Folder;
use crate::sftp::fake_fs::{FakeFs, REFUSED};

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
}

fn file(name: &str) -> Entry {
    Entry::new(name, EntryKind::File, 1, None)
}

#[test]
fn files_and_links_are_a_quick_delete_and_a_folder_or_101_items_a_job() {
    let files: Vec<Entry> = (0..100).map(|index| file(&format!("f{index}"))).collect();
    let link = Entry::new("to-folder", EntryKind::Symlink, 0, None);
    let mut quick: Vec<Option<&Entry>> = files.iter().map(Some).collect();
    assert!(!delete_needs_job(&quick));
    quick.pop();
    quick.push(Some(&link));
    assert!(
        !delete_needs_job(&quick),
        "a link to a folder is deleted as a link"
    );
    let extra = file("f100");
    let mut many: Vec<Option<&Entry>> = files.iter().map(Some).collect();
    many.push(Some(&extra));
    assert!(delete_needs_job(&many));
    let folder = Entry::new("logs", EntryKind::Folder, 0, None);
    assert!(delete_needs_job(&[Some(&folder)]));
    assert!(delete_needs_job(&[Some(&extra), None]), "an unknown kind");
}

#[test]
fn the_quick_delete_removes_the_files_and_keeps_the_rest() {
    let tree = FakeFs::default()
        .folder("/srv", 1)
        .file("/srv/a.txt", 1)
        .file("/srv/b.txt", 1)
        .file("/srv/keep.txt", 1)
        .folder("/srv/target", 1)
        .file("/srv/target/inside.txt", 1)
        .link("/srv/link", "/srv/target");
    let paths = vec![
        "/srv/a.txt".to_owned(),
        "/srv/b.txt".to_owned(),
        "/srv/link".to_owned(),
    ];
    let home = Folder::from_remote_path("/home/me");
    let (result, lines) = runtime().block_on(delete_quickly(&tree, &paths, Some(&home)));
    assert_eq!(result, Ok(()));
    assert!(lines.is_empty());
    assert!(!tree.has("/srv/a.txt") && !tree.has("/srv/b.txt") && !tree.has("/srv/link"));
    assert!(tree.has("/srv/keep.txt"));
    assert!(
        tree.has("/srv/target/inside.txt"),
        "the link's folder keeps its files"
    );
}

#[test]
fn the_quick_delete_refuses_a_real_path_that_is_home_and_deletes_nothing() {
    // `/data` leads to `/home`, so `/data/me` is the home folder; `/data/me` is no link itself.
    let tree = FakeFs::default()
        .folder("/home", 1)
        .folder("/home/me", 1)
        .file("/home/me/notes.txt", 1)
        .file("/home/a.txt", 1)
        .link("/data", "/home");
    let paths = vec!["/data/a.txt".to_owned(), "/data/me".to_owned()];
    let home = Folder::from_remote_path("/home/me");
    let (result, lines) = runtime().block_on(delete_quickly(&tree, &paths, Some(&home)));
    assert_eq!(
        result,
        Err("me is your home folder on the server. PenSSH does not delete it.".to_owned())
    );
    assert_eq!(
        lines,
        vec![
            "Did not delete /data/me: me is your home folder on the server. PenSSH does not \
             delete it."
                .to_owned()
        ]
    );
    assert!(tree.has("/home/a.txt") && tree.has("/home/me/notes.txt"));
}

#[test]
fn an_item_that_cannot_be_looked_at_is_refused_and_nothing_is_deleted() {
    let tree = FakeFs::default()
        .folder("/srv", 1)
        .file("/srv/a.txt", 1)
        .file("/srv/b.txt", 1)
        .failing("/srv/b.txt");
    let paths = vec!["/srv/a.txt".to_owned(), "/srv/b.txt".to_owned()];
    let home = Folder::from_remote_path("/home/me");
    let (result, lines) = runtime().block_on(delete_quickly(&tree, &paths, Some(&home)));
    assert_eq!(result, Err(REFUSED.to_owned()));
    assert_eq!(lines, vec![format!("Did not delete /srv/b.txt: {REFUSED}")]);
    assert!(tree.has("/srv/a.txt"));
}
