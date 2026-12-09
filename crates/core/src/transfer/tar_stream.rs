//! The tar stream (docs/spec.md, Milestone 7, "Tar stream"): many small files of one upload row
//! go to the server as one tar archive, built here with the `tar` crate and streamed into an SSH
//! exec channel that runs `mkdir -p -- '<dest>' && tar -xokf - -C '<dest>'`. One stream takes one
//! slot of the queue.
//!
//! - **The choice**: [`worth_it`] says whether the files that do not clash are many and small
//!   enough; [`probe`] tells once per connection whether the server has `tar`.
//! - **The archive** carries each file's and folder's modified time and `/` separators; tar
//!   sets the times by itself. `-o` gives the files the server user, `-k` never replaces a file.
//! - **An early stop** (tar's error, Cancel, a lost connection) may leave half files under their
//!   real names: [`clean_up`] lists the destination folders once and deletes the files of the
//!   stream whose size differs from the source.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::io::{self, Read, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use russh::ChannelMsg;
use russh::client::Handle;
use russh::client::Msg;
use russh_sftp::client::SftpSession;
use russh_sftp::client::error::Error as SftpError;
use tokio::sync::mpsc;

use crate::errors;
use crate::ssh::connect::Client;

/// A row needs at least this many files without a clash to go as a tar stream.
pub const MIN_FILES: usize = 50;
/// The average size of those files may be at most this many bytes.
pub const MAX_AVERAGE_SIZE: u64 = 1024 * 1024;
/// The probe gives up after this long (no tar then).
const PROBE_TIMEOUT: Duration = Duration::from_secs(15);
/// The archive goes into the channel in pieces of this size.
const CHUNK: usize = 256 * 1024;
/// Pieces the builder may make ahead of the channel.
const CHUNKS_AHEAD: usize = 8;
/// At most this much of tar's error output is kept.
const ERRORS_LIMIT: usize = 16 * 1024;
/// After the channel refuses data, tar's answer is awaited this long.
const ANSWER_WAIT: Duration = Duration::from_secs(5);
/// Closing the channel may take this long.
const CLOSE_WAIT: Duration = Duration::from_secs(2);
/// The mode of files in the archive (the server's umask applies).
const FILE_MODE: u32 = 0o644;
/// The mode of folders in the archive (the server's umask applies).
const FOLDER_MODE: u32 = 0o755;

/// A folder that the stream creates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamFolder {
    /// The path parts below the destination.
    pub relative: Vec<String>,
    /// Seconds since 1970; None or a time before 1970 gives the folder the time it is made.
    pub modified: Option<i64>,
}

/// A file that the stream sends.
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
}

/// How a stream ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamEnd {
    /// tar read the whole archive and exited with 0.
    Finished,
    /// tar failed or the stream broke: the reason for the row.
    Failed(String),
    /// Stopped by Cancel, a lost connection or the window closing.
    Stopped,
}

/// What a stream did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamResult {
    pub end: StreamEnd,
    /// Files that could not be opened, left out of the archive: (index in the files, reason).
    pub unreadable: Vec<(usize, String)>,
}

/// Tells whether the files of a row that do not clash are worth a tar stream: at least
/// [`MIN_FILES`] of them, with an average size of at most [`MAX_AVERAGE_SIZE`].
///
/// @param sizes the sizes of the files without a clash.
/// @return true when they should go as one stream (if the server has tar).
pub fn worth_it(sizes: &[u64]) -> bool {
    if sizes.len() < MIN_FILES {
        return false;
    }
    let total: u128 = sizes.iter().map(|size| u128::from(*size)).sum();
    let count = u128::try_from(sizes.len()).unwrap_or(u128::MAX);
    total <= count.saturating_mul(u128::from(MAX_AVERAGE_SIZE))
}

