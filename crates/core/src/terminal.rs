//! Opening `ssh`, or a shell in a local folder, in a terminal window: Windows Terminal,
//! PowerShell 7 or Windows PowerShell.
//!
//! PenSSH has no terminal of its own. The command lines built here never hold a secret; the
//! profile checks keep spaces, quotes and `;` out of the profile values that go into them, and
//! folder paths are quoted for the server's shell and escaped for the terminal.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::profiles::{Login, Profile};
use crate::sftp::{Folder, Side};

/// A terminal program PenSSH can open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TerminalKind {
    /// Windows Terminal, `wt.exe`.
    WindowsTerminal,
    /// PowerShell 7, `pwsh.exe`.
    Pwsh,
    /// Windows PowerShell 5, `powershell.exe`, part of Windows.
    Powershell,
}

impl TerminalKind {
    /// Every kind, in the order they are offered and looked for.
    pub const ALL: [TerminalKind; 3] = [
        TerminalKind::WindowsTerminal,
        TerminalKind::Pwsh,
        TerminalKind::Powershell,
    ];

    /// The name people see in Edit profile and in errors.
    ///
    /// @return "Windows Terminal", "PowerShell 7 (pwsh)" or "Windows PowerShell".
    pub fn label(self) -> &'static str {
        match self {
            TerminalKind::WindowsTerminal => "Windows Terminal",
            TerminalKind::Pwsh => "PowerShell 7 (pwsh)",
            TerminalKind::Powershell => "Windows PowerShell",
        }
    }

    /// The program file name.
    ///
    /// @return "wt.exe", "pwsh.exe" or "powershell.exe".
    pub fn program(self) -> &'static str {
        match self {
            TerminalKind::WindowsTerminal => "wt.exe",
            TerminalKind::Pwsh => "pwsh.exe",
            TerminalKind::Powershell => "powershell.exe",
        }
    }
}

/// The default terminal: the first of Windows Terminal, PowerShell 7 and Windows PowerShell that
/// is on `PATH`. Windows PowerShell is part of Windows, so it is the fallback.
///
/// @return the terminal kind.
pub fn default_terminal() -> TerminalKind {
    TerminalKind::ALL
        .into_iter()
        .find(|kind| find_on_path(kind.program()).is_some())
        .unwrap_or(TerminalKind::Powershell)
}

/// Looks for a program in the folders of `PATH`. Empty and relative entries are skipped, so a
/// file in the working folder never counts.
///
/// @param program the file name with its extension: "wt.exe".
/// @return the full path of the first match.
pub fn find_on_path(program: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    find_on_path_with(&path, program, &|candidate| candidate.is_file())
}

/// `find_on_path` with the value of `PATH` and the disk passed in.
///
/// @param path_var the value of `PATH`.
/// @param program the file name with its extension.
/// @param is_file tells whether a path is a file.
/// @return the full path of the first match in an absolute folder.
fn find_on_path_with(
    path_var: &OsStr,
    program: &str,
    is_file: &dyn Fn(&Path) -> bool,
) -> Option<PathBuf> {
    std::env::split_paths(path_var)
        .filter(|folder| folder.is_absolute())
        .map(|folder| folder.join(program))
        .find(|candidate| is_file(candidate))
}

/// What to run for one terminal window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalCommand {
    /// The terminal it runs in.
    pub kind: TerminalKind,
    /// Where its shell runs: `Remote` for `ssh`, `Local` for a terminal in a local folder.
    pub side: Side,
    /// The program: "wt.exe", "pwsh.exe" or "powershell.exe".
    pub program: &'static str,
    /// The arguments, each passed to the program as one argument.
    pub args: Vec<String>,
}

