//! Unit tests of the rm script of a delete on the server: its text, and reading what it and the
//! counting command print.

use super::{
    CountOutput, ItemOutcome, ScriptLine, ScriptOutput, command, count_command, count_script,
    paths_input, reason_of, script,
};
use crate::archive::ToolSet;
use crate::archive::remote::{CommandOutput, Ended};

const TOKEN: &str = "0123456789abcdef";

/// The tool sets the script is made for: every option, none, and each alone.
fn option_sets() -> Vec<ToolSet> {
    let none = ToolSet {
        rm_verbose: false,
        rm_one_fs: false,
        ..ToolSet::all()
    };
    vec![
        ToolSet::all(),
        none,
        ToolSet {
            rm_verbose: true,
            ..none
        },
        ToolSet {
            rm_one_fs: true,
            ..none
        },
    ]
}

/// Owned paths.
///
/// @param list the paths.
/// @return the paths.
fn paths(list: &[&str]) -> Vec<String> {
    list.iter().map(|path| (*path).to_owned()).collect()
}

#[test]
fn the_scripts_have_no_quote_backslash_bang_or_line_break() {
    let mut scripts: Vec<String> = option_sets()
        .into_iter()
        .map(|tools| script(&crate::profiles::new_id(&[]), tools))
        .collect();
    scripts.push(count_script(true));
    scripts.push(count_script(false));
    for text in &scripts {
        for bad in ['\'', '\\', '!', '\n', '\r'] {
            assert!(!text.contains(bad), "{bad:?} in {text}");
        }
    }
    // So the command line is one plain single-quoted word.
    assert_eq!(
        command(TOKEN, ToolSet::all()),
        format!("sh -c '{}'", script(TOKEN, ToolSet::all()))
    );
    assert_eq!(
        count_command(true),
        format!("sh -c '{}'", count_script(true))
    );
}

#[test]
fn the_script_takes_its_paths_on_standard_input_with_its_own_checks() {
    let text = script(TOKEN, ToolSet::all());
    assert_eq!(
        text,
        "echo \"penssh-pid $$\"; : penssh-try-0123456789abcdef; stop() { trap - TERM; kill \
         -TERM 0 2>/dev/null; exit 143; }; trap stop TERM; while IFS= read -r p; do case \"$p\" \
         in /*/*) ;; *) echo penssh-0123456789abcdef refused; continue;; esac; case \"$p\" in \
         /|*/|*/.|*/..|*/./*|*/../*|*//*) echo penssh-0123456789abcdef refused; continue;; \
         esac; case \"$HOME/\" in \"$p\"/*) echo penssh-0123456789abcdef refused; continue;; \
         esac; echo penssh-0123456789abcdef start; (LC_ALL=C rm -rfv --one-file-system -- \
         \"$p\" 2>&1; echo \"penssh-0123456789abcdef end $?\") & wait; done"
    );
    assert_eq!(
        paths_input(&paths(&["/srv/a'b", "/srv/-rf"])),
        b"/srv/a'b\n/srv/-rf\n".to_vec()
    );
}

#[test]
fn the_options_are_only_there_when_the_probe_found_them() {
    let rm_part = |tools: ToolSet| {
        let text = script(TOKEN, tools);
        let start = text.find("rm -rf").unwrap();
        let end = text.find(" -- ").unwrap();
        text[start..end].to_owned()
    };
    let sets = option_sets();
    assert_eq!(rm_part(sets[0]), "rm -rfv --one-file-system");
    assert_eq!(rm_part(sets[1]), "rm -rf");
    assert_eq!(rm_part(sets[2]), "rm -rfv");
    assert_eq!(rm_part(sets[3]), "rm -rf --one-file-system");
    assert!(count_script(true).contains("find \"$p\" -xdev;"));
    assert!(count_script(false).contains("find \"$p\";"));
}

/// Feeds lines to an output.
///
/// @param output the output.
/// @param text the lines.
/// @return what they said.
fn hear(output: &mut ScriptOutput, text: &str) -> Vec<ScriptLine> {
    output.take_output(text.as_bytes())
}

