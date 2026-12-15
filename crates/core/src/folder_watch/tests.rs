//! Tests of the folder watch on temporary folders of the system drive.

use super::{FolderWatch, Unfollowed, WatchReport, decide, drive_of, followable};
use crate::errors;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

/// How long a watch may take to open its handles on its own thread before a test changes the
/// folder.
const ARMED_AFTER: Duration = Duration::from_millis(300);

/// A temporary folder holding the watched folder `watched`; deleted when dropped.
struct TempRoot(PathBuf);

impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl TempRoot {
    fn new() -> TempRoot {
        let path = std::env::temp_dir().join(format!(
            "penssh-watch-test-{}",
            crate::profiles::new_id(&[])
        ));
        std::fs::create_dir_all(path.join("watched")).unwrap();
        TempRoot(path)
    }

    fn watched(&self) -> PathBuf {
        self.0.join("watched")
    }
}

/// Starts a watch whose reports arrive with the time they came, and waits until it is armed.
fn start(folder: &Path) -> (FolderWatch, Receiver<(Instant, WatchReport)>) {
    let (sender, receiver) = channel();
    let watch = FolderWatch::start(folder.to_path_buf(), move |report| {
        let _ = sender.send((Instant::now(), report));
    });
    std::thread::sleep(ARMED_AFTER);
    (watch, receiver)
}

/// The next report within a time.
fn next(reports: &Receiver<(Instant, WatchReport)>, within: Duration) -> Option<WatchReport> {
    reports.recv_timeout(within).ok().map(|(_, report)| report)
}

/// Waits for `Gone`, skipping the `Changed` reports of the folder emptied before.
fn gone_within(reports: &Receiver<(Instant, WatchReport)>, within: Duration) -> bool {
    let deadline = Instant::now() + within;
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match next(reports, left) {
            Some(WatchReport::Gone) => return true,
            Some(WatchReport::Changed) => continue,
            _ => return false,
        }
    }
    false
}

/// Every report until none came for a while, with their times.
fn until_quiet(reports: &Receiver<(Instant, WatchReport)>) -> Vec<(Instant, WatchReport)> {
    let mut all = Vec::new();
    while let Ok(report) = reports.recv_timeout(Duration::from_millis(1500)) {
        all.push(report);
    }
    all
}

/// Checks that a change of the watched folder gives `Changed` within 1 s, then waits past the
/// watch's pause so the next change gives a report of its own.
fn expect_changed(reports: &Receiver<(Instant, WatchReport)>, change: &str) {
    assert_eq!(
        next(reports, Duration::from_secs(1)),
        Some(WatchReport::Changed),
        "{change}"
    );
    std::thread::sleep(Duration::from_millis(400));
    while reports.try_recv().is_ok() {}
}

#[test]
fn a_new_file_a_delete_a_rename_and_an_append_each_report_changed() {
    use std::io::Write;
    let root = TempRoot::new();
    let folder = root.watched();
    let (_watch, reports) = start(&folder);
    let file = folder.join("notes.txt");
    let renamed = folder.join("renamed.txt");
    std::fs::write(&file, b"one").unwrap();
    expect_changed(&reports, "new file");
    let mut open = std::fs::File::options().append(true).open(&file).unwrap();
    open.write_all(b" two").unwrap();
    drop(open);
    expect_changed(&reports, "append");
    std::fs::rename(&file, &renamed).unwrap();
    expect_changed(&reports, "rename");
    std::fs::remove_file(&renamed).unwrap();
    expect_changed(&reports, "delete");
}

#[test]
fn many_files_at_once_give_few_reports_and_the_last_after_the_last_file() {
    let root = TempRoot::new();
    let folder = root.watched();
    let (_watch, reports) = start(&folder);
    let started = Instant::now();
    for number in 0..300 {
        std::fs::write(folder.join(format!("file-{number:03}.txt")), b"x").unwrap();
    }
    let last_file = Instant::now();
    let all = until_quiet(&reports);
    assert!(
        all.iter()
            .all(|(_, report)| *report == WatchReport::Changed)
    );
    let (last_report, _) = all.last().expect("at least one report");
    let elapsed = last_report.duration_since(started);
    let most = usize::try_from(elapsed.as_millis() / 500).unwrap() + 2;
    assert!(
        all.len() <= most,
        "{} reports in {elapsed:?}, at most {most}",
        all.len()
    );
    assert!(
        *last_report > last_file,
        "the last report follows the last file"
    );
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 300);
}

