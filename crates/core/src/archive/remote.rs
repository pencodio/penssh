//! Compress and extract on the server (docs/spec.md, Milestone 12, "Remote jobs"): the tools
//! probe, the commands, running them on an exec channel of the window's connection, and
//! stopping them. PenSSH never reads or writes an archive's bytes here; only the server's
//! `tar`, `gzip`, `zip` and `unzip` do.
//!
//! - Every command runs under `sh -c` with the paths as positional arguments (so the login
//!   shell never parses a path), prints `penssh-pid $$` and then `exec`s its tool, so the tool
//!   has that process id. A compress gives the tool its names on standard input.
//! - Cancel and a closing window run `kill -TERM <pid>` on another exec channel and wait up to
//!   [`KILL_WAIT`] for the command to end. A compress then deletes its part file; an extract
//!   the file the tool named last, unless the tool refused it.
//! - `output.rs` reads what the tools print and decides how the command ended.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use russh::client::{Handle, Msg};
use russh::{ChannelMsg, ChannelReadHalf, ChannelWriteHalf};
use russh_sftp::client::SftpSession;
use russh_sftp::client::error::Error as SftpError;
use russh_sftp::protocol::StatusCode;
use tokio::time::Instant;

use super::{ArchiveKind, ArchiveTools, CompressDone, ExtractDone, JobError, JobProgress, ToolSet};
use crate::archive::names::{archive_kind, line_break_problem};
use crate::errors;
use crate::sftp::remote::{RemoteFs, join};
use crate::ssh::connect::Client;
use crate::transfer::conflict::FILE_EXISTS;
use crate::transfer::pipelined::{remove_remote_part, upload_part_name};
use crate::transfer::tar_stream::{CLOSE_WAIT, PROBE_TIMEOUT, quote};
use crate::transfer::walk::{WalkKind, walk_remote};

mod output;

pub use output::{Ended, Line, Output, Tool, command_stopped};

/// The probe: prints the name of each tool the server has (`cp` and `mv` for a paste on the
/// server, Milestone 13).
pub const TOOLS_COMMAND: &str = "sh -c 'for t in tar gzip zip unzip cp mv; do command -v \"$t\" \
                                 >/dev/null 2>&1 && echo \"$t\"; done; exit 0'";
/// Why remote rows fail when the connection drops.
pub const CONNECTION_LOST: &str =
    "Connection lost. The command may still be running on the server.";
/// After Cancel, the command gets this long to end once it was told to stop.
pub const KILL_WAIT: Duration = Duration::from_secs(2);
/// How often a running command looks at its stop flag.
const STOP_CHECK: Duration = Duration::from_millis(100);
/// At most this much of the probe's answer is read.
const PROBE_LIMIT: usize = 4096;

/// What the probe heard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProbeAnswer {
    /// The server refused the exec request.
    Refused,
    /// The command's standard output.
    Printed(Vec<u8>),
    /// No answer in time, or the channel could not be opened.
    Nothing,
}

/// The tools a probe answer tells of.
///
/// @param answer what the probe heard.
/// @return `NoCommands` for a refused exec, otherwise the tools found (none without an answer).
pub fn tools_from(answer: &ProbeAnswer) -> ArchiveTools {
    let printed = match answer {
        ProbeAnswer::Refused => return ArchiveTools::NoCommands,
        ProbeAnswer::Nothing => return ArchiveTools::Found(ToolSet::default()),
        ProbeAnswer::Printed(printed) => printed,
    };
    let mut tools = ToolSet::default();
    for line in String::from_utf8_lossy(printed).lines() {
        match line.trim() {
            "tar" => tools.tar = true,
            "gzip" => tools.gzip = true,
            "zip" => tools.zip = true,
            "unzip" => tools.unzip = true,
            "cp" => tools.cp = true,
            "mv" => tools.mv = true,
            _ => {}
        }
    }
    ArchiveTools::Found(tools)
}

