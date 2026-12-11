//! The command list of `penssh` and the help built from it (docs/spec.md, Milestone 11,
//! `penssh --help`). Each command's usage line and description live next to its code; a new
//! command shows up in the help once it is in [`COMMANDS`].

use crate::context::Context;
use crate::exit::{Exit, Failure, Outcome};

/// Who runs a command: people (and AI agents), or ssh.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Audience {
    /// Listed under "Commands:" with its description.
    People,
    /// Listed under "Used by ssh, not by people:", usage only.
    Ssh,
}

/// One command of `penssh`.
pub struct Command {
    /// The word that picks it: "list", "--version".
    pub name: &'static str,
    /// Its usage line: "penssh list [--json]".
    pub usage: &'static str,
    /// Its description, one help line each; `{version}` stands for the version.
    pub description: &'static [&'static str],
    /// Who runs it.
    pub audience: Audience,
    /// Runs it with the words after its name.
    pub run: fn(&mut Context, &[String]) -> Outcome,
}

/// Every command, in the order of the help.
pub const COMMANDS: [&Command; 7] = [
    &crate::list::COMMAND,
    &crate::status::COMMAND,
    &crate::request::COMMAND,
    &crate::ssh::COMMAND,
    &crate::open::COMMAND,
    &VERSION_COMMAND,
    &crate::host_key::COMMAND,
];

/// The version of this build: "0.2.0".
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// `penssh --version`.
pub const VERSION_COMMAND: Command = Command {
    name: "--version",
    usage: "penssh --version",
    description: &["The version: \"penssh {version}\"."],
    audience: Audience::People,
    run: run_version,
};

/// Prints `penssh <version>`.
///
/// @param context the command's context.
/// @param args the words after `--version`: none.
/// @return 0, or 2 for extra words.
fn run_version(context: &mut Context, args: &[String]) -> Outcome {
    no_arguments(VERSION_COMMAND.name, args)?;
    let _ = writeln!(context.out, "penssh {VERSION}");
    Ok(0)
}

/// Refuses words after a command that takes none.
///
/// @param name the command's name.
/// @param args the words after it.
/// @return Ok, or the exit 2 failure naming the first word.
pub fn no_arguments(name: &str, args: &[String]) -> Result<(), Failure> {
    match args.first() {
        None => Ok(()),
        Some(word) => Err(unknown_option(name, word)),
    }
}

/// The failure for a word a command does not know.
///
/// @param name the command's name.
/// @param word the word.
/// @return the exit 2 failure.
pub fn unknown_option(name: &str, word: &str) -> Failure {
    Failure::new(
        Exit::WrongArguments,
        format!(
            "\"penssh {name}\" does not take \"{word}\". Run \"penssh --help\" to see the commands."
        ),
    )
}

/// The text after the command list. `{config}` stands for the generated config's path.
const AFTER_COMMANDS: &str = "\
For AI agents and scripts:
  Use \"penssh ssh\", not plain ssh: Git Bash and other Unix-like shells run their
  own ssh, which cannot use PenSSH.
  1. Run \"penssh status <host>\". Exit 0: connect with \"penssh ssh <host> ...\".
  2. Exit 12: run \"penssh request <host>\" and tell the user in the chat to
     confirm in PenSSH. Exit 0: connect. Exit 11: the user has not answered yet;
     ask them, then run \"penssh request <host>\" again.
  3. Exit 3: PenSSH is not running; run \"penssh open\" or ask the user to start it.
  4. Exit 8, 9 or 11 from \"penssh ssh\": tell the user what the message says and
     wait for them. Do not retry in a loop.
  5. Exit 10: the host key was not trusted. Ask the user to check it in PenSSH.
  An exit code is PenSSH's only when the last line on stderr starts with
  \"penssh: \". Otherwise it is the remote command's (or ssh's 255).

Plain ssh, scp and sftp:
  When ~/.ssh/config includes PenSSH's hosts (PenSSH: Settings, Other programs),
  \"ssh <host>\", \"scp file <host>:path\" and \"sftp <host>\" work for key profiles
  with the ssh of Windows (cmd, PowerShell, Windows Terminal), not in Git Bash.
  The hosts are in {config}.

When ssh waits:
  The first time a program uses a profile, PenSSH shows a prompt, flashes its
  taskbar button and shows a Windows notification; \"penssh ssh\" prints
  \"Waiting for approval in PenSSH...\" and ssh waits up to 60 s. A locked key asks
  for its passphrase in that prompt. The prompt stays open 10 more minutes, so an
  answer given late still counts for the next try. An unknown or changed host key
  is shown in PenSSH for the user to check; it is never accepted in the terminal.

JSON:
  --json prints one object that starts with \"format\": 1. Fields are only added
  later; a change that breaks readers raises \"format\".