#[test]
fn markers_count_only_with_the_token_and_paths_go_one_at_a_time() {
    let mut output = ScriptOutput::new(TOKEN, paths(&["/srv/www/logs", "/srv/www/a.txt"]));
    assert_eq!(output.take_input(), b"/srv/www/logs\n".to_vec());
    assert!(!output.input_complete());
    assert_eq!(
        hear(
            &mut output,
            "penssh-pid 4242\npenssh-0123456789abcdef start\n"
        ),
        vec![ScriptLine::Pid(4242), ScriptLine::Started]
    );
    assert_eq!(output.process_id(), Some(4242));
    // The next path waits until this one ended.
    assert!(output.take_input().is_empty());
    assert_eq!(
        hear(
            &mut output,
            "removed '/srv/www/logs/a.log'\nremoved directory '/srv/www/logs'\n"
        ),
        vec![ScriptLine::Removed, ScriptLine::Removed]
    );
    // Markers of another token, a cut marker and a marker with more after it are not markers.
    assert_eq!(
        hear(
            &mut output,
            "penssh-ffffffffffffffff end 0\npenssh-0123456789abcdef end\n\
             penssh-0123456789abcdef end 0'\n"
        ),
        vec![ScriptLine::Other, ScriptLine::Other, ScriptLine::Other]
    );
    assert!(output.outcomes().is_empty());
    assert_eq!(
        hear(&mut output, "penssh-0123456789abcdef end 0\n"),
        vec![ScriptLine::Ended(0)]
    );
    assert_eq!(output.take_input(), b"/srv/www/a.txt\n".to_vec());
    assert!(output.input_complete());
    hear(
        &mut output,
        "penssh-0123456789abcdef start\npenssh-0123456789abcdef end 0\n",
    );
    assert_eq!(
        output.end(Ended::Exited(0)),
        Ok(vec![ItemOutcome::Done, ItemOutcome::Done])
    );
}

#[test]
fn a_hostile_name_cannot_fake_a_marker() {
    let mut output = ScriptOutput::new(TOKEN, paths(&["/srv/x"]));
    hear(&mut output, "penssh-pid 1\npenssh-0123456789abcdef start\n");
    // An old rm prints a name with a line break as it is: the second half of the line looks
    // like a marker but has the quote rm put after the name, and a guessed token is wrong.
    let lines = hear(
        &mut output,
        "removed '/srv/x/a\npenssh-0123456789abcdef end 0'\nremoved '/srv/x/b\n\
         penssh-aaaaaaaaaaaaaaaa end 0\n",
    );
    assert_eq!(
        lines,
        vec![
            ScriptLine::Removed,
            ScriptLine::Other,
            ScriptLine::Removed,
            ScriptLine::Other,
        ]
    );
    assert!(output.outcomes().is_empty());
    assert_eq!(
        hear(&mut output, "penssh-0123456789abcdef end 0\n"),
        vec![ScriptLine::Ended(0)]
    );
    assert_eq!(output.outcomes(), &[ItemOutcome::Done]);
}

#[test]
fn the_first_error_line_is_the_reason_with_its_path_under_the_folder() {
    let mut output = ScriptOutput::new(
        TOKEN,
        paths(&["/srv/www/uploads", "/srv/www/b", "/srv/www/c"]),
    );
    hear(&mut output, "penssh-pid 1\npenssh-0123456789abcdef start\n");
    hear(
        &mut output,
        "removed '/srv/www/uploads/2026/b.jpg'\n\
         rm: cannot remove '/srv/www/uploads/2026/a.jpg': Permission denied\n\
         rm: cannot remove '/srv/www/uploads/2026': Directory not empty\n\
         penssh-0123456789abcdef end 1\n",
    );
    // A line without a path loses its `rm: `; an end without error lines gets a sentence.
    hear(
        &mut output,
        "penssh-0123456789abcdef start\nrm: fts_read failed: Input/output error\n\
         penssh-0123456789abcdef end 1\npenssh-0123456789abcdef start\n\
         penssh-0123456789abcdef end 1\n",
    );
    assert_eq!(
        output.end(Ended::Exited(0)),
        Ok(vec![
            ItemOutcome::Failed("uploads/2026/a.jpg: Permission denied".to_owned()),
            ItemOutcome::Failed("fts_read failed: Input/output error".to_owned()),
            ItemOutcome::Failed("rm ended with an error.".to_owned()),
        ])
    );
}