/// Builds the `ssh` arguments for a profile (see `docs/spec.md`, Milestone 10, "Terminal
/// arguments"). A key profile names its key with `-i`: the public key file while the agent runs
/// (`ssh.exe` then signs with that key in the agent, and only that key), else the private file.
///
/// @param profile the profile.
/// @param home the user folder, to expand `~` in the key file.
/// @param agent_pipe the built-in agent's pipe while it runs, for `-o IdentityAgent=`.
/// @param identity_file the file the agent made ready for this key (its public key file), or
///   None.
/// @param remote_command the command to run on the server ([`remote_command`]), or None for a
///   plain login shell in the home folder.
/// @return the arguments after `ssh`.
pub fn ssh_args_for_profile(
    profile: &Profile,
    home: Option<&Path>,
    agent_pipe: Option<&str>,
    identity_file: Option<&Path>,
    remote_command: Option<&str>,
) -> Vec<String> {
    let mut args = ssh_options_for_profile(profile, home, agent_pipe, identity_file);
    push_destination(&mut args, ssh_destination(profile), remote_command);
    args
}

/// Ends `ssh` arguments with the destination and, when there is one, the remote command:
/// `-t <destination> <command>`. `-t` asks for a terminal on the server, which ssh leaves out
/// when a command is given.
///
/// @param args the options so far.
/// @param destination the profile's destination or the config host's name.
/// @param remote_command the command, or None.
fn push_destination(args: &mut Vec<String>, destination: String, remote_command: Option<&str>) {
    match remote_command {
        Some(remote_command) => {
            args.push("-t".to_owned());
            args.push(destination);
            args.push(remote_command.to_owned());
        }
        None => args.push(destination),
    }
}

/// What the server runs to start its login shell in a folder: `cd '<folder>'; exec $SHELL -l`,
/// the folder quoted with [`login_shell_quote`]. It has no double quote, no `--` and no `&&`, so
/// every login shell (sh, bash, zsh, ksh, fish, csh) reads it the same way, and Windows
/// PowerShell 5.1 passes it on whole. When `cd` fails the shell prints its error and starts in
/// the home folder.
///
/// @param folder the remote folder the terminal starts in.
/// @param login_folder the folder the server logs in to (`PaneSnapshot::home`), if known.
/// @return the command, or None when the folder is the login folder: the terminal is then a
///   plain login.
pub fn remote_command(folder: &Folder, login_folder: Option<&Folder>) -> Option<String> {
    if login_folder == Some(folder) {
        return None;
    }
    Some(format!(
        "cd {}; exec $SHELL -l",
        login_shell_quote(&folder.text())
    ))
}

/// Puts a path in single quotes for any login shell: sh, bash, zsh, ksh, fish and csh. A `'`
/// becomes `'\''` and a `\` becomes `'\\'`: each closes the quote, writes the character escaped
/// and opens the quote again. fish reads `\'` and `\\` inside single quotes as escapes, so no
/// backslash may stay inside them. (`tar_stream::quote` runs under `sh -c` only and keeps `\`.)
///
/// @param text the path.
/// @return the quoted path.
fn login_shell_quote(text: &str) -> String {
    let mut quoted = String::with_capacity(text.len() + 2);
    quoted.push('\'');
    for character in text.chars() {
        match character {
            '\'' => quoted.push_str(r"'\''"),
            '\\' => quoted.push_str(r"'\\'"),
            other => quoted.push(other),
        }
    }
    quoted.push('\'');
    quoted
}

/// The options of [`ssh_args_for_profile`] without the destination at its end, so a caller can
/// put more options between them (`penssh ssh`).
///
/// @param profile the profile.
/// @param home the user folder, to expand `~` in the key file.
/// @param agent_pipe the built-in agent's pipe while it runs, for `-o IdentityAgent=`.
/// @param identity_file the file the agent made ready for this key (its public key file), or
///   None.
/// @return the options.
pub fn ssh_options_for_profile(
    profile: &Profile,
    home: Option<&Path>,
    agent_pipe: Option<&str>,
    identity_file: Option<&Path>,
) -> Vec<String> {
    let mut args = identity_agent_args(agent_pipe);
    if profile.port != 22 {
        args.push("-p".to_owned());
        args.push(profile.port.to_string());
    }
    match profile.login {
        Login::Key => {
            let key = match (agent_pipe, identity_file) {
                (Some(_), Some(identity_file)) => identity_file.to_path_buf(),
                _ => crate::paths::expand_tilde(&profile.key_file, home),
            };
            args.push("-i".to_owned());
            args.push(key.display().to_string());
            args.push("-o".to_owned());
            args.push("IdentitiesOnly=yes".to_owned());
        }
        Login::Password => {
            args.push("-o".to_owned());
            args.push("PreferredAuthentications=password,keyboard-interactive".to_owned());
        }
    }
    if !profile.proxy_jump.is_empty() {
        args.push("-J".to_owned());
        args.push(profile.proxy_jump.clone());
    }
    args
}

