//! `.zip` files on this PC (docs/spec.md, Milestone 12, "Local jobs"): writing one from a
//! checked selection (Deflate, Stored for empty files, folders as `name/`, the DOS time and the
//! extended timestamp, ZIP64 when needed), and extracting one (Stored, Deflate and Deflate64;
//! encrypted archives refused, links and devices skipped, the extended timestamp preferred to
//! the DOS time).

use std::fs::File;
use std::io::{BufWriter, Read, Seek, Write};
use std::path::Path;

use zip::extra_fields::ExtraField;
use zip::read::{ZipFile, ZipFileEntry};
use zip::result::ZipError;
use zip::write::FullFileOptions;
use zip::{CompressionMethod, DateTime, ZipArchive, ZipWriter};

use super::destination::{Content, Destination};
use super::names::{MemberPath, member_path};
use super::{
    ArchiveKind, BUFFER, CompressPlan, JobError, JobProgress, SourceReader, open_archive,
    write_error,
};
use crate::errors;
use crate::time::{CalendarTime, local_calendar, unix_from_local};
use crate::transfer::tar_stream::archive_path;
use crate::transfer::walk::WalkKind;

/// The type bits of a Unix mode.
const TYPE_MASK: u32 = 0o170_000;
/// The type bits of a folder.
const TYPE_FOLDER: u32 = 0o040_000;
/// The type bits of a regular file.
const TYPE_FILE: u32 = 0o100_000;
/// The type bits of a symbolic link.
const TYPE_LINK: u32 = 0o120_000;

/// The read buffer of a zip: small, because the zip crate reaches every member with a seek,
/// which empties the buffer.
const ZIP_BUFFER: usize = 8 * 1024;
/// Files from this size on get ZIP64 sizes: well below 4 GiB, so a file that does not shrink
/// (or grows a little under Deflate) still fits.
const LARGE_FILE: u64 = 2 * 1024 * 1024 * 1024;

/// The compression methods PenSSH reads.
const READABLE: [CompressionMethod; 3] = [
    CompressionMethod::Stored,
    CompressionMethod::Deflated,
    CompressionMethod::Deflate64,
];

/// Writes a `.zip` of a checked selection into the part file.
///
/// @param file the part file, just created.
/// @param plan the walked selection.
/// @param part the part file's path, never put in the archive.
/// @param archive the archive's name, for write errors.
/// @param progress the job's counters and stop flag.
/// @return Ok, or why the job ends.
pub(super) fn write(
    file: File,
    plan: &CompressPlan,
    part: &Path,
    archive: &str,
    progress: &JobProgress,
) -> Result<(), JobError> {
    let failed = |error: ZipError| zip_write_error(error, archive);
    let mut zip = ZipWriter::new(BufWriter::with_capacity(BUFFER, file));
    let mut buffer = vec![0_u8; BUFFER];
    for entry in &plan.entries {
        let name = archive_path(&entry.relative);
        match &entry.kind {
            WalkKind::Folder { modified } => {
                let options =
                    entry_options(*modified, CompressionMethod::Stored, 0).map_err(failed)?;
                zip.add_directory(format!("{name}/"), options)
                    .map_err(failed)?;
            }
            WalkKind::File {
                source,
                size,
                modified,
            } => {
                if Path::new(source) == part {
                    continue;
                }
                let mut reader = SourceReader::open(source, *size, progress)?;
                let method = if *size == 0 {
                    CompressionMethod::Stored
                } else {
                    CompressionMethod::Deflated
                };
                let options = entry_options(*modified, method, *size).map_err(failed)?;
                zip.start_file(name, options).map_err(failed)?;
                copy(&mut reader, &mut zip, &mut buffer, archive)?;
                progress.add_file();
            }
            // Checking refused a selection with these.
            WalkKind::Failed { .. } => {}
        }
    }
    let writer = zip.finish().map_err(failed)?;
    writer
        .into_inner()
        .map_err(|error| write_error(error.error(), archive))?;
    Ok(())
}