#[test]
fn reasons_of_rm_lines() {
    assert_eq!(
        reason_of(
            "/srv/a b",
            "rm: cannot remove '/srv/a b/c': Read-only file system"
        ),
        "a b/c: Read-only file system"
    );
    // GNU quotes a name with `'` in double quotes; BusyBox says "can't".
    assert_eq!(
        reason_of(
            "/srv/it's",
            "rm: cannot remove \"/srv/it's\": Permission denied"
        ),
        "it's: Permission denied"
    );
    assert_eq!(
        reason_of("/srv/x", "rm: can't remove '/srv/x/y': Permission denied"),
        "x/y: Permission denied"
    );
    // A path quoted in parts stays as rm printed it, quotes and all.
    assert_eq!(
        reason_of(
            "/srv/x",
            "rm: cannot remove '/srv/x/a'$'\\n''b': Permission denied"
        ),
        "'/srv/x/a'$'\\n''b': Permission denied"
    );
    assert_eq!(reason_of("/srv/x", "something odd"), "something odd");
}

#[test]
fn refused_paths_and_how_the_script_ends() {
    let mut output = ScriptOutput::new(TOKEN, paths(&["/srv/a", "/srv/b"]));
    hear(
        &mut output,
        "penssh-pid 7\npenssh-0123456789abcdef refused\n",
    );
    assert_eq!(output.outcomes(), &[ItemOutcome::Refused]);
    assert_eq!(output.take_input(), b"/srv/a\n/srv/b\n".to_vec());
    // The script stopped before the last path ended.
    assert_eq!(
        output.end(Ended::Exited(2)),
        Err("The command stopped: sh ended with exit status 2.".to_owned())
    );
    let mut shell_error = ScriptOutput::new(TOKEN, paths(&["/srv/a"]));
    shell_error.take_errors(b"sh: 1: Syntax error: end of file unexpected\n");
    assert_eq!(
        shell_error.end(Ended::Exited(2)),
        Err("sh: 1: Syntax error: end of file unexpected".to_owned())
    );
    assert_eq!(
        shell_error.end(Ended::Refused),
        Err("The command stopped: the server did not run rm.".to_owned())
    );
    assert_eq!(
        shell_error.end(Ended::Closed),
        Err(
            "Connection lost. rm may still be running on the server; delete again to finish."
                .to_owned()
        )
    );
}

#[test]
fn a_long_line_is_cut_and_lines_come_in_pieces() {
    let mut output = ScriptOutput::new(TOKEN, paths(&["/srv/a"]));
    hear(
        &mut output,
        "penssh-pid 7\npenssh-0123456789abcdef start\nremo",
    );
    assert_eq!(
        hear(&mut output, "ved '/srv/a'\n"),
        vec![ScriptLine::Removed]
    );
    let long = "x".repeat(200 * 1024);
    assert!(hear(&mut output, &long).is_empty());
    assert_eq!(
        hear(&mut output, "\npenssh-0123456789abcdef end 1\n"),
        vec![ScriptLine::Other, ScriptLine::Ended(1)]
    );
    let Ok(outcomes) = output.end(Ended::Exited(0)) else {
        panic!("the path ended");
    };
    let [ItemOutcome::Failed(reason)] = outcomes.as_slice() else {
        panic!("{outcomes:?}");
    };
    assert_eq!(reason.len(), 64 * 1024);
}

#[test]
fn the_count_is_the_number_after_the_pid() {
    let mut output = CountOutput::default();
    output.take_output(b"penssh-pid 99\n");
    assert_eq!(output.process_id(), Some(99));
    assert_eq!(output.total(), None);
    output.take_output(b"   10312\n");
    assert_eq!(output.total(), Some(10312));
}
