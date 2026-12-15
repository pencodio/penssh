//! A paste on the server (docs/spec.md, Milestone 13, "Server copy and move"): a cut is one SFTP
//! rename per item, done at once; copies, and moves whose rename failed with the generic SFTP
//! failure (most often another file system), are a job that runs the server's own `cp -RPp` or
//! `mv` in one script on an exec channel of the window's connection (M12's command shape,
//! `archive::remote::run`), so nothing travels through the PC.
//!
//! - The script prints `penssh-pid $$` first, then reads the source and target paths from
//!   standard input, two lines per item (the login shell never parses a path). For each item it
//!   prints `penssh-exists <target>` (the name was taken meanwhile), or `penssh-start <target>`
//!   and then `penssh-done` or `penssh-failed`. The tool's error output goes to standard output
//!   too, so its first line comes before the item's `penssh-failed` line.
//! - The tool runs in the background and the script waits for it, with a trap that passes
//!   `kill -TERM` (Cancel, a closing window) on to it. A copy then removes the item it was
//!   writing; a copy that failed removes its half copy too (only a target the script made). A
//!   move never removes its target: `mv` across file systems removes the source only after the
//!   copy, so a target it stopped in may already hold files that left the source.

use std::collections::HashMap;

use russh_sftp::client::SftpSession;
use russh_sftp::client::error::Error as SftpError;
use russh_sftp::protocol::{FileAttributes, StatusCode};

use super::{
    ClashChoice, INTO_ITSELF, PasteDone, PasteEntry, PasteItems, PasteKind, Prepared,
    pasted_into_itself, plan, same_folder, settle_names,
};
use crate::archive::names::line_break_problem;
use crate::archive::remote::{CONNECTION_LOST, CommandOutput, Ended, Ran, Server, command_stopped};
use crate::errors;
use crate::jobs::progress::{JobError, JobProgress};
use crate::sftp::remote::{RemoteFs, join};
use crate::sftp::{Folder, Side};
use crate::transfer::conflict::FILE_EXISTS;
use crate::transfer::tar_stream::quote;
use crate::transfer::walk::walk_remote;

/// Why a rename fails when the name is taken.
const NAME_TAKEN: &str = "A file or folder with that name already exists.";
/// A line longer than this is cut (a path is never this long).
const LINE_LIMIT: usize = 64 * 1024;

/// The script of a copy or move job, run by `sh` (see the module's doc).
///
/// @param kind copy (`cp -RPp`) or move (`mv`).
/// @return the script, one line.
pub fn script(kind: PasteKind) -> String {
    let (tool, stop_cleanup, failed_cleanup) = match kind {
        PasteKind::Copy => (
            "cp -RPp",
            " if [ -n \"$w\" ]; then rm -rf -- \"$d\"; fi;",
            " rm -rf -- \"$d\";",
        ),
        PasteKind::Move => ("mv", "", ""),
    };
    format!(
        "echo \"penssh-pid $$\"; c=; w=; \
         trap 'if [ -n \"$c\" ]; then kill \"$c\" 2>/dev/null; wait \"$c\" 2>/dev/null; \
         fi;{stop_cleanup} exit 143' TERM; \
         while IFS= read -r s && IFS= read -r d; do \
         if [ -e \"$d\" ] || [ -L \"$d\" ]; then printf 'penssh-exists %s\\n' \"$d\"; continue; fi; \
         w=1; printf 'penssh-start %s\\n' \"$d\"; \
         {tool} -- \"$s\" \"$d\" 2>&1 >/dev/null & c=$!; \
         if wait \"$c\"; then c=; w=; printf 'penssh-done %s\\n' \"$d\"; \
         else c=;{failed_cleanup} w=; printf 'penssh-failed %s\\n' \"$d\"; fi; \
         done"
    )
}

/// The command line of a copy or move job: the script under `sh -c`, quoted for the login
/// shell.
///
/// @param kind copy or move.
/// @return the command line.
pub fn command(kind: PasteKind) -> String {
    format!("sh -c {}", quote(&script(kind)))
}