/// Copies a source file into the zip entry that was started.
///
/// @param reader the source.
/// @param zip the archive.
/// @param buffer the copy buffer.
/// @param archive the archive's name, for write errors.
/// @return Ok, or why the job ends.
fn copy<W: Write + Seek>(
    reader: &mut SourceReader<'_>,
    zip: &mut ZipWriter<W>,
    buffer: &mut [u8],
    archive: &str,
) -> Result<(), JobError> {
    loop {
        let read = reader
            .read(buffer)
            .map_err(|error| write_error(&error, archive))?;
        if read == 0 {
            return Ok(());
        }
        let chunk = buffer.get(..read).unwrap_or_default();
        zip.write_all(chunk)
            .map_err(|error| write_error(&error, archive))?;
    }
}

/// The options of one entry: its method, the DOS time (local time) and the extended timestamp
/// (UTC seconds) of the source's time, and ZIP64 for a big file ([`LARGE_FILE`]).
///
/// @param modified the source's time in seconds since 1970.
/// @param method the compression method.
/// @param size the file's size (0 for a folder).
/// @return the options.
fn entry_options(
    modified: Option<i64>,
    method: CompressionMethod,
    size: u64,
) -> Result<FullFileOptions<'static, 'static>, ZipError> {
    let options = FullFileOptions::default()
        .compression_method(method)
        .large_file(size >= LARGE_FILE)
        .last_modified_time(dos_time(modified));
    match modified.and_then(|seconds| u32::try_from(seconds).ok()) {
        Some(seconds) => options.with_extended_timestamp(Some(seconds), None, None),
        None => Ok(options),
    }
}

/// The DOS time of a source's time: its local date and time, 1980-01-01 for a time before
/// 1980 (or after 2107), now without a time.
///
/// @param modified the time in seconds since 1970.
/// @return the DOS time.
fn dos_time(modified: Option<i64>) -> DateTime {
    let Some(seconds) = modified else {
        return DateTime::default_for_write();
    };
    local_calendar(seconds)
        .and_then(|local| {
            DateTime::from_date_and_time(
                local.year,
                u8::try_from(local.month).ok()?,
                u8::try_from(local.day).ok()?,
                u8::try_from(local.hour).ok()?,
                u8::try_from(local.minute).ok()?,
                u8::try_from(local.second).ok()?,
            )
            .ok()
        })
        .unwrap_or(DateTime::DEFAULT)
}

/// The job's end for an error of the zip writer.
///
/// @param error the error.
/// @param archive the archive's name.
/// @return the job's error.
fn zip_write_error(error: ZipError, archive: &str) -> JobError {
    match error {
        ZipError::Io(error) => write_error(&error, archive),
        other => JobError::Failed(format!(
            "{archive}: {}",
            errors::sentence(&other.to_string())
        )),
    }
}

/// What a zip member is, from its name and Unix mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MemberKind {
    Folder,
    File,
    Link,
    /// A device, pipe or socket.
    Other,
}

/// Tells what a zip member is.
///
/// @param entry the member.
/// @return its kind.
fn member_kind(entry: &ZipFileEntry<'_>) -> MemberKind {
    if entry.is_dir() {
        return MemberKind::Folder;
    }
    match entry.unix_mode().map(|mode| mode & TYPE_MASK) {
        None | Some(0 | TYPE_FILE) => MemberKind::File,
        Some(TYPE_FOLDER) => MemberKind::Folder,
        Some(TYPE_LINK) => MemberKind::Link,
        Some(_) => MemberKind::Other,
    }
}

/// What the extract needs of one member, read before its content is opened.
struct MemberFacts {
    name: String,
    path: MemberPath,
    kind: MemberKind,
    method: CompressionMethod,
    size: u64,
}

/// Reads the facts of one member.
///
/// @param entry the member.
/// @return the facts.
fn member_facts(entry: &ZipFileEntry<'_>) -> MemberFacts {
    let name = match entry.name() {
        Ok(name) => name.into_owned(),
        Err(_) => String::from_utf8_lossy(entry.name_raw()).into_owned(),
    };
    // PenSSH's own check first, so a name Windows does not allow (`CON`, which the zip crate
    // also refuses on Windows) fails with its sentence; then the zip crate's check on top.
    let path = match member_path(&name) {
        MemberPath::Inside(_) if entry.enclosed_name().is_none() => MemberPath::Leaves,
        path => path,
    };
    MemberFacts {
        path,
        kind: member_kind(entry),
        method: entry.compression(),
        size: entry.size(),
        name,
    }
}