/// The Log line of the probe: "Archive tools on the server: tar, gzip (zip and unzip not
/// found)", or the line of a server that does not run commands.
///
/// @param tools what the probe found.
/// @return the line, or None while the tools are unknown.
pub fn tools_line(tools: ArchiveTools) -> Option<String> {
    let set = match tools {
        ArchiveTools::Unknown => return None,
        ArchiveTools::NoCommands => {
            return Some(
                "The server does not run commands: Compress and Extract are off in the remote \
                 pane."
                    .to_owned(),
            );
        }
        ArchiveTools::Found(set) => set,
    };
    let all = [
        ("tar", set.tar),
        ("gzip", set.gzip),
        ("zip", set.zip),
        ("unzip", set.unzip),
    ];
    Some(found_line("Archive tools on the server", &all))
}

/// The Log line of the probe for a paste on the server, only when `cp` or `mv` is missing:
/// "Copy tools on the server: cp (mv not found)".
///
/// @param tools what the probe found.
/// @return the line, or None when both were found, while the tools are unknown, or on a server
///   that does not run commands (its line is [`tools_line`]'s).
pub fn copy_tools_line(tools: ArchiveTools) -> Option<String> {
    let ArchiveTools::Found(set) = tools else {
        return None;
    };
    if set.cp && set.mv {
        return None;
    }
    Some(found_line(
        "Copy tools on the server",
        &[("cp", set.cp), ("mv", set.mv)],
    ))
}

/// A Log line of the probe: "<label>: tar, gzip (zip and unzip not found)".
///
/// @param label the start of the line.
/// @param all each tool's name and whether it was found.
/// @return the line.
fn found_line(label: &str, all: &[(&str, bool)]) -> String {
    let found: Vec<&str> = all
        .iter()
        .filter(|(_, there)| *there)
        .map(|(name, _)| *name)
        .collect();
    let missing: Vec<&str> = all
        .iter()
        .filter(|(_, there)| !*there)
        .map(|(name, _)| *name)
        .collect();
    let found_text = if found.is_empty() {
        "none".to_owned()
    } else {
        found.join(", ")
    };
    match missing.split_last() {
        None => format!("{label}: {found_text}"),
        Some((last, [])) => format!("{label}: {found_text} ({last} not found)"),
        Some((last, others)) => format!(
            "{label}: {found_text} ({} and {last} not found)",
            others.join(", ")
        ),
    }
}

/// Asks the server once per connection which archive tools it has, within the probe's 15 s.
///
/// @param handle the window's SSH session to the server.
/// @return the tools.
pub async fn probe(handle: &Handle<Client>) -> ArchiveTools {
    let asking = async {
        let Ok(channel) = handle.channel_open_session().await else {
            return ProbeAnswer::Nothing;
        };
        let (mut reading, writing) = channel.split();
        if writing.exec(true, TOOLS_COMMAND).await.is_err() {
            return ProbeAnswer::Nothing;
        }
        let mut printed = Vec::new();
        while let Some(message) = reading.wait().await {
            match message {
                ChannelMsg::Data { data } => {
                    let room = PROBE_LIMIT.saturating_sub(printed.len());
                    printed.extend_from_slice(data.get(..data.len().min(room)).unwrap_or_default());
                }
                ChannelMsg::Failure => return ProbeAnswer::Refused,
                ChannelMsg::Close => break,
                _ => {}
            }
        }
        ProbeAnswer::Printed(printed)
    };
    let answer = tokio::time::timeout(PROBE_TIMEOUT, asking)
        .await
        .unwrap_or(ProbeAnswer::Nothing);
    tools_from(&answer)
}

/// The command of a compress: in the folder, removes an old part file, prints its pid and runs
/// `tar -czvf` (C locale) or `zip -r -y` on the names from standard input.
///
/// @param format `Zip` or `TarGz`.
/// @param folder the folder of the selected names, where the archive goes.
/// @param part the part file's name in that folder.
/// @return the command line.
pub fn compress_command(format: ArchiveKind, folder: &str, part: &str) -> String {
    let tool = match format {
        ArchiveKind::Zip => "exec zip -r -y \"$2\" -@",
        ArchiveKind::Tar | ArchiveKind::TarGz => "exec env LC_ALL=C tar -czvf \"$2\" -T -",
    };
    format!(
        "sh -c 'cd -- \"$1\" && rm -f -- \"$2\" && echo \"penssh-pid $$\" && {tool}' sh {} {}",
        quote(folder),
        quote(part)
    )
}

