//! The words of `penssh ssh [ssh options...] <host> [command...]` (docs/spec.md, Milestone 11,
//! `penssh ssh`): ssh's own syntax, the options PenSSH refuses, and the arguments built for the
//! ssh of Windows, PenSSH's options first (OpenSSH keeps the first value of each option).

use std::path::Path;

use penssh_core::profiles::{Login, Profile};

use crate::exit::{Exit, Failure};

/// The option letters of ssh that take a value: the next word, or the rest of the word.
pub const VALUE_LETTERS: &str = "BbcDEeFIiJLlmOoPpQRSWw";

/// Option letters PenSSH refuses: they would change how ssh logs in or who is trusted (`-F`,
/// `-i`, `-A`, `-J`), or the profile sets them (`-l`, `-p`).
pub const REFUSED_LETTERS: &str = "FiAJlp";

/// `-o` options PenSSH refuses, named as ssh names them (compared ignoring case).
pub const REFUSED_OPTIONS: [&str; 27] = [
    "ProxyJump",
    "StrictHostKeyChecking",
    "KnownHostsCommand",
    "UserKnownHostsFile",
    "GlobalKnownHostsFile",
    "CheckHostIP",
    "UpdateHostKeys",
    "IdentityAgent",
    "IdentityFile",
    "IdentitiesOnly",
    "CertificateFile",
    "PreferredAuthentications",
    "PubkeyAuthentication",
    "PasswordAuthentication",
    "KbdInteractiveAuthentication",
    "BatchMode",
    "NumberOfPasswordPrompts",
    "ForwardAgent",
    "PKCS11Provider",
    "SecurityKeyProvider",
    "ProxyCommand",
    "ProxyUseFdpass",
    "PermitLocalCommand",
    "LocalCommand",
    "User",
    "Port",
    "HostName",
];

/// Old names ssh still reads for refused options (OpenSSH `readconf.c`, its keyword table),
/// refused like the options they stand for.
pub const REFUSED_OLD_NAMES: [&str; 8] = [
    // IdentityFile.
    "IdentityFile2",
    // PKCS11Provider.
    "SmartcardDevice",
    // KbdInteractiveAuthentication.
    "ChallengeResponseAuthentication",
    "SKeyAuthentication",
    "TISAuthentication",
    // PubkeyAuthentication.
    "DSAAuthentication",
    // GlobalKnownHostsFile and UserKnownHostsFile in older versions.
    "GlobalKnownHostsFile2",
    "UserKnownHostsFile2",
];

/// The failure for a `-o` value whose option name is not plain letters and digits. ssh strips
/// quotes and reads more than one spelling of a name, so only a plain name can be checked.
pub const NOT_A_PLAIN_NAME: &str =
    "-o needs an option name of letters and digits, like -o ServerAliveInterval=30.";

/// The words of one `penssh ssh` call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshCall {
    /// The caller's ssh options, each word as given.
    pub options: Vec<String>,
    /// The host: a profile's alias or name.
    pub host: String,
    /// The remote command, every word after the host, untouched.
    pub command: Vec<String>,
}

/// The failure for an option PenSSH sets itself.
///
/// @param option the option as the message names it: `-i`, `-o StrictHostKeyChecking`.
/// @return the exit 2 failure.
fn refused(option: &str) -> Failure {
    Failure::new(
        Exit::WrongArguments,
        format!("{option} is set by PenSSH for this profile and cannot be given."),
    )
}

/// Checks the value of a `-o` option: `Key=value`, `Key value` or `Key = value`.
///
/// @param value the option's value.
/// @return Ok, or the exit 2 failure when the option is refused or its name is not plain.
fn check_option_value(value: &str) -> Result<(), Failure> {
    let key: String = value
        .trim_start()
        .chars()
        .take_while(|character| *character != '=' && !character.is_whitespace())
        .collect();
    if key.is_empty()
        || !key
            .chars()
            .all(|character| character.is_ascii_alphanumeric())
    {
        return Err(Failure::new(Exit::WrongArguments, NOT_A_PLAIN_NAME));
    }
    let found = REFUSED_OPTIONS
        .iter()
        .chain(REFUSED_OLD_NAMES.iter())
        .find(|name| name.eq_ignore_ascii_case(&key));
    match found {
        Some(name) => Err(refused(&format!("-o {name}"))),
        None => Ok(()),
    }
}

