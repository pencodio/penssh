//! Unit tests of this module.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use super::{
    CopyFacts, EditAnswer, Edits, InstanceFolder, RemoteFacts, Watch, clean_temp_root,
    new_copy_folder, read_copy,
};
use crate::sftp::Folder;
use crate::transfer::queue::{RowButton, RowIcon, RowState};

/// A temporary folder for one test.
///
/// @param name the test's name.
/// @return the folder, created empty.
fn temp_folder(name: &str) -> PathBuf {
    let folder = std::env::temp_dir().join(format!(
        "penssh-edit-test-{name}-{}",
        crate::profiles::new_id(&[])
    ));
    std::fs::create_dir_all(&folder).unwrap();
    folder
}

/// Sets a file's modified time.
///
/// @param path the file.
/// @param seconds seconds since 1970.
fn set_time(path: &Path, seconds: u64) {
    let file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
    file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(seconds))
        .unwrap();
}

#[test]
fn the_watch_uploads_a_save_once_it_stays_the_same_for_a_second() {
    let folder = temp_folder("watch");
    let copy = folder.join("config.php");
    std::fs::write(&copy, b"<?php // first").unwrap();
    set_time(&copy, 1_700_000_000);
    let start = Instant::now();
    let (known, readable) = read_copy(&copy).unwrap();
    assert!(readable);
    let mut watch = Watch::new(known);
    let look = |watch: &mut Watch, after: u64| {
        let (facts, readable) = read_copy(&copy).unwrap();
        watch.look(Some(facts), readable, start + Duration::from_millis(after))
    };
    assert_eq!(look(&mut watch, 1_000), None, "nothing changed");
    // A save: the size and time change.
    std::fs::write(&copy, b"<?php // second save").unwrap();
    set_time(&copy, 1_700_000_100);
    assert_eq!(
        look(&mut watch, 2_000),
        None,
        "just changed: not stable yet"
    );
    assert_eq!(
        look(&mut watch, 2_500),
        None,
        "stable for only half a second"
    );
    let save = look(&mut watch, 3_000).expect("stable for a second: upload");
    assert_eq!(save.size, 20);
    assert_eq!(save.modified_seconds(), Some(1_700_000_100));
    assert_eq!(
        look(&mut watch, 4_000),
        None,
        "the same save is uploaded once"
    );
    // Another save that changes again before it settles waits for the last change.
    std::fs::write(&copy, b"<?php // third").unwrap();
    set_time(&copy, 1_700_000_200);
    assert_eq!(look(&mut watch, 5_000), None);
    std::fs::write(&copy, b"<?php // fourth!").unwrap();
    set_time(&copy, 1_700_000_201);
    assert_eq!(
        look(&mut watch, 6_000),
        None,
        "changed again: the second starts over"
    );
    assert!(look(&mut watch, 7_000).is_some());
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn the_watch_waits_while_the_copy_is_locked_or_gone() {
    let start = Instant::now();
    let known = CopyFacts {
        size: 10,
        modified: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(100)),
    };
    let saved = CopyFacts {
        size: 12,
        modified: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(200)),
    };
    let mut watch = Watch::new(known);
    assert_eq!(watch.look(Some(saved), false, start), None);
    assert_eq!(
        watch.look(Some(saved), false, start + Duration::from_secs(2)),
        None,
        "an app still holds the copy"
    );
    assert_eq!(
        watch.look(None, false, start + Duration::from_secs(3)),
        None,
        "the copy cannot be read"
    );
    assert_eq!(
        watch.look(Some(saved), true, start + Duration::from_secs(4)),
        None,
        "seen again after a gap: the second starts over"
    );
    assert_eq!(
        watch.look(Some(saved), true, start + Duration::from_secs(5)),
        Some(saved)
    );
}

/// Ends an instance the way a crash does: its lock is let go, its folder and lock file stay.
///
/// @param instance the instance.
fn crash(mut instance: InstanceFolder) {
    drop(instance.lock.take());
}