/// The command of an extract: makes the destination, prints its pid and runs `tar -xvokf`
/// (`-xzvokf` for a `.tar.gz`; C locale) or `unzip -n`, which never replace a file.
///
/// @param kind the archive's kind.
/// @param into the destination folder.
/// @param archive the archive's full path.
/// @return the command line.
pub fn extract_command(kind: ArchiveKind, into: &str, archive: &str) -> String {
    let tool = match kind {
        ArchiveKind::Zip => "exec unzip -n \"$2\" -d \"$1\"",
        ArchiveKind::Tar => "exec env LC_ALL=C tar -xvokf \"$2\" -C \"$1\"",
        ArchiveKind::TarGz => "exec env LC_ALL=C tar -xzvokf \"$2\" -C \"$1\"",
    };
    // unzip reads its archive name as a pattern: `backup*.zip` would also open backup1.zip.
    let archive = if kind == ArchiveKind::Zip {
        without_wildcards(archive)
    } else {
        archive.to_owned()
    };
    format!(
        "sh -c 'mkdir -p -- \"$1\" && echo \"penssh-pid $$\" && {tool}' sh {} {}",
        quote(into),
        quote(&archive)
    )
}

/// Escapes the characters unzip reads as a pattern (`*`, `?`, `[` and `\`) with `\`.
///
/// @param path the archive's path.
/// @return the path unzip reads as itself.
fn without_wildcards(path: &str) -> String {
    let mut escaped = String::with_capacity(path.len());
    for character in path.chars() {
        if matches!(character, '*' | '?' | '[' | '\\') {
            escaped.push('\\');
        }
        escaped.push(character);
    }
    escaped
}

/// The standard input of a compress: each selected name as `./<name>` on a line of its own
/// (so a name starting with `-` is never an option). tar reads the names with its escapes
/// (`--unquote` is its default), so a `\` goes to tar as `\\`; zip reads them as they are.
///
/// @param format `Zip` or `TarGz`.
/// @param names the selected names (without line breaks).
/// @return the bytes.
pub fn names_input(format: ArchiveKind, names: &[String]) -> Vec<u8> {
    let mut input = String::new();
    for name in names {
        input.push_str("./");
        if format == ArchiveKind::Zip {
            input.push_str(name);
        } else {
            input.push_str(&name.replace('\\', "\\\\"));
        }
        input.push('\n');
    }
    input.into_bytes()
}

/// A remote compress after Checking.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RemotePlan {
    /// The number of files (links inside folders count as files: the tools store them).
    pub files: u64,
    /// Their bytes.
    pub bytes: u64,
    /// The size of each file by its path below the pane folder (`Holiday/a.txt`).
    sizes: HashMap<String, u64>,
}

impl RemotePlan {
    /// The size Checking found for a name a tool printed.
    ///
    /// @param name the name (`./Holiday/a.txt` or `Holiday/a.txt`).
    /// @return the size, 0 for a name Checking did not see.
    pub fn size_of(&self, name: &str) -> u64 {
        self.sizes
            .get(without_dot_slash(name))
            .copied()
            .unwrap_or(0)
    }
}

/// Checking of a remote compress: walks the selected entries over SFTP for the file count
/// and sizes of the bar. The tool, not the walk, decides what can be packed: links (also
/// broken ones and links to folders, which the walk does not follow) count as files of no
/// bytes, and so does what the walk could not read (the tool then says why).
///
/// @param sftp the window's first session.
/// @param folder the pane's folder.
/// @param names the selected names in it.
/// @return the plan.
pub async fn check_compress<S: RemoteFs + Send + 'static>(
    sftp: &Arc<S>,
    folder: &str,
    names: &[String],
) -> RemotePlan {
    let mut plan = RemotePlan::default();
    for name in names {
        let walked = walk_remote(sftp, &join(folder, name)).await;
        plan.files = plan
            .files
            .saturating_add(u64::try_from(walked.skipped.len()).unwrap_or(u64::MAX));
        for entry in walked.entries {
            match entry.kind {
                WalkKind::Failed { .. } => plan.files += 1,
                WalkKind::File { size, .. } => {
                    plan.files += 1;
                    plan.bytes = plan.bytes.saturating_add(size);
                    plan.sizes.insert(entry.relative.join("/"), size);
                }
                WalkKind::Folder { .. } => {}
            }
        }
    }
    plan
}

