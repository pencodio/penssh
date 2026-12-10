//! Opening `ssh` in a terminal window: Windows Terminal, PowerShell 7 or Windows PowerShell.
//!
//! PenSSH has no terminal of its own. The command lines built here never hold a secret; the
//! profile checks keep spaces, quotes and `;` out of the values that go into them.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::profiles::{Login, Profile};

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

/// Looks for a program in the folders of `PATH`.
///
/// @param program the file name with its extension: "wt.exe".
/// @return the full path of the first match.
pub fn find_on_path(program: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|folder| folder.join(program))
        .find(|candidate| candidate.is_file())
}

/// What to run for one terminal window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalCommand {
    /// The terminal it runs in.
    pub kind: TerminalKind,
    /// The program: "wt.exe", "pwsh.exe" or "powershell.exe".
    pub program: &'static str,
    /// The arguments, each passed to the program as one argument.
    pub args: Vec<String>,
}

/// Builds the `ssh` arguments for a profile (see `docs/spec.md`, Terminals).
///
/// @param profile the profile.
/// @param home the user folder, to expand `~` in the key file.
/// @param agent_pipe the built-in agent's pipe while it runs, for `-o IdentityAgent=`.
/// @return the arguments after `ssh`.
pub fn ssh_args_for_profile(
    profile: &Profile,
    home: Option<&Path>,
    agent_pipe: Option<&str>,
) -> Vec<String> {
    let mut args = identity_agent_args(agent_pipe);
    if profile.port != 22 {
        args.push("-p".to_owned());
        args.push(profile.port.to_string());
    }
    match profile.login {
        Login::Key => {
            let key = crate::paths::expand_tilde(&profile.key_file, home);
            args.push("-i".to_owned());
            args.push(key.display().to_string());
            args.push("-o".to_owned());
            args.push("IdentitiesOnly=yes".to_owned());
        }
        Login::Password => {
            args.push("-o".to_owned());
            args.push("PreferredAuthentications=password,keyboard-interactive".to_owned());
        }
        Login::Agent => {}
    }
    if !profile.proxy_jump.is_empty() {
        args.push("-J".to_owned());
        args.push(profile.proxy_jump.clone());
    }
    if profile.user.is_empty() {
        args.push(profile.host.clone());
    } else {
        args.push(format!("{}@{}", profile.user, profile.host));
    }
    args
}