Exit codes (each comes with a \"penssh: \" line on stderr):
";

/// The text before the command list.
const BEFORE_COMMANDS: &str = "\
penssh: use PenSSH profiles from the command line.

PenSSH (penssh.exe) keeps SSH profiles, keys and passwords for this Windows user. Other
programs connect through it: keys never leave PenSSH, and PenSSH asks the user before a
program uses a profile for the first time.

Commands:
";

/// Builds the help text from the command list and the exit codes.
///
/// @param config_path the generated ssh config as the help names it:
///   `~/AppData/Local/penssh/ssh_config`.
/// @return the whole text, ending with a line end.
pub fn help_text(config_path: &str) -> String {
    let mut text = String::from(BEFORE_COMMANDS);
    for command in COMMANDS {
        if command.audience != Audience::People {
            continue;
        }
        text.push_str(&format!("  {}\n", command.usage));
        for line in command.description {
            text.push_str(&format!("      {}\n", line.replace("{version}", VERSION)));
        }
    }
    text.push_str("\nUsed by ssh, not by people:\n");
    for command in COMMANDS {
        if command.audience == Audience::Ssh {
            text.push_str(&format!("  {}\n", command.usage));
        }
    }
    text.push('\n');
    text.push_str(&AFTER_COMMANDS.replace("{config}", config_path));
    for exit in Exit::ALL {
        text.push_str(&format!("{:>3}  {}\n", exit.code(), exit.meaning()));
    }
    text
}

/// The generated ssh config as the help names it: `/` for `\`, `~` for the user folder.
///
/// @param context the command's context.
/// @return the path, or the `%LOCALAPPDATA%` form when `LOCALAPPDATA` is not set.
pub fn help_config_path(context: &Context) -> String {
    match context.places.ssh_config.as_deref() {
        Some(path) => penssh_core::paths::contract_tilde(path, context.places.home.as_deref())
            .replace('\\', "/"),
        None => "%LOCALAPPDATA%/penssh/ssh_config".to_owned(),
    }
}

/// Runs `penssh` with its arguments: the help for none, `help`, `--help` or `-h`, else the
/// command the first word names.
///
/// @param context the command's context.
/// @param args the words after `penssh`.
/// @return the process exit code; a failure's `penssh: ` line is written to stderr.
pub fn run(context: &mut Context, args: &[String]) -> i32 {
    let Some(first) = args.first() else {
        return print_help(context);
    };
    if matches!(first.as_str(), "help" | "--help" | "-h") {
        return print_help(context);
    }
    let found = COMMANDS.iter().find(|command| command.name == first);
    let outcome = match found {
        Some(command) => (command.run)(context, args.get(1..).unwrap_or_default()),
        None => Err(Failure::new(
            Exit::WrongArguments,
            format!("there is no command \"{first}\". Run \"penssh --help\" to see the commands."),
        )),
    };
    match outcome {
        Ok(code) => code,
        Err(failure) => {
            context.say(&failure.message);
            failure.exit.code()
        }
    }
}

/// Prints the help to standard output.
///
/// @param context the command's context.
/// @return 0.
fn print_help(context: &mut Context) -> i32 {
    let text = help_text(&help_config_path(context));
    let _ = context
        .out
        .write_all(crate::output::ascii_text(&text).as_bytes());
    let _ = context.out.flush();
    0
}

#[cfg(test)]
mod tests {
    use super::{COMMANDS, VERSION, help_text};

    /// The help text in docs/spec.md, Milestone 11, the code block after "**`penssh --help`**".
    fn help_in_spec() -> String {
        let spec = include_str!("../../../docs/spec.md").replace("\r\n", "\n");
        let start = spec
            .find("**`penssh --help`**")
            .expect("the spec has the help paragraph");
        let after = &spec[start..];
        let block = after.find("```\n").expect("the help's code block") + 4;
        let end = after[block..].find("```\n").expect("the end of the block");
        after[block..block + end].to_owned()
    }

    #[test]
    fn the_help_is_the_text_of_the_spec() {
        let help = help_text("<path of the generated ssh config>")
            .replace(&format!("\"penssh {VERSION}\""), "\"penssh 0.2.0\"");
        let spec = help_in_spec();
        for (number, (ours, theirs)) in help.lines().zip(spec.lines()).enumerate() {
            assert_eq!(ours, theirs, "line {}", number + 1);
        }
        assert_eq!(help, spec);
        assert!(help.is_ascii());
    }

    #[test]
    fn every_command_has_a_unique_name_and_its_usage_starts_with_it() {
        for (index, command) in COMMANDS.iter().enumerate() {
            assert!(
                command
                    .usage
                    .starts_with(&format!("penssh {}", command.name)),
                "{}",
                command.usage
            );
            assert!(
                COMMANDS
                    .iter()
                    .skip(index + 1)
                    .all(|other| other.name != command.name),
                "{}",
                command.name
            );
        }
    }
}