/// The standard input of a job: the source and the target path of each item, a line each.
///
/// @param pairs (source, target) per item, without line breaks.
/// @return the bytes.
pub fn paths_input(pairs: &[(String, String)]) -> Vec<u8> {
    let mut input = String::new();
    for (source, target) in pairs {
        input.push_str(source);
        input.push('\n');
        input.push_str(target);
        input.push('\n');
    }
    input.into_bytes()
}

/// The refusal of items whose names or paths have a line break, which the script cannot read.
///
/// @param pairs (source, target) per item.
/// @param entries the items, in the same order.
/// @return "<name> has a line break in its name, which the server's tools cannot take.", or
///   None.
pub fn line_break_refusal(pairs: &[(String, String)], entries: &[PasteEntry]) -> Option<String> {
    let names: Vec<String> = entries
        .iter()
        .flat_map(|entry| [entry.original.clone(), entry.name.clone()])
        .collect();
    let paths: Vec<String> = pairs
        .iter()
        .flat_map(|(source, target)| [source.clone(), target.clone()])
        .collect();
    line_break_problem(&names).or_else(|| line_break_problem(&paths))
}

/// One whole line the script printed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScriptLine {
    /// The script's process id.
    Pid(u32),
    /// The tool started on the item of this index.
    Started(usize),
    /// The item arrived.
    Done(usize),
    /// The tool failed on the item.
    Failed(usize),
    /// The item's name was taken before the tool started; nothing was touched.
    Exists(usize),
    /// Anything else: an error line of the tool.
    Other,
}

/// How one item ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ItemOutcome {
    Done,
    /// The reason: the tool's first error line.
    Failed(String),
}

/// What the script printed so far.
#[derive(Debug)]
pub struct ScriptOutput {
    /// "cp" or "mv", for the reasons.
    program: &'static str,
    /// The items' target paths, in order.
    targets: Vec<String>,
    pid: Option<u32>,
    /// Standard output after the last whole line.
    output: Vec<u8>,
    /// Error output after the last whole line.
    errors: Vec<u8>,
    /// The first line the shell itself wrote to standard error.
    first_error: Option<String>,
    /// The item the script is on.
    next: usize,
    /// The first error line of that item.
    reason: Option<String>,
    /// How each item ended, in order.
    outcomes: Vec<ItemOutcome>,
}

impl ScriptOutput {
    /// Nothing heard yet.
    ///
    /// @param kind copy or move.
    /// @param targets the items' target paths, in the order of the input.
    /// @return the output.
    pub fn new(kind: PasteKind, targets: Vec<String>) -> ScriptOutput {
        ScriptOutput {
            program: match kind {
                PasteKind::Copy => "cp",
                PasteKind::Move => "mv",
            },
            targets,
            pid: None,
            output: Vec::new(),
            errors: Vec::new(),
            first_error: None,
            next: 0,
            reason: None,
            outcomes: Vec::new(),
        }
    }

    /// How the items that ended so far ended.
    ///
    /// @return the outcomes, in order.
    pub fn outcomes(&self) -> &[ItemOutcome] {
        &self.outcomes
    }

    /// Reads one line of standard output. A `penssh-` line counts only when it names the item
    /// the script is on, so a tool's message cannot end another item.
    ///
    /// @param line the line without its end.
    /// @return what it says.
    fn read_line(&mut self, line: &[u8]) -> ScriptLine {
        if self.pid.is_none()
            && let Some(id) = std::str::from_utf8(line)
                .ok()
                .and_then(|text| text.strip_prefix("penssh-pid "))
                .and_then(|id| id.trim().parse::<u32>().ok())
        {
            self.pid = Some(id);
            return ScriptLine::Pid(id);
        }
        let index = self.next;
        if let Some(target) = self.targets.get(index) {
            let names = |word: &str| line == format!("penssh-{word} {target}").as_bytes();
            if names("start") {
                self.reason = None;
                return ScriptLine::Started(index);
            }
            if names("done") {
                self.finish(ItemOutcome::Done);
                return ScriptLine::Done(index);
            }
            if names("failed") {
                let reason = self
                    .reason
                    .take()
                    .unwrap_or_else(|| format!("{} ended with an error.", self.program));
                self.finish(ItemOutcome::Failed(reason));
                return ScriptLine::Failed(index);
            }
            if names("exists") {
                self.finish(ItemOutcome::Failed(FILE_EXISTS.to_owned()));
                return ScriptLine::Exists(index);
            }
        }
        let text = String::from_utf8_lossy(line).trim().to_owned();
        if self.reason.is_none() && !text.is_empty() {
            self.reason = Some(text);
        }
        ScriptLine::Other
    }

