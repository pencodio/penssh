//! The rm script of a delete on the server (docs/spec.md, Milestone 16, "The rm script") and
//! reading what it prints; also the command that counts the entries first (Checking).
//!
//! - The script is fixed text: the paths go on standard input, one line each, so no path is
//!   ever parsed by the login shell, whatever that shell is. The text has no `'`, `\`, `!` and
//!   no line break, so `quote` gives one plain single-quoted word that every login shell reads
//!   the same way.
//! - The script prints `penssh-pid $$` first, then for each path `penssh-<token> start`, rm's
//!   own lines (`removed …` with `-v`, its error lines), and `penssh-<token> end <status>`; or
//!   `penssh-<token> refused` for a path its own checks refuse (a second guard after core's).
//!   Only whole lines with the try's random token are markers, so a name inside a deleted tree
//!   cannot fake one.
//! - rm runs in the background and the script waits, so `kill -TERM <pid>` (Cancel, a closing
//!   window) reaches the script's trap at once; the trap stops the whole process group of the
//!   exec, rm included.

use crate::archive::ToolSet;
use crate::archive::remote::{CommandOutput, Ended, command_stopped};
use crate::paste::remote::whole_lines;
use crate::transfer::tar_stream::quote;

use super::{connection_lost, under_item_folder};

/// The script that deletes each path from standard input with `rm -rf` (see the module's doc).
///
/// @param token the try's random word (letters and digits).
/// @param tools what the probe found: `-v` only with `rm_verbose`, `--one-file-system` only with
///   `rm_one_fs`.
/// @return the script, one line.
pub fn script(token: &str, tools: ToolSet) -> String {
    let verbose = if tools.rm_verbose { "v" } else { "" };
    let one_fs = if tools.rm_one_fs {
        " --one-file-system"
    } else {
        ""
    };
    let refuse = format!("echo penssh-{token} refused; continue;;");
    format!(
        "echo \"penssh-pid $$\"; : penssh-try-{token}; \
         stop() {{ trap - TERM; kill -TERM 0 2>/dev/null; exit 143; }}; trap stop TERM; \
         while IFS= read -r p; do \
         case \"$p\" in /*/*) ;; *) {refuse} esac; \
         case \"$p\" in /|*/|*/.|*/..|*/./*|*/../*|*//*) {refuse} esac; \
         case \"$HOME/\" in \"$p\"/*) {refuse} esac; \
         echo penssh-{token} start; \
         (LC_ALL=C rm -rf{verbose}{one_fs} -- \"$p\" 2>&1; echo \"penssh-{token} end $?\") & wait; \
         done"
    )
}

/// The command line of a delete: the script under `sh -c`, quoted for the login shell.
///
/// @param token the try's random word.
/// @param tools what the probe found.
/// @return the command line.
pub fn command(token: &str, tools: ToolSet) -> String {
    format!("sh -c {}", quote(&script(token, tools)))
}

/// The script that counts what the paths on standard input hold, the paths themselves
/// included (`find` names each entry once, as `rm -v` does); `-xdev` keeps it on one file
/// system like `rm --one-file-system`. Its standard input is passed on explicitly, as `sh`
/// gives a command in the background none of its own.
///
/// @param one_fs `rm` stays on one file system.
/// @return the script, one line: it prints `penssh-pid $$`, then the number.
pub fn count_script(one_fs: bool) -> String {
    let xdev = if one_fs { " -xdev" } else { "" };
    format!(
        "echo \"penssh-pid $$\"; \
         stop() {{ trap - TERM; kill -TERM 0 2>/dev/null; exit 143; }}; trap stop TERM; \
         exec 3<&0; \
         (while IFS= read -r p; do find \"$p\"{xdev}; done <&3 2>/dev/null | wc -l) & wait"
    )
}

/// The command line that counts the entries of a delete (Checking).
///
/// @param one_fs `rm` stays on one file system.
/// @return the command line.
pub fn count_command(one_fs: bool) -> String {
    format!("sh -c {}", quote(&count_script(one_fs)))
}