#[test]
fn the_clean_up_keeps_running_instances_and_removes_dead_ones_and_strays() {
    let root = temp_folder("clean");
    let own = InstanceFolder::claim(&root).unwrap();
    assert!(own.name().starts_with("instance-"));
    let own_copy = new_copy_folder(own.folder());
    std::fs::create_dir_all(&own_copy).unwrap();
    std::fs::write(own_copy.join("config.php"), b"x").unwrap();
    // A second PenSSH that still runs: its lock is held.
    let running = InstanceFolder::claim(&root).unwrap();
    std::fs::write(running.folder().join("notes.txt"), b"y").unwrap();
    // A PenSSH that crashed: its lock file is there but nobody holds it.
    let dead = InstanceFolder::claim(&root).unwrap();
    let dead_folder = dead.folder().to_path_buf();
    let dead_lock = root.join(format!("{}.lock", dead.name()));
    std::fs::write(dead_folder.join("report.xlsx"), b"z").unwrap();
    crash(dead);
    assert!(dead_folder.exists() && dead_lock.exists());
    // A folder of the old layout, a stray file, and an instance folder without its lock
    // file (the lock is made first, so this one is left over).
    let old_layout = new_copy_folder(&root);
    std::fs::create_dir_all(&old_layout).unwrap();
    std::fs::write(old_layout.join("report.xlsx"), b"z").unwrap();
    std::fs::write(root.join("stray.txt"), b"z").unwrap();
    let unlocked = root.join("instance-0123456789abcdef");
    std::fs::create_dir_all(&unlocked).unwrap();

    assert_eq!(clean_temp_root(&root, &own.name()), 0);
    assert!(own_copy.join("config.php").exists(), "the own folder stays");
    assert!(
        running.folder().join("notes.txt").exists(),
        "a running instance keeps its folder"
    );
    assert!(!dead_folder.exists(), "a dead instance's folder goes");
    assert!(!dead_lock.exists());
    assert!(!old_layout.exists());
    assert!(!root.join("stray.txt").exists());
    assert!(!unlocked.exists());

    // The running instance's own clean-up never touches the first one's folder either.
    assert_eq!(clean_temp_root(&root, &running.name()), 0);
    assert!(own_copy.join("config.php").exists());

    // A normal exit deletes an instance's folder and lock file.
    let own_folder = own.folder().to_path_buf();
    let own_lock = root.join(format!("{}.lock", own.name()));
    drop(own);
    assert!(!own_folder.exists() && !own_lock.exists());
    drop(running);
    assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
    assert_eq!(clean_temp_root(&root.join("missing"), "x"), 0);
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_copy_its_app_still_holds_stays_until_a_later_start() {
    use std::os::windows::fs::OpenOptionsExt;
    let root = temp_folder("held");
    let own = InstanceFolder::claim(&root).unwrap();
    let dead = InstanceFolder::claim(&root).unwrap();
    let held_path = dead.folder().join("report.xlsx");
    std::fs::write(&held_path, b"y").unwrap();
    crash(dead);
    {
        // An app that still holds the copy without sharing delete.
        let _held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&held_path)
            .unwrap();
        assert_eq!(clean_temp_root(&root, &own.name()), 1);
        assert!(held_path.exists());
    }
    // Its lock file went with the first try; the folder is left over and goes now.
    assert_eq!(clean_temp_root(&root, &own.name()), 0);
    assert!(!held_path.exists());
    drop(own);
    std::fs::remove_dir_all(&root).unwrap();
}

/// An opened file that finished downloading.
///
/// @return the list with row 7 open on `/var/www/shop/config.php`.
fn opened() -> (Edits, Instant) {
    let mut edits = Edits::new();
    let folder = Folder::from_remote_path("/var/www/shop");
    edits.add(
        7,
        &folder,
        "config.php",
        PathBuf::from(r"C:\temp\0123456789abcdef"),
    );
    assert_eq!(edits.start_downloads(), vec![7]);
    assert!(edits.start_downloads().is_empty(), "started once");
    assert!(edits.opened(7, server(3_482, 1_000), copy(3_482, 1_000)));
    (edits, Instant::now())
}

/// The server's file.
fn server(size: u64, modified: i64) -> RemoteFacts {
    RemoteFacts {
        size,
        modified: Some(modified),
    }
}

/// The copy on this PC.
fn copy(size: u64, modified: u64) -> CopyFacts {
    CopyFacts {
        size,
        modified: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(modified)),
    }
}

/// Lets the watch see a save of the copy.
fn save(edits: &mut Edits, start: Instant, facts: CopyFacts) {
    assert!(!edits.looked(7, Some(facts), true, start));
    assert!(edits.looked(7, Some(facts), true, start + Duration::from_secs(1)));
}

