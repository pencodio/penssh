//! The destination folder of a local extract: where each member goes, the checks on the way
//! (no path through a link, junction or mount point; a file onto a folder or a folder onto a
//! file fails), existing files kept and counted, new files written as `<name>.penssh-part` and
//! renamed when whole, and the folders' times set at the end, deepest first.

use std::collections::HashSet;
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use super::names::{self, MemberPath};
use super::{BUFFER, ExtractDone, JobError, JobProgress, MemberFailure, system_time};
use crate::errors;
use crate::transfer::conflict::{FILE_EXISTS, FOLDER_EXISTS};
use crate::transfer::pipelined::download_part_name;

/// Why a member's folder cannot be used.
enum Blocked {
    /// A part of the path is a link, junction or mount point: the member is skipped.
    Link,
    /// A part of the path is a file: the member fails.
    File,
    /// The folder could not be read or made: the member fails with this sentence.
    Failed(String),
}

/// The destination of one extract and what happened in it so far.
pub(super) struct Destination {
    root: PathBuf,
    /// True once the destination folder is known to exist.
    root_made: bool,
    /// Folders below the root (as parts) known to be real folders, made or found.
    known_folders: HashSet<Vec<String>>,
    /// Folders this extract made, which get the time of their entry at the end.
    made_folders: HashSet<Vec<String>>,
    /// The times of folder entries, set at the end.
    folder_times: Vec<(Vec<String>, i64)>,
    /// The copy buffer, one for the whole extract.
    buffer: Vec<u8>,
    done: ExtractDone,
}

/// The content of a file member.
pub(super) struct Content<'reader> {
    pub(super) reader: &'reader mut dyn Read,
    /// The member's size when the archive says it, checked at the end (a cut archive gives
    /// fewer bytes).
    pub(super) size: Option<u64>,
    /// Its time in seconds since 1970.
    pub(super) modified: Option<i64>,
}

/// A file member that may be written.
pub(super) struct NewFile {
    member: String,
    target: PathBuf,
}

impl Destination {
    /// A destination folder, not made yet: [`Destination::make_root`] makes it once the archive
    /// has been found readable, so a refused archive leaves no empty folder.
    ///
    /// @param root the destination folder.
    /// @return the destination, or why it cannot be used (it is a file).
    pub(super) fn new(root: &Path) -> Result<Destination, JobError> {
        if std::fs::metadata(root).is_ok_and(|metadata| !metadata.is_dir()) {
            return Err(JobError::Failed(format!(
                "{}: {FILE_EXISTS}",
                root.display()
            )));
        }
        Ok(Destination {
            root: root.to_path_buf(),
            root_made: false,
            known_folders: HashSet::new(),
            made_folders: HashSet::new(),
            folder_times: Vec::new(),
            buffer: vec![0_u8; BUFFER],
            done: ExtractDone::default(),
        })
    }

    /// Makes the destination folder when it does not exist yet. Call it before the first member
    /// is handled and once the archive was read to its end; it does nothing the second time.
    ///
    /// @return Ok, or why the extract cannot go on.
    pub(super) fn make_root(&mut self) -> Result<(), JobError> {
        if self.root_made {
            return Ok(());
        }
        std::fs::create_dir_all(&self.root).map_err(|error| {
            JobError::Failed(format!(
                "{}: {}",
                self.root.display(),
                errors::io_text(&error)
            ))
        })?;
        self.root_made = true;
        Ok(())
    }

    /// Checks a member's path: a path that leaves the destination is skipped with its Log
    /// line, a name Windows does not allow fails the member.
    ///
    /// @param member the member's name in the archive.
    /// @param path what [`names::member_path`] (and for zip `enclosed_name`) said.
    /// @return the parts below the destination, or None when the member is done with.
    pub(super) fn checked_parts(&mut self, member: &str, path: MemberPath) -> Option<Vec<String>> {
        match path {
            MemberPath::Inside(parts) => Some(parts),
            MemberPath::Leaves => {
                self.done.skipped.push(names::leaves_line(member));
                None
            }
            MemberPath::NotAllowed(reason) => {
                self.fail(member, reason);
                None
            }
        }
    }

