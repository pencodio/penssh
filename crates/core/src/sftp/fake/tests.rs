//! Unit tests of this module.

use std::path::PathBuf;
use std::sync::Arc;

use crate::archive::{ArchiveTools, ToolSet};
use crate::fixtures;
use crate::sftp::{Folder, SftpCommand, SftpHandle, Side};
use crate::transfer::Direction;
use crate::transfer::conflict::ClashAnswer;
use crate::transfer::queue::{RowButton, RowIcon, RowState};

#[test]
fn a_failed_window_saves_local_bookmarks_on_a_thread_of_its_own() {
    let folder = std::env::temp_dir().join(format!(
        "penssh-fake-places-{}",
        crate::profiles::new_id(&[])
    ));
    let file = folder.join("places.toml");
    let places = crate::places::Places::open(Some(file.clone()));
    let (sender, woken) = std::sync::mpsc::channel();
    let sender = std::sync::Mutex::new(sender);
    let notify: crate::agent::Notify = Arc::new(move || {
        let _ = sender.lock().unwrap().send(());
    });
    let mut handle = SftpHandle::failed("web-01", "No such host.", Some(places), Some(notify));
    // A window without a plan has no remote list.
    assert_eq!(handle.bookmarks(Side::Remote), None);
    assert_eq!(handle.bookmarks(Side::Local), Some(Vec::new()));
    handle.send(SftpCommand::Bookmark {
        side: Side::Local,
        path: r"D:\Photos".to_owned(),
        add: true,
    });
    woken
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("the window is woken after the save");
    let log = handle.snapshot().log;
    assert_eq!(
        log.last().map(|line| line.text.as_str()),
        Some(r"Bookmarked D:\Photos")
    );
    assert_eq!(
        handle.bookmarks(Side::Local),
        Some(vec![r"D:\Photos".to_owned()])
    );
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains(r"D:\Photos"), "{text}");
    let _ = std::fs::remove_dir_all(&folder);
}

#[test]
fn a_failed_window_logs_a_places_file_that_could_not_be_read() {
    let folder = std::env::temp_dir().join(format!(
        "penssh-fake-broken-{}",
        crate::profiles::new_id(&[])
    ));
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("places.toml");
    std::fs::write(&file, "not toml [").unwrap();
    let places = crate::places::Places::open(Some(file));
    let (sender, woken) = std::sync::mpsc::channel();
    let sender = std::sync::Mutex::new(sender);
    let notify: crate::agent::Notify = Arc::new(move || {
        let _ = sender.lock().unwrap().send(());
    });
    let handle = SftpHandle::failed("web-01", "No such host.", Some(places), Some(notify));
    woken
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("the window is woken after the read");
    let log = handle.snapshot().log;
    assert!(
        log.iter().any(|line| line
            .text
            .starts_with("Bookmarks and last folders could not be read: ")),
        "{log:?}"
    );
    let _ = std::fs::remove_dir_all(&folder);
}

#[test]
fn the_fixture_window_answers_folder_names_without_changing_the_pane() {
    let mut handle = SftpHandle::fixtures("web-01");
    let before = handle.snapshot();
    handle.send(SftpCommand::ListFolders {
        side: Side::Remote,
        folder: Folder::from_remote_path("/var/www/shop"),
    });
    handle.send(SftpCommand::ListFolders {
        side: Side::Remote,
        folder: Folder::from_remote_path("/nowhere"),
    });
    let after = handle.snapshot();
    let answers = &after.remote.folder_names;
    assert_eq!(answers.len(), 2);
    assert_eq!(answers[0].folder.text(), "/var/www/shop");
    let names: Vec<&str> = answers[0]
        .names
        .as_ref()
        .unwrap()
        .iter()
        .map(String::as_str)
        .collect();
    assert_eq!(names, ["current", "html", "logs", "uploads"]);
    assert_eq!(answers[1].names, None);
    assert!(answers[1].serial > answers[0].serial);
    assert!(
        after.log.last().is_some_and(|line| line
            .text
            .starts_with("Could not read /nowhere for suggestions: ")),
        "{:?}",
        after.log
    );
    // The pane's folder, history and banner stay as they were.
    assert_eq!(after.error, None);
    assert_eq!(
        after.remote.listing.as_ref().map(|listing| listing.serial),
        before.remote.listing.as_ref().map(|listing| listing.serial)
    );
    assert!(!after.remote.loading);
    assert_eq!(
        after.remote.home.as_ref().map(Folder::text).as_deref(),
        Some("/home/deploy")
    );
}