#[test]
fn an_editing_row_shows_opening_watching_and_saved() {
    let mut edits = Edits::new();
    edits.add(
        3,
        &Folder::from_remote_path("/var/www/shop"),
        "config.php",
        PathBuf::from(r"C:\temp\0123456789abcdef"),
    );
    let row = edits.views(true).remove(0);
    assert_eq!(row.state, RowState::Editing);
    assert_eq!(row.icon, RowIcon::Edit);
    assert_eq!(row.status, "Opening…");
    assert_eq!(row.note, "open for editing, saves are uploaded");
    assert_eq!(row.buttons, vec![RowButton::Stop]);
    assert_eq!(edits.views(false).remove(0).status, "Paused");
    edits.start_downloads();
    edits.set_size(3, 1_000);
    edits.rows()[0]
        .progress
        .store(250, std::sync::atomic::Ordering::Relaxed);
    let row = edits.views(true).remove(0);
    assert!((row.progress - 0.25).abs() < 0.001, "the download progress");
    assert_eq!(row.size, "1000 B");
    edits.download_stopped(3);
    assert_eq!(
        edits.start_downloads(),
        vec![3],
        "downloads again after a stop"
    );
    assert!(edits.opened(3, server(1_000, 5), copy(1_000, 5)));
    assert!(edits.rows()[0].is_open());
    assert_eq!(
        edits.rows()[0].copy(),
        PathBuf::from(r"C:\temp\0123456789abcdef\config.php")
    );
    let row = edits.views(true).remove(0);
    assert_eq!(row.status, "Watching");
    assert!((row.progress - 1.0).abs() < f32::EPSILON);
    assert_eq!(edits.find_path("/var/www/shop/config.php").unwrap().id, 3);
    assert!(edits.find_path("/var/www/shop/other.php").is_none());
}

#[test]
fn an_unchanged_server_file_gets_the_save_and_remembers_it() {
    let (mut edits, start) = opened();
    save(&mut edits, start, copy(3_500, 2_000));
    assert_eq!(
        edits.views(false)[0].status,
        "Paused",
        "waits for the connection"
    );
    let checks = edits.start_checks();
    assert_eq!(checks, vec![(7, "/var/www/shop/config.php".to_owned())]);
    assert!(edits.start_checks().is_empty(), "checked once");
    assert_eq!(edits.views(true)[0].status, "Saving…");
    assert!(edits.unchanged(7, Some(server(3_482, 1_000))));
    let upload = edits.upload_original(7).unwrap();
    assert!(upload.original);
    assert_eq!(upload.name, "config.php");
    assert_eq!(upload.folder, "/var/www/shop");
    assert_eq!(upload.facts.size, 3_500);
    edits.save_ended(7, upload.facts, Ok(Some(server(3_500, 2_000))), "12:47");
    assert_eq!(edits.views(true)[0].status, "Saved 12:47");
    // The next save compares with the uploaded file.
    save(
        &mut edits,
        start + Duration::from_secs(5),
        copy(3_600, 3_000),
    );
    edits.start_checks();
    assert!(edits.unchanged(7, Some(server(3_500, 2_000))));
    assert!(!edits.unchanged(7, Some(server(3_482, 1_000))));
}

#[test]
fn a_server_change_asks_and_only_an_upload_to_the_original_is_remembered() {
    let (mut edits, start) = opened();
    save(&mut edits, start, copy(3_400, 2_000));
    edits.start_checks();
    assert!(!edits.unchanged(7, Some(server(3_600, 1_500))));
    edits.ask(7, Some(server(3_600, 1_500)), "config (1).php".to_owned());
    let question = edits.question().unwrap();
    assert_eq!(question.row, 7);
    assert_eq!(question.name, "config.php");
    assert_eq!(question.folder, "/var/www/shop");
    assert_eq!(question.server, Some(server(3_600, 1_500)));
    assert_eq!(question.copy_size, 3_400);
    assert_eq!(question.copy_modified, Some(2_000));
    assert_eq!(edits.views(true)[0].status, "Asking…");
    assert!(
        edits
            .answer(question.serial + 1, EditAnswer::Overwrite)
            .is_none(),
        "stale"
    );
    // Keep both uploads under the free name and does not update what is remembered.
    let upload = edits.answer(question.serial, EditAnswer::KeepBoth).unwrap();
    assert!(!upload.original);
    assert_eq!(upload.name, "config (1).php");
    assert!(edits.question().is_none());
    edits.save_ended(7, upload.facts, Ok(None), "12:48");
    save(
        &mut edits,
        start + Duration::from_secs(5),
        copy(3_450, 2_100),
    );
    edits.start_checks();
    assert!(
        !edits.unchanged(7, Some(server(3_600, 1_500))),
        "after Keep both the next save asks again"
    );
    // Don't upload this save leaves everything as it was.
    edits.ask(7, Some(server(3_600, 1_500)), "config (2).php".to_owned());
    let question = edits.question().unwrap();
    assert!(
        edits
            .answer(question.serial, EditAnswer::DontUpload)
            .is_none()
    );
    assert_eq!(edits.views(true)[0].status, "Saved 12:48");
    assert!(edits.start_checks().is_empty(), "the save is left out");
    save(
        &mut edits,
        start + Duration::from_secs(10),
        copy(3_460, 2_200),
    );
    edits.start_checks();
    assert!(
        !edits.unchanged(7, Some(server(3_600, 1_500))),
        "asks again"
    );
    // Overwrite goes to the original path and is remembered.
    edits.ask(7, None, "config (2).php".to_owned());
    let question = edits.question().unwrap();
    assert_eq!(question.server, None, "deleted on the server");
    let upload = edits
        .answer(question.serial, EditAnswer::Overwrite)
        .unwrap();
    assert!(upload.original);
    edits.save_ended(7, upload.facts, Ok(Some(server(3_460, 2_200))), "12:50");
    save(
        &mut edits,
        start + Duration::from_secs(15),
        copy(3_470, 2_300),
    );
    edits.start_checks();
    assert!(edits.unchanged(7, Some(server(3_460, 2_200))));
}

