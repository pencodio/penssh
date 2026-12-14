//! Unit tests of this module.

use super::{
    SSH_INSTALL_STEPS, SshFound, TerminalCommand, TerminalError, TerminalKind, command,
    command_for, find_on_path_with, find_ssh_with, local_command, local_title, remote_command,
    ssh_args_for_config_host, ssh_args_for_profile,
};
use crate::profiles::{Login, Profile};
use crate::sftp::{Folder, Side};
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
        ssh_args_for_profile(&profile(Login::Key), Some(home), None, None, None),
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
        ssh_args_for_profile(&bare, Some(home), None, None, None),
        [
            "-o",
            "PreferredAuthentications=password,keyboard-interactive",
            "staging.shop.example.com"
        ]
    );
    let password = ssh_args_for_profile(&profile(Login::Password), Some(home), None, None, None);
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
        ssh_args_for_profile(&keyed, None, pipe, None, None),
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
        ssh_args_for_profile(&profile(Login::Key), Some(home), pipe, Some(public), None),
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
        ssh_args_for_profile(&profile(Login::Key), Some(home), None, Some(public), None),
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
    let password = ssh_args_for_profile(&profile(Login::Password), None, pipe, Some(public), None);
    assert!(!password.iter().any(|arg| arg.ends_with(".pub")));
    assert!(
        password.contains(&"PreferredAuthentications=password,keyboard-interactive".to_owned())
    );
    assert_eq!(
        ssh_args_for_config_host("bastion", pipe, None),
        [
            "-o",
            r"IdentityAgent=\\\\.\\pipe\\penssh-agent-dev",
            "bastion"
        ]
    );
    assert_eq!(ssh_args_for_config_host("bastion", None, None), ["bastion"]);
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

/// The remote command for a folder whose login folder is elsewhere.
fn command_in(path: &str) -> String {
    let login = Folder::from_remote_path("/home/deploy");
    remote_command(&Folder::from_remote_path(path), Some(&login)).expect("a command")
}

/// The command for each terminal kind, with plain `ssh` on `PATH`.
fn in_each_terminal(title: &str, ssh_args: &[String]) -> [TerminalCommand; 3] {
    TerminalKind::ALL.map(|kind| command(kind, title, "ssh", ssh_args))
}

#[test]
fn the_remote_command_quotes_the_folder_for_the_server_shell() {
    assert_eq!(
        command_in("/var/www/shop"),
        "cd '/var/www/shop'; exec $SHELL -l"
    );
    assert_eq!(
        command_in("/var/www/my shop"),
        "cd '/var/www/my shop'; exec $SHELL -l"
    );
    assert_eq!(
        command_in("/home/deploy/it's"),
        r"cd '/home/deploy/it'\''s'; exec $SHELL -l"
    );
    assert_eq!(command_in("/srv/a;b"), "cd '/srv/a;b'; exec $SHELL -l");
    assert_eq!(
        command_in("/srv/ảnh/2026"),
        "cd '/srv/ảnh/2026'; exec $SHELL -l"
    );
}

#[test]
fn windows_terminal_escapes_every_semicolon_of_the_remote_command() {
    let args = ssh_args_for_config_host("web-01", None, Some(&command_in("/srv/a;b")));
    let built = command(TerminalKind::WindowsTerminal, "web-01", "ssh", &args);
    assert_eq!(
        built.args,
        [
            "new-tab",
            "--title",
            "web-01",
            "ssh",
            "-t",
            "web-01",
            r"cd '/srv/a\;b'\; exec $SHELL -l"
        ]
    );
}

#[test]
fn the_login_folder_adds_no_command() {
    let login = Folder::from_remote_path("/home/deploy");
    assert_eq!(remote_command(&login, Some(&login)), None);
    // An unknown login folder cannot be the pane's folder: the command is added.
    assert_eq!(
        remote_command(&login, None).as_deref(),
        Some("cd '/home/deploy'; exec $SHELL -l")
    );
    // Without a command the arguments are exactly the Hosts page's.
    let home = Path::new(r"C:\Users\dev");
    let command = remote_command(&login, Some(&login));
    assert_eq!(
        ssh_args_for_profile(
            &profile(Login::Key),
            Some(home),
            None,
            None,
            command.as_deref()
        ),
        ssh_args_for_profile(&profile(Login::Key), Some(home), None, None, None)
    );
    assert_eq!(
        ssh_args_for_config_host("web-01", None, command.as_deref()),
        ["web-01"]
    );
}