#[test]
fn a_pane_keeps_the_newest_sixteen_folder_answers() {
    let mut pane = crate::sftp::PaneSnapshot::default();
    for index in 0..20 {
        pane.add_folder_names(Folder::from_remote_path(&format!("/f{index}")), None);
    }
    assert_eq!(pane.folder_names.len(), crate::sftp::MAX_FOLDER_NAMES);
    assert_eq!(pane.folder_names[0].folder.text(), "/f4");
    assert_eq!(pane.folder_names[15].serial, 20);
}

#[test]
fn a_failed_window_reads_local_folder_names_on_a_thread_of_its_own() {
    let folder = std::env::temp_dir().join(format!(
        "penssh-fake-names-{}",
        crate::profiles::new_id(&[])
    ));
    std::fs::create_dir_all(folder.join("Beta")).unwrap();
    std::fs::create_dir_all(folder.join("alpha")).unwrap();
    std::fs::write(folder.join("file.txt"), "x").unwrap();
    let (sender, woken) = std::sync::mpsc::channel();
    let sender = std::sync::Mutex::new(sender);
    let notify: crate::agent::Notify = Arc::new(move || {
        let _ = sender.lock().unwrap().send(());
    });
    let mut handle = SftpHandle::failed("web-01", "No such host.", None, Some(notify));
    let asked = Folder::from_local_path(&folder).unwrap();
    handle.send(SftpCommand::ListFolders {
        side: Side::Local,
        folder: asked.clone(),
    });
    woken
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("the window is woken after the read");
    let answers = handle.snapshot().local.folder_names;
    assert_eq!(answers.len(), 1);
    assert_eq!(answers[0].folder, asked);
    assert_eq!(
        answers[0].names.as_deref(),
        Some(&vec!["alpha".to_owned(), "Beta".to_owned()])
    );
    // Its remote pane has no folders, at once.
    handle.send(SftpCommand::ListFolders {
        side: Side::Remote,
        folder: Folder::from_remote_path("/"),
    });
    assert_eq!(handle.snapshot().remote.folder_names[0].names, None);
    let _ = std::fs::remove_dir_all(&folder);
}

#[test]
fn the_fixture_window_answers_the_queue_commands_in_memory() {
    let mut handle = SftpHandle::fixtures("web-01");
    assert!(handle.snapshot().queue.is_empty());
    assert_eq!(handle.snapshot().queue_summary, None);
    handle.send(SftpCommand::Upload {
        paths: vec![
            PathBuf::from(r"D:\Photos\2026\Holiday"),
            PathBuf::from(r"D:\Photos\2026\IMG_20261124_181502.jpg"),
        ],
        to: Folder::from_remote_path("/var/www/shop"),
        remove_sources: false,
    });
    let snapshot = handle.snapshot();
    let names: Vec<&str> = snapshot.queue.iter().map(|row| row.name.as_str()).collect();
    assert_eq!(names, ["Holiday/", "IMG_20261124_181502.jpg"]);
    assert!(snapshot.queue.iter().all(|row| row.icon == RowIcon::Upload));
    assert!(
        snapshot
            .queue
            .iter()
            .all(|row| row.state == RowState::Waiting)
    );
    assert_eq!(
        snapshot.queue_summary.map(|summary| summary.counts),
        Some("Counting files… · 1 file found".to_owned())
    );
    assert_eq!(snapshot.busy.waiting, 2);
    assert_eq!(
        snapshot.log.last().map(|line| line.text.as_str()),
        Some("Upload 2 files to /var/www/shop")
    );

    // The screens' rows and question, then the header and row buttons.
    handle.edit_fixed(|snapshot| {
        let (rows, summary) = fixtures::queue_2_1b(false);
        snapshot.queue = Arc::new(rows);
        snapshot.queue_summary = Some(summary);
        snapshot.file_exists = Some(fixtures::file_exists_question(Direction::Upload));
    });
    handle.send(SftpCommand::RetryFailed);
    let snapshot = handle.snapshot();
    assert!(
        snapshot
            .queue
            .iter()
            .all(|row| row.state != RowState::Failed)
    );
    assert_eq!(snapshot.queue[3].status, "Waiting");
    assert!(snapshot.queue[3].note.is_empty());
    handle.send(SftpCommand::ClearFinished);
    assert_eq!(handle.snapshot().queue.len(), 4);
    // A stale answer leaves the question; the right one closes it.
    handle.send(SftpCommand::AnswerFileExists {
        serial: 99,
        answer: ClashAnswer::Skip,
        same_for_others: false,
    });
    assert!(handle.snapshot().file_exists.is_some());
    // Cancel upload in the dialog cancels the question's row.
    handle.send(SftpCommand::CancelRow { row: 4 });
    let snapshot = handle.snapshot();
    assert_eq!(snapshot.queue.len(), 3);
    assert!(snapshot.queue.iter().all(|row| row.id != 4));
    assert!(snapshot.file_exists.is_none());
    assert_eq!(
        snapshot.log.last().map(|line| line.text.as_str()),
        Some("Cancelled IMG_20261124_181744.jpg")
    );
    handle.send(SftpCommand::Download {
        from: Folder::from_remote_path("/var/www/shop"),
        names: vec!["config.php".to_owned()],
        to: Folder::local("D:", vec!["Photos".to_owned(), "2026".to_owned()]),
        remove_sources: false,
    });
    let snapshot = handle.snapshot();
    let last = snapshot
        .queue
        .last()
        .map(|row| (row.icon, row.name.clone()));
    assert_eq!(last, Some((RowIcon::Download, "config.php".to_owned())));
}