/// The standard input of the paths, one line each.
///
/// @param paths the paths, without line breaks.
/// @return the bytes.
pub fn paths_input(paths: &[String]) -> Vec<u8> {
    let mut input = Vec::new();
    for path in paths {
        input.extend_from_slice(path.as_bytes());
        input.push(b'\n');
    }
    input
}

/// One whole line the delete script printed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScriptLine {
    /// The script's process id.
    Pid(u32),
    /// rm started on the next path.
    Started,
    /// rm removed one entry (`removed '…'`, `removed directory '…'`).
    Removed,
    /// rm ended on the path with this exit status.
    Ended(u32),
    /// The script's own checks refused the path.
    Refused,
    /// Anything else: an error line of rm (or text outside an item).
    Other,
}

/// How one path ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ItemOutcome {
    Done,
    /// The reason: rm's first error line, the path under the item's folder.
    Failed(String),
    /// The script's own checks refused it.
    Refused,
}

/// What the delete script printed so far.
#[derive(Debug)]
pub struct ScriptOutput {
    /// The try's random word.
    token: String,
    /// The paths, in order.
    paths: Vec<String>,
    /// The paths handed to the script so far.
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
    /// rm runs on the path of index `outcomes.len()`.
    running: bool,
    /// The first error line of that path.
    reason: Option<String>,
    /// How each path ended, in order.
    outcomes: Vec<ItemOutcome>,
}

impl ScriptOutput {
    /// Nothing heard yet; the first path waits to be sent.
    ///
    /// @param token the try's random word.
    /// @param paths the paths, in order, without line breaks.
    /// @return the output.
    pub fn new(token: &str, paths: Vec<String>) -> ScriptOutput {
        let mut output = ScriptOutput {
            token: token.to_owned(),
            paths,
            sent: 0,
            input: Vec::new(),
            pid: None,
            output: Vec::new(),
            errors: Vec::new(),
            first_error: None,
            running: false,
            reason: None,
            outcomes: Vec::new(),
        };
        output.send_next();
        output
    }

    /// Queues the next path for the script's standard input.
    fn send_next(&mut self) {
        if let Some(path) = self.paths.get(self.sent) {
            self.input.extend_from_slice(path.as_bytes());
            self.input.push(b'\n');
            self.sent += 1;
        }
    }

    /// How the paths that ended so far ended.
    ///
    /// @return the outcomes, in order.
    pub fn outcomes(&self) -> &[ItemOutcome] {
        &self.outcomes
    }

    /// Reads one line of standard output.
    ///
    /// @param line the line without its end.
    /// @return what it says.
    fn read_line(&mut self, line: &[u8]) -> ScriptLine {
        let text = String::from_utf8_lossy(line);
        if self.pid.is_none()
            && let Some(id) = text
                .strip_prefix("penssh-pid ")
                .and_then(|id| id.trim().parse::<u32>().ok())
        {
            self.pid = Some(id);
            return ScriptLine::Pid(id);
        }
        if let Some(marker) = text
            .strip_prefix("penssh-")
            .and_then(|rest| rest.strip_prefix(self.token.as_str()))
            .and_then(|rest| rest.strip_prefix(' '))
        {
            if marker == "start" {
                self.running = true;
                self.reason = None;
                return ScriptLine::Started;
            }
            if marker == "refused" {
                self.finish(ItemOutcome::Refused);
                return ScriptLine::Refused;
            }
            if let Some(status) = marker
                .strip_prefix("end ")
                .filter(|status| !status.is_empty() && status.bytes().all(|b| b.is_ascii_digit()))
                .and_then(|status| status.parse::<u32>().ok())
            {
                let outcome = if status == 0 {
                    ItemOutcome::Done
                } else {
                    ItemOutcome::Failed(
                        self.reason
                            .take()
                            .unwrap_or_else(|| "rm ended with an error.".to_owned()),
                    )
                };
                self.finish(outcome);
                return ScriptLine::Ended(status);
            }
        }
        if !self.running {
            return ScriptLine::Other;
        }
        if text.starts_with("removed ") {
            return ScriptLine::Removed;
        }
        let trimmed = text.trim();
        if self.reason.is_none() && !trimmed.is_empty() {
            let item = self
                .paths
                .get(self.outcomes.len())
                .map_or("", String::as_str);
            self.reason = Some(reason_of(item, trimmed));
        }
        ScriptLine::Other
    }

