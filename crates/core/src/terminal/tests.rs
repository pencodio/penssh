//! Unit tests of this module.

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
    let wt =
        command_for(Some(&on_path), TerminalKind::WindowsTerminal, "web", &args).expect("command");
    assert_eq!(wt.args, ["new-tab", "--title", "web", "ssh", "web-01"]);
    let wt =
        command_for(Some(&fallback), TerminalKind::WindowsTerminal, "web", &args).expect("command");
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