/// The destination ssh connects to for a profile.
///
/// @param profile the profile.
/// @return `user@host`, or the host alone when the profile has no user.
pub fn ssh_destination(profile: &Profile) -> String {
    if profile.user.is_empty() {
        profile.host.clone()
    } else {
        format!("{}@{}", profile.user, profile.host)
    }
}

/// Builds the `ssh` arguments for a host of `~/.ssh/config`: ssh reads the rest from the config.
///
/// @param name the host name in the config.
/// @param agent_pipe the built-in agent's pipe while it runs, for `-o IdentityAgent=`.
/// @param remote_command the command to run on the server ([`remote_command`]), or None for a
///   plain login shell in the home folder.
/// @return the arguments after `ssh`.
pub fn ssh_args_for_config_host(
    name: &str,
    agent_pipe: Option<&str>,
    remote_command: Option<&str>,
) -> Vec<String> {
    let mut args = identity_agent_args(agent_pipe);
    push_destination(&mut args, name.to_owned(), remote_command);
    args
}

/// The option that points ssh at the built-in agent. The pipe name is not a secret.
///
/// @param agent_pipe the pipe while the agent runs, or None.
/// @return `-o IdentityAgent=<pipe>`, or nothing.
fn identity_agent_args(agent_pipe: Option<&str>) -> Vec<String> {
    match agent_pipe {
        Some(pipe) => vec![
            "-o".to_owned(),
            format!(
                "IdentityAgent={}",
                crate::agent::pipe::identity_agent_value(pipe)
            ),
        ],
        None => Vec::new(),
    }
}

/// Builds the command that opens `ssh` with some arguments in a terminal.
///
/// @param kind the terminal.
/// @param title the window or tab title: the profile or host name.
/// @param ssh_program "ssh" when `ssh.exe` is on `PATH`, else the full path of the one found.
/// @param ssh_args the arguments after `ssh`.
/// @return the program and its arguments.
pub fn command(
    kind: TerminalKind,
    title: &str,
    ssh_program: &str,
    ssh_args: &[String],
) -> TerminalCommand {
    let args = match kind {
        TerminalKind::WindowsTerminal => {
            // wt.exe splits its command line at `;` into several commands; `\;` is a plain `;`.
            let mut args = vec![
                "new-tab".to_owned(),
                "--title".to_owned(),
                wt_escape(title),
                wt_escape(ssh_program),
            ];
            args.extend(ssh_args.iter().map(|arg| wt_escape(arg)));
            args
        }
        TerminalKind::Pwsh | TerminalKind::Powershell => {
            let program = if ssh_program == PLAIN_SSH {
                PLAIN_SSH.to_owned()
            } else {
                powershell_quote(ssh_program)
            };
            let mut script = format!(
                "$Host.UI.RawUI.WindowTitle = {}; & {program}",
                powershell_quote(title)
            );
            for arg in ssh_args {
                script.push(' ');
                script.push_str(&powershell_quote(arg));
            }
            vec![
                "-NoLogo".to_owned(),
                "-NoExit".to_owned(),
                "-Command".to_owned(),
                script,
            ]
        }
    };
    TerminalCommand {
        kind,
        side: Side::Remote,
        program: kind.program(),
        args,
    }
}

