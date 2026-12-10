//! Tar batches (docs/spec.md, Milestone 7, "Tar batches (step 4b)"): the small files of one
//! upload row go to the server in tar archives of at most [`BATCH_FILES`] files or
//! [`BATCH_BYTES`] bytes. Each archive is built here with the `tar` crate, uploaded whole to a
//! temporary file in the server temp folder (`~/.penssh-tmp/`), and only then unpacked by
//! `tar` on an exec channel, so a stop during the upload never leaves a cut file under its real
//! name. One batch takes one slot of the queue.
//!
//! - **The choice**: [`is_small`] and [`enough`] say which files and rows go in batches;
//!   [`probe`] tells once per connection whether the server has `tar`.
//! - **The archive** carries each file's and folder's modified time and `/` separators. A plain
//!   batch unpacks with `-k` (never replaces a file), an overwrite batch with `-p` (each header
//!   carries the replaced file's permission bits).
//! - **The server temp folder** is made and its old entries removed by
//!   [`prepare_temp_folder`] when a window connects.
//! - **When tar fails**, [`clean_up`] lists the destination folders once and deletes the files
//!   of the batch that tar left half written.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use russh::ChannelMsg;
use russh::client::Handle;
use russh_sftp::client::SftpSession;
use russh_sftp::client::error::Error as SftpError;
use russh_sftp::protocol::{FileAttributes, OpenFlags};
use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc;

use crate::errors;
use crate::sftp::remote::join;
use crate::ssh::connect::Client;

/// A row needs at least this many small files without a clash to use tar batches.
pub const MIN_FILES: usize = 50;
/// A file of at most this many bytes is small.
pub const SMALL_FILE: u64 = 1024 * 1024;
/// A batch holds at most this many files.
pub const BATCH_FILES: usize = 1000;
/// A batch holds at most this many file bytes.
pub const BATCH_BYTES: u64 = 64 * 1024 * 1024;
/// The server temp folder's name in the user's home.
pub const TEMP_FOLDER: &str = ".penssh-tmp";
/// Entries of the server temp folder not modified for this many seconds are removed (tar
/// archives, markers, leftovers).
pub const TEMP_MAX_AGE: i64 = 60 * 60;
/// Part files (`*.penssh-part`) in the server temp folder are removed after this many seconds
/// without a change, so an upload can be resumed after a weekend (Milestone 9).
pub const PART_MAX_AGE: i64 = 7 * 24 * 60 * 60;
/// The probe gives up after this long (no tar then).
const PROBE_TIMEOUT: Duration = Duration::from_secs(15);
/// The archive goes to the server in pieces of this size.
const CHUNK: usize = 256 * 1024;
/// Pieces the builder may make ahead of the upload.
const CHUNKS_AHEAD: usize = 8;
/// At most this much of tar's error output is kept.
const ERRORS_LIMIT: usize = 16 * 1024;
/// At most this much of tar's name list and error output is kept for the clean-up (1000
/// files with long names fit).
const REPORT_LIMIT: usize = 16 * 1024 * 1024;
/// The error tar prints for a file it never opened (with `-k`: "File exists").
const NOT_OPENED: &[u8] = b": Cannot open: ";
/// Closing the channel may take this long.
const CLOSE_WAIT: Duration = Duration::from_secs(2);
/// The mode of new files in a plain batch (the server's umask applies).
const FILE_MODE: u32 = 0o644;
/// The mode of folders in the archive (the server's umask applies).
const FOLDER_MODE: u32 = 0o755;
/// The mode of the server temp folder.
const TEMP_FOLDER_MODE: u32 = 0o700;

/// A folder that a batch creates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamFolder {
    /// The path parts below the destination.
    pub relative: Vec<String>,
    /// Seconds since 1970; None or a time before 1970 gives the folder the time it is made.
    pub modified: Option<i64>,
}

/// A file that a batch sends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamFile {
    /// The path parts below the destination.
    pub relative: Vec<String>,
    /// The full local path.
    pub source: String,
    /// The size found by Checking; the archive holds exactly this many bytes.
    pub size: u64,
    /// Seconds since 1970; None or a time before 1970 gives the file the time it is written.
    pub modified: Option<i64>,
    /// The permission bits the header carries (an overwrite batch keeps the replaced file's);
    /// None gives 0644.
    pub mode: Option<u32>,
}

/// A file of a batch on the server, for the clean-up after tar failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SentFile {
    /// The full remote path.
    pub path: String,
    /// The size of the source: a file of this size arrived whole.
    pub size: u64,
    /// The source's modified time (seconds since 1970): tar gives a whole copy this time.
    pub modified: Option<i64>,
    /// The file an overwrite batch replaces (size and time from Checking): still there
    /// unchanged when tar stopped before it, so it is not deleted.
    pub original: Option<(u64, Option<i64>)>,
}

/// How a batch ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamEnd {
    /// tar unpacked the whole archive and exited with 0.
    Finished,
    /// The upload or tar failed: the reason for the row.
    Failed(String),
    /// Stopped by Cancel, a lost connection or the window closing.
    Stopped,
}

/// Tells whether a file is small enough for a tar batch.
///
/// @param size the file's size.
/// @return true for at most [`SMALL_FILE`] bytes.
pub fn is_small(size: u64) -> bool {
    size <= SMALL_FILE
}

/// Tells whether a row has enough small files without a clash for tar batches.
///
/// @param count the number of those files.
/// @return true for at least [`MIN_FILES`].
pub fn enough(count: usize) -> bool {
    count >= MIN_FILES
}