/// Splits the words after `penssh ssh` as ssh does: options before the host (a value letter
/// takes the rest of its word or the next word; `--` ends the options), the first other word is
/// the host, and every word after it is the remote command.
///
/// @param words the words after `ssh`.
/// @return the call, or the exit 2 failure: no host, an option without its value, or a refused
///   option.
pub fn parse(words: &[String]) -> Result<SshCall, Failure> {
    let mut options: Vec<String> = Vec::new();
    let mut index = 0;
    while let Some(word) = words.get(index) {
        if word == "--" {
            index += 1;
            break;
        }
        if !word.starts_with('-') || word == "-" {
            break;
        }
        options.push(word.clone());
        index += 1;
        let letters: Vec<char> = word.chars().skip(1).collect();
        for (position, letter) in letters.iter().enumerate() {
            if REFUSED_LETTERS.contains(*letter) {
                return Err(refused(&format!("-{letter}")));
            }
            if !VALUE_LETTERS.contains(*letter) {
                continue;
            }
            let rest: String = letters.iter().skip(position + 1).collect();
            let value = if rest.is_empty() {
                let Some(next) = words.get(index) else {
                    return Err(Failure::new(
                        Exit::WrongArguments,
                        format!("-{letter} needs a value."),
                    ));
                };
                options.push(next.clone());
                index += 1;
                next.clone()
            } else {
                rest
            };
            if *letter == 'o' {
                check_option_value(&value)?;
            }
            break;
        }
    }
    let Some(host) = words.get(index) else {
        return Err(Failure::new(
            Exit::WrongArguments,
            "name a host. Run \"penssh list\" to see them.",
        ));
    };
    Ok(SshCall {
        options,
        host: host.clone(),
        command: words.get(index + 1..).unwrap_or_default().to_vec(),
    })
}

/// The `KnownHostsCommand` option, as the generated config writes it: the full path in quotes
/// with `/`, then `host-key %I %H %p %t %K`.
///
/// @param command this `penssh` command.
/// @return `KnownHostsCommand="C:/.../penssh.exe" host-key %I %H %p %t %K`.
pub fn known_hosts_command_option(command: &Path) -> String {
    format!(
        "KnownHostsCommand={} host-key %I %H %p %t %K",
        penssh_core::other_programs::generated_config::quoted_full_path(command)
    )
}

/// The `UserKnownHostsFile` option for an ssh older than 8.5 whose host key the user trusted in
/// PenSSH: ssh's two default files, then the file with the trusted line.
///
/// @param file the file with the trusted line.
/// @return `UserKnownHostsFile="~/.ssh/known_hosts" "~/.ssh/known_hosts2" "C:/.../file"`.
pub fn trusted_known_hosts_option(file: &Path) -> String {
    format!(
        "UserKnownHostsFile=\"~/.ssh/known_hosts\" \"~/.ssh/known_hosts2\" {}",
        quoted_plain_path(file)
    )
}

/// A path in quotes with `/` and nothing doubled: for options that an older ssh does not
/// expand `%` in. The caller keeps `%` and quotes out of the path.
///
/// @param path the path.
/// @return `"C:/..."`.
fn quoted_plain_path(path: &Path) -> String {
    format!("\"{}\"", path.display().to_string().replace('\\', "/"))
}

/// Builds the arguments of the ssh of Windows: PenSSH's own options first, then the profile's
/// (as a terminal gets them, with the agent pipe for other programs), then the caller's
/// options, the destination and, after `--`, the remote command. ssh reads options after the
/// destination too, so the `--` keeps the command's words from becoming options.
///
/// @param profile the profile.
/// @param identity_file its key's public file (or the private file when its public part is
///   unknown); None for a password profile.
/// @param home the user folder, for `~`.
/// @param agent_pipe the agent pipe for other programs.
/// @param call the caller's options and command.
/// @param known_hosts_command this `penssh` command for `KnownHostsCommand`; None leaves it out
///   (an ssh older than 8.5, or a path that is not known).
/// @return the arguments after `ssh`.
pub fn build(
    profile: &Profile,
    identity_file: Option<&Path>,
    home: Option<&Path>,
    agent_pipe: &str,
    call: &SshCall,
    known_hosts_command: Option<&Path>,
) -> Vec<String> {
    // CheckHostIP=no: an ssh older than 8.5 checks it by default and would add the address
    // to ~/.ssh/known_hosts itself, also for a key the user trusted without saving.
    // PermitLocalCommand=no: a LocalCommand from ~/.ssh/config never runs, so nothing in it can
    // run penssh-askpass with ssh's environment and print the password.
    let mut args: Vec<String> = vec![
        "-o".to_owned(),
        "StrictHostKeyChecking=yes".to_owned(),
        "-o".to_owned(),
        "CheckHostIP=no".to_owned(),
        "-o".to_owned(),
        "PermitLocalCommand=no".to_owned(),
    ];
    // ProxyCommand=none: a ProxyCommand of ~/.ssh/config (also under a Match) cannot run the
    // helper with ssh's environment. A ProxyJump profile needs its jump, so it is left alone.
    if profile.proxy_jump.trim().is_empty() {
        args.push("-o".to_owned());
        args.push("ProxyCommand=none".to_owned());
    }
    if let Some(command) = known_hosts_command {
        args.push("-o".to_owned());
        args.push(known_hosts_command_option(command));
    }
    let profile_options = match profile.login {
        Login::Key => {
            args.extend([
                "-o".to_owned(),
                "PreferredAuthentications=publickey".to_owned(),
                "-o".to_owned(),
                "BatchMode=yes".to_owned(),
            ]);
            penssh_core::terminal::ssh_options_for_profile(
                profile,
                home,
                Some(agent_pipe),
                identity_file,
            )
        }
        Login::Password => {
            penssh_core::terminal::ssh_options_for_profile(profile, home, None, None)
        }
    };
    args.extend(profile_options);
    args.extend(call.options.iter().cloned());
    args.push(penssh_core::terminal::ssh_destination(profile));
    if !call.command.is_empty() {
        args.push("--".to_owned());
        args.extend(call.command.iter().cloned());
    }
    args
}