#[test]
fn the_fixture_window_changes_permissions_in_memory() {
    use crate::sftp::permissions::{ModeChange, Scope, boxes_of_mode};
    let mut handle = SftpHandle::fixtures("web-01");
    let shop = Folder::from_remote_path("/var/www/shop");
    let mode_of = |handle: &SftpHandle, name: &str| {
        handle.snapshot().remote.listing.and_then(|listing| {
            listing
                .entries
                .iter()
                .find(|entry| entry.name == name)
                .and_then(|entry| entry.permissions)
        })
    };
    handle.send(SftpCommand::ChangePermissions {
        folder: shop.clone(),
        names: vec!["index.php".to_owned()],
        change: ModeChange::from_boxes(&boxes_of_mode(0o640)),
        recursive: None,
    });
    assert_eq!(mode_of(&handle, "index.php"), Some(0o640));
    assert_eq!(
        handle.snapshot().log.last().map(|line| line.text.clone()),
        Some("Changed the permissions of index.php to rw-r-----.".to_owned())
    );
    // A link is skipped; only the files inside the folder change.
    handle.send(SftpCommand::ChangePermissions {
        folder: shop,
        names: vec!["uploads".to_owned(), "current".to_owned()],
        change: ModeChange {
            set: 0,
            clear: 0o004,
        },
        recursive: Some(Scope::OnlyFiles),
    });
    assert_eq!(mode_of(&handle, "uploads"), Some(0o775));
    assert_eq!(mode_of(&handle, "current"), Some(0o777));
    let log: Vec<String> = handle
        .snapshot()
        .log
        .iter()
        .rev()
        .take(2)
        .map(|line| line.text.clone())
        .collect();
    assert_eq!(
        log,
        [
            "Changed the permissions of 2 items in /var/www/shop.",
            "Skipped the link current: the permissions of links are not changed."
        ]
    );
    handle.send(SftpCommand::List {
        side: Side::Remote,
        folder: Folder::from_remote_path("/var/www/shop/uploads"),
        kind: crate::sftp::ListKind::Open,
    });
    let uploads = handle.snapshot().remote.listing.unwrap();
    assert!(
        uploads
            .entries
            .iter()
            .all(|entry| entry.permissions == Some(0o640))
    );
}

