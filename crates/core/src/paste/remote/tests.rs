//! Unit tests of a paste on the server: the script and its input, reading what it prints and
//! how a job ends, the line-break refusal, which failed renames `mv` may take over, and how the
//! script of a try that broke is stopped.

use russh_sftp::client::error::Error as SftpError;
use russh_sftp::protocol::{Status, StatusCode};

use super::{
    EARLIER_RUNNING, ItemOutcome, ScriptLine, ScriptOutput, command, heard_line, job_or_refuse,
    line_break_refusal, pair_input, script, stop_answer, stop_command,
};
use crate::archive::remote::{CONNECTION_LOST, CommandOutput, Ended};
use crate::jobs::progress::{JobProgress, RunningScript};
use crate::paste::{PasteEntry, PasteKind, Prepared};
use crate::sftp::remote::RenameError;
use crate::transfer::conflict::FILE_EXISTS;

/// An item of a job.
///
/// @param name its name.
/// @return the item, in /srv/www.
fn entry(name: &str) -> PasteEntry {
    PasteEntry {
        source: format!("/srv/www/{name}"),
        original: name.to_owned(),
        name: name.to_owned(),
        folder: false,
        here: false,
    }
}

/// The (source, target) pairs of items copied from /srv/www into /srv/b.
///
/// @param names the target names.
/// @return the pairs.
fn pairs(names: &[&str]) -> Vec<(String, String)> {
    names
        .iter()
        .map(|name| (format!("/srv/www/{name}"), format!("/srv/b/{name}")))
        .collect()
}

/// Reads a piece of standard output.
///
/// @param output the output.
/// @param text the piece.
/// @return the lines it finished.
fn hear(output: &mut ScriptOutput, text: &str) -> Vec<ScriptLine> {
    output.take_output(text.as_bytes())
}

#[test]
fn the_script_copies_or_moves_each_pair_and_never_over_a_name() {
    let copy = script(PasteKind::Copy, "0123abcd");
    assert!(copy.starts_with("echo \"penssh-pid $$\"; : penssh-try-0123abcd; "));
    assert!(copy.contains("while IFS= read -r s && IFS= read -r d; do"));
    assert!(copy.contains("if [ -e \"$d\" ] || [ -L \"$d\" ]; then printf 'penssh-exists %s\\n'"));
    assert!(copy.contains("cp -RPp -- \"$a\" \"$d\" 2>&1 >/dev/null & c=$!;"));
    // The copy makes a folder or file target itself (create-only) and says so; only then may
    // it remove it. A name taken meanwhile is an exists.
    assert!(copy.contains(
        "elif [ -d \"$s\" ]; then mkdir -- \"$d\" 2>/dev/null && w=1 && a=\"$s/.\"; elif [ -f \
         \"$s\" ]; then (set -C; : > \"$d\") 2>/dev/null && w=1; fi; if [ -z \"$w\" ] && { [ -e \
         \"$d\" ] || [ -L \"$d\" ]; }; then printf 'penssh-exists %s\\n' \"$d\"; continue; fi;"
    ));
    assert!(copy.contains("if [ -n \"$w\" ]; then printf 'penssh-made %s\\n' \"$d\"; fi;"));
    // The trap passes the signal on and removes the item it was copying.
    assert!(copy.contains(
        "trap 'if [ -n \"$c\" ]; then kill \"$c\" 2>/dev/null; wait \"$c\" 2>/dev/null; fi; if \
         [ -n \"$w\" ]; then rm -rf -- \"$d\"; fi; exit 143' TERM;"
    ));
    // A copy that failed keeps its half copy (owner, 2026-12-15): rm only in the trap.
    assert_eq!(copy.matches("rm -rf").count(), 1);
    assert!(copy.contains("else c=; w=; printf 'penssh-failed %s\\n'"));
    let moving = script(PasteKind::Move, "0123abcd");
    assert!(moving.contains("mv -- \"$a\" \"$d\" 2>&1 >/dev/null & c=$!;"));
    // A move never makes or removes its target.
    assert!(!moving.contains("rm -rf"));
    assert!(!moving.contains("w=1"));
    // A target that is there with its source gone was moved by the try that broke.
    assert!(moving.contains(
        "then if [ ! -e \"$s\" ] && [ ! -L \"$s\" ]; then printf 'penssh-done %s\\n' \"$d\"; \
         continue; fi; printf 'penssh-exists"
    ));
    // The script goes to sh as one quoted word: its own quotes are escaped for the login shell.
    let line = command(PasteKind::Copy, "0123abcd");
    assert!(line.starts_with("sh -c 'echo \"penssh-pid $$\"; "));
    assert!(line.contains("trap '\\''if [ -n"));
    assert!(line.ends_with("done'"));
}

