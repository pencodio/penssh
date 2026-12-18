//! Going on from where a file stopped (docs/spec.md, Milestone 9, "Pause, resume and
//! interrupted transfers"): the part file a stopped try left, what the try found out while it ran
//! (shared with the queue), and the check before a part file is trusted.
//!
//! A part file is trusted only when the source still has the size and modified time recorded
//! when the part was started, the part is not longer than the source, and its last 1 MiB (all of
//! it when shorter) is byte for byte the same as the source at the same place. Anything else
//! starts the file again from its beginning.

use std::future::Future;
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};

use russh_sftp::client::SftpSession;
use tokio::io::{AsyncReadExt, AsyncSeekExt};

use crate::errors;

/// The end of a part file compared with the source before it is trusted.
pub const TAIL: u64 = 1024 * 1024;

/// The part file of a file that stopped before it was done.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartFile {
    /// The part file's full path: on the server for an upload, on this PC for a download.
    pub path: String,
    /// The source's size when the part file was started.
    pub size: u64,
    /// The source's modified time then (seconds since 1970).
    pub modified: Option<i64>,
}

/// What one try of a file found out while it ran, shared by the job and the queue: the part
/// file it writes, where it went on from, and whether an old part file did not match.
#[derive(Debug, Default)]
pub struct FileTrack {
    part: Mutex<Option<PartFile>>,
    resumed_at: AtomicU64,
    mismatch: AtomicBool,
    started: AtomicBool,
}

impl FileTrack {
    /// Locks the part file, also after a panic elsewhere.
    ///
    /// @return the guard.
    fn lock_part(&self) -> MutexGuard<'_, Option<PartFile>> {
        match self.part.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    /// Notes the part file this try writes (once it exists).
    ///
    /// @param part the part file.
    pub fn set_part(&self, part: PartFile) {
        *self.lock_part() = Some(part);
    }

    /// The part file this try writes.
    ///
    /// @return the part file, or None before it was made (or when the try made none).
    pub fn part(&self) -> Option<PartFile> {
        self.lock_part().clone()
    }

    /// Notes that this try went on from a part file.
    ///
    /// @param offset the bytes that were already there.
    pub fn set_resumed_at(&self, offset: u64) {
        self.resumed_at.store(offset, Ordering::Relaxed);
    }

    /// The bytes that were already there when this try went on, 0 for a try from the
    /// beginning.
    ///
    /// @return the offset.
    pub fn resumed_at(&self) -> u64 {
        self.resumed_at.load(Ordering::Relaxed)
    }

    /// Notes that this try knows where it starts: it looked at the part file of before, or
    /// had none.
    pub fn note_started(&self) {
        self.started.store(true, Ordering::Relaxed);
    }

    /// Tells whether this try knows where it starts ([`FileTrack::note_started`]).
    ///
    /// @return true once it looked at the part file of before.
    pub fn started(&self) -> bool {
        self.started.load(Ordering::Relaxed)
    }

    /// Notes that the part file of before did not match and was deleted.
    pub fn note_mismatch(&self) {
        self.mismatch.store(true, Ordering::Relaxed);
    }

    /// Takes the mismatch note, so it is logged once.
    ///
    /// @return true when the part file of before did not match since the last call.
    pub fn take_mismatch(&self) -> bool {
        self.mismatch.swap(false, Ordering::Relaxed)
    }
}

/// The Log line of a part file that did not match.
///
/// @param name the file's name.
/// @return the line.
pub fn mismatch_line(name: &str) -> String {
    format!(
        "{name}: the part sent before does not match any more; sending it again from the beginning."
    )
}

/// Where a file goes on from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resume {
    /// The part file matches: the rest is sent from this offset.
    From(u64),
    /// There is no part file (or an empty one): the file starts at byte 0.
    Fresh,
    /// The part file does not match: it is deleted and the file starts at byte 0.
    Mismatch,
}

/// What the facts alone say about a part file, before its end is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Facts {
    /// Decided without reading.
    Decided(Resume),
    /// The part's end must equal the source's: compare `length` bytes at `offset`; a match goes
    /// on from `resume_at`.
    CompareTail {
        offset: u64,
        length: u64,
        resume_at: u64,
    },
}