/// Tells whether one more file fits a batch.
///
/// @param count the files already in the batch.
/// @param bytes their bytes.
/// @param size the next file's size.
/// @return true when it fits (the first file always does).
pub fn fits(count: usize, bytes: u64, size: u64) -> bool {
    count == 0 || (count < BATCH_FILES && bytes.saturating_add(size) <= BATCH_BYTES)
}

/// The number of batches some files are cut into, in their order.
///
/// @param sizes the files' sizes.
/// @return the count.
pub fn count_batches(sizes: &[u64]) -> usize {
    let mut batches = 0;
    let mut count = 0;
    let mut bytes: u64 = 0;
    for size in sizes {
        if count == 0 || !fits(count, bytes, *size) {
            batches += 1;
            count = 0;
            bytes = 0;
        }
        count += 1;
        bytes = bytes.saturating_add(*size);
    }
    batches
}

/// Puts a path in single quotes for the server's shell; a `'` becomes `'\''`.
///
/// @param text the path.
/// @return the quoted path.
pub fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// The command that unpacks a batch's archive on the server and then removes the archive.
///
/// @param destination the remote destination folder.
/// @param archive the archive's full path.
/// @param overwrite an overwrite batch: `-p` instead of `-k`.
/// tar runs with `-v` and the C locale: it prints each name it starts to write on standard
/// output (one line, escaped), and its messages are in English, for [`TarReport`].
///
/// @return `mkdir -p -- '<dest>' && env LC_ALL=C tar -xvokf '<temp>' -C '<dest>' &&
///   rm -f -- '<temp>'`.
pub fn unpack_command(destination: &str, archive: &str, overwrite: bool) -> String {
    let destination = quote(destination);
    let archive = quote(archive);
    let flags = if overwrite { "-xvopf" } else { "-xvokf" };
    format!(
        "mkdir -p -- {destination} && env LC_ALL=C tar {flags} {archive} -C {destination} && rm -f -- {archive}"
    )
}

/// What tar said while it unpacked a batch: the names it started to write (`-v`) and its error
/// output. The job fills it as the channel speaks, so a lost connection keeps what came so far.
#[derive(Debug, Default)]
pub struct TarReport {
    /// tar's standard output: one escaped name per line, printed before the entry is written.
    names: Vec<u8>,
    /// tar's error output.
    errors: Vec<u8>,
}

/// A batch's report, shared by the job and the queue.
pub type SharedReport = Arc<Mutex<TarReport>>;

impl TarReport {
    /// A report of what tar printed.
    ///
    /// @param names tar's standard output.
    /// @param errors tar's error output.
    /// @return the report.
    pub fn new(names: &[u8], errors: &[u8]) -> TarReport {
        let mut report = TarReport::default();
        report.hear_names(names);
        report.hear_errors(errors);
        report
    }

    /// Adds a piece of tar's standard output.
    ///
    /// @param data the piece.
    fn hear_names(&mut self, data: &[u8]) {
        keep_some(&mut self.names, data);
    }

    /// Adds a piece of tar's error output.
    ///
    /// @param data the piece.
    fn hear_errors(&mut self, data: &[u8]) {
        keep_some(&mut self.errors, data);
    }

    /// The files tar may have written: each name it printed on a whole line, except names it
    /// then refused with "Cannot open" (with `-k`, a file that was already there). Folders
    /// (names ending in `/`) are left out.
    ///
    /// @return archive paths as [`archive_path`] makes them.
    pub fn written(&self) -> HashSet<String> {
        let not_opened: HashSet<String> = self
            .errors
            .split(|byte| *byte == b'\n')
            .filter_map(not_opened_name)
            .collect();
        let mut lines: Vec<&[u8]> = self.names.split(|byte| *byte == b'\n').collect();
        // The last piece has no line end: tar was cut while printing it.
        lines.pop();
        lines
            .into_iter()
            .filter_map(unescape)
            .filter(|name| !name.is_empty() && !name.ends_with('/'))
            .filter(|name| !not_opened.contains(name))
            .collect()
    }
}

/// Appends data to a buffer, up to [`REPORT_LIMIT`].
///
/// @param buffer the buffer.
/// @param data the data.
fn keep_some(buffer: &mut Vec<u8>, data: &[u8]) {
    let room = REPORT_LIMIT.saturating_sub(buffer.len());
    buffer.extend_from_slice(data.get(..data.len().min(room)).unwrap_or_default());
}

/// The name in an error line `tar: <name>: Cannot open: <reason>`.
///
/// @param line one line of tar's error output.
/// @return the name, or None for any other line.
fn not_opened_name(line: &[u8]) -> Option<String> {
    let rest = line.strip_prefix(b"tar: ")?;
    // A colon inside the name is printed as `\:`, so the first bare colon ends it.
    let mut position = 0;
    while let Some(byte) = rest.get(position) {
        match byte {
            b'\\' => position += 2,
            b':' => break,
            _ => position += 1,
        }
    }
    let (name, after) = (rest.get(..position)?, rest.get(position..)?);
    if after.starts_with(NOT_OPENED) {
        unescape(name)
    } else {
        None
    }
}