/// Builds the command that opens a terminal in a local folder (the local pane's terminal
/// button). Windows Terminal opens a tab of its default profile there; PowerShell moves to it
/// with `Set-Location -LiteralPath`, which keeps `[`, `]` and `*` plain and takes long paths.
///
/// @param kind the terminal: the default terminal of Settings.
/// @param title the window or tab title ([`local_title`]).
/// @param folder the local folder.
/// @return the program and its arguments.
pub fn local_command(kind: TerminalKind, title: &str, folder: &Folder) -> TerminalCommand {
    let folder = folder.text();
    let args = match kind {
        TerminalKind::WindowsTerminal => vec![
            "new-tab".to_owned(),
            "-d".to_owned(),
            wt_escape(&folder),
            "--title".to_owned(),
            wt_escape(title),
        ],
        TerminalKind::Pwsh | TerminalKind::Powershell => vec![
            "-NoLogo".to_owned(),
            "-NoExit".to_owned(),
            "-Command".to_owned(),
            format!(
                "$Host.UI.RawUI.WindowTitle = {}; Set-Location -LiteralPath {}",
                powershell_quote(title),
                powershell_quote(&folder)
            ),
        ],
    };
    TerminalCommand {
        kind,
        side: Side::Local,
        program: kind.program(),
        args,
    }
}

/// The title of a local terminal: the folder's last name, or the drive for a drive root.
///
/// @param folder the local folder.
/// @return "2026" for `D:\Photos\2026`, "D:" for `D:\`.
pub fn local_title(folder: &Folder) -> String {
    folder
        .parts
        .last()
        .cloned()
        .unwrap_or_else(|| folder.drive.clone())
}

/// The program name that finds `ssh.exe` through `PATH`.
pub const PLAIN_SSH: &str = "ssh";

/// Where `ssh.exe` was found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshFound {
    /// The full path of `ssh.exe`.
    pub path: PathBuf,
    /// It is in a folder of `PATH`, so a terminal finds it by the name `ssh`.
    pub on_path: bool,
}

impl SshFound {
    /// What a terminal runs: plain `ssh` when it is on `PATH`, else the full path.
    ///
    /// @return the program text.
    pub fn program(&self) -> String {
        if self.on_path {
            PLAIN_SSH.to_owned()
        } else {
            self.path.display().to_string()
        }
    }
}

/// Looks for `ssh.exe` the way a terminal will: in the absolute folders of `PATH`, then in
/// `System32\OpenSSH` of the Windows folder, where the OpenSSH Client installs it.
///
/// @param path_var the value of `PATH`, if set.
/// @param system_dir the System32 folder, if known; ignored when it is not absolute.
/// @param is_file tells whether a path is a file; the real one asks the disk.
/// @return where `ssh.exe` is, or None when it is missing.
pub fn find_ssh_with(
    path_var: Option<&OsStr>,
    system_dir: Option<&Path>,
    is_file: &dyn Fn(&Path) -> bool,
) -> Option<SshFound> {
    if let Some(path_var) = path_var
        && let Some(path) = find_on_path_with(path_var, "ssh.exe", is_file)
    {
        return Some(SshFound {
            path,
            on_path: true,
        });
    }
    let system_dir = system_dir.filter(|folder| folder.is_absolute())?;
    let installed = system_dir.join("OpenSSH").join("ssh.exe");
    is_file(&installed).then_some(SshFound {
        path: installed,
        on_path: false,
    })
}

/// Looks for `ssh.exe` on this machine, each time it is called. It asks the disk, so run it off
/// the UI thread.
///
/// @return where `ssh.exe` is, or None when it is missing.
pub fn find_ssh() -> Option<SshFound> {
    find_ssh_with(
        std::env::var_os("PATH").as_deref(),
        system_directory().as_deref(),
        &|candidate| candidate.is_file(),
    )
}

/// The System32 folder, from Windows (not from an environment variable a user could change).
///
/// @return the folder, or None when Windows does not say.
pub fn system_directory() -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;

    let mut buffer = [0u16; 520];
    let capacity = u32::try_from(buffer.len()).unwrap_or(0);
    // SAFETY: the buffer is valid for `capacity` UTF-16 units, which is what we pass.
    let length = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), capacity) };
    let length = usize::try_from(length).ok()?;
    if length == 0 || length >= buffer.len() {
        return None;
    }
    Some(PathBuf::from(OsString::from_wide(buffer.get(..length)?)))
}

/// The bold first sentence of the banner when `ssh.exe` is missing.
pub const SSH_MISSING_TITLE: &str = "ssh.exe was not found.";