#[test]
fn the_paths_go_on_standard_input_as_they_are() {
    assert_eq!(
        String::from_utf8(pair_input("/srv/www/it's.txt", "/srv/b/it's.txt")).unwrap(),
        "/srv/www/it's.txt\n/srv/b/it's.txt\n"
    );
    assert_eq!(
        String::from_utf8(pair_input("/srv/www/Ảnh \\ -1", "/srv/b/Ảnh \\ -1 (1)")).unwrap(),
        "/srv/www/Ảnh \\ -1\n/srv/b/Ảnh \\ -1 (1)\n"
    );
}

#[test]
fn the_next_item_goes_to_the_script_only_after_the_last_one_ended() {
    let mut output = ScriptOutput::new(PasteKind::Copy, pairs(&["a", "b"]));
    assert_eq!(
        String::from_utf8(output.take_input()).unwrap(),
        "/srv/www/a\n/srv/b/a\n"
    );
    assert!(!output.input_complete());
    hear(&mut output, "penssh-pid 9\npenssh-start /srv/b/a\n");
    assert!(
        output.take_input().is_empty(),
        "nothing more while a is copied"
    );
    hear(&mut output, "penssh-failed /srv/b/a\n");
    assert_eq!(
        String::from_utf8(output.take_input()).unwrap(),
        "/srv/www/b\n/srv/b/b\n"
    );
    assert!(
        output.input_complete(),
        "b was the last item: the input can end"
    );
}

#[test]
fn names_with_a_line_break_are_refused() {
    assert_eq!(
        line_break_refusal(&entry("b\nc.txt"), "/srv/b").as_deref(),
        Some("b\nc.txt has a line break in its name, which the server's tools cannot take.")
    );
    assert!(line_break_refusal(&entry("a.txt"), "/srv/x\ny").is_some());
    assert_eq!(line_break_refusal(&entry("a.txt"), "/srv/b"), None);
}

#[test]
fn the_output_ends_each_item_with_its_reason() {
    let mut output = ScriptOutput::new(PasteKind::Copy, pairs(&["it's", "-x", "Ảnh"]));
    assert_eq!(
        hear(&mut output, "penssh-pid 4242\npenssh-start /srv/b/it"),
        vec![ScriptLine::Pid(4242)]
    );
    assert_eq!(output.process_id(), Some(4242));
    // A line comes in pieces.
    assert_eq!(
        hear(&mut output, "'s\npenssh-done /srv/b/it's\n"),
        vec![ScriptLine::Started(0), ScriptLine::Done(0)]
    );
    // The tool's error lines come first; the first one is the reason. A line that names
    // another item does not end this one.
    assert_eq!(
        hear(
            &mut output,
            "penssh-start /srv/b/-x\ncp: cannot open '/srv/www/-x/k': Permission denied\n\
             penssh-done /srv/b/Ảnh\ncp: second\npenssh-failed /srv/b/-x\n"
        ),
        vec![
            ScriptLine::Started(1),
            ScriptLine::Other,
            ScriptLine::Other,
            ScriptLine::Other,
            ScriptLine::Failed(1),
        ]
    );
    assert_eq!(
        hear(&mut output, "penssh-exists /srv/b/Ảnh\r\n"),
        vec![ScriptLine::Exists(2)]
    );
    assert_eq!(
        output.end(Ended::Exited(0)),
        Ok(vec![
            ItemOutcome::Done,
            ItemOutcome::Failed("cp: cannot open '/srv/www/-x/k': Permission denied".to_owned()),
            ItemOutcome::Failed(FILE_EXISTS.to_owned()),
        ])
    );
}

#[test]
fn a_job_that_did_not_end_every_item_fails() {
    let mut output = ScriptOutput::new(PasteKind::Move, pairs(&["a", "c"]));
    hear(
        &mut output,
        "penssh-pid 7\npenssh-start /srv/b/a\npenssh-failed /srv/b/a\n",
    );
    assert_eq!(
        output.outcomes(),
        [ItemOutcome::Failed("mv ended with an error.".to_owned())]
    );
    // No exit status: the connection broke.
    assert_eq!(output.end(Ended::Closed), Err(CONNECTION_LOST.to_owned()));
    assert_eq!(
        output.end(Ended::Refused),
        Err("The command stopped: the server did not run mv.".to_owned())
    );
    assert_eq!(
        output.end(Ended::Exited(2)),
        Err("The command stopped: sh ended with exit status 2.".to_owned())
    );
    // The shell's own message is the reason when there is one.
    output.take_errors(b"sh: 1: Syntax error\n");
    assert_eq!(
        output.end(Ended::Exited(2)),
        Err("sh: 1: Syntax error".to_owned())
    );
    let mut whole = ScriptOutput::new(PasteKind::Move, pairs(&["a", "c"]));
    hear(
        &mut whole,
        "penssh-pid 7\npenssh-start /srv/b/a\npenssh-done /srv/b/a\npenssh-start /srv/b/c\n\
         penssh-done /srv/b/c\n",
    );
    assert_eq!(
        whole.end(Ended::Exited(0)),
        Ok(vec![ItemOutcome::Done, ItemOutcome::Done])
    );
}