/// Undoes GNU tar's escape quoting of a name (`\\`, `\n`, `\t`, `\:`, `\303` and the like).
///
/// @param text the name as tar printed it.
/// @return the name, or None when it is not valid UTF-8 or ends half way through an escape.
fn unescape(text: &[u8]) -> Option<String> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut position = 0;
    while let Some(byte) = text.get(position) {
        position += 1;
        if *byte != b'\\' {
            bytes.push(*byte);
            continue;
        }
        let escaped = *text.get(position)?;
        position += 1;
        let plain = match escaped {
            b'a' => 0x07,
            b'b' => 0x08,
            b'f' => 0x0c,
            b'n' => b'\n',
            b'r' => b'\r',
            b't' => b'\t',
            b'v' => 0x0b,
            b'0'..=b'7' => {
                let mut value = u32::from(escaped - b'0');
                for _ in 0..2 {
                    match text.get(position) {
                        Some(digit @ b'0'..=b'7') => {
                            value = value * 8 + u32::from(digit - b'0');
                            position += 1;
                        }
                        _ => break,
                    }
                }
                u8::try_from(value).ok()?
            }
            other => other,
        };
        bytes.push(plain);
    }
    String::from_utf8(bytes).ok()
}

/// The files tar may have written while unpacking a batch, for the clean-up after a failed or
/// cut unpack: a file it never named, or refused, is never touched.
///
/// @param report what tar said.
/// @return archive paths as [`archive_path`] makes them.
pub fn written_names(report: &Mutex<TarReport>) -> HashSet<String> {
    lock_report(report).written()
}

/// A new path for a batch's archive on the server: `<random>.tar` in the server temp folder,
/// or `.penssh-<random>.tar` in the destination folder when the temp folder cannot be used.
///
/// @param temp the server temp folder, or None.
/// @param destination the batch's destination folder.
/// @return the full path.
pub fn archive_path_on_server(temp: Option<&str>, destination: &str) -> String {
    let name = format!("{}.tar", crate::profiles::new_id(&[]));
    match temp {
        Some(folder) => join(folder, &name),
        None => join(destination, &format!(".penssh-{name}")),
    }
}

/// The path of an entry in the archive.
///
/// @param relative the path parts below the destination.
/// @return the parts joined with `/`.
pub fn archive_path(relative: &[String]) -> String {
    relative.join("/")
}

/// The time an archive header carries.
///
/// @param modified the source's time in seconds since 1970.
/// @param now the current time, for a missing time or one before 1970.
/// @return seconds since 1970.
fn header_time(modified: Option<i64>, now: u64) -> u64 {
    modified
        .and_then(|time| u64::try_from(time).ok())
        .unwrap_or(now)
}

/// Reads a file of the archive: exactly its size from Checking, counting the bytes read.
struct FileReader<'count> {
    file: io::Take<std::fs::File>,
    left: u64,
    source: String,
    counted: &'count Cell<u64>,
}

impl Read for FileReader<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let read = self.file.read(buffer)?;
        if read == 0 && self.left > 0 && !buffer.is_empty() {
            return Err(io::Error::other(format!(
                "The file {} got shorter while it was sent.",
                self.source
            )));
        }
        let read_bytes = u64::try_from(read).unwrap_or(0);
        self.left = self.left.saturating_sub(read_bytes);
        self.counted
            .set(self.counted.get().saturating_add(read_bytes));
        Ok(read)
    }
}

/// Writes an archive. Blocks (it reads the local files): run it in `spawn_blocking`.
///
/// @param writer where the archive goes.
/// @param folders the folders, parents first.
/// @param files the files.
/// @param counted the file bytes read so far; the builder adds to it.
/// @return the files that could not be opened (index, reason), or why the archive stopped.
pub fn build<W: Write>(
    writer: W,
    folders: &[StreamFolder],
    files: &[StreamFile],
    counted: &Cell<u64>,
) -> Result<(W, Vec<(usize, String)>), String> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let mut builder = tar::Builder::new(writer);
    for folder in folders {
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Directory);
        header.set_mode(FOLDER_MODE);
        header.set_size(0);
        header.set_mtime(header_time(folder.modified, now));
        builder
            .append_data(&mut header, archive_path(&folder.relative), io::empty())
            .map_err(|error| stopped_text(&errors::io_text(&error)))?;
    }
    let mut unreadable = Vec::new();
    for (index, file) in files.iter().enumerate() {
        let opened = match std::fs::File::open(&file.source) {
            Ok(opened) => opened,
            Err(error) => {
                unreadable.push((index, errors::io_text(&error)));
                continue;
            }
        };
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Regular);
        header.set_mode(file.mode.unwrap_or(FILE_MODE));
        header.set_size(file.size);
        header.set_mtime(header_time(file.modified, now));
        let reader = FileReader {
            file: opened.take(file.size),
            left: file.size,
            source: file.source.clone(),
            counted,
        };
        builder
            .append_data(&mut header, archive_path(&file.relative), reader)
            .map_err(|error| stopped_text(&errors::io_text(&error)))?;
    }
    let writer = builder
        .into_inner()
        .map_err(|error| stopped_text(&errors::io_text(&error)))?;
    Ok((writer, unreadable))
}

/// The reason of a batch that broke.
///
/// @param reason what went wrong, as a sentence.
/// @return "The tar batch stopped: <reason>".
pub fn stopped_text(reason: &str) -> String {
    let reason = reason.trim();
    let reason = reason.strip_suffix('.').unwrap_or(reason);
    let mut letters = reason.chars();
    let lowered = match letters.next() {
        Some(first) => first.to_lowercase().chain(letters).collect(),
        None => String::new(),
    };
    format!("The tar batch stopped: {lowered}.")
}

/// A piece of the archive and the file bytes read up to its end.
struct Chunk {
    bytes: Vec<u8>,
    file_bytes: u64,
}

/// Cuts the archive into pieces for the upload.
struct ChunkWriter<'count> {
    pending: Vec<u8>,
    sender: mpsc::Sender<Chunk>,
    counted: &'count Cell<u64>,
}