#[test]
fn a_key_profile_with_a_port_and_proxy_jump_starts_in_the_folder() {
    let home = Path::new(r"C:\Users\dev");
    let remote = command_in("/var/www/shop");
    let args = ssh_args_for_profile(&profile(Login::Key), Some(home), None, None, Some(&remote));
    assert_eq!(
        args,
        [
            "-p",
            "2222",
            "-i",
            r"C:\Users\dev\.ssh\servers_ed25519",
            "-o",
            "IdentitiesOnly=yes",
            "-J",
            "bastion",
            "-t",
            "deploy@staging.shop.example.com",
            "cd '/var/www/shop'; exec $SHELL -l"
        ]
    );
    let [wt, pwsh, powershell] = in_each_terminal("shop-staging", &args);
    assert_eq!(wt.program, "wt.exe");
    assert_eq!(
        wt.args,
        [
            "new-tab",
            "--title",
            "shop-staging",
            "ssh",
            "-p",
            "2222",
            "-i",
            r"C:\Users\dev\.ssh\servers_ed25519",
            "-o",
            "IdentitiesOnly=yes",
            "-J",
            "bastion",
            "-t",
            "deploy@staging.shop.example.com",
            r"cd '/var/www/shop'\; exec $SHELL -l"
        ]
    );
    let script = r"$Host.UI.RawUI.WindowTitle = 'shop-staging'; & ssh '-p' '2222' '-i' 'C:\Users\dev\.ssh\servers_ed25519' '-o' 'IdentitiesOnly=yes' '-J' 'bastion' '-t' 'deploy@staging.shop.example.com' 'cd ''/var/www/shop''; exec $SHELL -l'";
    assert_eq!(pwsh.program, "pwsh.exe");
    assert_eq!(pwsh.args, ["-NoLogo", "-NoExit", "-Command", script]);
    assert_eq!(powershell.program, "powershell.exe");
    assert_eq!(powershell.args, pwsh.args);
    assert!(
        [wt, pwsh, powershell]
            .iter()
            .all(|built| built.side == Side::Remote)
    );
}

#[test]
fn a_password_profile_starts_in_a_folder_with_a_quote() {
    let remote = command_in("/home/deploy/it's here");
    let args = ssh_args_for_profile(&profile(Login::Password), None, None, None, Some(&remote));
    assert_eq!(
        args,
        [
            "-p",
            "2222",
            "-o",
            "PreferredAuthentications=password,keyboard-interactive",
            "-J",
            "bastion",
            "-t",
            "deploy@staging.shop.example.com",
            r"cd '/home/deploy/it'\''s here'; exec $SHELL -l"
        ]
    );
    let [wt, pwsh, powershell] = in_each_terminal("shop-staging", &args);
    assert_eq!(
        wt.args,
        [
            "new-tab",
            "--title",
            "shop-staging",
            "ssh",
            "-p",
            "2222",
            "-o",
            "PreferredAuthentications=password,keyboard-interactive",
            "-J",
            "bastion",
            "-t",
            "deploy@staging.shop.example.com",
            r"cd '/home/deploy/it'\''s here'\; exec $SHELL -l"
        ]
    );
    let script = r"$Host.UI.RawUI.WindowTitle = 'shop-staging'; & ssh '-p' '2222' '-o' 'PreferredAuthentications=password,keyboard-interactive' '-J' 'bastion' '-t' 'deploy@staging.shop.example.com' 'cd ''/home/deploy/it''\''''s here''; exec $SHELL -l'";
    assert_eq!(pwsh.args, ["-NoLogo", "-NoExit", "-Command", script]);
    assert_eq!(powershell.args, pwsh.args);
}