#[test]
fn the_fixture_window_opens_and_stops_remote_files_in_memory() {
    let mut handle = SftpHandle::fixtures("web-01");
    let shop = Folder::from_remote_path("/var/www/shop");
    handle.send(SftpCommand::OpenRemote {
        folder: shop.clone(),
        name: "config.php".to_owned(),
    });
    let snapshot = handle.snapshot();
    let row = snapshot.queue.last().unwrap().clone();
    assert_eq!(row.icon, RowIcon::Edit);
    assert_eq!(row.state, RowState::Editing);
    assert_eq!(row.status, "Watching");
    assert_eq!(row.note, "open for editing, saves are uploaded");
    assert_eq!(snapshot.busy.editing, vec!["config.php".to_owned()]);
    assert_eq!(
        snapshot.log.last().map(|line| line.text.as_str()),
        Some("Opened /var/www/shop/config.php for editing")
    );
    // The same path again keeps its one row.
    handle.send(SftpCommand::OpenRemote {
        folder: shop,
        name: "config.php".to_owned(),
    });
    assert_eq!(handle.snapshot().queue.len(), snapshot.queue.len());
    handle.edit_fixed(|snapshot| snapshot.edit_changed = Some(fixtures::edit_changed_question()));
    handle.send(SftpCommand::AnswerEditChanged {
        serial: 99,
        answer: crate::transfer::edit::EditAnswer::KeepBoth,
    });
    assert!(handle.snapshot().edit_changed.is_some(), "a stale answer");
    handle.send(SftpCommand::StopEditing { row: row.id });
    let snapshot = handle.snapshot();
    assert!(
        snapshot
            .queue
            .iter()
            .all(|candidate| candidate.id != row.id)
    );
    assert!(snapshot.busy.editing.is_empty());
    assert!(
        snapshot.edit_changed.is_none(),
        "its question goes with the row"
    );
    assert_eq!(
        snapshot.log.last().map(|line| line.text.as_str()),
        Some("Stopped editing /var/www/shop/config.php")
    );
    // A local fixture file is not on this PC: nothing starts and nothing fails.
    handle.send(SftpCommand::OpenLocal {
        path: PathBuf::from(r"D:\Photos\2026\IMG_1.jpg"),
    });
    assert!(handle.snapshot().error.is_none());
}

#[test]
fn the_fixture_window_compresses_and_extracts_in_memory() {
    let mut handle = SftpHandle::fixtures("web-01");
    assert_eq!(
        handle.snapshot().archive_tools,
        ArchiveTools::Found(ToolSet::all()),
        "the fixture server has every tool"
    );
    let photos = Folder::local("D:", vec!["Photos".to_owned(), "2026".to_owned()]);
    handle.send(SftpCommand::Compress {
        side: Side::Local,
        folder: photos,
        names: vec!["Holiday".to_owned()],
        archive: "Holiday.zip".to_owned(),
    });
    let snapshot = handle.snapshot();
    let row = snapshot.queue.last().cloned().unwrap();
    assert_eq!(row.icon, RowIcon::Archive);
    assert_eq!(row.state, RowState::Running);
    assert_eq!(row.name, "Compress to Holiday.zip");
    assert_eq!(row.status, "Compressing…");
    assert_eq!(row.buttons, vec![RowButton::Cancel]);
    assert_eq!(snapshot.busy.archives, 1);
    assert_eq!(
        snapshot.log.last().map(|line| line.text.as_str()),
        Some(r"Compress Holiday/ in D:\Photos\2026 to Holiday.zip")
    );
    // The next command ends it Done, with the archive selected.
    handle.send(SftpCommand::Drives);
    let snapshot = handle.snapshot();
    let row = snapshot.queue.last().cloned().unwrap();
    assert_eq!(row.state, RowState::Done);
    assert_eq!(row.name, "Compress to Holiday.zip (1 file)");
    assert!(row.buttons.is_empty());
    assert_eq!(snapshot.busy.archives, 0);
    let listing = snapshot.local.listing.clone().unwrap();
    assert_eq!(listing.select.as_deref(), Some("Holiday.zip"));
    assert!(
        listing
            .entries
            .iter()
            .any(|entry| entry.name == "Holiday.zip")
    );
    assert!(
        snapshot
            .log
            .iter()
            .any(|line| line.text.starts_with("Done Holiday.zip in 1 s (1 file, "))
    );

    // Extract to… a new folder on the server: a hatched row that ends Done and makes the folder.
    let shop = Folder::from_remote_path("/var/www/shop");
    handle.send(SftpCommand::Extract {
        side: Side::Remote,
        folder: shop.clone(),
        names: vec!["site.zip".to_owned()],
        into: Some(Folder::from_remote_path("/var/www/shop/site")),
    });
    let snapshot = handle.snapshot();
    let row = snapshot.queue.last().cloned().unwrap();
    assert_eq!(row.name, "Extract site.zip");
    assert_eq!(row.note, "on the server");
    assert!(row.hatched);
    assert_eq!(row.status, "Extracting…");
    assert_eq!(
        snapshot.log.last().map(|line| line.text.as_str()),
        Some("Extract site.zip to /var/www/shop/site")
    );
    // Cancel on the running row removes it instead of ending it.
    handle.send(SftpCommand::CancelRow { row: row.id });
    let snapshot = handle.snapshot();
    assert!(
        snapshot
            .queue
            .iter()
            .all(|candidate| candidate.id != row.id)
    );
    handle.send(SftpCommand::Extract {
        side: Side::Remote,
        folder: shop,
        names: vec!["site.zip".to_owned()],
        into: Some(Folder::from_remote_path("/var/www/shop/site")),
    });
    handle.send(SftpCommand::ClearLog);
    let snapshot = handle.snapshot();
    let row = snapshot.queue.last().cloned().unwrap();
    assert_eq!(row.state, RowState::Done);
    assert!(!row.hatched);
    let listing = snapshot.remote.listing.unwrap();
    assert!(
        listing
            .entries
            .iter()
            .any(|entry| entry.name == "site" && entry.opens_as_folder())
    );
    // Retry of a failed archive row puts it back with Cancel only.
    handle.edit_fixed(|snapshot| {
        let (rows, summary) = fixtures::queue_2_19();
        snapshot.queue = Arc::new(rows);
        snapshot.queue_summary = Some(summary);
    });
    // Pause all leaves the archive rows alone and pauses the upload.
    handle.send(SftpCommand::PauseAll);
    let snapshot = handle.snapshot();
    assert_eq!(snapshot.queue[0].state, RowState::Running);
    assert_eq!(snapshot.queue[1].state, RowState::Running);
    assert_eq!(snapshot.queue[4].state, RowState::Paused);
    handle.send(SftpCommand::RetryRow { row: 4 });
    let snapshot = handle.snapshot();
    assert_eq!(snapshot.queue[3].state, RowState::Waiting);
    assert_eq!(snapshot.queue[3].buttons, vec![RowButton::Cancel]);
}