impl ChunkWriter<'_> {
    /// Hands the pending bytes to the upload; waits while it is [`CHUNKS_AHEAD`] behind.
    ///
    /// @return an error when the upload was stopped.
    fn send_pending(&mut self) -> io::Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let bytes = std::mem::replace(&mut self.pending, Vec::with_capacity(CHUNK));
        self.sender
            .blocking_send(Chunk {
                bytes,
                file_bytes: self.counted.get(),
            })
            .map_err(|_| io::Error::other("the upload was stopped"))
    }
}

impl Write for ChunkWriter<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.pending.extend_from_slice(data);
        if self.pending.len() >= CHUNK {
            self.send_pending()?;
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.send_pending()
    }
}

/// Builds the archive into the upload's pieces. Blocks: run it in `spawn_blocking`.
///
/// @param sender where the pieces go.
/// @param folders the folders.
/// @param files the files.
/// @return the files that could not be opened, or why the archive stopped.
fn build_into(
    sender: mpsc::Sender<Chunk>,
    folders: &[StreamFolder],
    files: &[StreamFile],
) -> Result<Vec<(usize, String)>, String> {
    let counted = Cell::new(0);
    let writer = ChunkWriter {
        pending: Vec::with_capacity(CHUNK),
        sender,
        counted: &counted,
    };
    let (mut writer, unreadable) = build(writer, folders, files, &counted)?;
    writer
        .flush()
        .map_err(|error| stopped_text(&errors::io_text(&error)))?;
    Ok(unreadable)
}

/// Writes the archive's pieces into a new file on the server.
///
/// @param sftp the slot's session.
/// @param path the archive's full path.
/// @param chunks the pieces from the builder; dropped when this ends, which stops the builder.
/// @param progress the file bytes uploaded so far.
/// @return the archive's size in bytes, or why the upload stopped.
async fn write_chunks(
    sftp: &SftpSession,
    path: &str,
    mut chunks: mpsc::Receiver<Chunk>,
    progress: &AtomicU64,
) -> Result<u64, String> {
    let mut remote = sftp
        .open_with_flags(
            path,
            OpenFlags::CREATE | OpenFlags::EXCLUDE | OpenFlags::WRITE,
        )
        .await
        .map_err(|error| stopped_text(&errors::sftp_text(&error)))?;
    let mut written: u64 = 0;
    while let Some(chunk) = chunks.recv().await {
        remote
            .write_all(&chunk.bytes)
            .await
            .map_err(|error| stopped_text(&errors::io_text(&error)))?;
        written = written.saturating_add(u64::try_from(chunk.bytes.len()).unwrap_or(0));
        progress.store(chunk.file_bytes, Ordering::Relaxed);
    }
    remote
        .shutdown()
        .await
        .map_err(|error| stopped_text(&errors::io_text(&error)))?;
    Ok(written)
}

/// Builds a batch's archive and uploads it whole to a new file on the server (pipelined, like a
/// file), then checks its size there. Dropping the future stops the upload; the caller then
/// deletes the archive.
///
/// @param sftp the slot's session.
/// @param path the archive's full path on the server.
/// @param folders the folders the batch creates, parents first.
/// @param files the files.
/// @param progress the file bytes uploaded so far.
/// @return the files left out because they could not be opened (index, reason), or why the
///   upload failed.
pub async fn upload_archive(
    sftp: &SftpSession,
    path: &str,
    folders: Vec<StreamFolder>,
    files: Vec<StreamFile>,
    progress: Arc<AtomicU64>,
) -> Result<Vec<(usize, String)>, String> {
    let (sender, chunks) = mpsc::channel::<Chunk>(CHUNKS_AHEAD);
    let builder = tokio::task::spawn_blocking(move || build_into(sender, &folders, &files));
    let written = write_chunks(sftp, path, chunks, &progress).await;
    let built = builder
        .await
        .unwrap_or_else(|_| Err(stopped_text("the archive could not be built")));
    // A broken archive on this side wins: the upload then only saw it end early.
    let unreadable = built?;
    let written = written?;
    let on_server = sftp
        .metadata(path)
        .await
        .map_err(|error| stopped_text(&errors::sftp_text(&error)))?;
    if on_server.size != Some(written) {
        return Err(stopped_text("the archive on the server has the wrong size"));
    }
    Ok(unreadable)
}

/// What the server said on an exec channel.
#[derive(Debug, Default)]
struct Heard {
    status: Option<u32>,
    errors: Vec<u8>,
    /// The server refused to run the command.
    refused: bool,
}

/// Reads an exec channel until it closes: the exit status and the error output.
///
/// @param reading the channel's read half.
/// @param report where the output goes as it comes (for an unpack), or None.
/// @return what was heard.
async fn listen(reading: &mut russh::ChannelReadHalf, report: Option<&Mutex<TarReport>>) -> Heard {
    let mut heard = Heard::default();
    while let Some(message) = reading.wait().await {
        match message {
            ChannelMsg::Data { data } => {
                if let Some(report) = report {
                    lock_report(report).hear_names(&data);
                }
            }
            ChannelMsg::ExtendedData { data, ext: 1 } => {
                let room = ERRORS_LIMIT.saturating_sub(heard.errors.len());
                heard
                    .errors
                    .extend_from_slice(data.get(..data.len().min(room)).unwrap_or_default());
                if let Some(report) = report {
                    lock_report(report).hear_errors(&data);
                }
            }
            ChannelMsg::ExitStatus { exit_status } => heard.status = Some(exit_status),
            ChannelMsg::Failure => {
                heard.refused = true;
                break;
            }
            ChannelMsg::Close => break,
            _ => {}
        }
    }
    heard
}

