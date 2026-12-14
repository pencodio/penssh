//! Tests of the local compress and extract jobs, in temporary folders.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, ZipWriter};

use super::names::{leaves_line, link_line, not_file_line, through_link_line};
use super::{
    CompressDone, ExtractDone, JobError, JobProgress, MemberFailure, check_compress, compress,
    extract,
};
use crate::time::{CalendarTime, unix_from_local};
use crate::transfer::walk::unix_seconds;

/// The time the test sources get: 2021-06-15 10:20:31 UTC. An odd second, which a DOS time
/// cannot hold, so a zip round trip proves the extended timestamp was written and read.
const SOURCE_TIME: i64 = 1_623_752_431;
/// The time the test folders get: 2020-01-02 03:04:07 UTC (odd, as above).
const FOLDER_TIME: i64 = 1_577_934_247;
/// The non-ASCII file of the test sources.
const NON_ASCII: &str = "Ảnh ngày 1.txt";
/// The bytes of the test sources: 5000 in the sub folder's file and "xin chào" (9 in UTF-8).
const SOURCE_BYTES: u64 = 5009;

/// A temporary folder removed when dropped.
struct TempFolder(PathBuf);

impl Drop for TempFolder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn temp_folder() -> TempFolder {
    let path = std::env::temp_dir().join(format!(
        "penssh-archive-test-{}",
        crate::profiles::new_id(&[])
    ));
    std::fs::create_dir_all(path.join("pane")).unwrap();
    TempFolder(path)
}

fn time_of(seconds: i64) -> std::time::SystemTime {
    super::system_time(seconds).unwrap()
}

fn set_file_time(path: &Path, seconds: i64) {
    let file = std::fs::File::options().write(true).open(path).unwrap();
    file.set_modified(time_of(seconds)).unwrap();
}

fn modified(path: &Path) -> i64 {
    unix_seconds(std::fs::metadata(path).unwrap().modified().unwrap()).unwrap()
}

/// `pane/Site` with an empty folder, a non-ASCII name, a 0-byte file and a file in a sub
/// folder, all with known times.
fn make_site(pane: &Path) {
    let site = pane.join("Site");
    std::fs::create_dir_all(site.join("empty")).unwrap();
    std::fs::create_dir_all(site.join("sub")).unwrap();
    std::fs::write(site.join(NON_ASCII), "xin chào").unwrap();
    std::fs::write(site.join("zero.bin"), b"").unwrap();
    std::fs::write(site.join("sub").join("a.txt"), "a".repeat(5000)).unwrap();
    for file in [
        site.join(NON_ASCII),
        site.join("zero.bin"),
        site.join("sub").join("a.txt"),
    ] {
        set_file_time(&file, SOURCE_TIME);
    }
    for folder in [site.join("empty"), site.join("sub"), site.clone()] {
        crate::local::set_folder_time(&folder, time_of(FOLDER_TIME)).unwrap();
    }
}

fn compress_site(pane: &Path, archive: &str) -> CompressDone {
    let plan = check_compress(pane, &["Site".to_owned()]).unwrap();
    let progress = JobProgress::default();
    let done = compress(&plan, pane, archive, &progress).unwrap();
    let counts = progress.counts();
    assert_eq!(counts.files_total, Some(3));
    assert_eq!(counts.files_done, 3);
    assert_eq!(counts.bytes_done, counts.bytes_total);
    assert_eq!(counts.bytes_total, SOURCE_BYTES);
    done
}

fn extract_into(archive: &Path, into: &Path) -> Result<ExtractDone, JobError> {
    extract(archive, into, &JobProgress::default())
}

/// Every file name below a folder, for checking that no part file is left.
fn all_names(folder: &Path) -> Vec<String> {
    let mut names = Vec::new();
    let Ok(reader) = std::fs::read_dir(folder) else {
        return names;
    };
    for child in reader.map(Result::unwrap) {
        names.push(child.file_name().to_string_lossy().into_owned());
        if child.file_type().unwrap().is_dir() {
            names.extend(all_names(&child.path()));
        }
    }
    names
}