    /// Ends the item the script is on.
    ///
    /// @param outcome how it ended.
    fn finish(&mut self, outcome: ItemOutcome) {
        self.outcomes.push(outcome);
        self.next += 1;
        self.reason = None;
    }

    /// Decides how the job ended: every item ended (each with its outcome), or the job fails
    /// with "Connection lost…" (no exit status), "The command stopped: …" (the server did not
    /// run it), or the shell's first error line (the script stopped early).
    ///
    /// @param ended how the channel ended.
    /// @return the outcomes, or the row's reason.
    pub fn end(&self, ended: Ended) -> Result<Vec<ItemOutcome>, String> {
        let status = match ended {
            Ended::Exited(status) => status,
            Ended::Refused => {
                return Err(command_stopped(&format!(
                    "the server did not run {}",
                    self.program
                )));
            }
            Ended::Closed => return Err(CONNECTION_LOST.to_owned()),
        };
        if self.outcomes.len() == self.targets.len() {
            return Ok(self.outcomes.clone());
        }
        Err(self
            .first_error
            .clone()
            .unwrap_or_else(|| command_stopped(&format!("sh ended with exit status {status}"))))
    }
}

impl CommandOutput for ScriptOutput {
    type Line = ScriptLine;

    fn take_output(&mut self, data: &[u8]) -> Vec<ScriptLine> {
        whole_lines(&mut self.output, data)
            .iter()
            .map(|line| self.read_line(line))
            .collect()
    }

    fn take_errors(&mut self, data: &[u8]) {
        for line in whole_lines(&mut self.errors, data) {
            let text = String::from_utf8_lossy(&line).trim().to_owned();
            if self.first_error.is_none() && !text.is_empty() {
                self.first_error = Some(text);
            }
        }
    }

    fn process_id(&self) -> Option<u32> {
        self.pid
    }
}

/// Moves the whole lines of a stream out of its buffer.
///
/// @param pending the bytes after the last whole line; what stays unfinished is kept there (at
///   most [`LINE_LIMIT`] of it).
/// @param data the new piece.
/// @return the whole lines, without their ends.
fn whole_lines(pending: &mut Vec<u8>, data: &[u8]) -> Vec<Vec<u8>> {
    pending.extend_from_slice(data);
    let mut lines = Vec::new();
    while let Some(end) = pending.iter().position(|byte| *byte == b'\n') {
        let mut line: Vec<u8> = pending.drain(..=end).collect();
        line.pop();
        if line.last() == Some(&b'\r') {
            line.pop();
        }
        lines.push(line);
    }
    pending.truncate(LINE_LIMIT);
    lines
}

/// How a rename into the destination failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RenameFailure {
    /// The generic SFTP failure (most often another file system): `mv` may do it.
    Generic(String),
    /// Any other reason, for the error banner.
    Other(String),
}

/// Sorts a failed SFTP rename.
///
/// @param error the error.
/// @return Generic for the status "failure", Other with the reason otherwise.
pub fn rename_failure(error: &SftpError) -> RenameFailure {
    let reason = errors::sftp_text(error);
    match error {
        SftpError::Status(status) if status.status_code == StatusCode::Failure => {
            RenameFailure::Generic(reason)
        }
        _ => RenameFailure::Other(reason),
    }
}

/// Renames an item into the destination, never over an existing name.
///
/// @param sftp the session.
/// @param from the item's path.
/// @param to the new path.
/// @return how it failed, if it did.
async fn rename_into(sftp: &SftpSession, from: &str, to: &str) -> Result<(), RenameFailure> {
    match sftp.symlink_metadata(to).await {
        Ok(_) => return Err(RenameFailure::Other(NAME_TAKEN.to_owned())),
        Err(SftpError::Status(status)) if status.status_code == StatusCode::NoSuchFile => {}
        Err(error) => return Err(RenameFailure::Other(errors::sftp_text(&error))),
    }
    sftp.rename(from, to)
        .await
        .map_err(|error| rename_failure(&error))
}