/// The window's connection to the server, for a job.
#[derive(Clone)]
pub struct Server {
    /// The SSH session: the commands run on exec channels of it.
    pub handle: Arc<Handle<Client>>,
    /// The window's first SFTP session: the part rename and the deletes.
    pub sftp: Arc<SftpSession>,
}

/// Makes a new archive on the server: the tool writes `.<archive>.penssh-part` in the folder,
/// which is renamed to the archive's name over SFTP when the tool ended well, never over an
/// existing file. A compress that failed or stopped deletes its part file.
///
/// @param server the connection.
/// @param folder the pane's folder.
/// @param names the selected names.
/// @param archive the archive's name (its ending gives the format).
/// @param plan what Checking found.
/// @param progress the try's counters and stop flag; its leftover is the part file while the
///   part may be on the server.
/// @return what was packed or why not, and the tool's messages for the Log as warnings (tar's
///   notices, and its message of a compress that ended with 1).
pub async fn compress(
    server: &Server,
    folder: &str,
    names: &[String],
    archive: &str,
    plan: &RemotePlan,
    progress: &JobProgress,
) -> (Result<CompressDone, JobError>, Vec<String>) {
    let Some(format) = archive_kind(archive).filter(|kind| kind.can_compress()) else {
        let reason = "The name must end in .zip or .tar.gz.".to_owned();
        return (Err(JobError::Failed(reason)), Vec::new());
    };
    if let Some(problem) = line_break_problem(names) {
        return (Err(JobError::Failed(problem)), Vec::new());
    }
    let part = join(folder, &upload_part_name(archive));
    let target = join(folder, archive);
    progress.set_bytes_total(plan.bytes);
    progress.set_files_total(plan.files);
    progress.set_leftover(Some(part.clone()));
    let command = compress_command(format, folder, &upload_part_name(archive));
    let mut output = Output::new(Tool::compress(format));
    let input = names_input(format, names);
    let ran = run(
        &server.handle,
        &command,
        &input,
        &mut output,
        progress,
        |_, lines| {
            for line in lines {
                if let Line::File(name) = line {
                    progress.add_file();
                    progress.add_bytes(plan.size_of(name));
                }
            }
        },
    )
    .await;
    let mut messages = output.notices().to_vec();
    let ended = match ran {
        // A Cancel after the tool ended still leaves no archive.
        Ok(Ran::Stopped) => {
            delete_part(server, &part, progress).await;
            return (Err(JobError::Stopped), messages);
        }
        Ok(Ran::Ended(_)) if progress.stopped() => {
            delete_part(server, &part, progress).await;
            return (Err(JobError::Stopped), messages);
        }
        // The connection broke: the part stays remembered for a Retry.
        Ok(Ran::Ended(Ended::Closed)) => {
            return (Err(JobError::Failed(CONNECTION_LOST.to_owned())), messages);
        }
        Ok(Ran::Ended(ended)) => output.end(ended),
        Err(reason) => Err(reason),
    };
    if let Err(reason) = ended {
        delete_part(server, &part, progress).await;
        return (Err(JobError::Failed(reason)), messages);
    }
    if let Err(reason) = rename_part(&server.sftp, &part, &target).await {
        delete_part(server, &part, progress).await;
        return (Err(JobError::Failed(reason)), messages);
    }
    progress.set_leftover(None);
    messages.extend_from_slice(output.error_lines());
    let done = CompressDone {
        archive: target.into(),
        files: plan.files,
        bytes: plan.bytes,
    };
    (Ok(done), messages)
}

