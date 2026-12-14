//! Reading what the server's tools print while they compress or extract (docs/spec.md,
//! Milestone 12, "Progress and the end"): the `penssh-pid` line, the names the tools print as
//! they go, tar's "File exists" lines (files and links `-k` kept), and how the exit status
//! ends the row.

use std::collections::HashSet;

use super::CONNECTION_LOST;
use crate::archive::ArchiveKind;
use crate::transfer::tar_stream::{not_opened_name, unescape};

/// The line every command prints before it starts its tool.
const PID_PREFIX: &str = "penssh-pid ";
/// The end of a tar error line for a file `-k` kept.
const FILE_EXISTS_END: &str = ": Cannot open: File exists";
/// The end of every tar error line for an entry `-k` kept: a file ("Cannot open: File
/// exists"), a link ("Cannot create symlink to 'a.txt': File exists") or a hard link.
const EXISTS_END: &str = ": File exists";
/// What tar says between the name and [`EXISTS_END`] for a link that exists.
const LINK_EXISTS: [&str; 2] = [": Cannot create symlink to ", ": Cannot hard link to "];
/// The last line tar prints after errors.
const TAR_EXITING: &str = "tar: Exiting with failure status";
/// The start of tar's notice for members it strips (any quote style): a warning, no error.
const TAR_REMOVING: &str = "tar: Removing leading";
/// At most this many error lines are kept (the first one is the row's reason).
const ERROR_LINES: usize = 100;
/// A line longer than this is cut (a name is never this long).
const LINE_LIMIT: usize = 64 * 1024;

/// The tool a command runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    /// `tar -czvf`: prints each member as it starts it.
    TarCompress,
    /// `zip -r -y`: prints "adding: <name> (…)".
    ZipCompress,
    /// `tar -xvokf` or `-xzvokf`: prints each member as it starts it.
    TarExtract,
    /// `unzip -n`: prints "inflating:", "extracting:", "creating:" and "linking:" lines.
    UnzipExtract,
}

impl Tool {
    /// The tool that makes an archive of a format.
    ///
    /// @param format `Zip` or `TarGz`.
    /// @return the tool.
    pub fn compress(format: ArchiveKind) -> Tool {
        match format {
            ArchiveKind::Zip => Tool::ZipCompress,
            ArchiveKind::Tar | ArchiveKind::TarGz => Tool::TarCompress,
        }
    }

    /// The tool that extracts an archive of a kind.
    ///
    /// @param kind the archive's kind.
    /// @return the tool.
    pub fn extract(kind: ArchiveKind) -> Tool {
        match kind {
            ArchiveKind::Zip => Tool::UnzipExtract,
            ArchiveKind::Tar | ArchiveKind::TarGz => Tool::TarExtract,
        }
    }

    /// The tool's program name, for the reasons.
    ///
    /// @return "tar", "zip" or "unzip".
    pub fn program(self) -> &'static str {
        match self {
            Tool::TarCompress | Tool::TarExtract => "tar",
            Tool::ZipCompress => "zip",
            Tool::UnzipExtract => "unzip",
        }
    }

    /// Tells whether the tool is tar, whose names and messages come escaped in the C locale.
    ///
    /// @return true for tar.
    fn is_tar(self) -> bool {
        matches!(self, Tool::TarCompress | Tool::TarExtract)
    }
}

/// One whole line of standard output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Line {
    /// The shell's process id, which the tool keeps (`exec`).
    Pid(u32),
    /// The tool named a file (or a link): its name as tar has it in the archive, the archive
    /// path zip stores, or the path unzip writes.
    File(String),
    /// The tool named a folder.
    Folder(String),
    /// Anything else.
    Other,
}

/// How a command's channel ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// The command sent its exit status.
    Exited(u32),
    /// The server refused to run the command.
    Refused,
    /// The channel closed without an exit status (the connection broke).
    Closed,
}

/// What a tool printed so far.
#[derive(Debug)]
pub struct Output {
    tool: Tool,
    pid: Option<u32>,
    /// Standard output after the last whole line.
    output: Vec<u8>,
    /// Error output after the last whole line.
    errors: Vec<u8>,
    /// Error lines other than kept files, in order (at most [`ERROR_LINES`]).
    error_lines: Vec<String>,
    /// Files tar kept because they existed.
    kept: u64,
    /// Files the tool named.
    files: u64,
    /// tar's notices ("Removing leading `/' from member names"), for the Log.
    notices: Vec<String>,
    /// The names tar kept because they existed: never a file a stop leaves cut.
    kept_names: HashSet<String>,
    /// The file the tool named last, unless it refused it: the one a stop may leave cut.
    last_new: Option<String>,
}

impl Output {
    /// Nothing heard yet.
    ///
    /// @param tool the tool that runs.
    /// @return the output.
    pub fn new(tool: Tool) -> Output {
        Output {
            tool,
            pid: None,
            output: Vec::new(),
            errors: Vec::new(),
            error_lines: Vec::new(),
            kept: 0,
            files: 0,
            last_new: None,
            notices: Vec::new(),
            kept_names: HashSet::new(),
        }
    }

