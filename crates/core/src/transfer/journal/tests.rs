//! Unit tests of this module.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use super::{
    Instances, Journal, JournalAnswer, JournalFile, JournalRow, OWN_INSTANCE_TESTS, Throttle,
    VERSION, Write, apply, check_row, drop_taken, forget_host, from_text, host_key, instance_of,
    left_over, new_window_path, profile_instances, release, take, to_text,
};
use crate::engine::Engine;
use crate::ssh::plan::HostRef;
use crate::transfer::edit::InstanceFolder;

/// What a test runs at one step of a take; None lets the step pass.
type TakeStep = Option<Box<dyn FnOnce()>>;

std::thread_local! {
    /// What runs at the next steps of a take on this thread, one entry per step.
    static TAKE_STEPS: std::cell::RefCell<std::collections::VecDeque<TakeStep>> =
        std::cell::RefCell::new(std::collections::VecDeque::new());
}

/// Runs what a test put between the steps of a take: after the name is marked in use,
/// and after the rename.
pub(super) fn between_take_steps() {
    let step = TAKE_STEPS.with(|steps| steps.borrow_mut().pop_front());
    if let Some(Some(action)) = step {
        action();
    }
}

/// Takes the journals of a host while a second window takes them at one step of the
/// first take.
///
/// @param step 0: after the first take marked its name; 1: after its rename.
/// @return the rows the first and the second window got.
fn take_twice_at(step: usize) -> (usize, usize) {
    let folder = temp_folder(&format!("take-race-{step}"));
    let root = temp_folder(&format!("take-race-{step}-root"));
    let instances = Instances {
        root: root.clone(),
        own: "instance-own".to_owned(),
    };
    std::fs::write(
        folder.join("instance-dead-w1.toml"),
        to_text(&journal("profile/ab12", 5)).unwrap(),
    )
    .unwrap();
    let second = std::rc::Rc::new(std::cell::RefCell::new(None));
    let kept = second.clone();
    let (second_folder, second_instances) = (folder.clone(), instances.clone());
    TAKE_STEPS.with(|steps| {
        let mut steps = steps.borrow_mut();
        for _ in 0..step {
            steps.push_back(None);
        }
        steps.push_back(Some(Box::new(move || {
            *kept.borrow_mut() = Some(take(&second_folder, &second_instances, "profile/ab12"));
        }) as Box<dyn FnOnce()>));
    });
    let first = take(&folder, &instances, "profile/ab12");
    TAKE_STEPS.with(|steps| steps.borrow_mut().clear());
    let second = second.borrow_mut().take().unwrap();
    let counts = (first.rows.len(), second.rows.len());
    drop(first);
    drop(second);
    std::fs::remove_dir_all(&folder).unwrap();
    std::fs::remove_dir_all(&root).unwrap();
    counts
}

#[test]
fn two_windows_taking_at_once_never_both_get_the_rows() {
    assert_eq!(
        take_twice_at(0),
        (0, 1),
        "the second window renamed it first; the first one's rename fails"
    );
    assert_eq!(
        take_twice_at(1),
        (1, 0),
        "the taken name is in use, so the second window leaves it"
    );
}

/// A journal of one upload row with a part file and an answer.
///
/// @param host the host key.
/// @param written the bytes in the part file.
/// @return the journal.
fn journal(host: &str, written: u64) -> Journal {
    Journal {
        version: VERSION,
        host: host.to_owned(),
        title: "web-01".to_owned(),
        rows: vec![JournalRow {
            upload: true,
            sources: vec![r"D:\Videos\big.mp4".to_owned()],
            drive: String::new(),
            folder: vec!["srv".to_owned()],
            kind: "file".to_owned(),
            name: "big.mp4".to_owned(),
            count: 0,
            paused: false,
            files: vec![JournalFile {
                relative: vec!["big.mp4".to_owned()],
                source: r"D:\Videos\big.mp4".to_owned(),
                destination: "/srv/big.mp4".to_owned(),
                size: 64_000_000,
                modified: Some(1_700_000_000),
                part: Some("/home/a/.penssh-tmp/0123456789abcdef.penssh-part".to_owned()),
                written,
                answer: Some(JournalAnswer {
                    existing_size: 10,
                    existing_modified: None,
                    overwrite: true,
                    name: "big.mp4".to_owned(),
                }),
                skipped: false,
            }],
            remove_sources: false,
        }],
    }
}

