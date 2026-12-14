//! A real run of the command a remote terminal sends to start in a folder (docs/spec.md,
//! Milestone 14, "Tests"), without a terminal: `ssh.exe` runs the built arguments with
//! `exec $SHELL -l` replaced by `pwd`, so the output is the folder the shell started in.
//!
//! Run with `cargo test -p penssh-core --test terminal_real -- --ignored --nocapture`. It
//! connects to `cayhost-buondua` from `~/.ssh/config` with `ssh.exe` and its own key settings
//! (`BatchMode=yes`, so it never asks), and works only in `~/tmp/penssh-test-<random>` on the
//! server, which it creates and removes.

#![expect(
    clippy::unwrap_used,
    reason = "the helpers of a test stop it on the first failure"
)]

use std::process::{Command, Output};

use penssh_core::sftp::Folder;
use penssh_core::terminal::{remote_command, ssh_args_for_config_host};
use penssh_core::transfer::tar_stream::quote;

/// The server the test works on.
const HOST: &str = "cayhost-buondua";

/// The test folder on the server, removed when the test ends, also when it fails.
struct TestFolder {
    /// `<home>/tmp/penssh-test-<random>`.
    folder: Folder,
}

impl Drop for TestFolder {
    fn drop(&mut self) {
        if self
            .folder
            .parts
            .last()
            .is_some_and(|name| name.starts_with("penssh-test-"))
        {
            let _ = ssh(&[HOST, &format!("rm -rf -- {}", quote(&self.folder.text()))]);
        }
    }
}

/// Runs `ssh.exe` without asking for anything.
///
/// @param args the arguments after `-o BatchMode=yes`.
/// @return what it printed and how it ended.
fn ssh(args: &[&str]) -> Output {
    Command::new("ssh.exe")
        .args(["-o", "BatchMode=yes"])
        .args(args)
        .output()
        .unwrap()
}

/// Runs the terminal's arguments for a folder with `pwd` instead of the login shell.
///
/// @param folder the folder the terminal starts in.
/// @param home the login folder.
/// @return what it printed and how it ended.
fn start_in(folder: &Folder, home: &Folder) -> Output {
    let command = remote_command(folder, Some(home))
        .unwrap()
        .replace("exec $SHELL -l", "pwd");
    let args = ssh_args_for_config_host(HOST, None, Some(&command));
    assert_eq!(args[0], "-t");
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    ssh(&args)
}

/// The text a command printed, without the line end.
///
/// @param bytes stdout or stderr.
/// @return the text.
fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).unwrap().trim().to_owned()
}

#[test]
#[ignore = "needs ssh.exe, ~/.ssh/config and the cayhost-buondua server"]
fn the_shell_starts_in_the_folder_or_in_home_when_it_is_gone() {
    let login = ssh(&[HOST, "pwd"]);
    assert!(login.status.success(), "{}", text(&login.stderr));
    let home = Folder::from_remote_path(&text(&login.stdout));
    let mut parts = home.parts.clone();
    parts.push("tmp".to_owned());
    parts.push(format!(
        "penssh-test-{}",
        penssh_core::profiles::new_id(&[])
    ));
    let test = TestFolder {
        folder: Folder::remote(parts),
    };

    let quoted_name = test.folder.path_of("a'b c");
    let non_ascii = test.folder.path_of("thư mục ảnh 2026");
    // Backslashes, also before a quote and at the end, which fish would read as escapes.
    let backslash_quote = test.folder.path_of(r"x\'y; echo no");
    let trailing_backslash = test.folder.path_of(r"ends\");
    let paths = [quoted_name, non_ascii, backslash_quote, trailing_backslash];
    let quoted: Vec<String> = paths.iter().map(|path| quote(path)).collect();
    let made = ssh(&[HOST, &format!("mkdir -p -- {}", quoted.join(" "))]);
    assert!(made.status.success(), "{}", text(&made.stderr));

    for path in paths {
        let output = start_in(&Folder::from_remote_path(&path), &home);
        assert!(output.status.success(), "{}", text(&output.stderr));
        assert_eq!(text(&output.stdout), path);
    }

    // A folder deleted meanwhile: the shell's own error, then the home folder.
    let gone = test.folder.path_of("gone");
    let made_and_removed = ssh(&[HOST, &format!("mkdir -- {0} && rmdir -- {0}", quote(&gone))]);
    assert!(
        made_and_removed.status.success(),
        "{}",
        text(&made_and_removed.stderr)
    );
    let output = start_in(&Folder::from_remote_path(&gone), &home);
    assert!(output.status.success(), "{}", text(&output.stderr));
    // `-t` gives the command a terminal on the server, which carries the error on stdout too.
    let printed = format!("{}\n{}", text(&output.stderr), text(&output.stdout));
    let lines: Vec<&str> = printed.lines().map(str::trim).collect();
    let error_line = lines
        .iter()
        .position(|line| line.contains("cd") && line.contains(&gone));
    let home_line = lines.iter().position(|line| *line == home.text());
    assert!(
        matches!((error_line, home_line), (Some(error), Some(home)) if error < home),
        "no cd error before the home folder: {printed}"
    );
}