    /// The process id the command printed.
    ///
    /// @return the id, or None before the line came.
    pub fn pid(&self) -> Option<u32> {
        self.pid
    }

    /// The files the tool named (an extract counts the kept ones too).
    ///
    /// @return the count.
    pub fn files(&self) -> u64 {
        self.files
    }

    /// The files tar kept because they existed.
    ///
    /// @return the count (always 0 for unzip, which skips them without a line).
    pub fn kept(&self) -> u64 {
        self.kept
    }

    /// The file the tool named last, unless it refused it.
    ///
    /// @return the name as [`Line::File`] has it, or None.
    pub fn last_new(&self) -> Option<&str> {
        self.last_new.as_deref()
    }

    /// The error lines other than kept files (tar's message of a compress that ended with 1
    /// goes to the Log).
    ///
    /// @return the lines, tar's escapes undone.
    pub fn error_lines(&self) -> &[String] {
        &self.error_lines
    }

    /// Takes a piece of standard output.
    ///
    /// @param data the piece.
    /// @return the whole lines it finished, read.
    pub fn hear_output(&mut self, data: &[u8]) -> Vec<Line> {
        let lines = whole_lines(&mut self.output, data);
        lines.iter().map(|line| self.read_line(line)).collect()
    }

    /// Takes a piece of error output.
    ///
    /// @param data the piece.
    pub fn hear_errors(&mut self, data: &[u8]) {
        for line in whole_lines(&mut self.errors, data) {
            self.read_error(&line);
        }
    }

    /// Reads one line of standard output.
    ///
    /// @param line the line without its end.
    /// @return what it says.
    fn read_line(&mut self, line: &[u8]) -> Line {
        if self.pid.is_none()
            && let Some(id) = std::str::from_utf8(line)
                .ok()
                .and_then(|text| text.strip_prefix(PID_PREFIX))
                .and_then(|id| id.trim().parse::<u32>().ok())
        {
            self.pid = Some(id);
            return Line::Pid(id);
        }
        let read = match self.tool {
            Tool::TarCompress | Tool::TarExtract => tar_name(line),
            Tool::ZipCompress => zip_name(line),
            Tool::UnzipExtract => unzip_name(line),
        };
        if let Line::File(name) = &read {
            self.files += 1;
            // A name tar already refused (its error line may come first) was the user's file.
            self.last_new = if self.kept_names.contains(name) {
                None
            } else {
                Some(name.clone())
            };
        }
        read
    }

    /// Reads one line of error output.
    ///
    /// @param line the line without its end.
    fn read_error(&mut self, line: &[u8]) {
        if self.tool == Tool::TarExtract
            && let Some(name) = kept_name(line)
        {
            self.kept += 1;
            if self.last_new.as_deref() == Some(name.as_str()) {
                self.last_new = None;
            }
            self.kept_names.insert(name);
            return;
        }
        let text = String::from_utf8_lossy(line).trim().to_owned();
        if text.is_empty() || self.error_lines.len() >= ERROR_LINES {
            return;
        }
        if !self.tool.is_tar() {
            self.error_lines.push(text);
            return;
        }
        let text = readable(&text);
        if text.starts_with(TAR_REMOVING) {
            self.notices.push(text);
        } else {
            self.error_lines.push(text);
        }
    }

    /// tar's notices, for the Log as warnings.
    ///
    /// @return the lines ("tar: Removing leading `../' from member names").
    pub fn notices(&self) -> &[String] {
        &self.notices
    }

    /// Decides how the command ended (docs/spec.md, "Progress and the end"): tar extract exit 0,
    /// or 2 when every error line was a kept file (tar's "Removing leading" notices aside), is
    /// Done; unzip 0 or 1 (warnings); a tar compress 0 or 1 ("file changed as we read it"); zip
    /// 0. Anything else fails with the first real error line (not a notice, not "Exiting with
    /// failure status"), or "The command stopped: <reason>". A channel that closed without an
    /// exit status lost its connection: "Connection lost. The command may still be running…".
    ///
    /// @param ended how the channel ended.
    /// @return Ok when the job is Done, otherwise the row's reason.
    pub fn end(&self, ended: Ended) -> Result<(), String> {
        let status = match ended {
            Ended::Exited(status) => status,
            Ended::Refused => {
                return Err(command_stopped(&format!(
                    "the server did not run {}",
                    self.tool.program()
                )));
            }
            Ended::Closed => return Err(CONNECTION_LOST.to_owned()),
        };
        let done = match self.tool {
            Tool::TarCompress => status <= 1,
            Tool::ZipCompress => status == 0,
            Tool::UnzipExtract => status <= 1,
            Tool::TarExtract => {
                status == 0
                    || (status == 2
                        && self
                            .error_lines
                            .iter()
                            .all(|line| line.starts_with(TAR_EXITING)))
            }
        };
        if done {
            return Ok(());
        }
        match self
            .error_lines
            .iter()
            .find(|line| !line.starts_with(TAR_EXITING))
        {
            Some(line) => Err(line.clone()),
            None => Err(command_stopped(&format!(
                "{} ended with exit status {status}",
                self.tool.program()
            ))),
        }
    }
}