#[test]
fn add_log_puts_a_line_in_the_log_with_its_level() {
    let mut handle = SftpHandle::fixtures("web-01");
    let before = handle.snapshot().log.len();
    handle.send(SftpCommand::AddLog {
        level: crate::ssh::LogLevel::Error,
        text: "Could not open a terminal: Windows Terminal was not found.".to_owned(),
    });
    let snapshot = handle.snapshot();
    assert_eq!(snapshot.log.len(), before + 1);
    let line = snapshot.log.last().unwrap();
    assert_eq!(line.level, crate::ssh::LogLevel::Error);
    assert_eq!(
        line.text,
        "Could not open a terminal: Windows Terminal was not found."
    );
}

#[test]
fn the_fixture_window_answers_a_paste_in_memory() {
    use crate::paste::{ClashChoice, PasteItems};
    let mut handle = SftpHandle::fixtures("web-01");
    let photos = Folder::local("D:", vec!["Photos".to_owned(), "2026".to_owned()]);
    // A copy into its own folder takes a free name and leaves a Done copy row.
    handle.send(SftpCommand::Paste {
        side: Side::Local,
        to: photos.clone(),
        items: PasteItems::Local(vec![PathBuf::from(
            r"D:\Photos\2026\IMG_20261124_181502.jpg",
        )]),
        cut: false,
        clash: ClashChoice::KeepBoth,
    });
    let snapshot = handle.snapshot();
    let listing = snapshot.local.listing.as_ref().expect("listed again");
    assert!(
        listing
            .entries
            .iter()
            .any(|entry| entry.name == "IMG_20261124_181502 (1).jpg")
    );
    let row = snapshot.queue.last().expect("a copy row");
    assert_eq!(row.icon, RowIcon::Copy);
    assert_eq!(row.state, RowState::Done);
    assert_eq!(row.note, "pasted as IMG_20261124_181502 (1).jpg");
    // A cut of a server item into another folder moves it at once, with no row.
    let shop = Folder::from_remote_path("/var/www/shop");
    handle.send(SftpCommand::Paste {
        side: Side::Remote,
        to: Folder::from_remote_path("/var/www/shop/uploads"),
        items: PasteItems::Remote {
            folder: shop.clone(),
            names: vec!["index.php".to_owned()],
        },
        cut: true,
        clash: ClashChoice::KeepBoth,
    });
    let snapshot = handle.snapshot();
    let remote = snapshot.remote.listing.as_ref().expect("the shop listing");
    assert_eq!(remote.folder, shop);
    assert!(!remote.entries.iter().any(|entry| entry.name == "index.php"));
    assert_eq!(snapshot.queue.len(), 1);
    assert_eq!(
        snapshot.log.last().map(|line| line.text.as_str()),
        Some("Moved index.php to /var/www/shop/uploads")
    );
    // A cut pasted into the other pane is a download whose sources go when done.
    handle.send(SftpCommand::Paste {
        side: Side::Local,
        to: photos,
        items: PasteItems::Remote {
            folder: shop,
            names: vec!["robots.txt".to_owned()],
        },
        cut: true,
        clash: ClashChoice::KeepBoth,
    });
    let snapshot = handle.snapshot();
    let row = snapshot.queue.last().expect("a download row");
    assert_eq!(row.icon, RowIcon::Download);
    assert_eq!(row.note, "moved: removed from the server when done");
}