    /// Ends the path the script is on and queues the next one.
    ///
    /// @param outcome how it ended.
    fn finish(&mut self, outcome: ItemOutcome) {
        self.outcomes.push(outcome);
        self.running = false;
        self.reason = None;
        self.send_next();
    }

    /// Decides how the script ended: every path ended (each with its outcome), or the delete
    /// fails with "Connection lost…" (no exit status), "The command stopped: …" (the server
    /// did not run it), or the shell's first error line (the script stopped early).
    ///
    /// @param ended how the channel ended.
    /// @return the outcomes, or the reason.
    pub fn end(&self, ended: Ended) -> Result<Vec<ItemOutcome>, String> {
        let status = match ended {
            Ended::Exited(status) => status,
            Ended::Refused => return Err(command_stopped("the server did not run rm")),
            Ended::Closed => return Err(connection_lost(None, true)),
        };
        if self.outcomes.len() == self.paths.len() {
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
        self.sent == self.paths.len() && self.input.is_empty()
    }
}

/// The reason an error line of rm gives: `rm: cannot remove '<path>': <reason>` (GNU) or
/// `rm: can't remove '<path>': <reason>` (BusyBox) is "<path under the item's folder>:
/// <reason>"; any other line is shown without its `rm: `.
///
/// @param item the item's full path.
/// @param line the error line, trimmed.
/// @return the reason.
pub fn reason_of(item: &str, line: &str) -> String {
    for start in ["rm: cannot remove ", "rm: can't remove "] {
        let Some(rest) = line.strip_prefix(start) else {
            continue;
        };
        let Some(split) = rest.rfind(": ") else {
            continue;
        };
        let (Some(quoted), Some(why)) = (rest.get(..split), rest.get(split + 2..)) else {
            continue;
        };
        return format!("{}: {why}", under_item_folder(item, &unquoted(quoted)));
    }
    line.strip_prefix("rm: ").unwrap_or(line).to_owned()
}

/// A path as rm quotes it, without its quotes: `'a b'` and `"it's"` lose them; a path quoted in
/// parts (`'a'$'\n''b'`) stays as printed.
///
/// @param quoted the path as printed.
/// @return the path.
fn unquoted(quoted: &str) -> String {
    for mark in ['\'', '"'] {
        if let Some(inner) = quoted
            .strip_prefix(mark)
            .and_then(|rest| rest.strip_suffix(mark))
            && !inner.contains(mark)
        {
            return inner.to_owned();
        }
    }
    quoted.to_owned()
}

/// What the counting command printed so far.
#[derive(Debug, Default)]
pub struct CountOutput {
    pid: Option<u32>,
    /// Standard output after the last whole line.
    output: Vec<u8>,
    /// The number it printed.
    total: Option<u64>,
}

impl CountOutput {
    /// The number of entries the command counted.
    ///
    /// @return it, or None when it printed none.
    pub fn total(&self) -> Option<u64> {
        self.total
    }
}

impl CommandOutput for CountOutput {
    type Line = ();

    fn take_output(&mut self, data: &[u8]) -> Vec<()> {
        for line in whole_lines(&mut self.output, data) {
            let text = String::from_utf8_lossy(&line);
            if self.pid.is_none()
                && let Some(id) = text
                    .strip_prefix("penssh-pid ")
                    .and_then(|id| id.trim().parse::<u32>().ok())
            {
                self.pid = Some(id);
                continue;
            }
            // BSD `wc` pads its number with spaces.
            if let Ok(total) = text.trim().parse::<u64>() {
                self.total = Some(total);
            }
        }
        Vec::new()
    }

    fn take_errors(&mut self, _data: &[u8]) {}

    fn process_id(&self) -> Option<u32> {
        self.pid
    }
}

#[cfg(test)]
mod tests;
