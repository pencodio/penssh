//! `penssh status [<host>] [--json]` (docs/spec.md, Milestone 11, "`penssh status`"): whether
//! PenSSH runs, which keys are unlocked and which programs are allowed; with a host, whether the
//! program that runs the command can use it now, or what the user must do first. It only asks:
//! it never opens a prompt and never starts PenSSH.

use penssh_core::other_programs::alias;
use penssh_core::other_programs::control::{
    ANSWER_TIME, ControlAnswer, ControlError, ControlRequest, HostNeed, HostStatusAnswer,
    StatusAnswer,
};
use serde::Serialize;

use crate::commands::{Audience, Command, unknown_option};
use crate::context::Context;
use crate::exit::{Exit, Failure, Outcome};
use crate::output::{ascii_json, ascii_line};

/// `penssh status [<host>] [--json]`.
pub const COMMAND: Command = Command {
    name: "status",
    usage: "penssh status [<host>] [--json]",
    description: &[
        "Whether PenSSH runs, which keys are unlocked, which programs are allowed.",
        "With a host: whether this program can use it now, or what the user must do.",
        "It never asks the user.",
    ],
    audience: Audience::People,
    run: run_status,
};

/// The whole status as JSON.
#[derive(Debug, Serialize)]
struct StatusJson<'a> {
    format: u32,
    running: bool,
    version: Option<&'a str>,
    pid: Option<u32>,
    keys: Vec<KeyJson<'a>>,
    allowed: Vec<AllowedJson<'a>>,
    ssh_config: Option<&'a str>,
    included: Option<bool>,
}

/// One unlocked key in the JSON status.
#[derive(Debug, Serialize)]
struct KeyJson<'a> {
    name: &'a str,
    fingerprint: Option<&'a str>,
    locks_in_minutes: Option<u64>,
}

/// One active grant in the JSON status.
#[derive(Debug, Serialize)]
struct AllowedJson<'a> {
    program: &'a str,
    profile: &'a str,
    until: Option<&'a str>,
    /// It covers the program's next connection only.
    once: bool,
}

/// The status for one host as JSON.
#[derive(Debug, Serialize)]
struct HostJson<'a> {
    format: u32,
    running: bool,
    host: &'a str,
    ready: bool,
    needs: &'a [HostNeed],
}

/// Tells about PenSSH, or about one host for this program.
///
/// @param context the command's context.
/// @param args the words after `status`: an optional host and `--json`.
/// @return 0, or the failure (2, 3, 4, 6, 7, 12).
fn run_status(context: &mut Context, args: &[String]) -> Outcome {
    let mut json = false;
    let mut host: Option<&String> = None;
    for word in args {
        if word == "--json" {
            json = true;
        } else if word.starts_with('-') || host.is_some() {
            return Err(unknown_option(COMMAND.name, word));
        } else {
            host = Some(word);
        }
    }
    match host {
        None => whole_status(context, json),
        Some(host) => host_status(context, host, json),
    }
}

/// Writes a JSON value and a line end to standard output.
///
/// @param context the command's context.
/// @param value the value.
fn print_json<T: Serialize>(context: &mut Context, value: &T) {
    if let Ok(mut text) = ascii_json(value) {
        text.push('\n');
        let _ = context.out.write_all(text.as_bytes());
        let _ = context.out.flush();
    }
}

/// Writes lines of text to standard output, in ASCII.
///
/// @param context the command's context.
/// @param lines the lines, without line ends.
fn print_lines(context: &mut Context, lines: &[String]) {
    for line in lines {
        let _ = writeln!(context.out, "{}", ascii_line(line));
    }
    let _ = context.out.flush();
}

/// The failure for a control pipe that gave no usable answer.
///
/// @param error why there is no answer, or None for an answer penssh does not know.
/// @return the exit 3 failure.
fn unreachable(error: Option<&ControlError>) -> Failure {
    match error {
        Some(ControlError::NotRunning) => {
            Failure::new(Exit::NotRunning, crate::request::NOT_RUNNING)
        }
        Some(error) => Failure::new(
            Exit::NotRunning,
            format!("PenSSH could not be reached: {error}"),
        ),
        None => Failure::new(
            Exit::NotRunning,
            "PenSSH could not be reached: it gave an answer this penssh does not know.",
        ),
    }
}

