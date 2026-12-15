//! Tests of a paste on this PC, in temporary folders: renames, free names, the copy job with
//! its times, links, retries, Cancel and files that fail.

use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::{Prepared, check, copy, copy_file, prepare, settle};
use crate::jobs::progress::{JobError, JobProgress};
use crate::paste::{ClashChoice, INTO_ITSELF, PasteKind};
use crate::sftp::Folder;
use crate::transfer::walk::unix_seconds;

/// The time the test files get: 2021-06-15 10:20:31 UTC.
const FILE_TIME: i64 = 1_623_752_431;
/// The time the test folders get: 2020-01-02 03:04:07 UTC.
const FOLDER_TIME: i64 = 1_577_934_247;
/// The non-ASCII file of the test site.
const NON_ASCII: &str = "Ảnh ngày 1.txt";

/// A temporary folder with `pane` and `out` in it, removed when dropped.
struct TempFolder(PathBuf);

impl Drop for TempFolder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl TempFolder {
    fn pane(&self) -> PathBuf {
        self.0.join("pane")
    }

    fn out(&self) -> PathBuf {
        self.0.join("out")
    }
}

fn temp_folder() -> TempFolder {
    let path = std::env::temp_dir().join(format!(
        "penssh-paste-test-{}",
        crate::profiles::new_id(&[])
    ));
    std::fs::create_dir_all(path.join("pane")).unwrap();
    std::fs::create_dir_all(path.join("out")).unwrap();
    TempFolder(path)
}

fn folder_of(path: &Path) -> Folder {
    Folder::from_local_path(path).unwrap()
}

fn set_file_time(path: &Path, seconds: i64) {
    let file = std::fs::File::options().write(true).open(path).unwrap();
    file.set_modified(crate::archive::system_time(seconds).unwrap())
        .unwrap();
}

fn modified(path: &Path) -> i64 {
    unix_seconds(std::fs::metadata(path).unwrap().modified().unwrap()).unwrap()
}

/// `pane/Site` with an empty folder, a non-ASCII name and a file in a sub folder, all with
/// known times.
fn make_site(pane: &Path) -> PathBuf {
    let site = pane.join("Site");
    std::fs::create_dir_all(site.join("empty")).unwrap();
    std::fs::create_dir_all(site.join("sub")).unwrap();
    std::fs::write(site.join(NON_ASCII), "xin chào").unwrap();
    std::fs::write(site.join("sub").join("a.txt"), "a".repeat(5000)).unwrap();
    set_file_time(&site.join(NON_ASCII), FILE_TIME);
    set_file_time(&site.join("sub").join("a.txt"), FILE_TIME);
    for folder in [site.join("empty"), site.join("sub"), site.clone()] {
        crate::local::set_folder_time(&folder, crate::archive::system_time(FOLDER_TIME).unwrap())
            .unwrap();
    }
    site
}

/// Makes a junction with `mklink /J`, which needs no extra rights.
fn junction(link: &Path, target: &Path) {
    let output = Command::new("cmd")
        .arg("/C")
        .arg("mklink")
        .arg("/J")
        .arg(link)
        .arg(target)
        .output()
        .unwrap();
    assert!(output.status.success(), "mklink /J failed: {output:?}");
}

/// Runs a prepared job's items as the window's task does: names, Checking, copy.
fn run_job(prepared: &mut Prepared, to: &Path, kind: PasteKind) -> crate::paste::PasteDone {
    settle(&mut prepared.job, to).unwrap();
    let checked = check(&prepared.job);
    copy(&checked, &prepared.job, to, kind, &JobProgress::default()).unwrap()
}

/// The part files left in a folder tree.
fn parts_in(folder: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut folders = vec![folder.to_path_buf()];
    while let Some(next) = folders.pop() {
        for item in std::fs::read_dir(&next).unwrap().filter_map(Result::ok) {
            let path = item.path();
            if path.is_dir() {
                folders.push(path);
            } else if path.to_string_lossy().ends_with(".penssh-part") {
                found.push(path);
            }
        }
    }
    found
}

#[test]
fn a_copy_keeps_times_and_empty_folders_skips_junctions_and_a_retry_keeps_whole_files() {
    let temp = temp_folder();
    let site = make_site(&temp.pane());
    let elsewhere = temp.0.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::fs::write(elsewhere.join("outside.txt"), "x").unwrap();
    junction(&site.join("link"), &elsewhere);
    // The junction changed the folder's time.
    crate::local::set_folder_time(&site, crate::archive::system_time(FOLDER_TIME).unwrap())
        .unwrap();
    let mut prepared = prepare(
        std::slice::from_ref(&site),
        &folder_of(&temp.out()),
        PasteKind::Copy,
        ClashChoice::KeepBoth,
    )
    .unwrap();
    assert!(prepared.moved.is_empty());
    let checked = check(&prepared.job);
    assert_eq!((checked.files, checked.bytes), (2, 5009));
    assert_eq!(checked.skipped_lines().len(), 1, "the junction is skipped");
    let done = run_job(&mut prepared, &temp.out(), PasteKind::Copy);
    assert!(done.failures.is_empty(), "{:?}", done.failures);
    let copied = temp.out().join("Site");
    assert_eq!(
        std::fs::read_to_string(copied.join(NON_ASCII)).unwrap(),
        "xin chào"
    );
    assert_eq!(modified(&copied.join("sub").join("a.txt")), FILE_TIME);
    assert_eq!(modified(&copied.join(NON_ASCII)), FILE_TIME);
    for folder in [copied.join("empty"), copied.join("sub"), copied.clone()] {
        assert!(folder.is_dir());
        assert_eq!(modified(&folder), FOLDER_TIME, "{}", folder.display());
    }
    assert!(!copied.join("link").exists());
    assert!(parts_in(&temp.out()).is_empty());
    let attributes = std::fs::metadata(copied.join(NON_ASCII)).unwrap();
    assert_eq!(
        std::os::windows::fs::MetadataExt::file_attributes(&attributes) & 0x2,
        0,
        "the copy is not hidden"
    );
    // A Retry keeps the names: whole files count as copied, another file in the way fails.
    std::fs::write(copied.join("sub").join("a.txt"), "changed").unwrap();
    let again = copy(
        &check(&prepared.job),
        &prepared.job,
        &temp.out(),
        PasteKind::Copy,
        &JobProgress::default(),
    )
    .unwrap();
    assert_eq!(
        again.failures,
        vec![(
            site.join("sub").join("a.txt").display().to_string(),
            "A file with this name exists.".to_owned()
        )]
    );
}