/// Locks a report; a poisoned lock still holds what was heard.
///
/// @param report the report.
/// @return the guard.
fn lock_report(report: &Mutex<TarReport>) -> std::sync::MutexGuard<'_, TarReport> {
    report
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The first line of tar's error output, with tar's escapes undone when the result prints
/// cleanly (tar runs in the C locale, which escapes non-ASCII names).
///
/// @param errors the error output.
/// @return the first non-empty line, or None.
fn first_line(errors: &[u8]) -> Option<String> {
    let line = String::from_utf8_lossy(errors)
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_owned)?;
    match unescape(line.as_bytes()) {
        Some(plain) if !plain.chars().any(char::is_control) => Some(plain),
        _ => Some(line),
    }
}

/// Tells once per connection whether the server has `tar` (`tar --version` exits with 0).
///
/// @param handle the destination's SSH session.
/// @return true when tar was found.
pub async fn probe(handle: &Handle<Client>) -> bool {
    let asking = async {
        let channel = handle.channel_open_session().await.ok()?;
        let (mut reading, writing) = channel.split();
        writing.exec(true, "tar --version").await.ok()?;
        let heard = listen(&mut reading, None).await;
        drop(writing);
        Some(heard.status == Some(0) && !heard.refused)
    };
    matches!(
        tokio::time::timeout(PROBE_TIMEOUT, asking).await,
        Ok(Some(true))
    )
}

/// Runs the unpack command of a batch on an exec channel and reads tar's exit status.
///
/// @param handle the destination's SSH session.
/// @param command the command from [`unpack_command`].
/// @param report filled with what tar prints as it prints it.
/// @return Ok when it exited with 0, otherwise the first line of the error output or "The tar
///   batch stopped: <reason>".
pub async fn unpack(
    handle: &Handle<Client>,
    command: &str,
    report: &Mutex<TarReport>,
) -> Result<(), String> {
    let channel = handle
        .channel_open_session()
        .await
        .map_err(|error| stopped_text(&errors::ssh_text(&error)))?;
    let (mut reading, writing) = channel.split();
    writing
        .exec(true, command)
        .await
        .map_err(|error| stopped_text(&errors::ssh_text(&error)))?;
    let _ = writing.eof().await;
    let heard = listen(&mut reading, Some(report)).await;
    let _ = tokio::time::timeout(CLOSE_WAIT, writing.close()).await;
    unpack_end(&heard)
}

/// Decides how an unpack ended from what the server said.
///
/// @param heard the exit status and error output.
/// @return Ok for exit status 0, otherwise the reason for the row.
fn unpack_end(heard: &Heard) -> Result<(), String> {
    if heard.status == Some(0) {
        return Ok(());
    }
    if let Some(line) = first_line(&heard.errors) {
        return Err(line);
    }
    let reason = if heard.refused {
        "the server did not run tar".to_owned()
    } else {
        match heard.status {
            Some(status) => format!("tar ended with exit status {status}"),
            None => "the server closed the channel".to_owned(),
        }
    };
    Err(stopped_text(&reason))
}

/// Makes the server temp folder `~/.penssh-tmp/` (mode 0700) when it is missing, and removes
/// its entries left by a crash, a killed PenSSH or a stopped upload: part files not modified for
/// [`PART_MAX_AGE`], everything else not modified for [`TEMP_MAX_AGE`]. Ages are measured with
/// the server's clock.
///
/// @param sftp the window's first session.
/// @return the folder's full path, or why it cannot be used.
pub async fn prepare_temp_folder(sftp: &SftpSession) -> Result<String, String> {
    let home = sftp
        .canonicalize(".")
        .await
        .map_err(|error| errors::sftp_text(&error))?;
    let folder = join(&home, TEMP_FOLDER);
    match sftp.create_dir(folder.as_str()).await {
        Ok(()) => {
            let attributes = FileAttributes {
                permissions: Some(TEMP_FOLDER_MODE),
                ..FileAttributes::empty()
            };
            sftp.set_metadata(folder.as_str(), attributes)
                .await
                .map_err(|error| errors::sftp_text(&error))?;
        }
        Err(error) => {
            let there = sftp
                .metadata(folder.as_str())
                .await
                .is_ok_and(|attributes| attributes.is_dir());
            if !there {
                return Err(errors::sftp_text(&error));
            }
        }
    }
    let now = server_now(sftp, &folder).await;
    if let Ok(entries) = sftp.read_dir(folder.as_str()).await {
        for item in entries {
            let name = item.file_name();
            if name == "." || name == ".." {
                continue;
            }
            let attributes = item.metadata();
            let modified = attributes.mtime.map(i64::from);
            if !is_old(&name, modified, now) {
                continue;
            }
            let path = join(&folder, &name);
            if attributes.is_dir() {
                let _ = sftp.remove_dir(path.as_str()).await;
            } else {
                let _ = sftp.remove_file(path.as_str()).await;
            }
        }
    }
    Ok(folder)
}

/// Tells whether an entry of the server temp folder is old enough to remove: a part file
/// (`*.penssh-part`) after [`PART_MAX_AGE`], anything else after [`TEMP_MAX_AGE`].
///
/// @param name the entry's name.
/// @param modified the entry's modified time (seconds since 1970).
/// @param now the server's time.
/// @return true when it was not modified for its age; an entry without a time stays.
pub fn is_old(name: &str, modified: Option<i64>, now: i64) -> bool {
    let age = if name.ends_with(super::pipelined::PART_ENDING) {
        PART_MAX_AGE
    } else {
        TEMP_MAX_AGE
    };
    modified.is_some_and(|time| now.saturating_sub(time) >= age)
}