#[test]
fn a_config_host_starts_in_the_folder_through_the_agent() {
    let pipe = Some(r"\\.\pipe\penssh-agent-dev");
    let remote = command_in("/srv/ảnh;2026");
    let args = ssh_args_for_config_host("web-01", pipe, Some(&remote));
    assert_eq!(
        args,
        [
            "-o",
            r"IdentityAgent=\\\\.\\pipe\\penssh-agent-dev",
            "-t",
            "web-01",
            "cd '/srv/ảnh;2026'; exec $SHELL -l"
        ]
    );
    let [wt, pwsh, powershell] = in_each_terminal("web-01", &args);
    assert_eq!(
        wt.args,
        [
            "new-tab",
            "--title",
            "web-01",
            "ssh",
            "-o",
            r"IdentityAgent=\\\\.\\pipe\\penssh-agent-dev",
            "-t",
            "web-01",
            r"cd '/srv/ảnh\;2026'\; exec $SHELL -l"
        ]
    );
    let script = r"$Host.UI.RawUI.WindowTitle = 'web-01'; & ssh '-o' 'IdentityAgent=\\\\.\\pipe\\penssh-agent-dev' '-t' 'web-01' 'cd ''/srv/ảnh;2026''; exec $SHELL -l'";
    assert_eq!(pwsh.args, ["-NoLogo", "-NoExit", "-Command", script]);
    assert_eq!(powershell.args, pwsh.args);
}