#[test]
fn deleting_the_folder_for_good_reports_gone_and_leaves_no_delete_pending_folder() {
    let root = TempRoot::new();
    let folder = root.watched();
    std::fs::write(folder.join("inside.txt"), b"x").unwrap();
    let (_watch, reports) = start(&folder);
    std::fs::remove_dir_all(&folder).unwrap();
    assert!(gone_within(&reports, Duration::from_secs(1)));
    let deadline = Instant::now() + Duration::from_secs(1);
    loop {
        let listed = std::fs::read_dir(&root.0)
            .unwrap()
            .any(|item| item.unwrap().file_name() == "watched");
        if !listed && std::fs::create_dir(&folder).is_ok() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the deleted folder still holds its name"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn renaming_the_folder_reports_gone() {
    let root = TempRoot::new();
    let folder = root.watched();
    let (_watch, reports) = start(&folder);
    std::fs::rename(&folder, root.0.join("other name")).unwrap();
    assert!(gone_within(&reports, Duration::from_secs(1)));
}

#[test]
fn moving_the_folder_into_another_folder_reports_gone() {
    let root = TempRoot::new();
    let folder = root.watched();
    std::fs::create_dir(root.0.join("elsewhere")).unwrap();
    let (_watch, reports) = start(&folder);
    std::fs::rename(&folder, root.0.join("elsewhere").join("watched")).unwrap();
    assert!(gone_within(&reports, Duration::from_secs(1)));
}

#[test]
fn a_sibling_folder_made_or_renamed_reports_nothing() {
    let root = TempRoot::new();
    let folder = root.watched();
    let (_watch, reports) = start(&folder);
    std::fs::create_dir(root.0.join("sibling")).unwrap();
    std::fs::rename(root.0.join("sibling"), root.0.join("sibling renamed")).unwrap();
    assert_eq!(next(&reports, Duration::from_secs(1)), None);
}

#[test]
fn a_folder_that_does_not_exist_is_not_followed() {
    let root = TempRoot::new();
    let (_watch, reports) = start(&root.0.join("missing"));
    assert_eq!(
        next(&reports, Duration::from_secs(1)),
        Some(WatchReport::NotFollowed(errors::NOT_FOUND.to_owned()))
    );
}

#[test]
fn dropping_the_watch_ends_its_thread_with_no_report_after() {
    let root = TempRoot::new();
    let folder = root.watched();
    let (watch, reports) = start(&folder);
    // A change whose report would come 200 ms later.
    std::fs::write(folder.join("late.txt"), b"x").unwrap();
    std::thread::sleep(Duration::from_millis(50));
    drop(watch);
    // The thread drops the report function (and its sender) when it ends.
    assert_eq!(
        reports.recv_timeout(Duration::from_secs(1)),
        Err(RecvTimeoutError::Disconnected)
    );
    std::fs::remove_dir_all(&folder).unwrap();
    std::fs::create_dir(&folder).unwrap();
}

#[test]
fn the_drive_of_a_folder() {
    assert_eq!(drive_of(Path::new(r"c:\Users\me")), Some("C:".to_owned()));
    assert_eq!(drive_of(Path::new(r"D:\")), Some("D:".to_owned()));
    assert_eq!(drive_of(Path::new(r"\\?\E:\long")), Some("E:".to_owned()));
    assert_eq!(
        drive_of(Path::new(r"\\server\share\folder")),
        Some(r"\\server\share".to_owned())
    );
    assert_eq!(drive_of(Path::new(r"relative\folder")), None);
}

#[test]
fn removable_cd_and_usb_drives_are_not_followed() {
    use windows_sys::Win32::Storage::FileSystem::{
        BusTypeMmc, BusTypeNvme, BusTypeSata, BusTypeSd, BusTypeUsb,
    };
    let fixed = 3;
    let remote = 4;
    assert_eq!(decide(2, None), Err(Unfollowed::Removable));
    assert_eq!(decide(5, None), Err(Unfollowed::Removable));
    assert_eq!(decide(fixed, Some(BusTypeUsb)), Err(Unfollowed::Removable));
    assert_eq!(decide(fixed, Some(BusTypeSd)), Err(Unfollowed::Removable));
    assert_eq!(decide(fixed, Some(BusTypeMmc)), Err(Unfollowed::Removable));
    assert_eq!(decide(fixed, Some(BusTypeSata)), Ok(()));
    assert_eq!(decide(fixed, Some(BusTypeNvme)), Ok(()));
    assert_eq!(decide(fixed, None), Ok(()));
    assert_eq!(decide(remote, None), Ok(()));
}

#[test]
fn a_drive_letter_that_does_not_exist_is_followable() {
    let taken: Vec<String> = crate::local::drives()
        .into_iter()
        .map(|drive| drive.letter)
        .collect();
    let free = ('D'..='Z')
        .map(|letter| format!("{letter}:"))
        .find(|letter| !taken.contains(letter))
        .expect("a free drive letter");
    assert_eq!(followable(&free), Ok(()));
}

#[test]
fn the_system_drive_answers_the_bus_query_without_administrator() {
    let drive = drive_of(&std::env::temp_dir()).unwrap();
    assert!(super::bus_type(&drive).is_some(), "{drive}");
    assert_eq!(followable(&drive), Ok(()));
}