/// Puts a path in single quotes for the server's shell; a `'` becomes `'\''`.
///
/// @param text the path.
/// @return the quoted path.
pub fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// The command the exec channel runs.
///
/// @param destination the remote destination folder.
/// @return `mkdir -p -- '<dest>' && tar -xokf - -C '<dest>'`.
pub fn command(destination: &str) -> String {
    let quoted = quote(destination);
    format!("mkdir -p -- {quoted} && tar -xokf - -C {quoted}")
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
        header.set_mode(FILE_MODE);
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

/// The reason of a stream that broke.
///
/// @param reason what went wrong, as a sentence.
/// @return "The tar stream stopped: <reason>".
pub fn stopped_text(reason: &str) -> String {
    let reason = reason.trim();
    let reason = reason.strip_suffix('.').unwrap_or(reason);
    let mut letters = reason.chars();
    let lowered = match letters.next() {
        Some(first) => first.to_lowercase().chain(letters).collect(),
        None => String::new(),
    };
    format!("The tar stream stopped: {lowered}.")
}

/// A piece of the archive and the file bytes read up to its end.
struct Chunk {
    bytes: Vec<u8>,
    file_bytes: u64,
}

/// Cuts the archive into pieces for the channel.
struct ChunkWriter<'count> {
    pending: Vec<u8>,
    sender: mpsc::Sender<Chunk>,
    counted: &'count Cell<u64>,
}

impl ChunkWriter<'_> {
    /// Hands the pending bytes to the channel side; waits while it is [`CHUNKS_AHEAD`] behind.
    ///
    /// @return an error when the stream was stopped.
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
            .map_err(|_| io::Error::other("the stream was stopped"))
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