fn no_part_files(folder: &Path) {
    let parts: Vec<String> = all_names(folder)
        .into_iter()
        .filter(|name| name.ends_with(".penssh-part"))
        .collect();
    assert!(parts.is_empty(), "part files left: {parts:?}");
}

fn round_trip(archive_name: &str) {
    let temp = temp_folder();
    let pane = temp.0.join("pane");
    make_site(&pane);
    let done = compress_site(&pane, archive_name);
    assert_eq!(done.archive, pane.join(archive_name));
    assert_eq!((done.files, done.bytes), (3, SOURCE_BYTES));
    no_part_files(&pane);

    let out = temp.0.join("out");
    let extracted = extract_into(&done.archive, &out).unwrap();
    assert_eq!(extracted.written, 3);
    assert_eq!(extracted.kept, 0);
    assert!(extracted.failures.is_empty(), "{:?}", extracted.failures);
    assert!(extracted.skipped.is_empty(), "{:?}", extracted.skipped);
    let site = out.join("Site");
    assert_eq!(
        std::fs::read_to_string(site.join(NON_ASCII)).unwrap(),
        "xin chào"
    );
    assert_eq!(std::fs::read(site.join("zero.bin")).unwrap(), b"");
    assert_eq!(
        std::fs::read_to_string(site.join("sub").join("a.txt")).unwrap(),
        "a".repeat(5000)
    );
    assert!(site.join("empty").is_dir());
    for file in [
        site.join(NON_ASCII),
        site.join("zero.bin"),
        site.join("sub").join("a.txt"),
    ] {
        assert_eq!(modified(&file), SOURCE_TIME, "{}", file.display());
    }
    for folder in [site.join("empty"), site.join("sub"), site.clone()] {
        assert_eq!(modified(&folder), FOLDER_TIME, "{}", folder.display());
    }
    no_part_files(&out);
}

#[test]
fn a_zip_round_trip_keeps_names_folders_and_times() {
    round_trip("Site.zip");
}

#[test]
fn a_tar_gz_round_trip_keeps_names_folders_and_times() {
    round_trip("Site.tar.gz");
}

fn extract_twice(archive_name: &str) {
    let temp = temp_folder();
    let pane = temp.0.join("pane");
    make_site(&pane);
    let done = compress_site(&pane, archive_name);
    let out = temp.0.join("out");
    assert_eq!(extract_into(&done.archive, &out).unwrap().written, 3);
    // A changed file must stay as it is.
    let changed = out.join("Site").join("sub").join("a.txt");
    std::fs::write(&changed, "mine").unwrap();

    let progress = JobProgress::default();
    let again = extract(&done.archive, &out, &progress).unwrap();
    assert_eq!((again.written, again.kept), (0, 3));
    assert_eq!(again.files(), 3);
    assert_eq!(again.failure_note(), None);
    assert_eq!(progress.counts().files_done, 3);
    assert_eq!(std::fs::read_to_string(&changed).unwrap(), "mine");
    no_part_files(&out);
}

#[test]
fn extracting_a_zip_twice_keeps_every_file_and_counts_them() {
    extract_twice("Site.zip");
}

#[test]
fn extracting_a_tar_gz_twice_keeps_every_file_and_counts_them() {
    extract_twice("Site.tar.gz");
}

#[test]
fn a_zip_extract_knows_its_file_count_and_a_tar_extract_does_not() {
    let temp = temp_folder();
    let pane = temp.0.join("pane");
    make_site(&pane);
    let zip = compress_site(&pane, "Site.zip");
    let tar = compress_site(&pane, "Site.tar.gz");
    let progress = JobProgress::default();
    extract(&zip.archive, &temp.0.join("zip"), &progress).unwrap();
    assert_eq!(progress.counts().files_total, Some(3));
    let progress = JobProgress::default();
    extract(&tar.archive, &temp.0.join("tar"), &progress).unwrap();
    let counts = progress.counts();
    assert_eq!(counts.files_total, None);
    assert_eq!(counts.files_done, 3);
    assert_eq!(counts.bytes_done, counts.bytes_total);
    assert!(counts.bytes_total > 0);
}