#[test]
fn only_the_generic_failure_of_a_rename_goes_to_mv() {
    let status = |code: StatusCode| {
        SftpError::Status(Status {
            id: 1,
            status_code: code,
            error_message: String::new(),
            language_tag: String::new(),
        })
    };
    assert!(RenameError::of(&status(StatusCode::Failure)).generic);
    assert!(!RenameError::of(&status(StatusCode::PermissionDenied)).generic);
    assert!(!RenameError::of(&status(StatusCode::NoSuchFile)).generic);
}

#[test]
fn a_retry_stops_the_script_of_the_try_that_broke_and_waits_for_its_end() {
    let line = stop_command(&RunningScript {
        pid: 4242,
        token: "0123abcd".to_owned(),
    });
    // The id and the token are arguments of the script, never part of it.
    assert!(line.starts_with("sh -c '"));
    assert!(line.ends_with("' sh 4242 '0123abcd'"));
    // Only the try's own script is touched, never the stop command itself.
    assert!(line.contains("if [ \"$p\" = \"$$\" ] ||"));
    assert!(line.contains("*\"penssh-try-$t;\"*) ;;"));
    // Its children are found without pkill, and their end is waited for too; TERM first, then
    // KILL of the children found then and the script.
    assert!(!line.contains("pkill"));
    assert!(line.contains("ps -eo pid=,ppid="));
    assert!(line.contains("/proc/[0-9]*/status"));
    assert!(line.contains("k=$(kids) || { echo penssh-unknown; exit 0; };"));
    assert!(line.contains("for x in $k; do kill -0"));
    assert!(line.contains("kill -TERM \"$p\""));
    assert!(line.contains("kill -KILL $n \"$p\""));
    assert!(line.contains("while alive; do"));
    assert_eq!(stop_answer(b"penssh-ended\n"), Ok(()));
    assert_eq!(
        stop_answer(b"penssh-alive\n"),
        Err(EARLIER_RUNNING.to_owned())
    );
    assert_eq!(
        stop_answer(b"penssh-unknown\n"),
        Err(EARLIER_RUNNING.to_owned())
    );
    assert_eq!(stop_answer(b""), Err(EARLIER_RUNNING.to_owned()));
}

#[test]
fn an_item_with_a_line_break_is_refused_before_the_job_is_made() {
    let mut prepared = Prepared::default();
    job_or_refuse(&mut prepared, entry("a.txt"), "/srv/b");
    job_or_refuse(&mut prepared, entry("b\nc.txt"), "/srv/b");
    let names: Vec<&str> = prepared.job.iter().map(|item| item.name.as_str()).collect();
    assert_eq!(names, ["a.txt"]);
    assert_eq!(
        prepared.failed,
        [(
            "b\nc.txt".to_owned(),
            "b\nc.txt has a line break in its name, which the server's tools cannot take."
                .to_owned()
        )]
    );
}

#[test]
fn only_a_target_the_copy_made_is_noted_as_a_half_copy() {
    let entries = vec![entry("a"), entry("b")];
    let pairs = pairs(&["a", "b"]);
    let progress = JobProgress::default();
    let hear_line = |line: ScriptLine| heard_line(&line, "t", &entries, &pairs, &[1, 2], &progress);
    hear_line(ScriptLine::Pid(77));
    // a: the name was taken just before cp, so the script did not make it.
    hear_line(ScriptLine::Started(0));
    assert_eq!(progress.leftover(), None);
    hear_line(ScriptLine::Failed(0));
    // b: made by the script, then cp failed.
    hear_line(ScriptLine::Started(1));
    hear_line(ScriptLine::Made(1));
    assert_eq!(progress.leftover().as_deref(), Some("/srv/b/b"));
    hear_line(ScriptLine::Failed(1));
    let earlier = progress.earlier_try();
    assert_eq!(earlier.half_copies, ["/srv/b/b"]);
    assert_eq!(earlier.cut, None);
    assert_eq!(
        earlier.process,
        Some(RunningScript {
            pid: 77,
            token: "t".to_owned()
        })
    );
}

#[test]
fn a_made_target_whose_name_is_not_plain_is_never_noted_for_a_delete() {
    // A server listed the name `x/y`: its target path reads as `/srv/b/x/y`.
    let entries = vec![entry("x/y")];
    let pairs = pairs(&["x/y"]);
    let progress = JobProgress::default();
    let hear_line = |line: ScriptLine| heard_line(&line, "t", &entries, &pairs, &[1], &progress);
    hear_line(ScriptLine::Started(0));
    hear_line(ScriptLine::Made(0));
    assert_eq!(progress.leftover(), None);
    hear_line(ScriptLine::Failed(0));
    let earlier = progress.earlier_try();
    assert!(earlier.half_copies.is_empty());
    assert_eq!(earlier.cut, None);
}