#[test]
fn a_local_terminal_opens_in_a_drive_root() {
    let root = Folder::local("D:", Vec::new());
    assert_eq!(local_title(&root), "D:");
    let [wt, pwsh, powershell] =
        TerminalKind::ALL.map(|kind| local_command(kind, &local_title(&root), &root));
    assert_eq!(wt.program, "wt.exe");
    assert_eq!(wt.args, ["new-tab", "-d", r"D:\", "--title", "D:"]);
    let script = r"$Host.UI.RawUI.WindowTitle = 'D:'; Set-Location -LiteralPath 'D:\'";
    assert_eq!(pwsh.program, "pwsh.exe");
    assert_eq!(pwsh.args, ["-NoLogo", "-NoExit", "-Command", script]);
    assert_eq!(powershell.program, "powershell.exe");
    assert_eq!(powershell.args, pwsh.args);
    assert!(
        [wt, pwsh, powershell]
            .iter()
            .all(|built| built.side == Side::Local)
    );
}

#[test]
fn a_local_terminal_keeps_quotes_brackets_and_semicolons_plain() {
    let folder = Folder::local("D:", vec!["Photos".to_owned(), "it's [1];2".to_owned()]);
    let title = local_title(&folder);
    assert_eq!(title, "it's [1];2");
    let wt = local_command(TerminalKind::WindowsTerminal, &title, &folder);
    assert_eq!(
        wt.args,
        [
            "new-tab",
            "-d",
            r"D:\Photos\it's [1]\;2",
            "--title",
            r"it's [1]\;2"
        ]
    );
    let script = r"$Host.UI.RawUI.WindowTitle = 'it''s [1];2'; Set-Location -LiteralPath 'D:\Photos\it''s [1];2'";
    for kind in [TerminalKind::Pwsh, TerminalKind::Powershell] {
        let built = local_command(kind, &title, &folder);
        assert_eq!(built.args, ["-NoLogo", "-NoExit", "-Command", script]);
    }
}

#[test]
fn a_local_terminal_takes_a_path_over_260_characters() {
    let parts: Vec<String> = (0..30).map(|index| format!("folder-{index:02}")).collect();
    let folder = Folder::local("C:", parts);
    let path = folder.text();
    assert!(path.chars().count() > 260, "{}", path.len());
    assert_eq!(local_title(&folder), "folder-29");
    let wt = local_command(TerminalKind::WindowsTerminal, "folder-29", &folder);
    assert_eq!(wt.args, ["new-tab", "-d", &path, "--title", "folder-29"]);
    for kind in [TerminalKind::Pwsh, TerminalKind::Powershell] {
        let built = local_command(kind, "folder-29", &folder);
        assert_eq!(
            built.args[3],
            format!("$Host.UI.RawUI.WindowTitle = 'folder-29'; Set-Location -LiteralPath '{path}'")
        );
    }
}

#[test]
fn a_missing_terminal_names_where_to_pick_another() {
    let remote = TerminalError::NotFound {
        terminal: TerminalKind::WindowsTerminal.label(),
        program: TerminalKind::WindowsTerminal.program(),
        side: Side::Remote,
    };
    assert_eq!(
        remote.to_string(),
        "Windows Terminal (wt.exe) was not found. Pick another terminal in Edit profile."
    );
    let local = TerminalError::NotFound {
        terminal: TerminalKind::Pwsh.label(),
        program: TerminalKind::Pwsh.program(),
        side: Side::Local,
    };
    assert_eq!(
        local.to_string(),
        "PowerShell 7 (pwsh) (pwsh.exe) was not found. Pick another terminal in Settings."
    );
}

#[test]
fn powershell_doubles_every_kind_of_single_quote() {
    for quote in ['\u{2018}', '\u{2019}', '\u{201A}', '\u{201B}'] {
        let folder = format!("/srv/x{quote}; calc; {quote}");
        let args = ssh_args_for_config_host("web-01", None, Some(&command_in(&folder)));
        for kind in [TerminalKind::Pwsh, TerminalKind::Powershell] {
            let built = command(kind, "web-01", "ssh", &args);
            let doubled = format!("{quote}{quote}");
            // The folder's quote is doubled, so `; calc;` stays inside the PowerShell string.
            assert!(
                built.args[3].contains(&format!("/srv/x{doubled}; calc; {doubled}")),
                "{quote}: {}",
                built.args[3]
            );
        }
    }
    let typographic = Folder::local("D:", vec!["Bob\u{2019}s".to_owned()]);
    let built = local_command(TerminalKind::Powershell, "Bob\u{2019}s", &typographic);
    assert_eq!(
        built.args[3],
        "$Host.UI.RawUI.WindowTitle = 'Bob\u{2019}\u{2019}s'; Set-Location -LiteralPath 'D:\\Bob\u{2019}\u{2019}s'"
    );
    for quote in ['\u{2018}', '\u{201A}', '\u{201B}'] {
        let folder = Folder::local("D:", vec![format!("a{quote}b")]);
        let built = local_command(TerminalKind::Pwsh, "t", &folder);
        assert_eq!(
            built.args[3],
            format!(
                "$Host.UI.RawUI.WindowTitle = 't'; Set-Location -LiteralPath 'D:\\a{quote}{quote}b'"
            )
        );
    }
}

#[test]
fn the_remote_command_keeps_backslashes_out_of_single_quotes() {
    // fish reads `\'` and `\\` inside single quotes as escapes: each `\` is written outside them.
    assert_eq!(
        command_in(r"/tmp/x\'; rm -rf ~; #"),
        r"cd '/tmp/x'\\''\''; rm -rf ~; #'; exec $SHELL -l"
    );
    assert_eq!(command_in(r"/tmp/x\"), r"cd '/tmp/x'\\''; exec $SHELL -l");
    assert_eq!(
        command_in(r"/tmp/a\\b"),
        r"cd '/tmp/a'\\''\\'b'; exec $SHELL -l"
    );
    let args = ssh_args_for_config_host("web-01", None, Some(&command_in(r"/tmp/x\")));
    let wt = command(TerminalKind::WindowsTerminal, "web-01", "ssh", &args);
    assert_eq!(wt.args[6], r"cd '/tmp/x'\\''\; exec $SHELL -l");
    let pwsh = command(TerminalKind::Pwsh, "web-01", "ssh", &args);
    assert!(
        pwsh.args[3].ends_with(r"'web-01' 'cd ''/tmp/x''\\''''; exec $SHELL -l'"),
        "{}",
        pwsh.args[3]
    );
}
