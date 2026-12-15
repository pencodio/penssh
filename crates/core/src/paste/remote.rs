//! A paste on the server (docs/spec.md, Milestone 13, "Server copy and move"): a cut is one SFTP
//! rename per item, done at once; copies, and moves whose rename failed with the generic SFTP
//! failure (most often another file system), are a job that runs the server's own `cp -RPp` or
//! `mv` in one script on an exec channel of the window's connection (M12's command shape,
//! `archive::remote::run`), so nothing travels through the PC.
//!
//! - The script prints `penssh-pid $$` first, then reads the source and target paths from
//!   standard input, two lines per item (the login shell never parses a path). PenSSH sends the
//!   next item only once the last one ended, so a script whose connection broke does at most
//!   the item it is on. For each item it prints `penssh-exists <target>` (the name was taken
//!   meanwhile), or `penssh-start <target>` and then `penssh-done` or `penssh-failed`. The
//!   tool's error output goes to standard output too, so its first line comes before the item's
//!   `penssh-failed` line. A failed item keeps what the tool wrote.
//! - The tool runs in the background and the script waits for it, with a trap that passes
//!   `kill -TERM` (Cancel, a closing window, a Retry after a lost connection) on to it. A copy
//!   then removes the item it was writing. A move never removes its target (owner, 2026-12-15):
//!   `mv` across file systems removes the source only after the copy, so a target it stopped in
//!   may already hold files that left the source.
//! - A Retry after a lost connection first stops the script of the try that broke, which the
//!   server keeps running, and waits until it ended ([`stop_command`]).

use std::collections::HashMap;

use russh::ChannelMsg;
use russh::client::Handle;
use russh_sftp::client::SftpSession;
use russh_sftp::protocol::FileAttributes;

use super::{
    ClashChoice, INTO_ITSELF, PasteDone, PasteEntry, PasteItems, PasteKind, Prepared,
    pasted_into_itself, plan, same_folder, settle_names,
};
use crate::archive::names::line_break_problem;
use crate::archive::remote::{CONNECTION_LOST, CommandOutput, Ended, Ran, Server, command_stopped};
use crate::errors;
use crate::jobs::progress::{JobError, JobProgress, RunningScript};
use crate::sftp::remote::{RemoteFs, join, rename_entry};
use crate::sftp::{Folder, Side};
use crate::ssh::connect::Client;
use crate::transfer::conflict::FILE_EXISTS;
use crate::transfer::tar_stream::quote;
use crate::transfer::walk::walk_remote;

/// A line longer than this is cut (a path is never this long).
const LINE_LIMIT: usize = 64 * 1024;

/// The script of a copy or move job, run by `sh` (see the module's doc).
///
/// - A copy first makes the target itself, so that only a target this script made is ever
///   removed: a folder with `mkdir` (then `cp -RPp -- "$s/." "$d"` fills it and gives it the
///   source's mode and times), a file with `set -C` (the shell's create-only). It then prints
///   `penssh-made <target>`. A link or another kind is left to `cp` and never removed.
/// - A move whose target exists and whose source is gone was already moved (by the try a lost
///   connection cut short): it is done.
///
/// @param kind copy (`cp -RPp`) or move (`mv`).
/// @param token this try's random word, which [`stop_command`] looks for in the process list.
/// @return the script, one line.
pub fn script(kind: PasteKind, token: &str) -> String {
    let (tool, stop_cleanup, moved_before, reserve) = match kind {
        PasteKind::Copy => (
            "cp -RPp",
            " if [ -n \"$w\" ]; then rm -rf -- \"$d\"; fi;",
            "",
            "if [ -L \"$s\" ]; then :; \
             elif [ -d \"$s\" ]; then mkdir -- \"$d\" 2>/dev/null && w=1 && a=\"$s/.\"; \
             elif [ -f \"$s\" ]; then (set -C; : > \"$d\") 2>/dev/null && w=1; fi; \
             if [ -z \"$w\" ] && { [ -e \"$d\" ] || [ -L \"$d\" ]; }; then \
             printf 'penssh-exists %s\\n' \"$d\"; continue; fi; ",
        ),
        PasteKind::Move => (
            "mv",
            "",
            "if [ ! -e \"$s\" ] && [ ! -L \"$s\" ]; then printf 'penssh-done %s\\n' \"$d\"; \
             continue; fi; ",
            "",
        ),
    };
    format!(
        "echo \"penssh-pid $$\"; : penssh-try-{token}; c=; w=; \
         trap 'if [ -n \"$c\" ]; then kill \"$c\" 2>/dev/null; wait \"$c\" 2>/dev/null; \
         fi;{stop_cleanup} exit 143' TERM; \
         while IFS= read -r s && IFS= read -r d; do \
         if [ -e \"$d\" ] || [ -L \"$d\" ]; then {moved_before}\
         printf 'penssh-exists %s\\n' \"$d\"; continue; fi; \
         a=\"$s\"; {reserve}\
         printf 'penssh-start %s\\n' \"$d\"; \
         if [ -n \"$w\" ]; then printf 'penssh-made %s\\n' \"$d\"; fi; \
         {tool} -- \"$a\" \"$d\" 2>&1 >/dev/null & c=$!; \
         if wait \"$c\"; then c=; w=; printf 'penssh-done %s\\n' \"$d\"; \
         else c=; w=; printf 'penssh-failed %s\\n' \"$d\"; fi; \
         done"
    )
}