/// Moves the whole lines of a stream out of its buffer.
///
/// @param pending the bytes after the last whole line; what stays unfinished is kept there.
/// @param data the new piece.
/// @return the whole lines, without their ends.
fn whole_lines(pending: &mut Vec<u8>, data: &[u8]) -> Vec<Vec<u8>> {
    let mut lines = Vec::new();
    for byte in data {
        if *byte == b'\n' {
            lines.push(std::mem::take(pending));
        } else if pending.len() < LINE_LIMIT {
            pending.push(*byte);
        }
    }
    lines
}

/// The name in a tar error line for an entry `-k` kept because it existed: "tar: <name>:
/// Cannot open: File exists", or the same for a link ("tar: <name>: Cannot create symlink to
/// 'a.txt': File exists").
///
/// @param line one line of tar's error output.
/// @return the name, its escapes undone, or None for any other line.
fn kept_name(line: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(line);
    let text = text.trim_end();
    if text.ends_with(FILE_EXISTS_END) {
        return not_opened_name(text.as_bytes());
    }
    if !text.ends_with(EXISTS_END) {
        return None;
    }
    let rest = text.strip_prefix("tar: ")?;
    // A colon inside the name is printed as `\:`, so the first bare colon ends it.
    let bytes = rest.as_bytes();
    let mut position = 0;
    while let Some(byte) = bytes.get(position) {
        match byte {
            b'\\' => position += 2,
            b':' => break,
            _ => position += 1,
        }
    }
    let name = rest.get(..position)?;
    let after = rest.get(position..)?;
    if LINK_EXISTS.iter().any(|phrase| after.starts_with(phrase)) {
        unescape(name.as_bytes())
    } else {
        None
    }
}

/// A name tar printed with `-v`, its escapes undone.
///
/// @param line the line.
/// @return a file, a folder (ending in `/`), or Other for an empty line.
fn tar_name(line: &[u8]) -> Line {
    let name = unescape(line).unwrap_or_else(|| String::from_utf8_lossy(line).into_owned());
    named(name)
}

/// The name of a zip line "  adding: <name> (deflated 61%)".
///
/// @param line the line.
/// @return a file or a folder, or Other for any other line.
fn zip_name(line: &[u8]) -> Line {
    let text = String::from_utf8_lossy(line);
    let Some(rest) = text.trim_start().strip_prefix("adding: ") else {
        return Line::Other;
    };
    let rest = rest.trim_end();
    let name = match rest.rfind(" (") {
        Some(open) if rest.ends_with(')') => rest.get(..open).unwrap_or(rest),
        _ => rest,
    };
    named(name.to_owned())
}

/// The path of an unzip line: "  inflating: <path>", " extracting: <path>", "    linking:
/// <path>  -> <target>" (files and links) or "   creating: <path>/" (folders).
///
/// @param line the line.
/// @return a file or a folder, or Other for any other line.
fn unzip_name(line: &[u8]) -> Line {
    let text = String::from_utf8_lossy(line);
    let text = text.trim_start();
    if let Some(path) = text.strip_prefix("creating: ") {
        return Line::Folder(path.trim_end().to_owned());
    }
    let path = if let Some(path) = text
        .strip_prefix("inflating: ")
        .or_else(|| text.strip_prefix("extracting: "))
    {
        path
    } else if let Some(link) = text.strip_prefix("linking: ") {
        link.rfind(" -> ")
            .and_then(|arrow| link.get(..arrow))
            .unwrap_or(link)
    } else {
        return Line::Other;
    };
    named(path.trim_end().to_owned())
}

/// A printed name as a file or a folder.
///
/// @param name the name.
/// @return Folder for a name ending in `/`, Other for an empty one, else File.
fn named(name: String) -> Line {
    if name.is_empty() {
        Line::Other
    } else if name.ends_with('/') {
        Line::Folder(name)
    } else {
        Line::File(name)
    }
}

/// A tar error line with tar's escapes undone when the result prints cleanly.
///
/// @param line the line.
/// @return the readable line.
fn readable(line: &str) -> String {
    match unescape(line.as_bytes()) {
        Some(plain) if !plain.chars().any(char::is_control) => plain,
        _ => line.to_owned(),
    }
}

/// The reason of a command that broke.
///
/// @param reason what went wrong.
/// @return "The command stopped: <reason>."
pub fn command_stopped(reason: &str) -> String {
    let reason = reason.trim();
    let reason = reason.strip_suffix('.').unwrap_or(reason);
    let mut letters = reason.chars();
    let lowered: String = match letters.next() {
        Some(first) => first.to_lowercase().chain(letters).collect(),
        None => String::new(),
    };
    format!("The command stopped: {lowered}.")
}