/// `penssh status`: the version, unlocked keys, allowed programs and the generated config.
///
/// @param context the command's context.
/// @param json print JSON instead of text.
/// @return 0, or exit 3 when PenSSH does not answer.
fn whole_status(context: &mut Context, json: bool) -> Outcome {
    let answer = context.system.ask(
        &context.places.control_pipe,
        &ControlRequest::Status,
        ANSWER_TIME,
    );
    let status = match answer {
        Ok(ControlAnswer::Status(status)) => status,
        other => {
            if json {
                let nothing = StatusJson {
                    format: 1,
                    running: false,
                    version: None,
                    pid: None,
                    keys: Vec::new(),
                    allowed: Vec::new(),
                    ssh_config: None,
                    included: None,
                };
                print_json(context, &nothing);
            }
            return Err(unreachable(other.as_ref().err()));
        }
    };
    if json {
        let whole = StatusJson {
            format: 1,
            running: true,
            version: Some(&status.version),
            pid: Some(status.pid),
            keys: status
                .keys
                .iter()
                .map(|key| KeyJson {
                    name: &key.name,
                    fingerprint: key.fingerprint.as_deref(),
                    locks_in_minutes: key.locks_in_minutes,
                })
                .collect(),
            allowed: status
                .allowed
                .iter()
                .map(|grant| AllowedJson {
                    program: &grant.program,
                    profile: &grant.profile,
                    until: grant.until.as_deref(),
                    once: grant.once,
                })
                .collect(),
            ssh_config: status.ssh_config.as_deref(),
            included: status.included,
        };
        print_json(context, &whole);
    } else {
        let lines = status_lines(&status, context.places.home.as_deref());
        print_lines(context, &lines);
    }
    Ok(0)
}

/// The text of `penssh status`.
///
/// @param status PenSSH's answer.
/// @param home the user folder, for the `~` form of the config's path.
/// @return the four lines.
pub fn status_lines(status: &StatusAnswer, home: Option<&std::path::Path>) -> Vec<String> {
    let keys: Vec<String> = status
        .keys
        .iter()
        .map(|key| match key.locks_in_minutes {
            Some(minutes) => format!("{} (locks in {minutes} min)", key.name),
            None => format!("{} (no time limit)", key.name),
        })
        .collect();
    let allowed: Vec<String> = status
        .allowed
        .iter()
        .map(|grant| {
            let until = match (grant.once, grant.until.as_deref()) {
                (true, _) => "for its next connection".to_owned(),
                (false, Some(time)) => format!("until {time}"),
                (false, None) => "until PenSSH closes".to_owned(),
            };
            format!("{} for {} {until}", grant.program, grant.profile)
        })
        .collect();
    let config = match status.ssh_config.as_deref() {
        Some(path) => {
            let shown = penssh_core::paths::contract_tilde(std::path::Path::new(path), home)
                .replace('\\', "/");
            match status.included {
                Some(true) => format!("ssh config: {shown} (included in ~/.ssh/config)"),
                Some(false) => format!("ssh config: {shown} (not included in ~/.ssh/config)"),
                None => format!("ssh config: {shown}"),
            }
        }
        None => "ssh config: none (LOCALAPPDATA is not set)".to_owned(),
    };
    vec![
        format!(
            "PenSSH {} is running (process {}).",
            status.version, status.pid
        ),
        format!("Keys unlocked: {}.", list_or_none(&keys)),
        format!("Programs allowed: {}.", list_or_none(&allowed)),
        config,
    ]
}

/// Joins items with ", ", or says "none".
///
/// @param items the items.
/// @return the text.
fn list_or_none(items: &[String]) -> String {
    if items.is_empty() {
        "none".to_owned()
    } else {
        items.join(", ")
    }
}