/// Looks at the sizes and times of a part file and its source.
///
/// @param part the part file as it was recorded.
/// @param size the source's size now.
/// @param modified the source's modified time now.
/// @param part_size the part file's size now, or None when it is gone.
/// @return the decision, or the range to compare.
pub fn compare_facts(
    part: &PartFile,
    size: u64,
    modified: Option<i64>,
    part_size: Option<u64>,
) -> Facts {
    let Some(part_size) = part_size else {
        return Facts::Decided(Resume::Fresh);
    };
    if size != part.size || modified != part.modified || part_size > size {
        return Facts::Decided(Resume::Mismatch);
    }
    if part_size == 0 {
        return Facts::Decided(Resume::Fresh);
    }
    let length = part_size.min(TAIL);
    Facts::CompareTail {
        offset: part_size - length,
        length,
        resume_at: part_size,
    }
}

/// Something bytes can be read from at an offset: the source or the part file of a transfer.
pub trait ReadAt {
    /// Reads exactly `length` bytes at `offset`.
    ///
    /// @param offset where to start.
    /// @param length how many bytes.
    /// @return the bytes, or why they could not be read (also when the file is shorter).
    fn read_at(
        &mut self,
        offset: u64,
        length: u64,
    ) -> impl Future<Output = Result<Vec<u8>, String>> + Send;
}

/// The check before going on: the facts, then the part's end against the source's.
///
/// @param part the part file as it was recorded.
/// @param size the source's size now.
/// @param modified the source's modified time now.
/// @param part_size the part file's size now, or None when it is gone.
/// @param source reads the source.
/// @param part_reader reads the part file.
/// @return where to go on from, or why the source could not be read (the file fails then).
pub async fn check<S: ReadAt, P: ReadAt>(
    part: &PartFile,
    size: u64,
    modified: Option<i64>,
    part_size: Option<u64>,
    source: &mut S,
    part_reader: &mut P,
) -> Result<Resume, String> {
    let (offset, length, resume_at) = match compare_facts(part, size, modified, part_size) {
        Facts::Decided(resume) => return Ok(resume),
        Facts::CompareTail {
            offset,
            length,
            resume_at,
        } => (offset, length, resume_at),
    };
    let Ok(written) = part_reader.read_at(offset, length).await else {
        // A part file that cannot be read is not trusted.
        return Ok(Resume::Mismatch);
    };
    let expected = source.read_at(offset, length).await?;
    if written == expected {
        Ok(Resume::From(resume_at))
    } else {
        Ok(Resume::Mismatch)
    }
}

/// Reads a local file at an offset, off the async loop.
pub struct LocalReader {
    pub path: PathBuf,
}

impl ReadAt for LocalReader {
    fn read_at(
        &mut self,
        offset: u64,
        length: u64,
    ) -> impl Future<Output = Result<Vec<u8>, String>> + Send {
        let path = self.path.clone();
        async move {
            tokio::task::spawn_blocking(move || read_local(&path, offset, length))
                .await
                .unwrap_or_else(|_| Err("The file could not be read.".to_owned()))
        }
    }
}

/// Reads bytes of a local file. Blocks.
///
/// @param path the file.
/// @param offset where to start.
/// @param length how many bytes.
/// @return the bytes, or why not.
fn read_local(path: &std::path::Path, offset: u64, length: u64) -> Result<Vec<u8>, String> {
    let length = usize::try_from(length).map_err(|_| "The file is too big.".to_owned())?;
    let mut file = std::fs::File::open(path).map_err(|error| errors::io_text(&error))?;
    file.seek(SeekFrom::Start(offset))
        .map_err(|error| errors::io_text(&error))?;
    let mut bytes = vec![0_u8; length];
    file.read_exact(&mut bytes)
        .map_err(|error| errors::io_text(&error))?;
    Ok(bytes)
}

/// Reads a remote file at an offset over SFTP.
pub struct RemoteReader<'session> {
    pub sftp: &'session SftpSession,
    pub path: String,
}