    /// Skips a link member with its Log line.
    ///
    /// @param member the member's name.
    pub(super) fn skip_link(&mut self, member: &str) {
        self.done.skipped.push(names::link_line(member));
    }

    /// Skips a device or pipe member with its Log line.
    ///
    /// @param member the member's name.
    pub(super) fn skip_other(&mut self, member: &str) {
        self.done.skipped.push(names::not_file_line(member));
    }

    /// Fails one member; the extract goes on.
    ///
    /// @param member the member's name.
    /// @param reason why, as a sentence.
    pub(super) fn fail(&mut self, member: &str, reason: String) {
        self.done.failures.push(MemberFailure {
            member: member.to_owned(),
            reason,
        });
    }

    /// A folder member: made when missing, used when it exists.
    ///
    /// @param member the member's name.
    /// @param parts its parts below the destination (none: the destination itself).
    /// @param modified its time in seconds since 1970, set at the end when this extract made it.
    pub(super) fn folder(&mut self, member: &str, parts: &[String], modified: Option<i64>) {
        if parts.is_empty() {
            return;
        }
        match self.make_folders(parts) {
            Ok(()) => {
                if let Some(time) = modified
                    && self.made_folders.contains(parts)
                {
                    self.folder_times.push((parts.to_vec(), time));
                }
            }
            Err(Blocked::Link) => self.done.skipped.push(names::through_link_line(member)),
            Err(Blocked::File) => self.fail(member, FILE_EXISTS.to_owned()),
            Err(Blocked::Failed(reason)) => self.fail(member, reason),
        }
    }

    /// Prepares a file member: makes its folders, and keeps a file that exists (any letter
    /// case) by counting it.
    ///
    /// @param member the member's name.
    /// @param parts its parts below the destination.
    /// @return the file to write, or None when it was kept, skipped or failed.
    pub(super) fn begin_file(&mut self, member: &str, parts: &[String]) -> Option<NewFile> {
        let Some((_, folder)) = parts.split_last() else {
            self.done.skipped.push(names::leaves_line(member));
            return None;
        };
        match self.make_folders(folder) {
            Ok(()) => {}
            Err(Blocked::Link) => {
                self.done.skipped.push(names::through_link_line(member));
                return None;
            }
            Err(Blocked::File) => {
                self.fail(member, FILE_EXISTS.to_owned());
                return None;
            }
            Err(Blocked::Failed(reason)) => {
                self.fail(member, reason);
                return None;
            }
        }
        let target = self.path_of(parts);
        match std::fs::symlink_metadata(&target) {
            Ok(existing) if existing.is_dir() => {
                self.fail(member, FOLDER_EXISTS.to_owned());
                None
            }
            Ok(_) => {
                self.done.kept += 1;
                None
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Some(NewFile {
                member: member.to_owned(),
                target,
            }),
            Err(error) => {
                self.fail(member, errors::io_text(&error));
                None
            }
        }
    }

    /// Writes a new file from the archive: into its part file, with its time, then renamed.
    /// A write error fails this file (its part is deleted); a read error is the archive's.
    ///
    /// @param file the file from [`Destination::begin_file`].
    /// @param content the member's content, size and time.
    /// @param invalid the sentence for an archive that cannot be read.
    /// @param progress the job's stop flag.
    /// @return Ok, or why the whole extract ends (the part is deleted).
    pub(super) fn write_file(
        &mut self,
        file: NewFile,
        content: Content<'_>,
        invalid: &str,
        progress: &JobProgress,
    ) -> Result<(), JobError> {
        let name = file
            .target
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let part = file.target.with_file_name(download_part_name(&name));
        let written = write_part(&part, content, &mut self.buffer, invalid, progress);
        let outcome = match written {
            Ok(()) => crate::local::rename(&part, &file.target).map_err(Written::Failed),
            Err(written) => Err(written),
        };
        match outcome {
            Ok(()) => {
                self.done.written += 1;
                Ok(())
            }
            Err(Written::NotMade(reason)) => {
                // The part file is someone else's (or nothing was made): it stays as it is.
                self.fail(&file.member, reason);
                Ok(())
            }
            Err(written) => {
                let _ = std::fs::remove_file(&part);
                match written {
                    Written::Failed(reason) | Written::NotMade(reason) => {
                        self.fail(&file.member, reason);
                        Ok(())
                    }
                    Written::Ended(error) => Err(error),
                }
            }
        }
    }

    /// Sets the times of the folders this extract made, deepest first, and gives the outcome.
    ///
    /// @return what was extracted.
    pub(super) fn finish(mut self) -> ExtractDone {
        let mut times = std::mem::take(&mut self.folder_times);
        times.sort_by_key(|(parts, _)| std::cmp::Reverse(parts.len()));
        for (parts, seconds) in times {
            if let Some(time) = system_time(seconds) {
                // A folder that keeps the extract time does no harm.
                let _ = crate::local::set_folder_time(&self.path_of(&parts), time);
            }
        }
        self.done
    }

    /// The path of some parts below the destination.
    ///
    /// @param parts the parts.
    /// @return the path.
    fn path_of(&self, parts: &[String]) -> PathBuf {
        let mut path = self.root.clone();
        for part in parts {
            path.push(part);
        }
        path
    }

    /// Makes sure every folder of a path below the destination is a real folder: made when
    /// missing, never through a link, junction or mount point.
    ///
    /// @param parts the folder's parts.
    /// @return Ok, or what is in the way.
    fn make_folders(&mut self, parts: &[String]) -> Result<(), Blocked> {
        for length in 1..=parts.len() {
            let Some(prefix) = parts.get(..length) else {
                break;
            };
            if self.known_folders.contains(prefix) {
                continue;
            }
            let path = self.path_of(prefix);
            match std::fs::symlink_metadata(&path) {
                // Junctions and mount points count as links on Windows.
                Ok(metadata) if metadata.file_type().is_symlink() => return Err(Blocked::Link),
                Ok(metadata) if metadata.is_dir() => {}
                Ok(_) => return Err(Blocked::File),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    std::fs::create_dir(&path)
                        .map_err(|error| Blocked::Failed(errors::io_text(&error)))?;
                    self.made_folders.insert(prefix.to_vec());
                }
                Err(error) => return Err(Blocked::Failed(errors::io_text(&error))),
            }
            self.known_folders.insert(prefix.to_vec());
        }
        Ok(())
    }
}