#[cfg(test)]
mod tests {
    use super::{NOT_A_PLAIN_NAME, REFUSED_OLD_NAMES, REFUSED_OPTIONS, SshCall, build, parse};
    use crate::exit::Exit;
    use crate::test_support::profile;
    use penssh_core::profiles::Login;
    use std::path::Path;

    fn words(text: &[&str]) -> Vec<String> {
        text.iter().map(|word| (*word).to_owned()).collect()
    }

    #[test]
    fn options_come_before_the_host_and_the_command_is_left_alone() {
        let call = parse(&words(&[
            "-v",
            "-L",
            "8080:localhost:80",
            "-oServerAliveInterval=30",
            "-tt",
            "web-01",
            "ls",
            "-la",
            "--",
            "-i",
            "x",
        ]))
        .unwrap();
        assert_eq!(
            call,
            SshCall {
                options: words(&[
                    "-v",
                    "-L",
                    "8080:localhost:80",
                    "-oServerAliveInterval=30",
                    "-tt"
                ]),
                host: "web-01".to_owned(),
                command: words(&["ls", "-la", "--", "-i", "x"]),
            }
        );
        // A value letter at the end of a group takes the next word; inside a word, the rest.
        let call = parse(&words(&["-vD", "1080", "-W", "h:22", "-Rr:1:h:2", "db"])).unwrap();
        assert_eq!(
            call.options,
            words(&["-vD", "1080", "-W", "h:22", "-Rr:1:h:2"])
        );
        assert_eq!(call.host, "db");
        assert!(call.command.is_empty());
        // `--` ends the options: the next word is the host even when it starts with `-`.
        let call = parse(&words(&["-v", "--", "-odd", "uptime"])).unwrap();
        assert_eq!(call.options, words(&["-v"]));
        assert_eq!(call.host, "-odd");
        assert_eq!(call.command, words(&["uptime"]));
    }

    #[test]
    fn no_host_and_a_missing_value_are_wrong_arguments() {
        for args in [&[][..], &["-v"][..], &["-v", "--"][..]] {
            let failure = parse(&words(args)).unwrap_err();
            assert_eq!(failure.exit, Exit::WrongArguments);
            assert_eq!(
                failure.message,
                "name a host. Run \"penssh list\" to see them."
            );
        }
        let failure = parse(&words(&["-L"])).unwrap_err();
        assert_eq!(failure.exit, Exit::WrongArguments);
        assert_eq!(failure.message, "-L needs a value.");
    }