/// How to install the OpenSSH Client by hand; the end of every ssh-missing banner.
pub const SSH_INSTALL_STEPS: &str = "Terminals need the OpenSSH Client of Windows. Install it in Settings > System > Optional features > Add a feature > OpenSSH Client, or run in an admin PowerShell: Add-WindowsCapability -Online -Name OpenSSH.Client~~~~0.0.1.0. SFTP windows work without it.";

/// Builds the command that opens `ssh` in a terminal, once `ssh.exe` was looked for.
///
/// @param found the result of the look-up (`find_ssh`, run off the UI thread).
/// @param kind the terminal.
/// @param title the window or tab title.
/// @param ssh_args the arguments after `ssh`.
/// @return the command, or `SshMissing` when `ssh.exe` was not found, so no terminal opens.
pub fn command_for(
    found: Option<&SshFound>,
    kind: TerminalKind,
    title: &str,
    ssh_args: &[String],
) -> Result<TerminalCommand, TerminalError> {
    let found = found.ok_or(TerminalError::SshMissing)?;
    Ok(command(kind, title, &found.program(), ssh_args))
}

/// Starts a terminal command in a window of its own.
///
/// @param command the command from `command_for`.
/// @return an error when the program cannot start.
pub fn spawn(command: &TerminalCommand) -> Result<(), TerminalError> {
    use std::os::windows::process::CommandExt;

    // A new console window for PowerShell; wt.exe opens its own window and ignores it.
    const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;

    let mut process = std::process::Command::new(command.program);
    process
        .args(command.args.iter().map(OsString::from))
        .creation_flags(CREATE_NEW_CONSOLE);
    match process.spawn() {
        Ok(_child) => Ok(()),
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => {
            Err(TerminalError::NotFound {
                terminal: command.kind.label(),
                program: command.program,
                side: command.side,
            })
        }
        Err(source) => Err(TerminalError::Start {
            terminal: command.kind.label(),
            source,
        }),
    }
}

/// Why a terminal did not open.
#[derive(Debug, thiserror::Error)]
pub enum TerminalError {
    /// The OpenSSH Client of Windows is not installed. Shown after `SSH_MISSING_TITLE`.
    #[error("{}", SSH_INSTALL_STEPS)]
    SshMissing,
    /// The program is not installed or not on `PATH`. The text sends the user where that
    /// terminal is chosen: Edit profile for an `ssh` terminal, Settings for a local one.
    #[error(
        "{terminal} ({program}) was not found. Pick another terminal in {}.",
        terminal_choice_place(*side)
    )]
    NotFound {
        terminal: &'static str,
        program: &'static str,
        side: Side,
    },
    /// The program is there but did not start.
    #[error("{terminal} did not start: {source}")]
    Start {
        terminal: &'static str,
        source: std::io::Error,
    },
}

/// Where the user picks the terminal of a side.
///
/// @param side where the terminal's shell runs.
/// @return "Edit profile" for `Remote`, "Settings" for `Local`.
fn terminal_choice_place(side: Side) -> &'static str {
    match side {
        Side::Remote => "Edit profile",
        Side::Local => "Settings",
    }
}

/// Escapes `;` for Windows Terminal, which treats it as a command separator.
///
/// @param text one argument.
/// @return the argument with `;` written as `\;`.
fn wt_escape(text: &str) -> String {
    text.replace(';', "\\;")
}

/// The characters PowerShell reads as a single quote: `'` and the typographic quotes
/// U+2018, U+2019, U+201A and U+201B.
const POWERSHELL_SINGLE_QUOTES: [char; 5] = ['\'', '\u{2018}', '\u{2019}', '\u{201A}', '\u{201B}'];

/// Quotes a value as a PowerShell single-quoted string, where nothing is expanded.
///
/// @param text the value.
/// @return `'text'` with each character PowerShell reads as a single quote doubled, so none of
///   them ends the string.
fn powershell_quote(text: &str) -> String {
    let mut quoted = String::with_capacity(text.len() + 2);
    quoted.push('\'');
    for character in text.chars() {
        if POWERSHELL_SINGLE_QUOTES.contains(&character) {
            quoted.push(character);
        }
        quoted.push(character);
    }
    quoted.push('\'');
    quoted
}

#[cfg(test)]
mod tests;