/// `penssh status <host>`: whether this program can use the host now.
///
/// @param context the command's context.
/// @param host the host as given.
/// @param json print JSON instead of text.
/// @return 0 when ready, or the failure (3, 4, 6, 7, 12).
fn host_status(context: &mut Context, host: &str, json: bool) -> Outcome {
    let profiles = crate::profiles::load(context)?;
    let aliases = alias::aliases(&profiles);
    let Some((profile, alias)) = alias::find_profile(&profiles, host)
        .and_then(|index| Some((profiles.get(index)?.clone(), aliases.get(index)?.clone())))
    else {
        return Err(Failure::new(
            Exit::NoProfile,
            format!("no profile called {host}. Run \"penssh list\" to see them."),
        ));
    };
    crate::ssh::check_profile(context, &profile)?;
    let answer = context.system.ask(
        &context.places.control_pipe,
        &ControlRequest::HostStatus {
            host: alias.clone(),
        },
        ANSWER_TIME,
    );
    let status = match answer {
        Ok(ControlAnswer::HostStatus(status)) => status,
        Ok(ControlAnswer::NoProfile { host }) => {
            return Err(Failure::new(
                Exit::NoProfile,
                format!("no profile called {host}. Run \"penssh list\" to see them."),
            ));
        }
        Ok(ControlAnswer::NotSupported { message }) => {
            return Err(Failure::new(Exit::WrongArguments, message));
        }
        other => {
            if json {
                let nothing = HostJson {
                    format: 1,
                    running: false,
                    host: &alias,
                    ready: false,
                    needs: &[],
                };
                print_json(context, &nothing);
            }
            return Err(unreachable(other.as_ref().err()));
        }
    };
    let ready = status.needs.is_empty();
    if json {
        let whole = HostJson {
            format: 1,
            running: true,
            host: &alias,
            ready,
            needs: &status.needs,
        };
        print_json(context, &whole);
    } else {
        let lines = host_lines(&alias, &status);
        print_lines(context, &lines);
    }
    if ready {
        return Ok(0);
    }
    Err(Failure::new(
        Exit::NeedsUser,
        format!("Run \"penssh request {alias}\" and ask the user to confirm in PenSSH."),
    ))
}