/// The command line of a copy or move job: the script under `sh -c`, quoted for the login
/// shell.
///
/// @param kind copy or move.
/// @param token this try's random word.
/// @return the command line.
pub fn command(kind: PasteKind, token: &str) -> String {
    format!("sh -c {}", quote(&script(kind, token)))
}

/// The standard input of one item: its source and target path, a line each.
///
/// @param source the source path, without line breaks.
/// @param target the target path, without line breaks.
/// @return the bytes.
pub fn pair_input(source: &str, target: &str) -> Vec<u8> {
    format!("{source}\n{target}\n").into_bytes()
}

/// The refusal of an item whose name or paths have a line break, which the script cannot read
/// (checked before the job is made).
///
/// @param entry the item.
/// @param to the destination folder's path.
/// @return "<name> has a line break in its name, which the server's tools cannot take.", or
///   None.
pub fn line_break_refusal(entry: &PasteEntry, to: &str) -> Option<String> {
    line_break_problem(&[entry.original.clone(), entry.name.clone()])
        .or_else(|| line_break_problem(&[entry.source.clone(), join(to, &entry.name)]))
}

/// One whole line the script printed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScriptLine {
    /// The script's process id.
    Pid(u32),
    /// The tool started on the item of this index.
    Started(usize),
    /// A copy made the item's target itself (so it may remove it).
    Made(usize),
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
    /// (source, target) per item, in order.
    pairs: Vec<(String, String)>,
    /// The items handed to the script so far.
    sent: usize,
    /// Standard input to send next.
    input: Vec<u8>,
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
    /// Nothing heard yet; the first item waits to be sent.
    ///
    /// @param kind copy or move.
    /// @param pairs (source, target) per item, in order.
    /// @return the output.
    pub fn new(kind: PasteKind, pairs: Vec<(String, String)>) -> ScriptOutput {
        let mut output = ScriptOutput {
            program: match kind {
                PasteKind::Copy => "cp",
                PasteKind::Move => "mv",
            },
            pairs,
            sent: 0,
            input: Vec::new(),
            pid: None,
            output: Vec::new(),
            errors: Vec::new(),
            first_error: None,
            next: 0,
            reason: None,
            outcomes: Vec::new(),
        };
        output.send_next();
        output
    }

    /// Queues the next item for the script's standard input.
    fn send_next(&mut self) {
        if let Some((source, target)) = self.pairs.get(self.sent) {
            self.input.extend(pair_input(source, target));
            self.sent += 1;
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
        if let Some((_, target)) = self.pairs.get(index) {
            let names = |word: &str| line == format!("penssh-{word} {target}").as_bytes();
            if names("start") {
                self.reason = None;
                return ScriptLine::Started(index);
            }
            if names("made") {
                return ScriptLine::Made(index);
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

    /// Ends the item the script is on and queues the next one.
    ///
    /// @param outcome how it ended.
    fn finish(&mut self, outcome: ItemOutcome) {
        self.outcomes.push(outcome);
        self.next += 1;
        self.reason = None;
        self.send_next();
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
        if self.outcomes.len() == self.pairs.len() {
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

    fn take_input(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.input)
    }

    fn input_complete(&self) -> bool {
        self.sent == self.pairs.len() && self.input.is_empty()
    }
}

/// Moves the whole lines of a stream out of its buffer.
///
/// @param pending the bytes after the last whole line; what stays unfinished is kept there (at
///   most [`LINE_LIMIT`] of it).
/// @param data the new piece.
/// @return the whole lines, without their ends.
pub(crate) fn whole_lines(pending: &mut Vec<u8>, data: &[u8]) -> Vec<Vec<u8>> {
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
/// An item that cannot be read, or that goes to the job with a line break in its name or path,
/// is left out with its reason.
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
    for entry in planned {
        let to_job = kind == PasteKind::Copy || !prepared.job.is_empty();
        if !to_job {
            match rename_entry(sftp, &entry.source, &join(&destination, &entry.name)).await {
                Ok(()) => prepared.moved.push(entry),
                Err(error) if error.generic && mv => {
                    job_or_refuse(&mut prepared, entry, &destination)
                }
                Err(error) => prepared.failed.push((entry.original, error.reason)),
            }
            continue;
        }
        job_or_refuse(&mut prepared, entry, &destination);
    }
    Ok(prepared)
}

/// Puts an item in the job, or leaves it out when its name or a path has a line break.
///
/// @param prepared the paste so far.
/// @param entry the item.
/// @param to the destination folder's path.
fn job_or_refuse(prepared: &mut Prepared, entry: PasteEntry, to: &str) {
    match line_break_refusal(&entry, to) {
        Some(refusal) => prepared.failed.push((entry.original, refusal)),
        None => prepared.job.push(entry),
    }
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
/// Retry leaves it out). For a Retry, `progress` also keeps the script's process id while it may
/// run, the target a copy is writing, and the half copies of the copies that failed.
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
    let bytes: u64 = sizes.iter().sum();
    progress.set_files_total(u64::try_from(entries.len()).unwrap_or(u64::MAX));
    progress.set_bytes_total(bytes);
    let mut output = ScriptOutput::new(kind, pairs.clone());
    let first = output.take_input();
    let token = crate::profiles::new_id(&[]);
    let ran = crate::archive::remote::run(
        &server.handle,
        &command(kind, &token),
        &first,
        &mut output,
        progress,
        |_, lines| {
            for line in lines {
                heard_line(line, &token, entries, &pairs, sizes, progress);
            }
        },
    )
    .await;
    let outcomes = match ran {
        Ok(Ran::Stopped) => return Err(JobError::Stopped),
        Ok(Ran::Ended(_)) if progress.stopped() => return Err(JobError::Stopped),
        Ok(Ran::Ended(ended)) => {
            // Without an exit status the script may still run: a Retry stops it first.
            if ended != Ended::Closed {
                progress.set_process(None);
            }
            output.end(ended).map_err(JobError::Failed)?
        }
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
/// @param token the try's random word, kept with the script's process id.
/// @param entries the items.
/// @param pairs (source, target) per item.
/// @param sizes the bytes of each item.
/// @param progress the try's counters.
fn heard_line(
    line: &ScriptLine,
    token: &str,
    entries: &[PasteEntry],
    pairs: &[(String, String)],
    sizes: &[u64],
    progress: &JobProgress,
) {
    let target = |index: &usize| pairs.get(*index).map(|(_, target)| target.clone());
    match line {
        ScriptLine::Pid(pid) => progress.set_process(Some(RunningScript {
            pid: *pid,
            token: token.to_owned(),
        })),
        // Only a target the copy made itself is ever removed; a move never makes one, so its
        // target is never deleted (owner, 2026-12-15). A target whose name is not plain (rule
        // 1 of a delete on the server) is never noted.
        ScriptLine::Made(index) => progress.set_leftover(target(index).filter(|made| {
            entries
                .get(*index)
                .is_some_and(|entry| crate::delete::check_named_path(made, &entry.name).is_ok())
        })),
        ScriptLine::Done(index) => {
            progress.add_file();
            progress.add_bytes(sizes.get(*index).copied().unwrap_or(0));
            if let Some(entry) = entries.get(*index) {
                progress.finish_item(&entry.source);
            }
            progress.set_leftover(None);
        }
        ScriptLine::Failed(index) => {
            progress.add_file();
            // The half copy of a target the copy made stays until a Retry (owner, 2026-12-15).
            if let Some(made) = progress.leftover()
                && target(index).as_ref() == Some(&made)
            {
                progress.add_half_copy(made);
            }
            progress.set_leftover(None);
        }
        ScriptLine::Exists(_) => {
            progress.add_file();
            progress.set_leftover(None);
        }
        ScriptLine::Started(_) | ScriptLine::Other => {}
    }
}

/// Why a Retry cannot start while the script of the try that broke may still run.
pub const EARLIER_RUNNING: &str =
    "The earlier try may still be running on the server. Try again later.";
/// How long stopping an earlier script may take, its own waits included.
const STOP_WAIT: std::time::Duration = std::time::Duration::from_secs(20);
/// At most this much of the stop command's answer is read.
const STOP_ANSWER_LIMIT: usize = 4096;

/// The command that stops the script of a try whose connection broke (the server does not stop
/// a command whose connection is gone) and waits until it and its children ended: `kill -TERM`
/// (its trap stops the tool, and a copy removes the item it made), then after 5 s `kill -KILL`
/// of its children and itself. A process is only touched when its command line holds the try's
/// own `penssh-try-<token>;`, as a process id may have been given to another program since; the
/// stop command itself never matches.
///
/// @param script the earlier try's script.
/// @return the command line; it prints `penssh-ended`, `penssh-alive` (still running after
///   10 s) or `penssh-unknown` (its command line or its children could not be read).
pub fn stop_command(script: &RunningScript) -> String {
    let stop = "p=$1; t=$2; \
         if [ \"$p\" = \"$$\" ] || ! kill -0 \"$p\" 2>/dev/null; then echo penssh-ended; exit 0; fi; \
         a=$( (tr '\\000' ' ' < /proc/\"$p\"/cmdline) 2>/dev/null || ps -o args= -p \"$p\" \
         2>/dev/null ); \
         case \"$a\" in *\"penssh-try-$t;\"*) ;; '') echo penssh-unknown; exit 0;; \
         *) echo penssh-ended; exit 0;; esac; \
         kids() { if l=$(ps -eo pid=,ppid= 2>/dev/null) && [ -n \"$l\" ]; then \
         echo \"$l\" | while read -r x y; do if [ \"$y\" = \"$p\" ]; then echo \"$x\"; fi; done; \
         elif [ -d /proc/\"$p\" ]; then for f in /proc/[0-9]*/status; do \
         q=$(sed -n 's/^PPid:[[:space:]]*//p' \"$f\" 2>/dev/null); \
         if [ \"$q\" = \"$p\" ]; then x=${f#/proc/}; echo \"${x%/status}\"; fi; done; \
         else return 1; fi; }; \
         k=$(kids) || { echo penssh-unknown; exit 0; }; \
         alive() { kill -0 \"$p\" 2>/dev/null && return 0; \
         for x in $k; do kill -0 \"$x\" 2>/dev/null && return 0; done; return 1; }; \
         kill -TERM \"$p\" 2>/dev/null; i=0; \
         while alive; do i=$((i+1)); \
         if [ \"$i\" -eq 5 ] && kill -0 \"$p\" 2>/dev/null; then \
         n=$(kids) || { echo penssh-unknown; exit 0; }; k=\"$k $n\"; \
         kill -KILL $n \"$p\" 2>/dev/null; fi; \
         if [ \"$i\" -gt 10 ]; then echo penssh-alive; exit 0; fi; sleep 1; done; \
         echo penssh-ended";
    format!(
        "sh -c {} sh {} {}",
        quote(stop),
        script.pid,
        quote(&script.token)
    )
}

/// Reads the answer of [`stop_command`].
///
/// @param printed what it printed.
/// @return Ok when the script has ended, else [`EARLIER_RUNNING`].
pub fn stop_answer(printed: &[u8]) -> Result<(), String> {
    let ended = String::from_utf8_lossy(printed)
        .lines()
        .any(|line| line.trim() == "penssh-ended");
    if ended {
        Ok(())
    } else {
        Err(EARLIER_RUNNING.to_owned())
    }
}

/// Stops the script of a try whose connection broke and waits until it ended.
///
/// @param handle the window's SSH session.
/// @param script the earlier try's script.
/// @return Ok once it ended, else [`EARLIER_RUNNING`].
pub async fn stop_earlier(handle: &Handle<Client>, script: &RunningScript) -> Result<(), String> {
    let asking = async {
        let channel = handle.channel_open_session().await.ok()?;
        let (mut reading, writing) = channel.split();
        writing.exec(true, stop_command(script)).await.ok()?;
        let mut printed = Vec::new();
        while let Some(message) = reading.wait().await {
            match message {
                ChannelMsg::Data { data } => {
                    let room = STOP_ANSWER_LIMIT.saturating_sub(printed.len());
                    printed.extend_from_slice(data.get(..data.len().min(room)).unwrap_or_default());
                }
                ChannelMsg::Close => break,
                _ => {}
            }
        }
        let _ = writing.close().await;
        Some(printed)
    };
    match tokio::time::timeout(STOP_WAIT, asking).await {
        Ok(Some(printed)) => stop_answer(&printed),
        _ => Err(EARLIER_RUNNING.to_owned()),
    }
}

#[cfg(test)]
mod tests;