/// The names in a folder on the server.
///
/// @param sftp the session.
/// @param folder the folder's path.
/// @return the names (without `.` and `..`), or the reason.
async fn names_in(sftp: &SftpSession, folder: &str) -> Result<Vec<String>, String> {
    let entries = sftp.read_folder(folder).await?;
    Ok(entries
        .into_iter()
        .map(|(name, _)| name)
        .filter(|name| name != "." && name != "..")
        .collect())
}

/// Prepares a paste of server items into a folder of the same server: plans the names against
/// the folder's entries and, for a cut, moves each item with an SFTP rename. When a rename fails
/// with the generic failure and the server has `mv`, that item and the rest go to a move job.
/// An item that cannot be read is left out with its reason.
///
/// @param sftp the window's first session.
/// @param folder the folder the items were cut or copied in.
/// @param names their names.
/// @param to the destination folder.
/// @param kind copy or move.
/// @param clash Keep both or Skip for names that exist.
/// @param mv the server has `mv`.
/// @return what was done and what the job does, or why nothing could be pasted.
pub async fn prepare(
    sftp: &SftpSession,
    folder: &Folder,
    names: &[String],
    to: &Folder,
    kind: PasteKind,
    clash: ClashChoice,
    mv: bool,
) -> Result<Prepared, String> {
    let items = PasteItems::Remote {
        folder: folder.clone(),
        names: names.to_vec(),
    };
    if pasted_into_itself(&items, to) {
        return Err(INTO_ITSELF.to_owned());
    }
    let destination = to.text();
    let existing = names_in(sftp, &destination).await?;
    let here = same_folder(Side::Remote, folder, to);
    let mut prepared = Prepared::default();
    let mut entries = Vec::new();
    // One listing of the source folder tells which items are there and which are folders; only
    // links are looked at one by one.
    let listed: HashMap<String, FileAttributes> = sftp
        .read_folder(&folder.text())
        .await?
        .into_iter()
        .collect();
    for name in names {
        let source = folder.path_of(name);
        let is_folder = match listed.get(name) {
            None => {
                prepared
                    .failed
                    .push((name.clone(), errors::NOT_FOUND.to_owned()));
                continue;
            }
            Some(attributes) if attributes.is_symlink() => sftp
                .metadata(source.as_str())
                .await
                .is_ok_and(|target| target.is_dir()),
            Some(attributes) => attributes.is_dir(),
        };
        entries.push(PasteEntry {
            source,
            original: name.clone(),
            name: name.clone(),
            folder: is_folder,
            here,
        });
    }
    if kind == PasteKind::Move {
        entries.retain(|entry| !entry.here);
    }
    let (planned, skipped) = plan(Side::Remote, entries, &existing, clash);
    prepared.skipped = skipped;
    if kind == PasteKind::Copy {
        prepared.job = planned;
        return Ok(prepared);
    }
    for entry in planned {
        if !prepared.job.is_empty() {
            prepared.job.push(entry);
            continue;
        }
        match rename_into(sftp, &entry.source, &join(&destination, &entry.name)).await {
            Ok(()) => prepared.moved.push(entry),
            Err(RenameFailure::Generic(_)) if mv => prepared.job.push(entry),
            Err(RenameFailure::Generic(reason) | RenameFailure::Other(reason)) => {
                prepared.failed.push((entry.original, reason));
            }
        }
    }
    Ok(prepared)
}

/// The check when a job first starts: an item whose name was taken since the paste gets the
/// next free name.
///
/// @param sftp the session.
/// @param entries the job's items.
/// @param to the destination folder's path.
/// @return the reason when the folder cannot be read.
pub async fn settle(
    sftp: &SftpSession,
    entries: &mut [PasteEntry],
    to: &str,
) -> Result<(), String> {
    let existing = names_in(sftp, to).await?;
    settle_names(Side::Remote, entries, &existing);
    Ok(())
}

