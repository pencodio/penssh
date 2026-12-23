//! Tests of the folder watch on temporary folders of the system drive.

use super::{FolderWatch, Unfollowed, WatchReport, decide, drive_of, followable};
use crate::errors;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

/// Longer than the watch's pace (one report every 500 ms at most): no report in this time means
/// the watch has nothing more to say.
const QUIET: Duration = Duration::from_millis(700);

/// The file a test changes until the watch reports it, to know the watch is armed.
const READY_FILE: &str = "ready.txt";

/// One report as a test sees it.
struct Report {
    /// When it came.
    at: Instant,
    what: WatchReport,
    /// How many entries the folder had when the report came (0 when it did not open).
    entries: usize,
}

type Reports = Receiver<Report>;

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

    /// Whether the root lists the watched folder's name.
    fn lists_watched(&self) -> bool {
        std::fs::read_dir(&self.0)
            .unwrap()
            .any(|item| item.unwrap().file_name() == "watched")
    }
}

/// Starts a watch whose reports come with their time and the folder's entry count then.
fn start_unarmed(folder: &Path) -> (FolderWatch, Reports) {
    let (sender, receiver) = channel();
    let listed = folder.to_path_buf();
    let watch = FolderWatch::start(folder.to_path_buf(), move |what| {
        let entries = std::fs::read_dir(&listed).map_or(0, Iterator::count);
        let _ = sender.send(Report {
            at: Instant::now(),
            what,
            entries,
        });
    });
    (watch, receiver)
}

/// Starts a watch and waits until it is armed: [`READY_FILE`] in the folder is written until the
/// watch reports it, then the reports are drained until quiet.
fn start(folder: &Path) -> (FolderWatch, Reports) {
    let (watch, reports) = start_unarmed(folder);
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut content = String::new();
    loop {
        content.push('x');
        std::fs::write(folder.join(READY_FILE), &content).unwrap();
        if next(&reports, Duration::from_millis(400)) == Some(WatchReport::Changed) {
            break;
        }
        assert!(Instant::now() < deadline, "the watch never reported");
    }
    drain(&reports);
    (watch, reports)
}

/// The next report within a time.
fn next(reports: &Reports, within: Duration) -> Option<WatchReport> {
    reports.recv_timeout(within).ok().map(|report| report.what)
}

/// Drops every report until none came for [`QUIET`].
fn drain(reports: &Reports) {
    while reports.recv_timeout(QUIET).is_ok() {}
}

/// Waits for `Gone`, skipping the `Changed` reports of the folder emptied before.
fn gone_within(reports: &Reports, within: Duration) -> bool {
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

/// Every report until none came for a while.
fn until_quiet(reports: &Reports) -> Vec<Report> {
    let mut all = Vec::new();
    while let Ok(report) = reports.recv_timeout(Duration::from_millis(1500)) {
        all.push(report);
    }
    all
}

/// Deletes the files of a folder, then the folder itself the classic way (not POSIX): Windows
/// keeps a folder deleted so "delete pending", name and all, until the last handle on it closes.
fn delete_for_good(folder: &Path) {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, DELETE, FILE_DISPOSITION_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_SHARE_DELETE,
        FILE_SHARE_READ, FILE_SHARE_WRITE, FileDispositionInfo, OPEN_EXISTING,
        SetFileInformationByHandle,
    };
    for item in std::fs::read_dir(folder).unwrap() {
        std::fs::remove_file(item.unwrap().path()).unwrap();
    }
    let wide = crate::local::wide_path(folder);
    // SAFETY: `wide` is a NUL-terminated wide string; the other pointers may be null.
    let raw = unsafe {
        CreateFileW(
            wide.as_ptr(),
            DELETE,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            std::ptr::null_mut(),
        )
    };
    assert!(!raw.is_null() && raw != windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE);
    // SAFETY: `raw` is a valid handle that nothing else owns.
    let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    let size = u32::try_from(std::mem::size_of::<FILE_DISPOSITION_INFO>()).unwrap();
    // SAFETY: the handle is open with DELETE access and the information lives for the call.
    let done = unsafe {
        SetFileInformationByHandle(
            handle.as_raw_handle(),
            FileDispositionInfo,
            std::ptr::from_ref(&disposition).cast(),
            size,
        )
    };
    assert_ne!(done, 0, "{}", std::io::Error::last_os_error());
}

