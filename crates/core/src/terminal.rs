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
/// @return the arguments after `ssh`.
pub fn ssh_args_for_profile(
    profile: &Profile,
    home: Option<&Path>,
    agent_pipe: Option<&str>,
    identity_file: Option<&Path>,
) -> Vec<String> {
    let mut args = ssh_options_for_profile(profile, home, agent_pipe, identity_file);
    args.push(ssh_destination(profile));
    args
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
        program: kind.program(),
        args,
    }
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
        SSH_INSTALL_STEPS, SshFound, TerminalError, TerminalKind, command, command_for,
        find_on_path_with, find_ssh_with, ssh_args_for_config_host, ssh_args_for_profile,
    };
    use crate::profiles::{Login, Profile};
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
            Some(Path::new(r"C:\Windows\System32")),
            &is_file,
        )
        .expect("found");
        assert_eq!(found.path, PathBuf::from(r"C:\Tools\ssh.exe"));
        assert!(found.on_path);
        assert_eq!(found.program(), "ssh");
    }

    #[test]
    fn ssh_is_found_in_the_system_openssh_folder() {
        let is_file = disk(&[r"C:\Windows\System32\OpenSSH\ssh.exe"]);
        let found = find_ssh_with(
            Some(OsStr::new(r"C:\Other")),
            Some(Path::new(r"C:\Windows\System32")),
            &is_file,
        )
        .expect("found");
        assert_eq!(
            found.path,
            PathBuf::from(r"C:\Windows\System32\OpenSSH\ssh.exe")
        );
        assert!(!found.on_path);
        assert_eq!(found.program(), r"C:\Windows\System32\OpenSSH\ssh.exe");
    }

    #[test]
    fn empty_and_relative_path_entries_never_count() {
        let is_file = disk(&[
            r"ssh.exe",
            r".\ssh.exe",
            r"bin\ssh.exe",
            r"System32\OpenSSH\ssh.exe",
        ]);
        let path_var = OsStr::new(r";.;bin");
        assert_eq!(find_on_path_with(path_var, "ssh.exe", &is_file), None);
        assert_eq!(
            find_ssh_with(Some(path_var), Some(Path::new("System32")), &is_file),
            None
        );
    }

    #[test]
    fn a_missing_ssh_gives_the_banner_text_and_no_command() {
        let is_file = disk(&[]);
        let missing = find_ssh_with(
            Some(OsStr::new(r"C:\Other")),
            Some(Path::new(r"C:\Windows\System32")),
            &is_file,
        );
        assert_eq!(missing, None);
        assert_eq!(find_ssh_with(None, None, &is_file), None);
        let error = command_for(
            None,
            TerminalKind::Powershell,
            "web-01",
            &["web-01".to_owned()],
        )
        .expect_err("no command without ssh.exe");
        assert!(matches!(error, TerminalError::SshMissing));
        assert_eq!(error.to_string(), SSH_INSTALL_STEPS);
    }

    #[test]
    fn ssh_on_path_runs_as_plain_ssh_and_the_fallback_by_full_path() {
        let on_path = SshFound {
            path: PathBuf::from(r"C:\Tools\ssh.exe"),
            on_path: true,
        };
        let fallback = SshFound {
            path: PathBuf::from(r"C:\Windows\System32\OpenSSH\ssh.exe"),
            on_path: false,
        };
        let args = ["web-01".to_owned()];
        let wt = command_for(Some(&on_path), TerminalKind::WindowsTerminal, "web", &args)
            .expect("command");
        assert_eq!(wt.args, ["new-tab", "--title", "web", "ssh", "web-01"]);
        let wt = command_for(Some(&fallback), TerminalKind::WindowsTerminal, "web", &args)
            .expect("command");
        assert_eq!(
            wt.args,
            [
                "new-tab",
                "--title",
                "web",
                r"C:\Windows\System32\OpenSSH\ssh.exe",
                "web-01"
            ]
        );
        let pwsh = command_for(Some(&on_path), TerminalKind::Pwsh, "web", &args).expect("command");
        assert_eq!(
            pwsh.args[3],
            "$Host.UI.RawUI.WindowTitle = 'web'; & ssh 'web-01'"
        );
        let pwsh = command_for(Some(&fallback), TerminalKind::Pwsh, "web", &args).expect("command");
        assert_eq!(
            pwsh.args[3],
            r"$Host.UI.RawUI.WindowTitle = 'web'; & 'C:\Windows\System32\OpenSSH\ssh.exe' 'web-01'"
        );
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
            ssh_args_for_profile(&profile(Login::Key), Some(home), None, None),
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
        let mut bare = profile(Login::Password);
        bare.port = 22;
        bare.user.clear();
        bare.proxy_jump.clear();
        assert_eq!(
            ssh_args_for_profile(&bare, Some(home), None, None),
            [
                "-o",
                "PreferredAuthentications=password,keyboard-interactive",
                "staging.shop.example.com"
            ]
        );
        let password = ssh_args_for_profile(&profile(Login::Password), Some(home), None, None);
        assert!(
            password.contains(&"PreferredAuthentications=password,keyboard-interactive".to_owned())
        );
    }

    #[test]
    fn the_agent_pipe_goes_first() {
        let pipe = Some(r"\\.\pipe\penssh-agent-dev");
        let mut keyed = profile(Login::Key);
        keyed.port = 22;
        keyed.proxy_jump.clear();
        assert_eq!(
            ssh_args_for_profile(&keyed, None, pipe, None),
            [
                "-o",
                r"IdentityAgent=\\\\.\\pipe\\penssh-agent-dev",
                "-i",
                "~/.ssh/servers_ed25519",
                "-o",
                "IdentitiesOnly=yes",
                "deploy@staging.shop.example.com"
            ]
        );
        // Agent running with the key unlocked: the public file, so ssh.exe signs in the agent.
        let public = Path::new(r"C:\Users\dev\AppData\Local\penssh\public\q3Vt-R0h_N6l.pub");
        let home = Path::new(r"C:\Users\dev");
        assert_eq!(
            ssh_args_for_profile(&profile(Login::Key), Some(home), pipe, Some(public)),
            [
                "-o",
                r"IdentityAgent=\\\\.\\pipe\\penssh-agent-dev",
                "-p",
                "2222",
                "-i",
                r"C:\Users\dev\AppData\Local\penssh\public\q3Vt-R0h_N6l.pub",
                "-o",
                "IdentitiesOnly=yes",
                "-J",
                "bastion",
                "deploy@staging.shop.example.com"
            ]
        );
        // Agent down: the private file, and ssh.exe asks in the console.
        assert_eq!(
            ssh_args_for_profile(&profile(Login::Key), Some(home), None, Some(public)),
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
        // A password profile does not change.
        let password = ssh_args_for_profile(&profile(Login::Password), None, pipe, Some(public));
        assert!(!password.iter().any(|arg| arg.ends_with(".pub")));
        assert!(
            password.contains(&"PreferredAuthentications=password,keyboard-interactive".to_owned())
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
            "ssh",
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
            "ssh",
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