/// Checking of a job on the server: walks each item over SFTP for the Size column.
///
/// @param sftp the session.
/// @param entries the job's items.
/// @return the bytes of each item, in order.
pub async fn check(sftp: &std::sync::Arc<SftpSession>, entries: &[PasteEntry]) -> Vec<u64> {
    let mut sizes = Vec::with_capacity(entries.len());
    for entry in entries {
        let (_, bytes) = walk_remote(sftp, &entry.source).await.totals();
        sizes.push(bytes);
    }
    sizes
}

/// Runs a copy or move job on the server. Each item that arrived is noted in `progress` (a
/// Retry leaves it out); while a copy writes an item, its target is the try's leftover, which
/// a Retry after a lost connection deletes first.
///
/// @param server the connection.
/// @param entries the items with their names.
/// @param to the destination folder's path.
/// @param kind copy or move.
/// @param sizes the bytes of each item (Checking).
/// @param progress the try's counters and stop flag.
/// @return what was done, or why the job stopped or failed as a whole.
pub async fn paste(
    server: &Server,
    entries: &[PasteEntry],
    to: &str,
    kind: PasteKind,
    sizes: &[u64],
    progress: &JobProgress,
) -> Result<PasteDone, JobError> {
    let pairs: Vec<(String, String)> = entries
        .iter()
        .map(|entry| (entry.source.clone(), join(to, &entry.name)))
        .collect();
    if let Some(refusal) = line_break_refusal(&pairs, entries) {
        return Err(JobError::Failed(refusal));
    }
    let bytes: u64 = sizes.iter().sum();
    progress.set_files_total(u64::try_from(entries.len()).unwrap_or(u64::MAX));
    progress.set_bytes_total(bytes);
    let targets: Vec<String> = pairs.iter().map(|(_, target)| target.clone()).collect();
    let mut output = ScriptOutput::new(kind, targets);
    let ran = crate::archive::remote::run(
        &server.handle,
        &command(kind),
        &paths_input(&pairs),
        &mut output,
        progress,
        |_, lines| {
            for line in lines {
                heard_line(line, kind, entries, &pairs, sizes, progress);
            }
        },
    )
    .await;
    let outcomes = match ran {
        Ok(Ran::Stopped) => return Err(JobError::Stopped),
        Ok(Ran::Ended(_)) if progress.stopped() => return Err(JobError::Stopped),
        Ok(Ran::Ended(ended)) => output.end(ended).map_err(JobError::Failed)?,
        Err(reason) => return Err(JobError::Failed(reason)),
    };
    let mut done = PasteDone {
        files: u64::try_from(entries.len()).unwrap_or(u64::MAX),
        items: true,
        bytes,
        ..PasteDone::default()
    };
    for ((entry, (source, target)), outcome) in entries.iter().zip(&pairs).zip(&outcomes) {
        let ItemOutcome::Failed(reason) = outcome else {
            continue;
        };
        done.failures.push((target.clone(), reason.clone()));
        if kind == PasteKind::Move && server.sftp.symlink_metadata(source.as_str()).await.is_ok() {
            done.not_removed.push((entry.shown_name(), reason.clone()));
        }
    }
    Ok(done)
}

/// Counts what one line of the script tells.
///
/// @param line the line.
/// @param kind copy or move.
/// @param entries the items.
/// @param pairs (source, target) per item.
/// @param sizes the bytes of each item.
/// @param progress the try's counters.
fn heard_line(
    line: &ScriptLine,
    kind: PasteKind,
    entries: &[PasteEntry],
    pairs: &[(String, String)],
    sizes: &[u64],
    progress: &JobProgress,
) {
    match line {
        ScriptLine::Started(index) => {
            // A move's target is never deleted (see the module's doc).
            if kind == PasteKind::Copy {
                progress.set_leftover(pairs.get(*index).map(|(_, target)| target.clone()));
            }
        }
        ScriptLine::Done(index) => {
            progress.add_file();
            progress.add_bytes(sizes.get(*index).copied().unwrap_or(0));
            if let Some(entry) = entries.get(*index) {
                progress.finish_item(&entry.source);
            }
            progress.set_leftover(None);
        }
        ScriptLine::Failed(_) | ScriptLine::Exists(_) => {
            progress.add_file();
            progress.set_leftover(None);
        }
        ScriptLine::Pid(_) | ScriptLine::Other => {}
    }
}

#[cfg(test)]
mod tests;