impl ReadAt for RemoteReader<'_> {
    async fn read_at(&mut self, offset: u64, length: u64) -> Result<Vec<u8>, String> {
        let length = usize::try_from(length).map_err(|_| "The file is too big.".to_owned())?;
        let mut file = self
            .sftp
            .open(self.path.as_str())
            .await
            .map_err(|error| errors::sftp_text(&error))?;
        file.seek(SeekFrom::Start(offset))
            .await
            .map_err(|error| errors::io_text(&error))?;
        let mut bytes = vec![0_u8; length];
        file.read_exact(&mut bytes)
            .await
            .map_err(|error| errors::io_text(&error))?;
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use std::future::Future;
    use std::path::PathBuf;

    use super::{
        Facts, FileTrack, LocalReader, PartFile, ReadAt, Resume, TAIL, check, compare_facts,
    };

    /// A file in memory (the fake session's side of a transfer).
    struct Memory {
        bytes: Vec<u8>,
        reads: usize,
    }

    impl ReadAt for Memory {
        fn read_at(
            &mut self,
            offset: u64,
            length: u64,
        ) -> impl Future<Output = Result<Vec<u8>, String>> + Send {
            self.reads += 1;
            let start = usize::try_from(offset).unwrap();
            let end = start + usize::try_from(length).unwrap();
            let read = self
                .bytes
                .get(start..end)
                .map(<[u8]>::to_vec)
                .ok_or_else(|| "short".to_owned());
            async move { read }
        }
    }

    /// Bytes that differ at every place, so a shifted tail never matches.
    ///
    /// @param length how many.
    /// @return the bytes.
    fn source_bytes(length: usize) -> Vec<u8> {
        (0..length)
            .map(|index| u8::try_from(index % 251).unwrap())
            .collect()
    }

    /// The record of an upload part file of a source of a size, made at a fixed time.
    ///
    /// @param size the source size the part was made for.
    /// @return the record.
    fn record(size: u64) -> PartFile {
        PartFile {
            path: "/home/a/.penssh-tmp/x.penssh-part".to_owned(),
            size,
            modified: Some(1_700_000_000),
        }
    }

    /// Runs a future to its end on a one-thread runtime.
    ///
    /// @param future the future.
    /// @return its output.
    fn run<T>(future: impl Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(future)
    }

    #[test]
    fn the_facts_decide_before_anything_is_read() {
        let part = record(3_000_000);
        assert_eq!(
            compare_facts(&part, 3_000_000, part.modified, None),
            Facts::Decided(Resume::Fresh),
            "a missing part starts at 0"
        );
        assert_eq!(
            compare_facts(&part, 3_000_000, part.modified, Some(0)),
            Facts::Decided(Resume::Fresh)
        );
        assert_eq!(
            compare_facts(&part, 3_000_001, part.modified, Some(10)),
            Facts::Decided(Resume::Mismatch),
            "a changed source size"
        );
        assert_eq!(
            compare_facts(&part, 3_000_000, Some(1_700_000_001), Some(10)),
            Facts::Decided(Resume::Mismatch),
            "a changed source time"
        );
        assert_eq!(
            compare_facts(&part, 3_000_000, part.modified, Some(3_000_001)),
            Facts::Decided(Resume::Mismatch),
            "a part longer than the source"
        );
        assert_eq!(
            compare_facts(&part, 3_000_000, part.modified, Some(2_500_000)),
            Facts::CompareTail {
                offset: 2_500_000 - TAIL,
                length: TAIL,
                resume_at: 2_500_000
            },
            "the last 1 MiB"
        );
        assert_eq!(
            compare_facts(&part, 3_000_000, part.modified, Some(1000)),
            Facts::CompareTail {
                offset: 0,
                length: 1000,
                resume_at: 1000
            },
            "all of a short part"
        );
    }

    #[test]
    fn the_same_tail_goes_on_and_a_changed_byte_starts_again() {
        let source = source_bytes(3_000_000);
        let part = record(3_000_000);
        let resumed = run(check(
            &part,
            3_000_000,
            part.modified,
            Some(2_000_000),
            &mut Memory {
                bytes: source.clone(),
                reads: 0,
            },
            &mut Memory {
                bytes: source.get(..2_000_000).unwrap().to_vec(),
                reads: 0,
            },
        ));
        assert_eq!(resumed, Ok(Resume::From(2_000_000)));

        let mut changed = source.get(..2_000_000).unwrap().to_vec();
        *changed.last_mut().unwrap() ^= 0xff;
        let resumed = run(check(
            &part,
            3_000_000,
            part.modified,
            Some(2_000_000),
            &mut Memory {
                bytes: source.clone(),
                reads: 0,
            },
            &mut Memory {
                bytes: changed,
                reads: 0,
            },
        ));
        assert_eq!(resumed, Ok(Resume::Mismatch));

        // A byte changed before the last 1 MiB is not looked at.
        let mut early = source.get(..2_000_000).unwrap().to_vec();
        *early.first_mut().unwrap() ^= 0xff;
        let resumed = run(check(
            &part,
            3_000_000,
            part.modified,
            Some(2_000_000),
            &mut Memory {
                bytes: source,
                reads: 0,
            },
            &mut Memory {
                bytes: early,
                reads: 0,
            },
        ));
        assert_eq!(resumed, Ok(Resume::From(2_000_000)));
    }

    #[test]
    fn a_mismatch_found_by_the_facts_reads_nothing() {
        let part = record(100);
        let mut source = Memory {
            bytes: source_bytes(100),
            reads: 0,
        };
        let mut written = Memory {
            bytes: source_bytes(200),
            reads: 0,
        };
        let resumed = run(check(
            &part,
            100,
            part.modified,
            Some(200),
            &mut source,
            &mut written,
        ));
        assert_eq!(resumed, Ok(Resume::Mismatch));
        assert_eq!(source.reads + written.reads, 0);
    }

    #[test]
    fn a_source_that_cannot_be_read_fails_and_an_unreadable_part_starts_again() {
        let part = record(100);
        let resumed = run(check(
            &part,
            100,
            part.modified,
            Some(50),
            &mut Memory {
                bytes: Vec::new(),
                reads: 0,
            },
            &mut Memory {
                bytes: source_bytes(50),
                reads: 0,
            },
        ));
        assert_eq!(resumed, Err("short".to_owned()));
        let resumed = run(check(
            &part,
            100,
            part.modified,
            Some(50),
            &mut Memory {
                bytes: source_bytes(100),
                reads: 0,
            },
            &mut Memory {
                bytes: Vec::new(),
                reads: 0,
            },
        ));
        assert_eq!(resumed, Ok(Resume::Mismatch));
    }

    #[test]
    fn temporary_files_are_compared_at_the_same_offset() {
        let folder =
            std::env::temp_dir().join(format!("penssh-resume-{}", crate::profiles::new_id(&[])));
        std::fs::create_dir_all(&folder).unwrap();
        let source_path = folder.join("source.bin");
        let part_path = folder.join("source.bin.penssh-part");
        let source = source_bytes(2_500_000);
        std::fs::write(&source_path, &source).unwrap();
        std::fs::write(&part_path, source.get(..1_800_000).unwrap()).unwrap();
        let part = PartFile {
            path: part_path.to_string_lossy().into_owned(),
            size: 2_500_000,
            modified: None,
        };
        let reader = |path: &PathBuf| LocalReader { path: path.clone() };
        let resumed = run(check(
            &part,
            2_500_000,
            None,
            Some(1_800_000),
            &mut reader(&source_path),
            &mut reader(&part_path),
        ));
        assert_eq!(resumed, Ok(Resume::From(1_800_000)));

        let mut changed = source.get(..1_800_000).unwrap().to_vec();
        *changed.get_mut(1_799_000).unwrap() ^= 1;
        std::fs::write(&part_path, &changed).unwrap();
        let resumed = run(check(
            &part,
            2_500_000,
            None,
            Some(1_800_000),
            &mut reader(&source_path),
            &mut reader(&part_path),
        ));
        assert_eq!(resumed, Ok(Resume::Mismatch));

        std::fs::remove_file(&part_path).unwrap();
        let resumed = run(check(
            &part,
            2_500_000,
            None,
            None,
            &mut reader(&source_path),
            &mut reader(&part_path),
        ));
        assert_eq!(resumed, Ok(Resume::Fresh), "a part that is gone");
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn the_track_keeps_the_part_and_logs_a_mismatch_once() {
        let track = FileTrack::default();
        assert_eq!(track.part(), None);
        track.set_part(record(5));
        assert_eq!(track.part(), Some(record(5)));
        assert!(!track.take_mismatch());
        track.note_mismatch();
        assert!(track.take_mismatch());
        assert!(!track.take_mismatch());
        track.set_resumed_at(42);
        assert_eq!(track.resumed_at(), 42);
    }
}