/// Checks that a change of the watched folder gives `Changed` within 1 s, then drains until
/// quiet so the next change must give a report of its own.
fn expect_changed(reports: &Reports, change: &str) {
    assert_eq!(
        next(reports, Duration::from_secs(1)),
        Some(WatchReport::Changed),
        "{change}"
    );
    drain(reports);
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
    assert!(all.iter().all(|report| report.what == WatchReport::Changed));
    let last = all.last().expect("at least one report");
    let elapsed = last.at.duration_since(started);
    let most = usize::try_from(elapsed.as_millis() / 500).unwrap() + 2;
    assert!(
        all.len() <= most,
        "{} reports in {elapsed:?}, at most {most}",
        all.len()
    );
    assert!(last.at > last_file, "the last report follows the last file");
    // A listing at the last report sees every file (and the ready file).
    assert_eq!(last.entries, 301);
}

#[test]
fn deleting_the_folder_for_good_reports_gone_and_leaves_no_delete_pending_folder() {
    let root = TempRoot::new();
    let folder = root.watched();
    std::fs::write(folder.join("inside.txt"), b"x").unwrap();
    let (_watch, reports) = start(&folder);
    delete_for_good(&folder);
    assert!(gone_within(&reports, Duration::from_secs(1)));
    // The watch closed its handles before it reported, so the name is free at once.
    assert!(
        !root.lists_watched(),
        "the deleted folder still holds its name"
    );
    std::fs::create_dir(&folder).unwrap();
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
    // Windows may report the ready file late, when its cache reaches the disk, so one report
    // proves nothing; a watch that mixes the two folders up reports every time.
    for number in 0..3 {
        let sibling = root.0.join(format!("sibling {number}"));
        std::fs::create_dir(&sibling).unwrap();
        std::fs::rename(&sibling, root.0.join(format!("renamed {number}"))).unwrap();
        match next(&reports, Duration::from_secs(1)) {
            None => return,
            Some(report) => assert_eq!(report, WatchReport::Changed),
        }
        drain(&reports);
    }
    panic!("every change of a sibling folder was reported");
}

#[test]
fn a_folder_that_does_not_exist_is_not_followed() {
    let root = TempRoot::new();
    let (_watch, reports) = start_unarmed(&root.0.join("missing"));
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
    // The thread drops the report function (and its sender) when it ends, after its handles.
    assert!(matches!(
        reports.recv_timeout(Duration::from_secs(1)),
        Err(RecvTimeoutError::Disconnected)
    ));
    delete_for_good(&folder);
    assert!(!root.lists_watched(), "the watch still holds the folder");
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

/// A drive letter no drive uses, as `X:`.
fn free_drive() -> String {
    let taken: Vec<String> = crate::local::drives()
        .into_iter()
        .map(|drive| drive.letter)
        .collect();
    ('D'..='Z')
        .map(|letter| format!("{letter}:"))
        .find(|letter| !taken.contains(letter))
        .expect("a free drive letter")
}

#[test]
fn a_drive_letter_that_does_not_exist_is_followable() {
    assert_eq!(followable(&free_drive()), Ok(()));
}

#[test]
fn the_drive_root_of_a_folder() {
    assert_eq!(
        super::drive_root(Path::new(r"C:\Users\me")),
        PathBuf::from(r"C:\")
    );
    assert_eq!(
        super::drive_root(Path::new(r"\\server\share\a\b")),
        PathBuf::from(r"\\server\share\")
    );
}

#[test]
fn a_folder_whose_drive_root_does_not_open_either_is_not_followed_instead_of_gone() {
    assert_eq!(super::gone_report(Ok(())), WatchReport::Gone);
    // ERROR_BAD_NETPATH: a network drive that went away.
    let away = || std::io::Error::from_raw_os_error(53);
    assert_eq!(
        super::gone_report(Err(away())),
        WatchReport::NotFollowed(errors::io_text(&away()))
    );
}

#[test]
fn a_folder_is_gone_only_while_its_drive_root_opens() {
    let root = TempRoot::new();
    assert!(!super::is_gone(&root.watched()));
    assert!(super::is_gone(&root.0.join("missing")));
    let away = PathBuf::from(format!(r"{}\Photos", free_drive()));
    assert!(!super::is_gone(&away), "{}", away.display());
}

#[test]
fn the_system_drive_answers_the_bus_query_without_administrator() {
    let drive = drive_of(&std::env::temp_dir()).unwrap();
    assert!(super::bus_type(&drive).is_some(), "{drive}");
    assert_eq!(followable(&drive), Ok(()));
}

#[test]
fn a_folder_deleted_while_a_handle_is_open_on_it_does_not_open() {
    use windows_sys::Win32::Storage::FileSystem::FILE_NOTIFY_CHANGE_FILE_NAME;
    let root = TempRoot::new();
    let folder = root.watched();
    let open = super::ChangeHandle::open(&folder, FILE_NOTIFY_CHANGE_FILE_NAME).unwrap();
    delete_for_good(&folder);
    // Delete pending: still listed in the parent, but it must not count as there.
    assert!(root.lists_watched());
    assert!(!super::opens(&folder));
    drop(open);
    assert!(!root.lists_watched());
}