/// The server's time: the modified time of an empty file made for that in the temp folder (and
/// removed), or this PC's time when that fails.
///
/// @param sftp the session.
/// @param folder the server temp folder.
/// @return seconds since 1970.
async fn server_now(sftp: &SftpSession, folder: &str) -> i64 {
    let local = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            i64::try_from(since.as_secs()).unwrap_or(i64::MAX)
        });
    let marker = join(folder, &format!("{}.now", crate::profiles::new_id(&[])));
    let Ok(mut created) = sftp
        .open_with_flags(
            marker.as_str(),
            OpenFlags::CREATE | OpenFlags::EXCLUDE | OpenFlags::WRITE,
        )
        .await
    else {
        return local;
    };
    let _ = created.shutdown().await;
    let time = sftp
        .metadata(marker.as_str())
        .await
        .ok()
        .and_then(|attributes| attributes.mtime)
        .map(i64::from);
    let _ = sftp.remove_file(marker.as_str()).await;
    time.unwrap_or(local)
}

/// What the clean-up does with a file of a failed batch found on the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    /// tar wrote it whole: done.
    Whole,
    /// The file an overwrite batch had not replaced yet: it stays, and is sent again.
    Keep,
    /// Half written by tar: deleted.
    Delete,
}

/// Decides what the clean-up does with a file of a failed batch. A plain batch's file of the
/// source's size is whole. An overwrite batch's file is whole only with the source's size and
/// time (tar sets the time after writing it); one that still has the replaced file's size and
/// time was not reached by tar and stays.
///
/// @param file the batch's file.
/// @param size the size found on the server.
/// @param modified the modified time found on the server.
/// @return the verdict.
fn verdict(file: &SentFile, size: u64, modified: Option<i64>) -> Verdict {
    let Some(original) = file.original else {
        return if size == file.size {
            Verdict::Whole
        } else {
            Verdict::Delete
        };
    };
    let is_original = original == (size, modified);
    let is_source = size == file.size && file.modified.is_some() && modified == file.modified;
    if is_source {
        Verdict::Whole
    } else if is_original {
        Verdict::Keep
    } else {
        Verdict::Delete
    }
}