    #[test]
    fn every_refused_option_is_refused_in_every_spelling() {
        for letter in ["-F", "-i", "-A", "-J", "-l", "-p"] {
            for spelling in [
                words(&[letter, "x", "web-01"]),
                words(&[&format!("{letter}x"), "web-01"]),
                words(&[&format!("-v{}", &letter[1..]), "x", "web-01"]),
            ] {
                let failure = parse(&spelling).unwrap_err();
                assert_eq!(failure.exit, Exit::WrongArguments, "{spelling:?}");
                assert_eq!(
                    failure.message,
                    format!("{letter} is set by PenSSH for this profile and cannot be given.")
                );
            }
        }
        for name in REFUSED_OPTIONS.iter().chain(REFUSED_OLD_NAMES.iter()) {
            let upper = name.to_uppercase();
            let lower = name.to_lowercase();
            for spelling in [
                words(&[&format!("-o{name}=no"), "web-01"]),
                words(&["-o", &format!("{name}=no"), "web-01"]),
                words(&["-o", &format!("{upper} no"), "web-01"]),
                words(&["-o", &format!("  {lower} = no"), "web-01"]),
                words(&["-vo", &format!("{name}=no"), "web-01"]),
            ] {
                let failure = parse(&spelling).unwrap_err();
                assert_eq!(failure.exit, Exit::WrongArguments, "{spelling:?}");
                assert_eq!(
                    failure.message,
                    format!("-o {name} is set by PenSSH for this profile and cannot be given.")
                );
            }
        }
        // Other options and a refused name inside the remote command go through.
        let call = parse(&words(&[
            "-o",
            "ServerAliveInterval=30",
            "-o",
            "UserKnown=1",
            "web-01",
            "-i",
            "-oBatchMode=no",
        ]))
        .unwrap();
        assert_eq!(call.command, words(&["-i", "-oBatchMode=no"]));
    }

    #[test]
    fn an_option_name_that_is_not_plain_is_refused() {
        for value in [
            "\"UserKnownHostsFile\" C:/x/kh",
            "'StrictHostKeyChecking'=no",
            "\"\"",
            "=no",
            "Identity-File x",
            "Batch\u{130}Mode=no",
        ] {
            for spelling in [
                words(&["-o", value, "web-01"]),
                words(&[&format!("-o{value}"), "web-01"]),
            ] {
                let failure = parse(&spelling).unwrap_err();
                assert_eq!(failure.exit, Exit::WrongArguments, "{spelling:?}");
                assert_eq!(failure.message, NOT_A_PLAIN_NAME, "{spelling:?}");
            }
        }
        // Plain names with values that hold quotes, spaces or `=` go through.
        let call = parse(&words(&["-o", "SetEnv FOO=\"a b\"", "web-01"])).unwrap();
        assert_eq!(call.options, words(&["-o", "SetEnv FOO=\"a b\""]));
    }

    #[test]
    fn penssh_options_come_first_and_the_command_after_a_double_dash() {
        let mut web = profile("web-01", Login::Key, "~/.ssh/servers_ed25519");
        web.user = "deploy".to_owned();
        web.port = 2222;
        web.proxy_jump = "bastion".to_owned();
        let call = parse(&words(&[
            "-v",
            "-o",
            "ServerAliveInterval=30",
            "web-01",
            "ls",
            "-la",
        ]))
        .unwrap();
        let args = build(
            &web,
            Some(Path::new(
                r"C:\Users\dev\AppData\Local\penssh\public\abc.pub",
            )),
            Some(Path::new(r"C:\Users\dev")),
            r"\\.\pipe\penssh-agent-dev",
            &call,
            Some(Path::new(r"C:\Apps\Pen SSH\cli\penssh.exe")),
        );
        assert_eq!(
            args,
            words(&[
                "-o",
                "StrictHostKeyChecking=yes",
                "-o",
                "CheckHostIP=no",
                "-o",
                "PermitLocalCommand=no",
                "-o",
                "KnownHostsCommand=\"C:/Apps/Pen SSH/cli/penssh.exe\" host-key %I %H %p %t %K",
                "-o",
                "PreferredAuthentications=publickey",
                "-o",
                "BatchMode=yes",
                "-o",
                r"IdentityAgent=\\\\.\\pipe\\penssh-agent-dev",
                "-p",
                "2222",
                "-i",
                r"C:\Users\dev\AppData\Local\penssh\public\abc.pub",
                "-o",
                "IdentitiesOnly=yes",
                "-J",
                "bastion",
                "-v",
                "-o",
                "ServerAliveInterval=30",
                "deploy@web-01.example.com",
                "--",
                "ls",
                "-la",
            ])
        );

        // A password profile: no agent, no batch mode; no command, no `--`.
        let pw = profile("db", Login::Password, "");
        let call = parse(&words(&["db"])).unwrap();
        let args = build(&pw, None, None, r"\\.\pipe\penssh-agent-dev", &call, None);
        assert_eq!(
            args,
            words(&[
                "-o",
                "StrictHostKeyChecking=yes",
                "-o",
                "CheckHostIP=no",
                "-o",
                "PermitLocalCommand=no",
                "-o",
                "ProxyCommand=none",
                "-o",
                "PreferredAuthentications=password,keyboard-interactive",
                "db.example.com",
            ])
        );
    }
}