/// A new empty temporary folder.
///
/// @param what a word for its name.
/// @return the folder.
fn temp_folder(what: &str) -> PathBuf {
    let folder = std::env::temp_dir().join(format!(
        "penssh-journal-{what}-{}",
        crate::profiles::new_id(&[])
    ));
    std::fs::create_dir_all(&folder).unwrap();
    folder
}

#[test]
fn a_journal_is_written_and_read_back_with_its_version() {
    let journal = journal("profile/ab12", 1_000);
    let text = to_text(&journal).unwrap();
    assert_eq!(from_text(&text).unwrap(), journal);
    let newer = text.replace("version = 1", "version = 2");
    assert!(from_text(&newer).is_err(), "an unknown version is not read");
    assert!(from_text("rows = [").is_err());
    assert_eq!(
        host_key(&HostRef::Profile("ab12".to_owned())),
        "profile/ab12"
    );
    assert_eq!(
        host_key(&HostRef::ConfigHost("storage".to_owned())),
        "config/storage"
    );
}

#[test]
fn rows_the_writer_could_not_write_are_never_settled() {
    // A folder where the journal file should be: the write fails.
    let unwritable = journal("profile/ab12", 5);
    let folder = temp_folder("unwritable");
    let path = folder.join("instance-a-w1.toml");
    std::fs::create_dir_all(path.join("in-the-way")).unwrap();
    let mut throttle = Throttle::default();
    let write = throttle.decide(&unwritable, Instant::now(), true).unwrap();
    assert!(apply(&path, &write).is_err(), "the writer cannot write it");
    std::fs::remove_dir_all(&path).unwrap();
    throttle.failed(&write);
    assert!(
        !throttle.settled(&unwritable),
        "taken journals stay while their rows are not on disk"
    );
    // Rows that can be written are settled once written.
    let writable = journal("profile/ab12", 5);
    let mut throttle = Throttle::default();
    let write = throttle.decide(&writable, Instant::now(), true).unwrap();
    apply(&path, &write).unwrap();
    throttle.confirm(&write);
    assert!(throttle.settled(&writable));
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn the_throttle_writes_changes_at_once_and_bytes_every_2_s() {
    let start = Instant::now();
    let mut throttle = Throttle::default();
    let first = journal("profile/ab12", 1_000);
    let write = throttle.decide(&first, start, false).unwrap();
    assert!(matches!(write, Write::Save(_)));
    assert_eq!(throttle.decide(&first, start, false), None, "in flight");
    throttle.confirm(&write);
    assert!(throttle.settled(&first));
    assert_eq!(
        throttle.decide(&first, start, false),
        None,
        "nothing changed"
    );
    // Only bytes moved: not before 2 s, unless forced.
    let moved = journal("profile/ab12", 2_000);
    assert!(throttle.settled(&moved), "the rows on disk are the same");
    let soon = start + Duration::from_millis(500);
    assert_eq!(throttle.decide(&moved, soon, false), None);
    let write = throttle.decide(&moved, soon, true).unwrap();
    throttle.confirm(&write);
    let more = journal("profile/ab12", 3_000);
    assert_eq!(throttle.decide(&more, soon, false), None);
    let later = soon + Duration::from_secs(2);
    let write = throttle.decide(&more, later, false).unwrap();
    throttle.confirm(&write);
    // A row paused: written at once.
    let mut paused = more.clone();
    paused.rows[0].paused = true;
    assert!(!throttle.settled(&paused));
    let write = throttle.decide(&paused, later, false).unwrap();
    assert!(matches!(&write, Write::Save(kept) if kept.rows[0].paused));
    // The write failed: tried again, but not before 2 s.
    throttle.failed(&write);
    assert!(!throttle.settled(&paused));
    let retry = later + Duration::from_secs(2);
    assert_eq!(
        throttle.decide(&paused, retry, false),
        Some(write.clone()),
        "the failed write comes again"
    );
    throttle.confirm(&write);
    // No row left: the file goes, once.
    let mut empty = paused.clone();
    empty.rows.clear();
    let delete = throttle.decide(&empty, retry, false);
    assert_eq!(delete, Some(Write::Delete));
    throttle.confirm(&Write::Delete);
    assert_eq!(throttle.decide(&empty, retry, false), None);
    assert!(throttle.settled(&empty));
}

#[test]
fn journal_names_tell_their_instance() {
    assert_eq!(
        instance_of("instance-0f1e2d3c4b5a6978-w3.toml"),
        Some("instance-0f1e2d3c4b5a6978")
    );
    assert_eq!(instance_of("instance-0f-t12.toml"), Some("instance-0f"));
    assert_eq!(instance_of("instance-0f-w3.toml.broken"), None);
    assert_eq!(instance_of("instance-0f-x3.toml"), None);
    assert_eq!(instance_of("instance-0f-w.toml"), None);
}

#[test]
fn only_journals_of_processes_that_ended_or_closed_windows_are_taken() {
    let folder = temp_folder("take");
    let root = temp_folder("root");
    // A running process: its lock is held.
    let running = InstanceFolder::claim(&root).unwrap();
    let running_name = running.name();
    let own = Instances {
        root: root.clone(),
        own: "instance-own".to_owned(),
    };
    let text = |host: &str| to_text(&journal(host, 5)).unwrap();
    std::fs::write(folder.join("instance-dead-w1.toml"), text("profile/ab12")).unwrap();
    std::fs::write(folder.join("instance-dead-w2.toml"), text("config/other")).unwrap();
    std::fs::write(
        folder.join(format!("{running_name}-w1.toml")),
        text("profile/ab12"),
    )
    .unwrap();
    std::fs::write(folder.join("instance-dead-w3.toml"), "not toml [").unwrap();
    // This process: a window that is open, and one that closed.
    let open = new_window_path(&folder, "instance-own");
    std::fs::write(&open, text("profile/ab12")).unwrap();
    let closed = new_window_path(&folder, "instance-own");
    std::fs::write(&closed, text("profile/ab12")).unwrap();
    release(&closed);

    let lefts = left_over(&folder, &own);
    assert_eq!(lefts.len(), 2, "{lefts:?}");
    assert_eq!((lefts[0].host.as_str(), lefts[0].rows), ("profile/ab12", 2));
    assert_eq!((lefts[1].host.as_str(), lefts[1].rows), ("config/other", 1));
    assert!(folder.join("instance-dead-w3.toml.broken").exists());

    let taken = take(&folder, &own, "profile/ab12");
    assert_eq!(taken.rows.len(), 2);
    assert_eq!(taken.files.len(), 2);
    assert!(!folder.join("instance-dead-w1.toml").exists());
    assert!(!closed.exists());
    assert!(open.exists(), "an open window keeps its journal");
    assert!(folder.join(format!("{running_name}-w1.toml")).exists());
    assert!(folder.join("instance-dead-w2.toml").exists());
    // Taken files are this process's until dropped: nobody takes them again.
    assert!(take(&folder, &own, "profile/ab12").rows.is_empty());
    drop_taken(&taken.files);
    assert!(taken.files.iter().all(|file| !file.exists()));
    release(&open);
    drop(running);
    std::fs::remove_dir_all(&folder).unwrap();
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_deleted_profile_loses_its_journals_and_local_part_files() {
    let folder = temp_folder("forget");
    let root = temp_folder("forget-root");
    let instances = Instances {
        root: root.clone(),
        own: "instance-own".to_owned(),
    };
    let part = folder.join("big.mp4.penssh-part");
    std::fs::write(&part, b"half").unwrap();
    let mut download = journal("profile/ab12", 4);
    download.rows[0].upload = false;
    download.rows[0].files[0].part = Some(part.to_string_lossy().into_owned());
    let destination = crate::sftp::Folder::from_local_path(&folder).unwrap();
    download.rows[0].drive = destination.drive;
    download.rows[0].folder = destination.parts;
    std::fs::write(
        folder.join("instance-dead-w1.toml"),
        to_text(&download).unwrap(),
    )
    .unwrap();
    std::fs::write(
        folder.join("instance-dead-w2.toml"),
        to_text(&journal("profile/cd34", 4)).unwrap(),
    )
    .unwrap();
    forget_host(&folder, &instances, "profile/ab12");
    assert!(!folder.join("instance-dead-w1.toml").exists());
    assert!(!part.exists());
    assert!(folder.join("instance-dead-w2.toml").exists());
    std::fs::remove_dir_all(&folder).unwrap();
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn apply_writes_and_deletes_the_file() {
    let folder = temp_folder("apply");
    let path = folder.join("queue").join("instance-a-w1.toml");
    let kept = journal("profile/ab12", 5);
    apply(&path, &Write::Save(std::sync::Arc::new(kept.clone()))).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert_eq!(
        text,
        to_text(&kept).unwrap(),
        "the writer turns it into text"
    );
    assert_eq!(from_text(&text).unwrap(), kept);
    apply(&path, &Write::Delete).unwrap();
    assert!(!path.exists());
    apply(&path, &Write::Delete).unwrap();
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn only_part_files_where_penssh_puts_them_and_plain_names_pass_the_check() {
    let good = journal("profile/ab12", 5);
    assert_eq!(
        check_row(&good.rows[0]),
        Ok(()),
        "a part in the server temp folder"
    );
    let with_part = |part: &str| {
        let mut row = good.rows[0].clone();
        row.files[0].part = Some(part.to_owned());
        row
    };
    assert!(check_row(&with_part("/srv/.big.mp4.penssh-part")).is_ok());
    let mut download = with_part(r"D:\Down\big.mp4.penssh-part");
    download.upload = false;
    download.drive = "D:".to_owned();
    download.folder = vec!["Down".to_owned()];
    assert!(check_row(&download).is_ok());
    let mut kept_both = download.clone();
    kept_both.files[0].answer.as_mut().unwrap().name = "big (1).mp4".to_owned();
    kept_both.files[0].part = Some(r"D:\Down\big (1).mp4.penssh-part".to_owned());
    assert!(check_row(&kept_both).is_ok(), "the name an answer gave");

    let mut tampered = download.clone();
    tampered.files[0].part = Some(r"C:\Users\me\Documents\thesis.docx".to_owned());
    assert!(check_row(&tampered).is_err());
    tampered.files[0].part = Some(r"C:\Users\me\Documents\thesis.docx.penssh-part".to_owned());
    assert!(check_row(&tampered).is_err(), "not next to the file");
    for part in [
        "/etc/.passwd.penssh-part",
        "/srv/../etc/.big.mp4.penssh-part",
        "/home/a/.penssh-tmp/../x.penssh-part",
        "/home/a/.penssh-tmp/a/b.penssh-part",
        "/home/a/other/0f.penssh-part",
        "/home/a/.penssh-tmp/0f.penssh-part",
        "/home/a/.penssh-tmp/0123456789ABCDEF.penssh-part",
        "/home/a/.penssh-tmp/0123456789abcdeg.penssh-part",
        "/home/a/.penssh-tmp/.0123456789abcdef.penssh-part",
    ] {
        assert!(check_row(&with_part(part)).is_err(), "{part}");
    }
    // A `:` on this PC names an alternate data stream of another file; on the server it is
    // a plain name.
    let mut stream = download.clone();
    stream.files[0].relative = vec!["thesis.docx:s".to_owned()];
    stream.files[0].answer.as_mut().unwrap().name = "thesis.docx:s".to_owned();
    stream.files[0].part = Some(r"D:\Down\thesis.docx:s.penssh-part".to_owned());
    assert!(check_row(&stream).is_err(), "a stream name on this PC");
    for name in ["a<b", "a>b", "a\"b", "a|b", "a?b", "a*b", "a\u{1}b"] {
        let mut odd = download.clone();
        odd.files[0].relative = vec![name.to_owned()];
        assert!(check_row(&odd).is_err(), "{name}");
        let mut folder = download.clone();
        folder.folder = vec![name.to_owned()];
        assert!(check_row(&folder).is_err(), "{name}");
    }
    let mut colon = good.rows[0].clone();
    colon.files[0].relative = vec!["12:30.log".to_owned()];
    colon.files[0].answer.as_mut().unwrap().name = "12:30.log".to_owned();
    colon.files[0].part = Some("/srv/.12:30.log.penssh-part".to_owned());
    assert!(check_row(&colon).is_ok(), "an upload name with a colon");
    let mut escaping = good.rows[0].clone();
    escaping.files[0].answer.as_mut().unwrap().name = r"..\..\x".to_owned();
    assert!(check_row(&escaping).is_err());
    let mut escaping = good.rows[0].clone();
    escaping.files[0].relative = vec!["..".to_owned(), "x".to_owned()];
    assert!(check_row(&escaping).is_err());
    let mut escaping = good.rows[0].clone();
    escaping.folder = vec!["srv/../etc".to_owned()];
    assert!(check_row(&escaping).is_err());
    let mut no_drive = download;
    no_drive.drive = r"\\server".to_owned();
    assert!(check_row(&no_drive).is_err());
}

#[test]
fn a_profile_delete_never_deletes_a_file_a_tampered_journal_names() {
    let folder = temp_folder("tampered");
    let root = temp_folder("tampered-root");
    let instances = Instances {
        root: root.clone(),
        own: "instance-own".to_owned(),
    };
    let precious = folder.join("thesis.docx");
    std::fs::write(&precious, b"years of work").unwrap();
    let mut tampered = journal("profile/ab12", 4);
    tampered.rows[0].upload = false;
    tampered.rows[0].drive = "C:".to_owned();
    tampered.rows[0].files[0].part = Some(precious.to_string_lossy().into_owned());
    std::fs::write(
        folder.join("instance-dead-w1.toml"),
        to_text(&tampered).unwrap(),
    )
    .unwrap();
    forget_host(&folder, &instances, "profile/ab12");
    assert!(precious.exists());
    assert!(!folder.join("instance-dead-w1.toml").exists());
    std::fs::remove_dir_all(&folder).unwrap();
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_profile_delete_takes_this_process_closed_windows_journals_too() {
    let folder = temp_folder("own-closed");
    let root = temp_folder("own-closed-root");
    let _serial = OWN_INSTANCE_TESTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    // The engine makes and locks this process's instance folder, as the app does.
    let mut engine = Engine::start().unwrap();
    engine.open_edit_temp(root.clone()).unwrap();
    let instances = profile_instances(root.clone());
    assert!(
        engine
            .edit_temp()
            .is_some_and(|own| !instances.own.is_empty() && own.ends_with(&instances.own)),
        "a profile delete knows this process's instance"
    );
    let text = to_text(&journal("profile/ab12", 5)).unwrap();
    let open = new_window_path(&folder, &instances.own);
    std::fs::write(&open, &text).unwrap();
    let closed = new_window_path(&folder, &instances.own);
    std::fs::write(&closed, &text).unwrap();
    release(&closed);
    forget_host(&folder, &instances, "profile/ab12");
    assert!(!closed.exists(), "a closed window's journal is left over");
    assert!(open.exists(), "an open window keeps its journal");
    release(&open);
    drop(engine);
    std::fs::remove_dir_all(&folder).unwrap();
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn taken_files_no_window_kept_are_free_again() {
    let folder = temp_folder("untaken");
    let root = temp_folder("untaken-root");
    let instances = Instances {
        root: root.clone(),
        own: "instance-own".to_owned(),
    };
    std::fs::write(
        folder.join("instance-dead-w1.toml"),
        to_text(&journal("profile/ab12", 5)).unwrap(),
    )
    .unwrap();
    let taken = take(&folder, &instances, "profile/ab12");
    assert_eq!(taken.files.len(), 1);
    assert!(take(&folder, &instances, "profile/ab12").files.is_empty());
    // The window closed before it took the rows over.
    drop(taken);
    let again = take(&folder, &instances, "profile/ab12");
    assert_eq!(again.rows.len(), 1, "the rows are not lost");
    drop(again);
    std::fs::remove_dir_all(&folder).unwrap();
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_journal_that_cannot_become_text_is_a_failed_write() {
    let mut unwritable = journal("profile/ab12", 5);
    unwritable.title = super::UNWRITABLE_TITLE.to_owned();
    assert!(to_text(&unwritable).is_err());
    let folder = temp_folder("no-text");
    let path = folder.join("instance-a-w1.toml");
    let start = Instant::now();
    let mut throttle = Throttle::default();
    let write = throttle.decide(&unwritable, start, true).unwrap();
    assert!(
        apply(&path, &write).is_err(),
        "the writer reports it failed"
    );
    assert!(!path.exists());
    throttle.failed(&write);
    assert!(!throttle.settled(&unwritable));
    // Tried again at a later look, like any failed write.
    assert_eq!(
        throttle.decide(&unwritable, start + Duration::from_secs(2), false),
        Some(write)
    );
    std::fs::remove_dir_all(&folder).unwrap();
}