/// Builds the `ssh` arguments for a host of `~/.ssh/config`: ssh reads the rest from the config.
///
/// @param name the host name in the config.
/// @param agent_pipe the built-in agent's pipe while it runs, for `-o IdentityAgent=`.
/// @return the arguments after `ssh`.
pub fn ssh_args_for_config_host(name: &str, agent_pipe: Option<&str>) -> Vec<String> {
    let mut args = identity_agent_args(agent_pipe);
    args.push(name.to_owned());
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
/// @param ssh_args the arguments after `ssh`.
/// @return the program and its arguments.
pub fn command(kind: TerminalKind, title: &str, ssh_args: &[String]) -> TerminalCommand {
    let args = match kind {
        TerminalKind::WindowsTerminal => {
            // wt.exe splits its command line at `;` into several commands; `\;` is a plain `;`.
            let mut args = vec![
                "new-tab".to_owned(),
                "--title".to_owned(),
                wt_escape(title),
                "ssh".to_owned(),
            ];
            args.extend(ssh_args.iter().map(|arg| wt_escape(arg)));
            args
        }
        TerminalKind::Pwsh | TerminalKind::Powershell => {
            let mut script = format!(
                "$Host.UI.RawUI.WindowTitle = {}; & ssh",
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
        program: kind.program(),
        args,
    }
}

/// Looks for `ssh.exe` the way a terminal will: in the folders of `PATH`, then in
/// `%SystemRoot%\System32\OpenSSH`, where the Windows OpenSSH Client installs it.
///
/// @param path_var the value of `PATH`, if set.
/// @param system_root the value of `SystemRoot`, if set.
/// @param is_file tells whether a path is a file; the real one asks the disk.
/// @return the full path of `ssh.exe`, or None when it is missing.
pub fn find_ssh_with(
    path_var: Option<&OsStr>,
    system_root: Option<&OsStr>,
    is_file: &dyn Fn(&Path) -> bool,
) -> Option<PathBuf> {
    if let Some(path_var) = path_var {
        let found = std::env::split_paths(path_var)
            .map(|folder| folder.join("ssh.exe"))
            .find(|candidate| is_file(candidate));
        if found.is_some() {
            return found;
        }
    }
    let installed = Path::new(system_root?)
        .join("System32")
        .join("OpenSSH")
        .join("ssh.exe");
    is_file(&installed).then_some(installed)
}

/// Looks for `ssh.exe` on this machine, each time it is called.
///
/// @return the full path of `ssh.exe`, or None when it is missing.
pub fn find_ssh() -> Option<PathBuf> {
    find_ssh_with(
        std::env::var_os("PATH").as_deref(),
        std::env::var_os("SystemRoot").as_deref(),
        &|candidate| candidate.is_file(),
    )
}

/// The bold first sentence of the banner when `ssh.exe` is missing.
pub const SSH_MISSING_TITLE: &str = "ssh.exe was not found.";

/// How to install the OpenSSH Client by hand; the end of every ssh-missing banner.
pub const SSH_INSTALL_STEPS: &str = "Terminals need the OpenSSH Client of Windows. Install it in Settings > System > Optional features > Add a feature > OpenSSH Client, or run in an admin PowerShell: Add-WindowsCapability -Online -Name OpenSSH.Client~~~~0.0.1.0. SFTP windows work without it.";

/// Starts a terminal command in a window of its own, after checking that `ssh.exe` exists.
///
/// @param command the command from `command`.
/// @return an error when `ssh.exe` is missing or the program cannot start.
pub fn spawn(command: &TerminalCommand) -> Result<(), TerminalError> {
    spawn_with(command, &find_ssh, &start_process)
}

/// `spawn` with the `ssh.exe` look-up and the process start passed in, so tests need neither.
///
/// @param command the command from `command`.
/// @param find_ssh the look-up for `ssh.exe`.
/// @param start starts the terminal program; not called when `ssh.exe` is missing.
/// @return an error when `ssh.exe` is missing or the program cannot start.
fn spawn_with(
    command: &TerminalCommand,
    find_ssh: &dyn Fn() -> Option<PathBuf>,
    start: &dyn Fn(&TerminalCommand) -> Result<(), TerminalError>,
) -> Result<(), TerminalError> {
    if find_ssh().is_none() {
        return Err(TerminalError::SshMissing);
    }
    start(command)
}

/// Starts the terminal program.
///
/// @param command the command from `command`.
/// @return an error when the program cannot start.
fn start_process(command: &TerminalCommand) -> Result<(), TerminalError> {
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
    /// The program is not installed or not on `PATH`.
    #[error("{terminal} ({program}) was not found. Pick another terminal in Edit profile.")]
    NotFound {
        terminal: &'static str,
        program: &'static str,
    },
    /// The program is there but did not start.
    #[error("{terminal} did not start: {source}")]
    Start {
        terminal: &'static str,
        source: std::io::Error,
    },
}

/// Escapes `;` for Windows Terminal, which treats it as a command separator.
///
/// @param text one argument.
/// @return the argument with `;` written as `\;`.
fn wt_escape(text: &str) -> String {
    text.replace(';', "\\;")
}

/// Quotes a value as a PowerShell single-quoted string, where nothing is expanded.
///
/// @param text the value.
/// @return `'text'` with each `'` doubled.
fn powershell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

#[cfg(test)]
mod tests {
    use super::{
        SSH_INSTALL_STEPS, TerminalCommand, TerminalError, TerminalKind, command, find_ssh_with,
        spawn_with, ssh_args_for_config_host, ssh_args_for_profile,
    };
    use crate::profiles::{Login, Profile};
    use std::cell::Cell;
    use std::ffi::OsStr;
    use std::path::{Path, PathBuf};

    /// A fake disk that holds only the given files.
    fn disk(files: &[&'static str]) -> impl Fn(&Path) -> bool {
        let files: Vec<PathBuf> = files.iter().map(PathBuf::from).collect();
        move |path| files.iter().any(|file| file == path)
    }

    #[test]
    fn ssh_is_found_on_path_first() {
        let is_file = disk(&[r"C:\Tools\ssh.exe", r"C:\Windows\System32\OpenSSH\ssh.exe"]);
        let found = find_ssh_with(
            Some(OsStr::new(r"C:\Other;C:\Tools")),
            Some(OsStr::new(r"C:\Windows")),
            &is_file,
        );
        assert_eq!(found, Some(PathBuf::from(r"C:\Tools\ssh.exe")));
    }

    #[test]
    fn ssh_is_found_in_the_system_openssh_folder() {
        let is_file = disk(&[r"C:\Windows\System32\OpenSSH\ssh.exe"]);
        let found = find_ssh_with(
            Some(OsStr::new(r"C:\Other")),
            Some(OsStr::new(r"C:\Windows")),
            &is_file,
        );
        assert_eq!(
            found,
            Some(PathBuf::from(r"C:\Windows\System32\OpenSSH\ssh.exe"))
        );
    }

    #[test]
    fn a_missing_ssh_gives_the_banner_text_and_no_terminal() {
        let is_file = disk(&[]);
        let missing = find_ssh_with(
            Some(OsStr::new(r"C:\Other")),
            Some(OsStr::new(r"C:\Windows")),
            &is_file,
        );
        assert_eq!(missing, None);
        assert_eq!(find_ssh_with(None, None, &is_file), None);

        let started = Cell::new(false);
        let built = command(TerminalKind::Powershell, "web-01", &["web-01".to_owned()]);
        let result = spawn_with(&built, &|| None, &|_: &TerminalCommand| {
            started.set(true);
            Ok(())
        });
        let error = result.expect_err("a missing ssh.exe must fail");
        assert!(matches!(error, TerminalError::SshMissing));
        assert!(!started.get(), "no terminal may open without ssh.exe");
        assert_eq!(error.to_string(), SSH_INSTALL_STEPS);
    }

    #[test]
    fn a_found_ssh_starts_the_terminal() {
        let started = Cell::new(false);
        let built = command(TerminalKind::Powershell, "web-01", &["web-01".to_owned()]);
        let result = spawn_with(
            &built,
            &|| Some(PathBuf::from(r"C:\Tools\ssh.exe")),
            &|_: &TerminalCommand| {
                started.set(true);
                Ok(())
            },
        );
        assert!(result.is_ok());
        assert!(started.get());
    }

    fn profile(login: Login) -> Profile {
        Profile {
            id: "1".to_owned(),
            name: "shop-staging".to_owned(),
            host: "staging.shop.example.com".to_owned(),
            port: 2222,
            user: "deploy".to_owned(),
            login,
            key_file: "~/.ssh/servers_ed25519".to_owned(),
            proxy_jump: "bastion".to_owned(),
            terminal: None,
            remote_folder: String::new(),
        }
    }

    #[test]
    fn ssh_args_follow_the_login() {
        let home = Path::new(r"C:\Users\dev");
        assert_eq!(
            ssh_args_for_profile(&profile(Login::Key), Some(home), None),
            [
                "-p",
                "2222",
                "-i",
                r"C:\Users\dev\.ssh\servers_ed25519",
                "-o",
                "IdentitiesOnly=yes",
                "-J",
                "bastion",
                "deploy@staging.shop.example.com"
            ]
        );
        let mut agent = profile(Login::Agent);
        agent.port = 22;
        agent.user.clear();
        agent.proxy_jump.clear();
        assert_eq!(
            ssh_args_for_profile(&agent, Some(home), None),
            ["staging.shop.example.com"]
        );
        let password = ssh_args_for_profile(&profile(Login::Password), Some(home), None);
        assert!(
            password.contains(&"PreferredAuthentications=password,keyboard-interactive".to_owned())
        );
    }

    #[test]
    fn the_agent_pipe_goes_first() {
        let pipe = Some(r"\\.\pipe\penssh-agent-dev");
        let mut agent = profile(Login::Agent);
        agent.port = 22;
        agent.proxy_jump.clear();
        assert_eq!(
            ssh_args_for_profile(&agent, None, pipe),
            [
                "-o",
                r"IdentityAgent=\\\\.\\pipe\\penssh-agent-dev",
                "deploy@staging.shop.example.com"
            ]
        );
        assert_eq!(
            ssh_args_for_config_host("bastion", pipe),
            [
                "-o",
                r"IdentityAgent=\\\\.\\pipe\\penssh-agent-dev",
                "bastion"
            ]
        );
        assert_eq!(ssh_args_for_config_host("bastion", None), ["bastion"]);
    }

    #[test]
    fn windows_terminal_opens_a_titled_tab() {
        let built = command(
            TerminalKind::WindowsTerminal,
            "web;01",
            &["web-01".to_owned()],
        );
        assert_eq!(built.program, "wt.exe");
        assert_eq!(
            built.args,
            ["new-tab", "--title", "web\\;01", "ssh", "web-01"]
        );
    }

    #[test]
    fn powershell_quotes_every_value() {
        let built = command(
            TerminalKind::Pwsh,
            "Bob's box",
            &["-p".to_owned(), "2222".to_owned(), "bob@box".to_owned()],
        );
        assert_eq!(built.program, "pwsh.exe");
        assert_eq!(
            built.args,
            [
                "-NoLogo",
                "-NoExit",
                "-Command",
                "$Host.UI.RawUI.WindowTitle = 'Bob''s box'; & ssh '-p' '2222' 'bob@box'"
            ]
        );
    }
}