#[test]
fn a_failed_upload_and_a_lost_connection_show_on_the_row() {
    let (mut edits, start) = opened();
    save(&mut edits, start, copy(3_400, 2_000));
    edits.start_checks();
    edits.upload_original(7).unwrap();
    edits.save_stopped(7);
    assert_eq!(edits.views(false)[0].status, "Paused", "the save waits");
    assert_eq!(
        edits.start_checks().len(),
        1,
        "checked again after reconnecting"
    );
    edits.ask(7, Some(server(1, 1)), "config (1).php".to_owned());
    edits.disconnected();
    assert!(edits.question().is_none(), "asked again after reconnecting");
    assert_eq!(edits.start_checks().len(), 1);
    let upload = edits.upload_original(7).unwrap();
    edits.save_ended(
        7,
        upload.facts,
        Err("Permission denied.".to_owned()),
        "12:47",
    );
    assert_eq!(edits.views(true)[0].status, "Not saved");
    assert!(edits.remove(7).is_some());
    assert!(edits.remove(7).is_none());
    assert!(edits.views(true).is_empty());
}

#[test]
fn a_save_made_during_an_upload_stays_and_goes_up_next() {
    let (mut edits, start) = opened();
    save(&mut edits, start, copy(3_500, 2_000));
    edits.start_checks();
    let first = edits.upload_original(7).unwrap();
    // The user saves again while the first save is on its way.
    save(
        &mut edits,
        start + Duration::from_secs(5),
        copy(3_600, 2_100),
    );
    assert!(edits.start_checks().is_empty(), "waits for the upload");
    edits.save_ended(7, first.facts, Ok(Some(server(3_500, 2_000))), "12:47");
    assert_eq!(edits.start_checks().len(), 1, "the newer save goes next");
    assert!(edits.unchanged(7, Some(server(3_500, 2_000))));
    let second = edits.upload_original(7).unwrap();
    assert_eq!(second.facts, copy(3_600, 2_100));
    // A failed upload keeps a newer save too.
    save(
        &mut edits,
        start + Duration::from_secs(10),
        copy(3_700, 2_200),
    );
    edits.save_ended(7, second.facts, Err("Permission denied.".to_owned()), "");
    assert_eq!(edits.start_checks().len(), 1);
}

#[test]
fn a_copy_that_changed_while_it_was_read_is_not_marked_saved() {
    let (mut edits, start) = opened();
    save(&mut edits, start, copy(3_500, 2_000));
    edits.start_checks();
    let upload = edits.upload_original(7).unwrap();
    // The server got a mix: it is remembered (our own write), the row is not saved, and
    // the watch still finds the newer save.
    edits.save_overtaken(7, upload.facts, Some(server(3_550, 2_000)));
    assert_eq!(edits.views(true)[0].status, "Watching");
    assert!(edits.start_checks().is_empty());
    save(
        &mut edits,
        start + Duration::from_secs(5),
        copy(3_600, 2_100),
    );
    assert_eq!(edits.start_checks().len(), 1);
    assert!(edits.unchanged(7, Some(server(3_550, 2_000))));
}

#[test]
fn a_save_made_while_the_question_is_open_replaces_the_one_asked_about() {
    let (mut edits, start) = opened();
    save(&mut edits, start, copy(3_400, 2_000));
    edits.start_checks();
    edits.ask(7, Some(server(3_600, 1_500)), "config (1).php".to_owned());
    let asked = edits.question().unwrap();
    save(
        &mut edits,
        start + Duration::from_secs(5),
        copy(3_450, 2_100),
    );
    let question = edits.question().unwrap();
    assert_ne!(question.serial, asked.serial, "asked again");
    assert_eq!(question.copy_size, 3_450);
    assert_eq!(question.copy_modified, Some(2_100));
    assert!(
        edits.answer(asked.serial, EditAnswer::DontUpload).is_none() && edits.question().is_some(),
        "an answer to the older question is ignored"
    );
    let upload = edits.answer(question.serial, EditAnswer::KeepBoth).unwrap();
    assert_eq!(upload.facts, copy(3_450, 2_100), "the newer save goes up");
}