/// Builds the archive into the channel side's pieces. Blocks: run it in `spawn_blocking`.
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
/// @return what was heard.
async fn listen(reading: &mut russh::ChannelReadHalf) -> Heard {
    let mut heard = Heard::default();
    while let Some(message) = reading.wait().await {
        match message {
            ChannelMsg::ExtendedData { data, ext: 1 } => {
                let room = ERRORS_LIMIT.saturating_sub(heard.errors.len());
                heard
                    .errors
                    .extend_from_slice(data.get(..data.len().min(room)).unwrap_or_default());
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

/// The first line of tar's error output.
///
/// @param errors the error output.
/// @return the first non-empty line, or None.
fn first_line(errors: &[u8]) -> Option<String> {
    String::from_utf8_lossy(errors)
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_owned)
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
        let heard = listen(&mut reading).await;
        drop(writing);
        Some(heard.status == Some(0) && !heard.refused)
    };
    matches!(
        tokio::time::timeout(PROBE_TIMEOUT, asking).await,
        Ok(Some(true))
    )
}

/// Sends the pieces of the archive into the channel, then the end of the input.
///
/// @param writing the channel's write half.
/// @param chunks the pieces from the builder.
/// @param progress the file bytes written into the channel.
/// @return the reason when the channel refused the data.
async fn send_chunks(
    writing: &russh::ChannelWriteHalf<Msg>,
    mut chunks: mpsc::Receiver<Chunk>,
    progress: &AtomicU64,
) -> Result<(), String> {
    while let Some(chunk) = chunks.recv().await {
        writing
            .data_bytes(chunk.bytes)
            .await
            .map_err(|error| errors::ssh_text(&error))?;
        progress.store(chunk.file_bytes, Ordering::Relaxed);
    }
    writing
        .eof()
        .await
        .map_err(|error| errors::ssh_text(&error))
}

/// Streams the files as one tar archive into `tar` on the server. Folders come first, so empty
/// folders are made too.
///
/// @param handle the destination's SSH session.
/// @param destination the remote folder the paths are below.
/// @param folders the folders the stream creates, parents first.
/// @param files the files.
/// @param progress the file bytes written into the channel so far.
/// @param stop ends when the stream must stop (Cancel, a lost connection, closing).
/// @return how it ended, and the files left out because they could not be opened.
pub async fn send(
    handle: &Handle<Client>,
    destination: &str,
    folders: Vec<StreamFolder>,
    files: Vec<StreamFile>,
    progress: Arc<AtomicU64>,
    stop: impl Future<Output = ()>,
) -> StreamResult {
    let failed = |reason: String| StreamResult {
        end: StreamEnd::Failed(reason),
        unreadable: Vec::new(),
    };
    let mut stop = std::pin::pin!(stop);
    let opened = tokio::select! {
        opened = handle.channel_open_session() => opened,
        () = &mut stop => {
            return StreamResult { end: StreamEnd::Stopped, unreadable: Vec::new() };
        }
    };
    let channel = match opened {
        Ok(channel) => channel,
        Err(error) => return failed(stopped_text(&errors::ssh_text(&error))),
    };
    let (mut reading, writing) = channel.split();
    if let Err(error) = writing.exec(true, command(destination)).await {
        return failed(stopped_text(&errors::ssh_text(&error)));
    }
    let (sender, chunks) = mpsc::channel::<Chunk>(CHUNKS_AHEAD);
    let builder = tokio::task::spawn_blocking(move || build_into(sender, &folders, &files));
    let (sent, heard) = {
        let mut sending = std::pin::pin!(send_chunks(&writing, chunks, &progress));
        let mut listening = std::pin::pin!(listen(&mut reading));
        let mut sent: Option<Result<(), String>> = None;
        let heard = loop {
            tokio::select! {
                result = &mut sending, if sent.is_none() => {
                    let broken = result.is_err();
                    sent = Some(result);
                    if broken {
                        // tar's error output may say why the channel stopped taking data.
                        break tokio::time::timeout(ANSWER_WAIT, &mut listening).await.ok();
                    }
                }
                heard = &mut listening => break Some(heard),
                () = &mut stop => {
                    // The builder stops when its pieces have nowhere to go.
                    let _ = tokio::time::timeout(CLOSE_WAIT, writing.close()).await;
                    return StreamResult { end: StreamEnd::Stopped, unreadable: Vec::new() };
                }
            }
        };
        (sent, heard)
    };
    let _ = tokio::time::timeout(CLOSE_WAIT, writing.close()).await;
    let built = builder
        .await
        .unwrap_or_else(|_| Err(stopped_text("the archive could not be built")));
    let unreadable = match &built {
        Ok(unreadable) => unreadable.clone(),
        Err(_) => Vec::new(),
    };
    let end = stream_end(built.err(), sent, heard);
    StreamResult { end, unreadable }
}

/// Decides how a stream ended. A broken archive on this side wins over tar's answer, since tar
/// may accept an archive that just stops.
///
/// @param built why the archive could not be built, if it could not.
/// @param sent how sending ended (None when tar ended first).
/// @param heard what tar said (None when it did not answer).
/// @return the end.
fn stream_end(
    built: Option<String>,
    sent: Option<Result<(), String>>,
    heard: Option<Heard>,
) -> StreamEnd {
    if let Some(reason) = built {
        return StreamEnd::Failed(reason);
    }
    let sent_reason = match &sent {
        Some(Err(reason)) => Some(reason.clone()),
        _ => None,
    };
    let Some(heard) = heard else {
        return StreamEnd::Failed(stopped_text(
            sent_reason
                .as_deref()
                .unwrap_or("the server did not answer"),
        ));
    };
    if heard.status == Some(0) && matches!(sent, Some(Ok(()))) {
        return StreamEnd::Finished;
    }
    if let Some(line) = first_line(&heard.errors) {
        return StreamEnd::Failed(line);
    }
    let reason = if heard.refused {
        "the server did not run tar".to_owned()
    } else if let Some(reason) = sent_reason {
        reason
    } else {
        match heard.status {
            Some(status) => format!("tar ended with exit status {status}"),
            None => "the server closed the channel".to_owned(),
        }
    };
    StreamEnd::Failed(stopped_text(&reason))
}

/// After a stream stopped early: lists each destination folder of the stream once and deletes
/// the files whose size differs from the source (half written by tar). Whole files stay.
///
/// @param sftp a session on the window's connection.
/// @param files (full remote path, size of the source) of the stream's files.
/// @return the paths of the whole files, or None when the server could not be reached.
pub async fn clean_up(sftp: &SftpSession, files: &[(String, u64)]) -> Option<HashSet<String>> {
    let mut by_folder: HashMap<&str, Vec<(&str, &str, u64)>> = HashMap::new();
    for (path, size) in files {
        if let Some((folder, name)) = path.rsplit_once('/') {
            let folder = if folder.is_empty() { "/" } else { folder };
            by_folder
                .entry(folder)
                .or_default()
                .push((path.as_str(), name, *size));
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
        let present: HashMap<String, (bool, u64)> = listed
            .map(|item| {
                let attributes = item.metadata();
                (
                    item.file_name(),
                    (attributes.is_regular(), attributes.size.unwrap_or(0)),
                )
            })
            .collect();
        for (path, name, size) in wanted {
            match present.get(name) {
                Some((true, found)) if *found == size => {
                    whole.insert(path.to_owned());
                }
                Some((true, _)) => match sftp.remove_file(path).await {
                    Ok(()) | Err(SftpError::Status(_)) => {}
                    Err(_) => return None,
                },
                _ => {}
            }
        }
    }
    Some(whole)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::{
        Heard, StreamEnd, StreamFile, StreamFolder, archive_path, build, command, quote,
        stream_end, worth_it,
    };

    #[test]
    fn the_choice_needs_fifty_small_files() {
        let kib = 1024;
        assert!(!worth_it(&[20 * kib; 49]));
        assert!(worth_it(&[20 * kib; 50]));
        // An average of exactly 1 MiB still goes; one byte more does not.
        assert!(worth_it(&[1024 * kib; 50]));
        let mut over = vec![1024 * kib; 50];
        over[0] += 1;
        assert!(!worth_it(&over));
        // Big and small files average out.
        let mut mixed = vec![0; 60];
        mixed[0] = 60 * 1024 * kib;
        assert!(worth_it(&mixed));
        mixed[1] = 1;
        assert!(!worth_it(&mixed));
    }

    #[test]
    fn the_command_quotes_the_destination() {
        assert_eq!(quote("/home/a/tmp"), "'/home/a/tmp'");
        assert_eq!(quote("/srv/it's here"), r"'/srv/it'\''s here'");
        assert_eq!(
            command("/srv/Bob's photos"),
            r"mkdir -p -- '/srv/Bob'\''s photos' && tar -xokf - -C '/srv/Bob'\''s photos'"
        );
    }

    #[test]
    fn headers_keep_times_and_use_slashes() {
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
            },
            StreamFile {
                relative: parts(&["Holiday", "sub", "Ảnh 1.jpg"]),
                source: second.display().to_string(),
                size: 10,
                modified: Some(1_614_834_368),
            },
            StreamFile {
                relative: parts(&["Holiday", "gone.txt"]),
                source: temp.join("gone.txt").display().to_string(),
                size: 3,
                modified: Some(1_614_834_369),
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
        let entries: Vec<(String, u64, u64, bool)> = read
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
                )
            })
            .collect();
        assert_eq!(
            entries,
            vec![
                ("Holiday".to_owned(), 1_600_000_000, 0, true),
                ("Holiday/sub".to_owned(), 1_600_000_001, 0, true),
                ("Holiday/empty".to_owned(), 1_600_000_002, 0, true),
                ("Holiday/a.txt".to_owned(), 1_614_834_367, 5, false),
                ("Holiday/sub/Ảnh 1.jpg".to_owned(), 1_614_834_368, 10, false),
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
        }];
        let result = build(Vec::new(), &[], &files, &Cell::new(0));
        let _ = std::fs::remove_dir_all(&temp);
        let reason = result.err().unwrap();
        assert!(reason.starts_with("The tar stream stopped: "), "{reason}");
    }

    #[test]
    fn the_end_comes_from_the_exit_status_and_the_error_output() {
        let heard = |status: Option<u32>, errors: &str| Heard {
            status,
            errors: errors.as_bytes().to_vec(),
            refused: false,
        };
        assert_eq!(
            stream_end(None, Some(Ok(())), Some(heard(Some(0), ""))),
            StreamEnd::Finished
        );
        assert_eq!(
            stream_end(
                None,
                Some(Ok(())),
                Some(heard(
                    Some(2),
                    "\ntar: a.txt: Cannot open: File exists\ntar: Exiting with failure status\n"
                ))
            ),
            StreamEnd::Failed("tar: a.txt: Cannot open: File exists".to_owned())
        );
        assert_eq!(
            stream_end(None, Some(Ok(())), Some(heard(Some(2), ""))),
            StreamEnd::Failed("The tar stream stopped: tar ended with exit status 2.".to_owned())
        );
        assert_eq!(
            stream_end(None, None, Some(heard(None, ""))),
            StreamEnd::Failed("The tar stream stopped: the server closed the channel.".to_owned())
        );
        assert_eq!(
            stream_end(
                None,
                Some(Err("Connection reset by the server.".to_owned())),
                None
            ),
            StreamEnd::Failed("The tar stream stopped: connection reset by the server.".to_owned())
        );
        // A broken archive fails even when tar was happy with what it got.
        assert_eq!(
            stream_end(
                Some("The tar stream stopped: the file got shorter.".to_owned()),
                Some(Ok(())),
                Some(heard(Some(0), ""))
            ),
            StreamEnd::Failed("The tar stream stopped: the file got shorter.".to_owned())
        );
    }
}