#[test]
fn the_extended_timestamp_wins_over_the_dos_time() {
    let temp = temp_folder();
    let archive = temp.0.join("times.zip");
    let dos = DateTime::from_date_and_time(2001, 2, 3, 4, 5, 6).unwrap();
    let mut zip = ZipWriter::new(std::fs::File::create(&archive).unwrap());
    let both = SimpleFileOptions::default()
        .last_modified_time(dos)
        .with_extended_timestamp(Some(1_600_000_000), None, None)
        .unwrap();
    zip.start_file("both.txt", both).unwrap();
    zip.write_all(b"both").unwrap();
    let dos_only = SimpleFileOptions::default().last_modified_time(dos);
    zip.start_file("dos.txt", dos_only).unwrap();
    zip.write_all(b"dos").unwrap();
    zip.finish().unwrap();

    let out = temp.0.join("out");
    assert_eq!(extract_into(&archive, &out).unwrap().written, 2);
    assert_eq!(modified(&out.join("both.txt")), 1_600_000_000);
    let local = CalendarTime {
        year: 2001,
        month: 2,
        day: 3,
        hour: 4,
        minute: 5,
        second: 6,
    };
    assert_eq!(Some(modified(&out.join("dos.txt"))), unix_from_local(local));
}

#[test]
fn cancel_of_a_local_compress_leaves_no_part_file() {
    for archive in ["Site.zip", "Site.tar.gz"] {
        let temp = temp_folder();
        let pane = temp.0.join("pane");
        make_site(&pane);
        let plan = check_compress(&pane, &["Site".to_owned()]).unwrap();
        let progress = JobProgress::default();
        progress.stop();
        assert_eq!(
            compress(&plan, &pane, archive, &progress),
            Err(JobError::Stopped)
        );
        no_part_files(&pane);
        assert!(!pane.join(archive).exists());
    }
}

#[test]
fn a_cancel_after_the_last_write_leaves_no_archive() {
    for archive in ["Empty.zip", "Empty.tar.gz"] {
        let temp = temp_folder();
        let pane = temp.0.join("pane");
        // Only an empty folder: the writer reads no file, so nothing sees the stop flag before
        // the rename.
        std::fs::create_dir_all(pane.join("Empty")).unwrap();
        let plan = check_compress(&pane, &["Empty".to_owned()]).unwrap();
        let progress = JobProgress::default();
        progress.stop();
        assert_eq!(
            compress(&plan, &pane, archive, &progress),
            Err(JobError::Stopped)
        );
        no_part_files(&pane);
        assert!(!pane.join(archive).exists());
    }
}

#[test]
fn a_name_taken_meanwhile_fails_the_compress_and_leaves_no_part() {
    let temp = temp_folder();
    let pane = temp.0.join("pane");
    make_site(&pane);
    let plan = check_compress(&pane, &["Site".to_owned()]).unwrap();
    std::fs::write(pane.join("Site.zip"), b"someone else's").unwrap();
    assert_eq!(
        compress(&plan, &pane, "Site.zip", &JobProgress::default()),
        Err(JobError::Failed("A file with this name exists.".to_owned()))
    );
    assert_eq!(
        std::fs::read(pane.join("Site.zip")).unwrap(),
        b"someone else's"
    );
    no_part_files(&pane);
}

#[test]
fn a_cut_tar_gz_is_not_valid() {
    let temp = temp_folder();
    let pane = temp.0.join("pane");
    make_site(&pane);
    let done = compress_site(&pane, "Site.tar.gz");
    let bytes = std::fs::read(&done.archive).unwrap();
    for cut_at in [bytes.len() / 2, bytes.len() - 4] {
        let cut = temp.0.join("cut.tar.gz");
        std::fs::write(&cut, &bytes[..cut_at]).unwrap();
        let out = temp.0.join(format!("out-{cut_at}"));
        assert_eq!(
            extract_into(&cut, &out),
            Err(JobError::Failed(
                "cut.tar.gz is not a valid .tar.gz file.".to_owned()
            ))
        );
        no_part_files(&out);
    }
}