/// Extracts an archive on the server into a folder, which is made when it does not exist.
/// Files that exist are kept (tar counts them; unzip skips them without a word).
///
/// @param server the connection.
/// @param archive the archive's full path.
/// @param into the destination folder.
/// @param progress the try's counters and stop flag; its leftover is the file the tool named
///   last while the tool may still write it.
/// @return what was extracted, or why the job failed or stopped (files written before stay);
///   and tar's notices for the Log as warnings.
pub async fn extract(
    server: &Server,
    archive: &str,
    into: &str,
    progress: &JobProgress,
) -> (Result<ExtractDone, JobError>, Vec<String>) {
    let name = archive.rsplit('/').next().unwrap_or(archive);
    let Some(kind) = archive_kind(name) else {
        let reason = format!("{name} is not a .zip, .tar, .tar.gz or .tgz file.");
        return (Err(JobError::Failed(reason)), Vec::new());
    };
    let tool = Tool::extract(kind);
    let command = extract_command(kind, into, archive);
    let mut output = Output::new(tool);
    let ran = run(
        &server.handle,
        &command,
        &[],
        &mut output,
        progress,
        |heard, lines| {
            for line in lines {
                if matches!(line, Line::File(_)) {
                    progress.add_file();
                }
            }
            progress.set_leftover(
                heard
                    .last_new()
                    .and_then(|named| leftover_path(tool, into, named)),
            );
        },
    )
    .await;
    let result = match ran {
        Ok(Ran::Stopped) => {
            if let Some(cut) = progress.leftover() {
                delete_part(server, &cut, progress).await;
            }
            Err(JobError::Stopped)
        }
        Ok(Ran::Ended(ended)) => {
            // The tool ended by itself: what it wrote is whole. Without an exit status the
            // connection broke and the last file stays remembered for a Retry.
            if ended != Ended::Closed {
                progress.set_leftover(None);
            }
            output
                .end(ended)
                .map(|()| ExtractDone {
                    written: output.files().saturating_sub(output.kept()),
                    kept: output.kept(),
                    skipped: Vec::new(),
                    failures: Vec::new(),
                })
                .map_err(JobError::Failed)
        }
        Err(reason) => Err(JobError::Failed(reason)),
    };
    (result, output.notices().to_vec())
}

/// Deletes what a try on the server left (a Retry after a lost connection), before it runs
/// again.
///
/// @param sftp the window's first session.
/// @param path the part file or the cut file.
pub async fn remove_leftover(sftp: &SftpSession, path: &str) {
    let _ = remove_remote_part(sftp, path).await;
}

/// The full path of a file a tool named, for the clean-up after a stop: a tar member below
/// the destination, or a path unzip printed inside the destination.
///
/// @param tool the tool.
/// @param into the destination folder.
/// @param named the name as the tool printed it.
/// @return the path, or None when the name does not stay inside the destination.
pub fn leftover_path(tool: Tool, into: &str, named: &str) -> Option<String> {
    let relative = match tool {
        Tool::UnzipExtract => {
            let inside = if into == "/" {
                named.strip_prefix('/')
            } else {
                named
                    .strip_prefix(into)
                    .and_then(|rest| rest.strip_prefix('/'))
            };
            inside?
        }
        Tool::TarExtract => named,
        Tool::TarCompress | Tool::ZipCompress => return None,
    };
    let mut parts = Vec::new();
    for part in relative.split('/') {
        match part {
            "." => {}
            "" | ".." => return None,
            plain => parts.push(plain),
        }
    }
    if parts.is_empty() {
        return None;
    }
    Some(join(into, &parts.join("/")))
}

/// A name without a leading `./`.
///
/// @param name the name.
/// @return the rest.
fn without_dot_slash(name: &str) -> &str {
    name.strip_prefix("./").unwrap_or(name)
}

/// Deletes a part or cut file; when it is gone the try leaves nothing.
///
/// @param server the connection.
/// @param path the file.
/// @param progress the try: its leftover is cleared once the file is gone.
async fn delete_part(server: &Server, path: &str, progress: &JobProgress) {
    if remove_remote_part(&server.sftp, path).await {
        progress.set_leftover(None);
    }
}