/// After tar failed: lists each destination folder once and deletes the files whose size
/// differs from the source (half written by tar). Whole files stay, and so does a file an
/// overwrite batch had not replaced yet (its size and time are still those of Checking).
/// Only the files tar may have written are given (see [`written_names`]): a file tar never
/// named, or refused because it was already there, is never touched.
///
/// @param sftp a session on the window's connection.
/// @param files the batch's files tar may have written.
/// @return the paths of the whole files, or None when the server could not be reached.
pub async fn clean_up(sftp: &SftpSession, files: &[SentFile]) -> Option<HashSet<String>> {
    let mut by_folder: HashMap<&str, Vec<(&SentFile, &str)>> = HashMap::new();
    for file in files {
        if let Some((folder, name)) = file.path.rsplit_once('/') {
            let folder = if folder.is_empty() { "/" } else { folder };
            by_folder.entry(folder).or_default().push((file, name));
        }
    }
    let mut whole = HashSet::new();
    for (folder, wanted) in by_folder {
        let listed = match sftp.read_dir(folder).await {
            Ok(listed) => listed,
            // The server answered (no such folder, no permission): nothing to delete there.
            Err(SftpError::Status(_)) => continue,
            Err(_) => return None,
        };
        let present: HashMap<String, (bool, u64, Option<i64>)> = listed
            .map(|item| {
                let attributes = item.metadata();
                (
                    item.file_name(),
                    (
                        attributes.is_regular(),
                        attributes.size.unwrap_or(0),
                        attributes.mtime.map(i64::from),
                    ),
                )
            })
            .collect();
        for (file, name) in wanted {
            let Some((true, found, modified)) = present.get(name) else {
                continue;
            };
            match verdict(file, *found, *modified) {
                Verdict::Whole => {
                    whole.insert(file.path.clone());
                }
                Verdict::Keep => {}
                Verdict::Delete => match sftp.remove_file(file.path.as_str()).await {
                    Ok(()) | Err(SftpError::Status(_)) => {}
                    Err(_) => return None,
                },
            }
        }
    }
    Some(whole)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use std::collections::HashSet;

    use super::{
        BATCH_BYTES, BATCH_FILES, Heard, SentFile, StreamFile, StreamFolder, TarReport, Verdict,
        archive_path, build, count_batches, enough, fits, is_old, is_small, not_opened_name, quote,
        unescape, unpack_command, unpack_end, verdict,
    };

    #[test]
    fn small_files_and_enough_of_them() {
        assert!(is_small(1024 * 1024));
        assert!(!is_small(1024 * 1024 + 1));
        assert!(!enough(49));
        assert!(enough(50));
    }

    #[test]
    fn batches_hold_at_most_1000_files_or_64_mib() {
        assert!(fits(0, 0, BATCH_BYTES * 2), "the first file always fits");
        assert!(fits(999, 0, 1));
        assert!(!fits(BATCH_FILES, 0, 1));
        assert!(fits(1, BATCH_BYTES - 10, 10));
        assert!(!fits(1, BATCH_BYTES - 10, 11));
        assert_eq!(count_batches(&[]), 0);
        assert_eq!(count_batches(&[20 * 1024; 1000]), 1);
        assert_eq!(count_batches(&[20 * 1024; 1001]), 2);
        assert_eq!(count_batches(&[20 * 1024; 2500]), 3);
        // 65 files of 1 MiB: 64 fit the bytes, the 65th starts a second batch.
        assert_eq!(count_batches(&[1024 * 1024; 65]), 2);
    }

    #[test]
    fn the_unpack_command_quotes_its_paths() {
        assert_eq!(quote("/home/a/tmp"), "'/home/a/tmp'");
        assert_eq!(quote("/srv/it's here"), r"'/srv/it'\''s here'");
        assert_eq!(
            unpack_command("/srv/Bob's photos", "/home/a/.penssh-tmp/0f.tar", false),
            r"mkdir -p -- '/srv/Bob'\''s photos' && env LC_ALL=C tar -xvokf '/home/a/.penssh-tmp/0f.tar' -C '/srv/Bob'\''s photos' && rm -f -- '/home/a/.penssh-tmp/0f.tar'"
        );
        assert_eq!(
            unpack_command("/srv", "/t/0f.tar", true),
            "mkdir -p -- '/srv' && env LC_ALL=C tar -xvopf '/t/0f.tar' -C '/srv' && rm -f -- '/t/0f.tar'"
        );
    }

    #[test]
    fn archives_are_old_after_an_hour_and_part_files_after_7_days() {
        let now = 1_700_000_000;
        let archive = "x1y2.tar";
        assert!(is_old(archive, Some(now - 3_600), now));
        assert!(!is_old(archive, Some(now - 3_599), now));
        assert!(!is_old(archive, Some(now + 50), now));
        assert!(!is_old(archive, None, now));
        let part = "x1y2.penssh-part";
        let week = 7 * 24 * 3_600;
        assert!(
            !is_old(part, Some(now - 3_600), now),
            "a part outlives an hour"
        );
        assert!(!is_old(part, Some(now - week + 1), now));
        assert!(is_old(part, Some(now - week), now));
        assert!(!is_old(part, None, now));
    }

    #[test]
    fn headers_keep_times_modes_and_use_slashes() {
        let temp =
            std::env::temp_dir().join(format!("penssh-tar-test-{}", crate::profiles::new_id(&[])));
        std::fs::create_dir_all(temp.join("sub")).unwrap();
        let first = temp.join("a.txt");
        let second = temp.join("sub").join("Ảnh 1.jpg");
        std::fs::write(&first, b"hello").unwrap();
        std::fs::write(&second, b"0123456789").unwrap();
        let parts = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect();
        let folders = vec![
            StreamFolder {
                relative: parts(&["Holiday"]),
                modified: Some(1_600_000_000),
            },
            StreamFolder {
                relative: parts(&["Holiday", "sub"]),
                modified: Some(1_600_000_001),
            },
            StreamFolder {
                relative: parts(&["Holiday", "empty"]),
                modified: Some(1_600_000_002),
            },
        ];
        let files = vec![
            StreamFile {
                relative: parts(&["Holiday", "a.txt"]),
                source: first.display().to_string(),
                size: 5,
                modified: Some(1_614_834_367),
                mode: None,
            },
            StreamFile {
                relative: parts(&["Holiday", "sub", "Ảnh 1.jpg"]),
                source: second.display().to_string(),
                size: 10,
                modified: Some(1_614_834_368),
                mode: Some(0o600),
            },
            StreamFile {
                relative: parts(&["Holiday", "gone.txt"]),
                source: temp.join("gone.txt").display().to_string(),
                size: 3,
                modified: Some(1_614_834_369),
                mode: None,
            },
        ];
        let counted = Cell::new(0);
        let (archive, unreadable) = build(Vec::new(), &folders, &files, &counted).unwrap();
        let _ = std::fs::remove_dir_all(&temp);
        assert_eq!(counted.get(), 15, "file bytes are counted");
        assert_eq!(unreadable.len(), 1);
        assert_eq!(
            unreadable[0].0, 2,
            "a file that cannot be opened is left out"
        );

        let mut read = tar::Archive::new(archive.as_slice());
        let entries: Vec<(String, u64, u64, bool, u32)> = read
            .entries()
            .unwrap()
            .map(|entry| {
                let entry = entry.unwrap();
                let header = entry.header();
                (
                    String::from_utf8(entry.path_bytes().into_owned()).unwrap(),
                    header.mtime().unwrap(),
                    header.size().unwrap(),
                    header.entry_type().is_dir(),
                    header.mode().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            entries,
            vec![
                ("Holiday".to_owned(), 1_600_000_000, 0, true, 0o755),
                ("Holiday/sub".to_owned(), 1_600_000_001, 0, true, 0o755),
                ("Holiday/empty".to_owned(), 1_600_000_002, 0, true, 0o755),
                ("Holiday/a.txt".to_owned(), 1_614_834_367, 5, false, 0o644),
                (
                    "Holiday/sub/Ảnh 1.jpg".to_owned(),
                    1_614_834_368,
                    10,
                    false,
                    0o600
                ),
            ]
        );
        assert!(!archive.contains(&b'\\'), "no backslash anywhere");
        assert_eq!(archive_path(&parts(&["a", "b"])), "a/b");
    }

    #[test]
    fn a_shorter_file_breaks_the_archive() {
        let temp =
            std::env::temp_dir().join(format!("penssh-tar-short-{}", crate::profiles::new_id(&[])));
        std::fs::create_dir_all(&temp).unwrap();
        let file = temp.join("a.txt");
        std::fs::write(&file, b"abc").unwrap();
        let files = vec![StreamFile {
            relative: vec!["a.txt".to_owned()],
            source: file.display().to_string(),
            size: 10,
            modified: None,
            mode: None,
        }];
        let result = build(Vec::new(), &[], &files, &Cell::new(0));
        let _ = std::fs::remove_dir_all(&temp);
        let reason = result.err().unwrap();
        assert!(reason.starts_with("The tar batch stopped: "), "{reason}");
    }

    #[test]
    fn the_report_reads_the_names_tar_printed_with_their_escapes() {
        // What GNU tar 1.35 printed in the C locale for these names, with "a" and "b:c d"
        // already in the destination; the last line was cut.
        let names = b"a\n\\341\\272\\242nh 1\nback\\\\slash\nb:c d\n-dash\nnew\\nline\nq'uote\nsub/\nsub/x\nhal";
        let errors = b"tar: a: Cannot open: File exists\ntar: b\\:c d: Cannot open: File exists\ntar: Exiting with failure status due to previous errors\n";
        let written = TarReport::new(names, errors).written();
        let expected: HashSet<String> = [
            "Ảnh 1",
            "back\\slash",
            "-dash",
            "new\nline",
            "q'uote",
            "sub/x",
        ]
        .iter()
        .map(|name| (*name).to_owned())
        .collect();
        assert_eq!(written, expected);
        // A name refused for another reason was not opened either.
        let written =
            TarReport::new(b"x\ny\n", b"tar: x: Cannot open: Permission denied\n").written();
        assert_eq!(written, HashSet::from(["y".to_owned()]));
        // A write error names a file tar did open: it may be a half copy.
        let written =
            TarReport::new(b"x\n", b"tar: x: Cannot write: No space left on device\n").written();
        assert_eq!(written, HashSet::from(["x".to_owned()]));
    }

    #[test]
    fn escapes_are_undone_byte_by_byte() {
        assert_eq!(unescape(b"plain name").as_deref(), Some("plain name"));
        assert_eq!(unescape(b"a\\tb\\\\c\\:d").as_deref(), Some("a\tb\\c:d"));
        assert_eq!(unescape(b"\\303\\251t\\303\\251").as_deref(), Some("été"));
        assert_eq!(unescape(b"\\1x").as_deref(), Some("\u{1}x"));
        // Half an escape, or bytes that are not UTF-8, match no file.
        assert_eq!(unescape(b"end\\"), None);
        assert_eq!(unescape(b"\\377"), None);
        assert_eq!(unescape(b"\\777"), None);
        assert_eq!(
            not_opened_name(b"tar: -x\\: y: Cannot open: File exists").as_deref(),
            Some("-x: y")
        );
        assert_eq!(not_opened_name(b"tar: Exiting with failure status"), None);
        assert_eq!(not_opened_name(b"x: Cannot open: File exists"), None);
    }

    #[test]
    fn the_unpack_ends_with_the_exit_status_and_the_error_output() {
        let heard = |status: Option<u32>, errors: &str| Heard {
            status,
            errors: errors.as_bytes().to_vec(),
            refused: false,
        };
        assert_eq!(unpack_end(&heard(Some(0), "")), Ok(()));
        assert_eq!(
            unpack_end(&heard(
                Some(2),
                "\ntar: a.txt: Cannot open: File exists\ntar: Exiting with failure status\n"
            )),
            Err("tar: a.txt: Cannot open: File exists".to_owned())
        );
        assert_eq!(
            unpack_end(&heard(Some(2), "")),
            Err("The tar batch stopped: tar ended with exit status 2.".to_owned())
        );
        assert_eq!(
            unpack_end(&heard(None, "")),
            Err("The tar batch stopped: the server closed the channel.".to_owned())
        );
        let refused = Heard {
            status: None,
            errors: Vec::new(),
            refused: true,
        };
        assert_eq!(
            unpack_end(&refused),
            Err("The tar batch stopped: the server did not run tar.".to_owned())
        );
        // tar runs in the C locale: a non-ASCII name comes back readable.
        assert_eq!(
            unpack_end(&heard(
                Some(2),
                "tar: \\341\\272\\242nh 1.jpg: Cannot open: File exists\n"
            )),
            Err("tar: Ảnh 1.jpg: Cannot open: File exists".to_owned())
        );
    }

    #[test]
    fn a_failed_overwrite_batch_keeps_the_files_tar_did_not_reach() {
        let file = |original: Option<(u64, Option<i64>)>| SentFile {
            path: "/srv/a.txt".to_owned(),
            size: 10,
            modified: Some(2_000),
            original,
        };
        // An overwrite whose new copy has the old size: only the source's time makes it whole.
        let same_size = file(Some((10, Some(1_000))));
        assert_eq!(verdict(&same_size, 10, Some(2_000)), Verdict::Whole);
        assert_eq!(
            verdict(&same_size, 10, Some(1_000)),
            Verdict::Keep,
            "the untouched original stays and is not done"
        );
        assert_eq!(verdict(&same_size, 4, Some(1_700_000_000)), Verdict::Delete);
        let other_size = file(Some((7, Some(1_000))));
        assert_eq!(verdict(&other_size, 7, Some(1_000)), Verdict::Keep);
        assert_eq!(verdict(&other_size, 10, Some(2_000)), Verdict::Whole);
        // A plain batch: the size decides, as before.
        let plain = file(None);
        assert_eq!(verdict(&plain, 10, Some(5)), Verdict::Whole);
        assert_eq!(verdict(&plain, 3, Some(2_000)), Verdict::Delete);
    }
}