/// How writing one file went wrong.
enum Written {
    /// The part file could not be made (a file or link of that name is there, perhaps a running
    /// download's part): this file fails with the sentence and nothing is deleted.
    NotMade(String),
    /// This file fails with the sentence; the extract goes on.
    Failed(String),
    /// The whole extract ends.
    Ended(JobError),
}

/// Writes a member's content into its part file and sets its time.
///
/// @param part the part file.
/// @param content the member's content, size and time.
/// @param buffer the copy buffer.
/// @param invalid the sentence for an archive that cannot be read.
/// @param progress the job's stop flag.
/// @return Ok, or what went wrong.
fn write_part(
    part: &Path,
    content: Content<'_>,
    buffer: &mut [u8],
    invalid: &str,
    progress: &JobProgress,
) -> Result<(), Written> {
    let write_failed = |error: io::Error| Written::Failed(errors::io_text(&error));
    // Never over an existing file, and never through a link of that name.
    let mut file = File::options()
        .write(true)
        .create_new(true)
        .open(part)
        .map_err(|error| {
            if error.kind() == io::ErrorKind::AlreadyExists {
                Written::NotMade(FILE_EXISTS.to_owned())
            } else {
                Written::NotMade(errors::io_text(&error))
            }
        })?;
    let mut copied: u64 = 0;
    loop {
        if progress.stopped() {
            return Err(Written::Ended(JobError::Stopped));
        }
        let read = match content.reader.read(buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(Written::Ended(JobError::Failed(invalid.to_owned()))),
        };
        let chunk = buffer.get(..read).unwrap_or_default();
        file.write_all(chunk).map_err(write_failed)?;
        copied = copied.saturating_add(u64::try_from(read).unwrap_or(0));
    }
    if content.size.is_some_and(|size| size != copied) {
        return Err(Written::Ended(JobError::Failed(invalid.to_owned())));
    }
    if let Some(time) = content.modified.and_then(system_time) {
        file.set_modified(time).map_err(write_failed)?;
    }
    Ok(())
}