/// Extracts a `.zip` into the destination.
///
/// @param archive the archive file.
/// @param name its file name.
/// @param destination where the members go.
/// @param progress the job's counters and stop flag.
/// @return Ok, or why the whole extract ends.
pub(super) fn extract(
    archive: &Path,
    name: &str,
    destination: &mut Destination,
    progress: &JobProgress,
) -> Result<(), JobError> {
    let invalid = ArchiveKind::Zip.invalid_text(name);
    let not_valid = |_: ZipError| JobError::Failed(invalid.clone());
    let reader = open_archive(archive, name, ZIP_BUFFER, progress)?;
    let mut zip = ZipArchive::new(reader).map_err(not_valid)?;
    // Before anything is written: an encrypted member refuses the archive, and the files are
    // counted for the row.
    let mut files: u64 = 0;
    for index in 0..zip.len() {
        let entry = zip.by_index_data(index).map_err(not_valid)?;
        if entry.encrypted() {
            return Err(JobError::Failed(format!(
                "{name} is encrypted. PenSSH cannot extract encrypted zip files."
            )));
        }
        if member_kind(&entry) == MemberKind::File {
            files += 1;
        }
    }
    progress.set_files_total(files);
    destination.make_root()?;
    // Opening read the central directory at the end; the bar starts again at the first member.
    progress.set_bytes_done(0);
    for index in 0..zip.len() {
        if progress.stopped() {
            return Err(JobError::Stopped);
        }
        let facts = member_facts(&zip.by_index_data(index).map_err(not_valid)?);
        match facts.kind {
            MemberKind::Link => destination.skip_link(&facts.name),
            MemberKind::Other => destination.skip_other(&facts.name),
            MemberKind::Folder => {
                let member = zip.by_index(index).map_err(not_valid)?;
                let modified = member_time(&member);
                drop(member);
                if let Some(parts) = destination.checked_parts(&facts.name, facts.path) {
                    destination.folder(&facts.name, &parts, modified);
                }
            }
            MemberKind::File => {
                extract_file(&mut zip, index, facts, destination, &invalid, progress)?;
                progress.add_file();
            }
        }
    }
    progress.set_bytes_done(progress.counts().bytes_total);
    Ok(())
}

/// Extracts one file member.
///
/// @param zip the archive.
/// @param index the member's index.
/// @param facts the member's facts.
/// @param destination where it goes.
/// @param invalid the sentence for an archive that cannot be read.
/// @param progress the job's stop flag.
/// @return Ok (also when the file failed or was kept), or why the whole extract ends.
fn extract_file<R: Read + Seek>(
    zip: &mut ZipArchive<R>,
    index: usize,
    facts: MemberFacts,
    destination: &mut Destination,
    invalid: &str,
    progress: &JobProgress,
) -> Result<(), JobError> {
    if !READABLE.contains(&facts.method) {
        destination.fail(
            &facts.name,
            format!(
                "{} uses a compression method PenSSH cannot read ({}).",
                facts.name, facts.method
            ),
        );
        return Ok(());
    }
    let Some(parts) = destination.checked_parts(&facts.name, facts.path) else {
        return Ok(());
    };
    let Some(file) = destination.begin_file(&facts.name, &parts) else {
        return Ok(());
    };
    let mut member = zip
        .by_index(index)
        .map_err(|_| JobError::Failed(invalid.to_owned()))?;
    let modified = member_time(&member);
    let content = Content {
        reader: &mut member,
        size: Some(facts.size),
        modified,
    };
    destination.write_file(file, content, invalid, progress)
}

/// The time of a member: its extended timestamp when it has one, else its DOS time read as
/// local time.
///
/// @param member the member.
/// @return seconds since 1970, or None without a valid time.
fn member_time<R: Read>(member: &ZipFile<'_, R>) -> Option<i64> {
    let extended = member.extra_data_fields().find_map(|field| match field {
        ExtraField::ExtendedTimestamp(timestamp) => timestamp.mod_time(),
        _ => None,
    });
    if let Some(seconds) = extended {
        return Some(i64::from(seconds));
    }
    let dos = member.last_modified()?;
    unix_from_local(CalendarTime {
        year: dos.year(),
        month: u16::from(dos.month()),
        day: u16::from(dos.day()),
        hour: u16::from(dos.hour()),
        minute: u16::from(dos.minute()),
        second: u16::from(dos.second()),
    })
}