/// The text of `penssh status <host>`: "web-01: ready.", or one line per need.
///
/// @param alias the profile's alias.
/// @param status PenSSH's answer.
/// @return the lines.
pub fn host_lines(alias: &str, status: &HostStatusAnswer) -> Vec<String> {
    if status.needs.is_empty() {
        return vec![format!("{alias}: ready.")];
    }
    status
        .needs
        .iter()
        .map(|need| match need {
            HostNeed::Approval => format!("{alias}: {} is not allowed yet.", status.program),
            HostNeed::Unlock => format!(
                "{alias}: key {} is locked.",
                status.key.as_deref().unwrap_or("of this profile")
            ),
            HostNeed::Password => {
                format!("{alias}: no saved password; the user types it in PenSSH.")
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::request::NOT_RUNNING;
    use crate::test_support::{Call, TestSetup, profile};
    use penssh_core::other_programs::control::{
        AllowedAnswer, ControlAnswer, ControlRequest, HostNeed, HostStatusAnswer, StatusAnswer,
        UnlockedKeyAnswer,
    };
    use penssh_core::profiles::Login;

    /// The generated config where PenSSH writes it: under the user folder.
    fn config_path(setup: &TestSetup) -> std::path::PathBuf {
        setup
            .home()
            .join("AppData")
            .join("Local")
            .join("penssh")
            .join("ssh_config")
    }

    fn status(setup: &TestSetup) -> StatusAnswer {
        StatusAnswer {
            version: "0.2.0".to_owned(),
            pid: 4812,
            keys: vec![UnlockedKeyAnswer {
                name: "servers_ed25519".to_owned(),
                fingerprint: Some("SHA256:abc".to_owned()),
                locks_in_minutes: Some(47),
            }],
            ssh_config: Some(config_path(setup).display().to_string()),
            allowed: vec![
                AllowedAnswer {
                    program: "claude.exe".to_owned(),
                    profile: "web-01".to_owned(),
                    until: Some("13:41".to_owned()),
                    once: false,
                },
                AllowedAnswer {
                    program: "codex.exe".to_owned(),
                    profile: "db".to_owned(),
                    until: None,
                    once: false,
                },
                AllowedAnswer {
                    program: "claude.exe".to_owned(),
                    profile: "db".to_owned(),
                    until: None,
                    once: true,
                },
            ],
            included: Some(true),
            ssh_version: None,
        }
    }

    #[test]
    fn the_status_tells_keys_programs_and_the_config() {
        let setup = TestSetup::new("status-text");
        setup.system.set_running(true);
        setup.system.set_status(status(&setup));
        let result = setup.run(&["status"]);
        assert_eq!(result.code, 0, "{}", result.err);
        assert_eq!(result.err, "");
        assert_eq!(
            result.out,
            "PenSSH 0.2.0 is running (process 4812).\n\
             Keys unlocked: servers_ed25519 (locks in 47 min).\n\
             Programs allowed: claude.exe for web-01 until 13:41, codex.exe for db until PenSSH closes, claude.exe for db for its next connection.\n\
             ssh config: ~/AppData/Local/penssh/ssh_config (included in ~/.ssh/config)\n"
        );
        assert_eq!(setup.system.calls(), [Call::Ask(ControlRequest::Status)]);

        // Nothing unlocked or allowed, not included, a key that never locks.
        let mut empty = status(&setup);
        empty.allowed.clear();
        empty.keys.clear();
        empty.included = Some(false);
        setup.system.set_status(empty.clone());
        let result = setup.run(&["status"]);
        assert_eq!(
            result.out,
            "PenSSH 0.2.0 is running (process 4812).\n\
             Keys unlocked: none.\n\
             Programs allowed: none.\n\
             ssh config: ~/AppData/Local/penssh/ssh_config (not included in ~/.ssh/config)\n"
        );
        empty.keys = vec![UnlockedKeyAnswer {
            name: "work".to_owned(),
            fingerprint: None,
            locks_in_minutes: None,
        }];
        empty.ssh_config = None;
        setup.system.set_status(empty);
        let result = setup.run(&["status"]);
        assert!(
            result
                .out
                .contains("Keys unlocked: work (no time limit).\n"),
            "{}",
            result.out
        );
        assert!(
            result
                .out
                .ends_with("ssh config: none (LOCALAPPDATA is not set)\n"),
            "{}",
            result.out
        );
    }

    #[test]
    fn the_status_json_has_every_field_and_format_1() {
        let setup = TestSetup::new("status-json");
        setup.system.set_running(true);
        setup.system.set_status(status(&setup));
        let result = setup.run(&["status", "--json"]);
        assert_eq!(result.code, 0, "{}", result.err);
        assert!(
            result.out.starts_with("{\n  \"format\": 1,"),
            "{}",
            result.out
        );
        let value: serde_json::Value = serde_json::from_str(&result.out).unwrap();
        assert_eq!(value["running"], true);
        assert_eq!(value["version"], "0.2.0");
        assert_eq!(value["pid"], 4812);
        assert_eq!(value["keys"][0]["name"], "servers_ed25519");
        assert_eq!(value["keys"][0]["fingerprint"], "SHA256:abc");
        assert_eq!(value["keys"][0]["locks_in_minutes"], 47);
        assert_eq!(value["allowed"][0]["program"], "claude.exe");
        assert_eq!(value["allowed"][0]["until"], "13:41");
        assert_eq!(value["allowed"][1]["until"], serde_json::Value::Null);
        assert_eq!(value["allowed"][2]["once"], true);
        assert_eq!(
            value["ssh_config"],
            config_path(&setup).display().to_string()
        );
        assert_eq!(value["included"], true);
    }

    #[test]
    fn a_closed_penssh_is_exit_3_and_never_started() {
        let setup = TestSetup::new("status-closed");
        setup.write_profiles(&[profile("db", Login::Password, "")]);
        setup.system.start_makes_running(true);
        for args in [&["status"][..], &["status", "db"][..]] {
            let result = setup.run(args);
            assert_eq!(result.code, 3, "{args:?}");
            assert_eq!(result.err, format!("penssh: {NOT_RUNNING}\n"));
            assert_eq!(result.out, "");
        }
        let result = setup.run(&["status", "--json"]);
        assert_eq!(result.code, 3);
        let value: serde_json::Value = serde_json::from_str(&result.out).unwrap();
        assert_eq!(value["format"], 1);
        assert_eq!(value["running"], false);
        let result = setup.run(&["status", "db", "--json"]);
        assert_eq!(result.code, 3);
        let value: serde_json::Value = serde_json::from_str(&result.out).unwrap();
        assert_eq!(value["running"], false);
        assert_eq!(value["host"], "db");
        assert_eq!(value["ready"], false);
        assert!(
            !setup
                .system
                .calls()
                .iter()
                .any(|call| matches!(call, Call::StartApp(..) | Call::LockStart))
        );
    }

    fn host_answer(needs: Vec<HostNeed>, key: Option<&str>) -> ControlAnswer {
        ControlAnswer::HostStatus(HostStatusAnswer {
            host: "web-01".to_owned(),
            program: "claude.exe".to_owned(),
            needs,
            key: key.map(str::to_owned),
        })
    }

    #[test]
    fn a_host_is_ready_or_says_what_the_user_must_do() {
        let setup = TestSetup::new("status-host");
        let key = setup.write_key("servers_ed25519");
        setup.write_profiles(&[
            profile("web-01", Login::Key, &key),
            profile("db", Login::Password, ""),
        ]);
        setup.system.set_running(true);

        setup.system.push_answer(host_answer(Vec::new(), None));
        let result = setup.run(&["status", "WEB-01"]);
        assert_eq!(result.code, 0, "{}", result.err);
        assert_eq!(result.out, "web-01: ready.\n");
        assert_eq!(result.err, "");
        assert_eq!(
            setup.system.calls().last(),
            Some(&Call::Ask(ControlRequest::HostStatus {
                host: "web-01".to_owned()
            }))
        );

        setup.system.push_answer(host_answer(
            vec![HostNeed::Approval, HostNeed::Unlock],
            Some("servers_ed25519"),
        ));
        let result = setup.run(&["status", "web-01"]);
        assert_eq!(result.code, 12);
        assert_eq!(
            result.out,
            "web-01: claude.exe is not allowed yet.\nweb-01: key servers_ed25519 is locked.\n"
        );
        assert_eq!(
            result.err,
            "penssh: Run \"penssh request web-01\" and ask the user to confirm in PenSSH.\n"
        );

        setup
            .system
            .push_answer(ControlAnswer::HostStatus(HostStatusAnswer {
                host: "db".to_owned(),
                program: "claude.exe".to_owned(),
                needs: vec![HostNeed::Password],
                key: None,
            }));
        let result = setup.run(&["status", "db", "--json"]);
        assert_eq!(result.code, 12);
        assert_eq!(
            result.out,
            "{\n  \"format\": 1,\n  \"running\": true,\n  \"host\": \"db\",\n  \"ready\": false,\n  \"needs\": [\n    \"password\"\n  ]\n}\n"
        );
        assert!(result.err.starts_with("penssh: Run \"penssh request db\""));

        setup
            .system
            .push_answer(host_answer(vec![HostNeed::Password], None));
        let result = setup.run(&["status", "db"]);
        assert_eq!(
            result.out,
            "db: no saved password; the user types it in PenSSH.\n"
        );
    }

    #[test]
    fn wrong_words_and_unknown_hosts_fail_before_penssh_is_asked() {
        let setup = TestSetup::new("status-words");
        let key = setup.write_key("servers_ed25519");
        setup.write_profiles(&[
            profile("web-01", Login::Key, &key),
            profile("no-key", Login::Key, ""),
        ]);
        setup.system.set_running(true);
        for (args, code) in [
            (&["status", "--x"][..], 2),
            (&["status", "web-01", "db"][..], 2),
            (&["status", "nowhere"][..], 4),
            (&["status", "no-key"][..], 6),
        ] {
            let result = setup.run(args);
            assert_eq!(result.code, code, "{args:?}: {}", result.err);
            assert!(result.err.starts_with("penssh: "), "{}", result.err);
            assert!(result.err.is_ascii());
        }
        assert!(
            setup.system.calls().is_empty(),
            "{:?}",
            setup.system.calls()
        );
    }
}