#[test]
fn a_zip_that_is_not_a_zip_is_refused() {
    let temp = temp_folder();
    let archive = temp.0.join("notes.ZIP");
    std::fs::write(&archive, b"just some text, not an archive").unwrap();
    let out = temp.0.join("out");
    assert_eq!(
        extract_into(&archive, &out),
        Err(JobError::Failed(
            "notes.ZIP is not a valid zip file.".to_owned()
        ))
    );
    // A refused archive makes no folder.
    assert!(!out.exists());
}

/// A Stored zip of some small files.
fn stored_zip(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    for (name, data) in files {
        zip.start_file(*name, options).unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

/// Changes a little-endian u16 field of a member's local and central headers.
///
/// @param bytes the zip.
/// @param member the member's name.
/// @param local_offset the field's offset in the local header (6 flags, 8 method).
/// @param change what to do to the value.
fn patch_member(bytes: &mut [u8], member: &str, local_offset: usize, change: fn(u16) -> u16) {
    let read_u16 = |bytes: &[u8], at: usize| u16::from_le_bytes([bytes[at], bytes[at + 1]]);
    let mut patched = 0;
    for start in 0..bytes.len() - 4 {
        let (name_length_at, name_at, field_at) = match &bytes[start..start + 4] {
            b"PK\x03\x04" => (start + 26, start + 30, start + local_offset),
            // The central header has "version made by" first: its fields sit 2 bytes later.
            b"PK\x01\x02" => (start + 28, start + 46, start + local_offset + 2),
            _ => continue,
        };
        let name_length = usize::from(read_u16(bytes, name_length_at));
        if &bytes[name_at..name_at + name_length] != member.as_bytes() {
            continue;
        }
        let value = change(read_u16(bytes, field_at));
        bytes[field_at..field_at + 2].copy_from_slice(&value.to_le_bytes());
        patched += 1;
    }
    assert_eq!(patched, 2, "the local and central headers of {member}");
}

#[test]
fn an_encrypted_zip_is_refused_before_anything_is_written() {
    let temp = temp_folder();
    let mut bytes = stored_zip(&[("open.txt", b"open"), ("secret.txt", b"secret")]);
    patch_member(&mut bytes, "secret.txt", 6, |flags| flags | 1);
    let archive = temp.0.join("secret.zip");
    std::fs::write(&archive, bytes).unwrap();
    let out = temp.0.join("out");
    assert_eq!(
        extract_into(&archive, &out),
        Err(JobError::Failed(
            "secret.zip is encrypted. PenSSH cannot extract encrypted zip files.".to_owned()
        ))
    );
    assert!(!out.exists());
}

#[test]
fn a_member_with_another_compression_method_fails_alone() {
    let temp = temp_folder();
    let mut bytes = stored_zip(&[("a.txt", b"aaa"), ("b.txt", b"bbb")]);
    patch_member(&mut bytes, "b.txt", 8, |_| 12);
    let archive = temp.0.join("mixed.zip");
    std::fs::write(&archive, bytes).unwrap();
    let out = temp.0.join("out");
    let done = extract_into(&archive, &out).unwrap();
    assert_eq!(done.written, 1);
    assert_eq!(std::fs::read(out.join("a.txt")).unwrap(), b"aaa");
    assert!(!out.join("b.txt").exists());
    let reason = "b.txt uses a compression method PenSSH cannot read (Bzip2).";
    assert_eq!(
        done.failures,
        vec![MemberFailure {
            member: "b.txt".to_owned(),
            reason: reason.to_owned(),
        }]
    );
    assert_eq!(done.failures[0].log_line(), reason);
    assert_eq!(
        done.failure_note(),
        Some(format!(
            "1 of 2 files failed: {}",
            reason.trim_end_matches('.')
        ))
    );
}

#[test]
fn links_and_devices_in_a_tar_are_skipped() {
    let temp = temp_folder();
    let archive = temp.0.join("links.tar.gz");
    let gzip = flate2::write::GzEncoder::new(
        std::fs::File::create(&archive).unwrap(),
        flate2::Compression::default(),
    );
    let mut builder = tar::Builder::new(gzip);
    let mut file = tar::Header::new_gnu();
    file.set_size(3);
    file.set_mode(0o644);
    builder
        .append_data(&mut file, "a.txt", &b"aaa"[..])
        .unwrap();
    let mut link = tar::Header::new_gnu();
    link.set_entry_type(tar::EntryType::Symlink);
    link.set_size(0);
    builder
        .append_link(&mut link, "passwd", "../../etc/passwd")
        .unwrap();
    let mut hard = tar::Header::new_gnu();
    hard.set_entry_type(tar::EntryType::Link);
    hard.set_size(0);
    builder
        .append_link(&mut hard, "again.txt", "a.txt")
        .unwrap();
    let mut fifo = tar::Header::new_gnu();
    fifo.set_entry_type(tar::EntryType::Fifo);
    fifo.set_size(0);
    builder
        .append_data(&mut fifo, "pipe", std::io::empty())
        .unwrap();
    builder.into_inner().unwrap().finish().unwrap();

    let out = temp.0.join("out");
    let done = extract_into(&archive, &out).unwrap();
    assert_eq!(done.written, 1);
    assert_eq!(
        done.skipped,
        vec![
            link_line("passwd"),
            link_line("again.txt"),
            not_file_line("pipe")
        ]
    );
    assert_eq!(all_names(&out), vec!["a.txt".to_owned()]);
}

#[test]
fn links_in_a_zip_are_skipped() {
    let temp = temp_folder();
    let archive = temp.0.join("links.zip");
    let mut zip = ZipWriter::new(std::fs::File::create(&archive).unwrap());
    zip.start_file("a.txt", SimpleFileOptions::default())
        .unwrap();
    zip.write_all(b"aaa").unwrap();
    zip.add_symlink("passwd", "../../etc/passwd", SimpleFileOptions::default())
        .unwrap();
    zip.finish().unwrap();

    let out = temp.0.join("out");
    let progress = JobProgress::default();
    let done = extract(&archive, &out, &progress).unwrap();
    assert_eq!(done.written, 1);
    assert_eq!(done.skipped, vec![link_line("passwd")]);
    assert_eq!(progress.counts().files_total, Some(1));
    assert_eq!(all_names(&out), vec!["a.txt".to_owned()]);
}

#[test]
fn members_that_leave_the_destination_are_skipped_and_bad_names_fail() {
    let temp = temp_folder();
    let bytes = stored_zip(&[
        ("../escape.txt", b"x"),
        ("a/../../escape2.txt", b"x"),
        ("C:\\escape3.txt", b"x"),
        ("CON", b"x"),
        ("ok.txt", b"ok"),
    ]);
    let archive = temp.0.join("evil.zip");
    std::fs::write(&archive, bytes).unwrap();
    let out = temp.0.join("dest").join("out");
    let done = extract_into(&archive, &out).unwrap();
    assert_eq!(done.written, 1);
    assert_eq!(
        done.skipped,
        vec![
            leaves_line("../escape.txt"),
            leaves_line("a/../../escape2.txt"),
            leaves_line("C:\\escape3.txt"),
        ]
    );
    assert_eq!(
        done.failures,
        vec![MemberFailure {
            member: "CON".to_owned(),
            reason: "The name CON is not allowed on Windows.".to_owned(),
        }]
    );
    assert_eq!(
        all_names(&temp.0.join("dest")),
        vec!["out".to_owned(), "ok.txt".to_owned()]
    );
    assert!(!temp.0.join("escape.txt").exists());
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

#[test]
fn a_member_through_a_junction_is_skipped() {
    let temp = temp_folder();
    let out = temp.0.join("out");
    let elsewhere = temp.0.join("elsewhere");
    std::fs::create_dir_all(&out).unwrap();
    std::fs::create_dir_all(&elsewhere).unwrap();
    junction(&out.join("j"), &elsewhere);
    let bytes = stored_zip(&[
        ("j/evil.txt", b"x"),
        ("j/deeper/evil.txt", b"x"),
        ("ok.txt", b"ok"),
    ]);
    let archive = temp.0.join("through.zip");
    std::fs::write(&archive, bytes).unwrap();

    let done = extract_into(&archive, &out).unwrap();
    assert_eq!(done.written, 1);
    assert_eq!(
        done.skipped,
        vec![
            through_link_line("j/evil.txt"),
            through_link_line("j/deeper/evil.txt")
        ]
    );
    assert!(all_names(&elsewhere).is_empty());
    assert!(out.join("ok.txt").is_file());
}

#[test]
fn a_file_onto_a_folder_fails_that_file() {
    let temp = temp_folder();
    let out = temp.0.join("out");
    std::fs::create_dir_all(out.join("a")).unwrap();
    let bytes = stored_zip(&[("a", b"x"), ("b.txt", b"b")]);
    let archive = temp.0.join("clash.zip");
    std::fs::write(&archive, bytes).unwrap();
    let done = extract_into(&archive, &out).unwrap();
    assert_eq!(done.written, 1);
    assert_eq!(
        done.failure_note(),
        Some("1 of 2 files failed: A folder with this name exists".to_owned())
    );
    assert!(out.join("a").is_dir());
}

#[test]
fn an_existing_part_file_is_never_written_over() {
    let temp = temp_folder();
    let out = temp.0.join("out");
    std::fs::create_dir_all(&out).unwrap();
    // A running download's part file in the destination.
    std::fs::write(out.join("a.txt.penssh-part"), b"someone's download").unwrap();
    // A member named like the part file of the member after it.
    let bytes = stored_zip(&[
        ("a.txt", b"aaa"),
        ("b.txt.penssh-part", b"a member"),
        ("b.txt", b"bbb"),
    ]);
    let archive = temp.0.join("parts.zip");
    std::fs::write(&archive, bytes).unwrap();

    let done = extract_into(&archive, &out).unwrap();
    assert_eq!(done.written, 1);
    let exists = "A file with this name exists.".to_owned();
    assert_eq!(
        done.failures,
        vec![
            MemberFailure {
                member: "a.txt".to_owned(),
                reason: exists.clone(),
            },
            MemberFailure {
                member: "b.txt".to_owned(),
                reason: exists,
            },
        ]
    );
    assert_eq!(
        std::fs::read(out.join("a.txt.penssh-part")).unwrap(),
        b"someone's download"
    );
    assert_eq!(
        std::fs::read(out.join("b.txt.penssh-part")).unwrap(),
        b"a member"
    );
    assert!(!out.join("a.txt").exists());
    assert!(!out.join("b.txt").exists());
}

#[test]
fn the_bar_of_a_zip_extract_follows_the_archive_not_the_bytes_read() {
    let temp = temp_folder();
    let names: Vec<String> = (0..2000).map(|index| format!("f{index:04}.txt")).collect();
    let files: Vec<(&str, &[u8])> = names
        .iter()
        .map(|name| (name.as_str(), &b"tiny"[..]))
        .collect();
    let archive = temp.0.join("many.zip");
    std::fs::write(&archive, stored_zip(&files)).unwrap();
    let size = std::fs::metadata(&archive).unwrap().len();

    let progress = JobProgress::default();
    let done = extract(&archive, &temp.0.join("out"), &progress).unwrap();
    assert_eq!(done.written, 2000);
    let counts = progress.counts();
    assert_eq!(counts.bytes_total, size);
    // Counting every byte read would pass the archive's size many times over.
    assert_eq!(counts.bytes_done, size);
}