/// Renames a finished part file to the archive's name, never over an existing file.
///
/// @param sftp the session.
/// @param part the part file.
/// @param target the archive's path.
/// @return the reason when it failed ("A file with this name exists." when the name is taken).
async fn rename_part(sftp: &SftpSession, part: &str, target: &str) -> Result<(), String> {
    match sftp.symlink_metadata(target).await {
        Ok(_) => return Err(FILE_EXISTS.to_owned()),
        Err(SftpError::Status(status)) if status.status_code == StatusCode::NoSuchFile => {}
        Err(error) => return Err(errors::sftp_text(&error)),
    }
    match sftp.rename(part, target).await {
        Ok(()) => Ok(()),
        Err(error) => {
            if sftp.symlink_metadata(target).await.is_ok() {
                Err(FILE_EXISTS.to_owned())
            } else {
                Err(errors::sftp_text(&error))
            }
        }
    }
}

/// What a command prints, read as it comes: the archive tools' [`Output`], or the script of a
/// paste on the server (`paste::remote`).
pub(crate) trait CommandOutput {
    /// What one whole line of standard output says.
    type Line;

    /// Takes a piece of standard output.
    ///
    /// @param data the piece.
    /// @return the whole lines it finished, read.
    fn take_output(&mut self, data: &[u8]) -> Vec<Self::Line>;

    /// Takes a piece of error output.
    ///
    /// @param data the piece.
    fn take_errors(&mut self, data: &[u8]);

    /// The process id the command printed first (`penssh-pid $$`).
    ///
    /// @return the id, or None before the line came.
    fn process_id(&self) -> Option<u32>;

    /// Standard input to send now, after the output heard so far (a paste on the server hands
    /// over its next item once the last one ended).
    ///
    /// @return the bytes; empty when there is nothing new.
    fn take_input(&mut self) -> Vec<u8> {
        Vec::new()
    }

    /// Tells whether all the standard input was handed over, so the end of input can be sent.
    ///
    /// @return true once nothing more will come.
    fn input_complete(&self) -> bool {
        true
    }
}

impl CommandOutput for Output {
    type Line = Line;

    fn take_output(&mut self, data: &[u8]) -> Vec<Line> {
        self.hear_output(data)
    }

    fn take_errors(&mut self, data: &[u8]) {
        self.hear_errors(data);
    }

    fn process_id(&self) -> Option<u32> {
        self.pid()
    }
}

/// How a command run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ran {
    /// The channel ended by itself.
    Ended(Ended),
    /// The job was told to stop: the tool was killed (or had already ended).
    Stopped,
}

