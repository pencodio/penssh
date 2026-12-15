//! Unit tests of a paste on the server: the script and its input, reading what it prints and
//! how a job ends, the line-break refusal, and which failed renames `mv` may take over.

use russh_sftp::client::error::Error as SftpError;
use russh_sftp::protocol::{Status, StatusCode};

use super::{
    ItemOutcome, RenameFailure, ScriptLine, ScriptOutput, command, line_break_refusal, paths_input,
    rename_failure, script,
};
use crate::archive::remote::{CONNECTION_LOST, CommandOutput, Ended};
use crate::paste::{PasteEntry, PasteKind};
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
    let copy = script(PasteKind::Copy);
    assert!(copy.starts_with("echo \"penssh-pid $$\"; "));
    assert!(copy.contains("while IFS= read -r s && IFS= read -r d; do"));
    assert!(copy.contains("if [ -e \"$d\" ] || [ -L \"$d\" ]; then printf 'penssh-exists %s\\n'"));
    assert!(copy.contains("cp -RPp -- \"$s\" \"$d\" 2>&1 >/dev/null & c=$!;"));
    // The trap passes the signal on and removes the item it was copying.
    assert!(copy.contains(
        "trap 'if [ -n \"$c\" ]; then kill \"$c\" 2>/dev/null; wait \"$c\" 2>/dev/null; fi; if \
         [ -n \"$w\" ]; then rm -rf -- \"$d\"; fi; exit 143' TERM;"
    ));
    let moving = script(PasteKind::Move);
    assert!(moving.contains("mv -- \"$s\" \"$d\" 2>&1 >/dev/null & c=$!;"));
    // A move never removes its target.
    assert!(!moving.contains("rm -rf"));
    // The script goes to sh as one quoted word: its own quotes are escaped for the login shell.
    let line = command(PasteKind::Copy);
    assert!(line.starts_with("sh -c 'echo \"penssh-pid $$\"; "));
    assert!(line.contains("trap '\\''if [ -n"));
    assert!(line.ends_with("done'"));
}

#[test]
fn the_paths_go_on_standard_input_as_they_are() {
    let pairs = vec![
        ("/srv/www/it's.txt".to_owned(), "/srv/b/it's.txt".to_owned()),
        ("/srv/www/-x".to_owned(), "/srv/b/-x".to_owned()),
        (
            "/srv/www/Ảnh \\ 1".to_owned(),
            "/srv/b/Ảnh \\ 1 (1)".to_owned(),
        ),
    ];
    assert_eq!(
        String::from_utf8(paths_input(&pairs)).unwrap(),
        "/srv/www/it's.txt\n/srv/b/it's.txt\n/srv/www/-x\n/srv/b/-x\n/srv/www/Ảnh \\ 1\n/srv/b/Ảnh \
         \\ 1 (1)\n"
    );
}

#[test]
fn names_with_a_line_break_are_refused() {
    let entries = vec![entry("a.txt"), entry("b\nc.txt")];
    let pairs: Vec<(String, String)> = entries
        .iter()
        .map(|item| (item.source.clone(), format!("/srv/b/{}", item.name)))
        .collect();
    assert_eq!(
        line_break_refusal(&pairs, &entries).as_deref(),
        Some("b\nc.txt has a line break in its name, which the server's tools cannot take.")
    );
    let plain = vec![entry("a.txt")];
    let into_odd = vec![("/srv/www/a.txt".to_owned(), "/srv/x\ny/a.txt".to_owned())];
    assert!(line_break_refusal(&into_odd, &plain).is_some());
    let fine = vec![("/srv/www/a.txt".to_owned(), "/srv/b/a.txt".to_owned())];
    assert_eq!(line_break_refusal(&fine, &plain), None);
}

#[test]
fn the_output_ends_each_item_with_its_reason() {
    let targets = vec![
        "/srv/b/it's".to_owned(),
        "/srv/b/-x".to_owned(),
        "/srv/b/Ảnh".to_owned(),
    ];
    let mut output = ScriptOutput::new(PasteKind::Copy, targets);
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
    let targets = vec!["/srv/b/a".to_owned(), "/srv/b/c".to_owned()];
    let mut output = ScriptOutput::new(PasteKind::Move, targets.clone());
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
    let mut whole = ScriptOutput::new(PasteKind::Move, targets);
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
    assert!(matches!(
        rename_failure(&status(StatusCode::Failure)),
        RenameFailure::Generic(_)
    ));
    assert!(matches!(
        rename_failure(&status(StatusCode::PermissionDenied)),
        RenameFailure::Other(_)
    ));
    assert!(matches!(
        rename_failure(&status(StatusCode::NoSuchFile)),
        RenameFailure::Other(_)
    ));
}