#[test]
fn a_copy_into_its_own_folder_takes_a_free_name() {
    let temp = temp_folder();
    let site = make_site(&temp.pane());
    let mut prepared = prepare(
        &[site],
        &folder_of(&temp.pane()),
        PasteKind::Copy,
        ClashChoice::Skip,
    )
    .unwrap();
    assert_eq!(prepared.job[0].name, "Site (1)");
    // A name taken since the paste gets the next one when the job starts.
    std::fs::create_dir(temp.pane().join("site (1)")).unwrap();
    let done = run_job(&mut prepared, &temp.pane(), PasteKind::Copy);
    assert!(done.failures.is_empty());
    assert!(
        temp.pane()
            .join("Site (2)")
            .join("sub")
            .join("a.txt")
            .is_file()
    );
}

#[test]
fn a_cut_on_one_drive_is_a_rename_and_a_cut_into_its_own_folder_does_nothing() {
    let temp = temp_folder();
    let site = make_site(&temp.pane());
    let stays = prepare(
        std::slice::from_ref(&site),
        &folder_of(&temp.pane()),
        PasteKind::Move,
        ClashChoice::KeepBoth,
    )
    .unwrap();
    assert_eq!(stays, Prepared::default());
    assert!(site.is_dir());
    std::fs::create_dir(temp.out().join("SITE")).unwrap();
    let moved = prepare(
        std::slice::from_ref(&site),
        &folder_of(&temp.out()),
        PasteKind::Move,
        ClashChoice::KeepBoth,
    )
    .unwrap();
    assert_eq!(moved.moved.len(), 1);
    assert!(moved.job.is_empty() && moved.failed.is_empty());
    assert!(!site.exists());
    assert!(
        temp.out()
            .join("Site (1)")
            .join("sub")
            .join("a.txt")
            .is_file()
    );
}

#[test]
fn a_folder_is_not_pasted_into_itself() {
    let temp = temp_folder();
    let site = make_site(&temp.pane());
    assert_eq!(
        prepare(
            std::slice::from_ref(&site),
            &folder_of(&site.join("sub")),
            PasteKind::Copy,
            ClashChoice::KeepBoth
        ),
        Err(INTO_ITSELF.to_owned())
    );
}

#[test]
fn cancel_stops_the_copy_and_leaves_no_part() {
    let temp = temp_folder();
    let source = temp.pane().join("big.bin");
    std::fs::write(&source, vec![7_u8; 1024 * 1024]).unwrap();
    let part = temp.out().join("big.bin.penssh-part");
    let progress = JobProgress::default();
    progress.stop();
    assert_eq!(
        copy_file(&source, &part, &progress, 0),
        Err(JobError::Stopped)
    );
    assert!(!part.exists());
}

#[test]
fn a_file_that_cannot_be_read_fails_alone_and_a_move_keeps_only_its_source() {
    let temp = temp_folder();
    let site = make_site(&temp.pane());
    let other = temp.pane().join("Other");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join("o.txt"), "o").unwrap();
    let locked_path = site.join("sub").join("a.txt");
    let locked = std::fs::File::options()
        .read(true)
        .share_mode(0)
        .open(&locked_path)
        .unwrap();
    let mut prepared = Prepared {
        job: prepare(
            &[site.clone(), other.clone()],
            &folder_of(&temp.out()),
            PasteKind::Copy,
            ClashChoice::KeepBoth,
        )
        .unwrap()
        .job,
        ..Prepared::default()
    };
    let done = run_job(&mut prepared, &temp.out(), PasteKind::Move);
    drop(locked);
    assert_eq!(done.failures.len(), 1);
    assert_eq!(done.failures[0].0, locked_path.display().to_string());
    assert!(done.failures[0].1.ends_with('.'), "a sentence");
    assert!(temp.out().join("Site").join(NON_ASCII).is_file());
    assert!(parts_in(&temp.out()).is_empty());
    assert_eq!(
        done.not_removed,
        vec![("Site/".to_owned(), "1 file failed.".to_owned())]
    );
    assert!(site.is_dir(), "the source stays");
    // The item that arrived whole goes to the Recycle Bin.
    assert!(temp.out().join("Other").join("o.txt").is_file());
    assert!(!other.exists());
    assert_eq!(done.removed, vec![other.display().to_string()]);
}