/// Runs a command on a new exec channel: sends its standard input, reads its output as it
/// comes, and stops it when the job's stop flag is set (`kill -TERM` on another channel, then
/// at most [`KILL_WAIT`] for it to end).
///
/// @param handle the SSH session.
/// @param command the command line.
/// @param input the first standard input; then what [`CommandOutput::take_input`] gives, and
///   the end of input once [`CommandOutput::input_complete`] says so.
/// @param output what the tool printed so far.
/// @param progress the try's stop flag.
/// @param heard called after each piece of output with the lines it finished.
/// @return how it ended, or "The command stopped: <reason>" when it could not run.
pub(crate) async fn run<O: CommandOutput>(
    handle: &Handle<Client>,
    command: &str,
    input: &[u8],
    output: &mut O,
    progress: &JobProgress,
    mut heard: impl FnMut(&O, &[O::Line]),
) -> Result<Ran, String> {
    let (mut reading, writing) = open_exec(handle, command).await?;
    let sending = async {
        if !input.is_empty() {
            writing.data(input).await?;
        }
        Ok::<(), russh::Error>(())
    };
    tokio::pin!(sending);
    let mut sent = false;
    let mut input_closed = false;
    let mut ticks = tokio::time::interval(STOP_CHECK);
    let mut status: Option<u32> = None;
    // Once stopping: the time to give up waiting (for the pid line, then for the end).
    let mut give_up: Option<Instant> = None;
    let mut killed = false;
    let ended = loop {
        tokio::select! {
            result = &mut sending, if !sent => {
                sent = true;
                // A tool that stopped reading its input ends with its own status.
                let _ = result;
            }
            message = reading.wait() => match message {
                None | Some(ChannelMsg::Close) => break status.map_or(Ended::Closed, Ended::Exited),
                Some(ChannelMsg::Data { data }) => {
                    let lines = output.take_output(&data);
                    heard(output, &lines);
                }
                Some(ChannelMsg::ExtendedData { data, ext: 1 }) => {
                    output.take_errors(&data);
                    heard(output, &[]);
                }
                Some(ChannelMsg::ExitStatus { exit_status }) => status = Some(exit_status),
                Some(ChannelMsg::Failure) => break Ended::Refused,
                Some(_) => {}
            },
            _ = ticks.tick() => {
                if !progress.stopped() {
                    continue;
                }
                if give_up.is_some_and(|limit| Instant::now() >= limit) {
                    break status.map_or(Ended::Closed, Ended::Exited);
                }
                if give_up.is_none() {
                    give_up = Some(Instant::now() + KILL_WAIT);
                }
                // Only while the command has not sent its exit status.
                if !killed
                    && status.is_none()
                    && let Some(pid) = output.process_id()
                {
                    killed = true;
                    kill(handle, pid).await;
                    give_up = Some(Instant::now() + KILL_WAIT);
                }
            }
        }
        // More input goes only after the first input went, in order.
        if sent && !input_closed {
            input_closed = send_more(&writing, output).await;
        }
    };
    let _ = tokio::time::timeout(CLOSE_WAIT, writing.close()).await;
    // A tool that sent its exit status before it was killed ended by itself: what it wrote is
    // whole (a compress still drops its archive after a Cancel).
    if progress.stopped() && (killed || status.is_none()) {
        return Ok(Ran::Stopped);
    }
    Ok(Ran::Ended(ended))
}

/// Opens an exec channel and starts a command on it.
///
/// @param handle the SSH session.
/// @param command the command line.
/// @return the channel's halves, or "The command stopped: <reason>".
async fn open_exec(
    handle: &Handle<Client>,
    command: &str,
) -> Result<(ChannelReadHalf, ChannelWriteHalf<Msg>), String> {
    let channel = handle
        .channel_open_session()
        .await
        .map_err(|error| command_stopped(&errors::ssh_text(&error)))?;
    let (reading, writing) = channel.split();
    writing
        .exec(true, command)
        .await
        .map_err(|error| command_stopped(&errors::ssh_text(&error)))?;
    Ok((reading, writing))
}

/// Sends the standard input a command's output asks for now, and the end of input once all of
/// it went.
///
/// @param writing the channel's writing half.
/// @param output what the command printed so far.
/// @return true once the end of input was sent.
async fn send_more<O: CommandOutput>(writing: &ChannelWriteHalf<Msg>, output: &mut O) -> bool {
    let more = output.take_input();
    if !more.is_empty() {
        // A command that stopped reading ends with its own status.
        let _ = writing.data(more.as_slice()).await;
    }
    if !output.input_complete() {
        return false;
    }
    let _ = writing.eof().await;
    true
}

/// Stops a tool: `kill -TERM <pid>` on another exec channel.
///
/// @param handle the SSH session.
/// @param pid the tool's process id.
async fn kill(handle: &Handle<Client>, pid: u32) {
    let killing = async {
        let channel = handle.channel_open_session().await.ok()?;
        let (mut reading, writing) = channel.split();
        writing.exec(true, format!("kill -TERM {pid}")).await.ok()?;
        while let Some(message) = reading.wait().await {
            if matches!(message, ChannelMsg::Close) {
                break;
            }
        }
        let _ = writing.close().await;
        Some(())
    };
    let _ = tokio::time::timeout(KILL_WAIT, killing).await;
}

#[cfg(test)]
mod tests;