/// The fixture remote pane's entry names.
///
/// @param handle the window.
/// @return the names in the listing.
fn remote_names(handle: &SftpHandle) -> Vec<String> {
    handle
        .snapshot()
        .remote
        .listing
        .as_ref()
        .map(|listing| {
            listing
                .entries
                .iter()
                .map(|entry| entry.name.clone())
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn the_fixture_window_deletes_a_remote_folder_as_a_row_and_a_file_at_once() {
    let mut handle = SftpHandle::fixtures("web-01");
    let shop = Folder::from_remote_path("/var/www/shop");
    let file = handle
        .snapshot()
        .remote
        .listing
        .as_ref()
        .and_then(|listing| {
            listing
                .entries
                .iter()
                .find(|entry| entry.kind == crate::entry::EntryKind::File)
                .map(|entry| entry.name.clone())
        })
        .unwrap();
    handle.send(SftpCommand::Delete {
        side: Side::Remote,
        folder: shop.clone(),
        names: vec![file.clone()],
    });
    assert!(
        handle
            .snapshot()
            .queue
            .iter()
            .all(|row| row.icon != RowIcon::Delete)
    );
    assert!(
        !remote_names(&handle).contains(&file),
        "a file goes at once"
    );

    handle.send(SftpCommand::Delete {
        side: Side::Remote,
        folder: shop.clone(),
        names: vec!["logs".to_owned()],
    });
    let snapshot = handle.snapshot();
    let row = snapshot.queue.last().cloned().unwrap();
    assert_eq!(row.icon, RowIcon::Delete);
    assert_eq!(row.state, RowState::Running);
    assert_eq!(row.name, "Delete logs/ in /var/www/shop");
    assert_eq!(row.buttons, vec![RowButton::Cancel]);
    assert!(row.hatched);
    assert_eq!(snapshot.busy.archives, 1);
    assert!(remote_names(&handle).contains(&"logs".to_owned()));
    handle.send(SftpCommand::Drives);
    let snapshot = handle.snapshot();
    let row = snapshot.queue.last().cloned().unwrap();
    assert_eq!(row.state, RowState::Done);
    assert_eq!(row.name, "Delete logs/ in /var/www/shop (1 item)");
    assert!(!remote_names(&handle).contains(&"logs".to_owned()));
    assert_eq!(
        snapshot.log.last().map(|line| line.text.as_str()),
        Some("Done deleting logs/ in /var/www/shop in 1 s (1 item)")
    );

    handle.send(SftpCommand::Delete {
        side: Side::Remote,
        folder: shop,
        names: vec!["uploads".to_owned()],
    });
    let id = handle.snapshot().queue.last().unwrap().id;
    handle.send(SftpCommand::CancelRow { row: id });
    let row = handle.snapshot().queue.last().cloned().unwrap();
    assert_eq!(row.state, RowState::Cancelled);
    assert!(row.buttons.is_empty());
    handle.send(SftpCommand::Drives);
    assert_eq!(
        handle.snapshot().queue.last().unwrap().state,
        RowState::Cancelled
    );
    assert!(remote_names(&handle).contains(&"uploads".to_owned()));
    handle.send(SftpCommand::RetryFailed);
    handle.send(SftpCommand::ClearFinished);
    assert!(
        handle
            .snapshot()
            .queue
            .iter()
            .all(|row| row.icon != RowIcon::Delete)
    );
}
