//! `.tar.gz`, `.tgz` and `.tar` files on this PC (docs/spec.md, Milestone 12, "Local jobs"):
//! writing a `.tar.gz` from a checked selection (GNU long names, modes 0644 and 0755, times
//! kept, through flate2's gzip writer), and extracting any of the three (links and devices
//! skipped, a cut or broken file refused).

use std::fs::File;
use std::io::{self, BufWriter, Read};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use flate2::Compression;
use flate2::read::MultiGzDecoder;
use flate2::write::GzEncoder;

use super::destination::{Content, Destination};
use super::names::member_path;
use super::{
    ArchiveKind, BUFFER, CompressPlan, JobError, JobProgress, SourceReader, open_archive,
    write_error,
};
use crate::transfer::tar_stream::{FILE_MODE, FOLDER_MODE, archive_path};
use crate::transfer::walk::WalkKind;

/// Writes a `.tar.gz` of a checked selection into the part file.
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
    let failed = |error: io::Error| write_error(&error, archive);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let gzip = GzEncoder::new(
        BufWriter::with_capacity(BUFFER, file),
        Compression::default(),
    );
    let mut builder = tar::Builder::new(gzip);
    for entry in &plan.entries {
        let path = archive_path(&entry.relative);
        match &entry.kind {
            WalkKind::Folder { modified } => {
                let mut header = tar::Header::new_gnu();
                header.set_entry_type(tar::EntryType::Directory);
                header.set_mode(FOLDER_MODE);
                header.set_size(0);
                header.set_mtime(header_time(*modified, now));
                builder
                    .append_data(&mut header, &path, io::empty())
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
                let reader = SourceReader::open(source, *size, progress)?;
                let mut header = tar::Header::new_gnu();
                header.set_entry_type(tar::EntryType::Regular);
                header.set_mode(FILE_MODE);
                header.set_size(*size);
                header.set_mtime(header_time(*modified, now));
                builder
                    .append_data(&mut header, &path, reader)
                    .map_err(failed)?;
                progress.add_file();
            }
            // Checking refused a selection with these.
            WalkKind::Failed { .. } => {}
        }
    }
    let gzip = builder.into_inner().map_err(failed)?;
    let buffered = gzip.finish().map_err(failed)?;
    buffered
        .into_inner()
        .map_err(|error| write_error(error.error(), archive))?;
    Ok(())
}

/// The time a header carries.
///
/// @param modified the source's time in seconds since 1970.
/// @param now the current time, for a missing time or one before 1970.
/// @return seconds since 1970.
fn header_time(modified: Option<i64>, now: u64) -> u64 {
    modified
        .and_then(|time| u64::try_from(time).ok())
        .unwrap_or(now)
}

/// Extracts a `.tar`, `.tar.gz` or `.tgz` into the destination.
///
/// @param archive the archive file.
/// @param name its file name.
/// @param kind `Tar` or `TarGz`.
/// @param destination where the members go.
/// @param progress the job's counters and stop flag.
/// @return Ok, or why the whole extract ends.
pub(super) fn extract(
    archive: &Path,
    name: &str,
    kind: ArchiveKind,
    destination: &mut Destination,
    progress: &JobProgress,
) -> Result<(), JobError> {
    let invalid = kind.invalid_text(name);
    let not_valid = |_: io::Error| JobError::Failed(invalid.clone());
    let reader = open_archive(archive, name, BUFFER, progress)?;
    let stream: Box<dyn Read + '_> = if kind == ArchiveKind::TarGz {
        Box::new(MultiGzDecoder::new(reader))
    } else {
        Box::new(reader)
    };
    let mut tar = tar::Archive::new(stream);
    for entry in tar.entries().map_err(not_valid)? {
        if progress.stopped() {
            return Err(JobError::Stopped);
        }
        let mut entry = entry.map_err(not_valid)?;
        destination.make_root()?;
        let member = String::from_utf8_lossy(&entry.path_bytes()).into_owned();
        let entry_type = entry.header().entry_type();
        let modified = entry
            .header()
            .mtime()
            .ok()
            .and_then(|seconds| i64::try_from(seconds).ok());
        if entry_type.is_pax_global_extensions() {
            continue;
        }
        if entry_type.is_symlink() || entry_type.is_hard_link() {
            destination.skip_link(&member);
            continue;
        }
        if entry_type.is_dir() {
            if let Some(parts) = destination.checked_parts(&member, member_path(&member)) {
                destination.folder(&member, &parts, modified);
            }
            continue;
        }
        let sparse = entry_type.is_gnu_sparse();
        if !(entry_type.is_file() || entry_type.is_contiguous() || sparse) {
            destination.skip_other(&member);
            continue;
        }
        if let Some(parts) = destination.checked_parts(&member, member_path(&member))
            && let Some(file) = destination.begin_file(&member, &parts)
        {
            // A sparse member reads back larger than it is stored.
            let size = (!sparse).then(|| entry.size());
            let content = Content {
                reader: &mut entry,
                size,
                modified,
            };
            destination.write_file(file, content, &invalid, progress)?;
        }
        progress.add_file();
    }
    // The rest of the stream: a cut .tar.gz shows only at the gzip end and its checksum.
    io::copy(&mut tar.into_inner(), &mut io::sink()).map_err(not_valid)?;
    // An archive without members still makes its folder.
    destination.make_root()
}
