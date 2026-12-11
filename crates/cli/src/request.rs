//! `penssh request <host> [--json]` (docs/spec.md, Milestone 11, "`penssh request`"): asks the
//! user in PenSSH to allow the program that runs the command to use a profile, with the prompt a
//! connection would open, and waits up to 60 s for the answer. It connects to nothing and never
//! starts PenSSH: it is a question for a user who must be there.

use penssh_core::other_programs::access::SshOutcome;
use penssh_core::other_programs::alias;
use penssh_core::other_programs::control::{
    ACCESS_WAIT_TIME, AccessAnswer, AccessAnswerResult, ControlAnswer, ControlError, ControlRequest,
};
use serde::Serialize;

use crate::commands::{Audience, Command, unknown_option};
use crate::context::Context;
use crate::exit::{Exit, Failure, Outcome};
use crate::output::ascii_json;

/// `penssh request <host> [--json]`.
pub const COMMAND: Command = Command {
    name: "request",
    usage: "penssh request <host> [--json]",
    description: &[
        "Asks the user in PenSSH to allow this program to use the host (and to unlock",
        "its key, or type its password, when needed). Waits up to 60 s for the answer.",
        "Connects to nothing.",
    ],
    audience: Audience::People,
    run: run_request,
};

/// The failure when PenSSH does not answer.
pub const NOT_RUNNING: &str =
    "PenSSH is not running. Run \"penssh open\" or ask the user to start it.";

/// The failure when too many requests wait in PenSSH already.
pub const BUSY: &str =
    "PenSSH has too many requests waiting. Ask the user to answer them in PenSSH, then retry.";

/// The JSON answer.
#[derive(Debug, Serialize)]
struct RequestJson<'a> {
    format: u32,
    host: &'a str,
    ready: bool,
    result: &'a str,
}

/// Asks the user in PenSSH and waits for the answer.
///
/// @param context the command's context.
/// @param args the words after `request`: the host and `--json`.
/// @return 0 when ready, or the failure (2, 3, 4, 6, 7, 8, 9, 11).
fn run_request(context: &mut Context, args: &[String]) -> Outcome {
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
    let Some(host) = host else {
        return Err(Failure::new(
            Exit::WrongArguments,
            "name a host. Run \"penssh list\" to see them.",
        ));
    };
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
    let first = ask(
        context,
        &ControlRequest::Access {
            host: alias.clone(),
        },
    )?;
    let result = match first.result {
        AccessAnswerResult::Waiting => {
            context.say(crate::ssh::WAITING);
            let ticket = first.ticket.unwrap_or_default();
            ask(context, &ControlRequest::AccessWait { ticket })?.result
        }
        other => other,
    };
    let (ready, word, failure) = match result {
        AccessAnswerResult::Ready => (true, "ready", None),
        AccessAnswerResult::Denied => (
            false,
            "denied",
            Some(crate::ssh::outcome_failure(&SshOutcome::Denied {
                program: first.program,
                profile: first.profile,
            })),
        ),
        AccessAnswerResult::Locked => (
            false,
            "locked",
            Some(crate::ssh::outcome_failure(&SshOutcome::Locked {
                key: first.key.unwrap_or_default(),
            })),
        ),
        AccessAnswerResult::Busy => (false, "no_answer", Some(Failure::new(Exit::NoAnswer, BUSY))),
        // The password prompt (1.8f) got no password: the user did not answer, or cancelled.
        AccessAnswerResult::NoPassword => (
            false,
            "no_answer",
            Some(crate::ssh::outcome_failure(&SshOutcome::NoPassword {
                profile: first.profile,
            })),
        ),
        AccessAnswerResult::NoAnswer | AccessAnswerResult::Waiting => (
            false,
            "no_answer",
            Some(crate::ssh::outcome_failure(&SshOutcome::NoAnswer {
                profile: first.profile,
            })),
        ),
    };
    if json {
        let whole = RequestJson {
            format: 1,
            host: &alias,
            ready,
            result: word,
        };
        if let Ok(mut text) = ascii_json(&whole) {
            text.push('\n');
            let _ = context.out.write_all(text.as_bytes());
            let _ = context.out.flush();
        }
    }
    match failure {
        Some(failure) => Err(failure),
        None => {
            context.say(&format!(
                "{alias} is ready. Connect with \"penssh ssh {alias}\"."
            ));
            Ok(0)
        }
    }
}

/// Asks PenSSH one access question.
///
/// @param context the command's context.
/// @param request the request.
/// @return the answer, or the failure: exit 3 when PenSSH does not answer, 4 when it does not
///   know the profile, 2 when it cannot answer this request.
fn ask(context: &mut Context, request: &ControlRequest) -> Result<AccessAnswer, Failure> {
    let answer = context.system.ask(
        &context.places.control_pipe,
        request,
        ACCESS_WAIT_TIME + std::time::Duration::from_secs(5),
    );
    match answer {
        Ok(ControlAnswer::Access(access)) => Ok(access),
        Ok(ControlAnswer::NoProfile { host }) => Err(Failure::new(
            Exit::NoProfile,
            format!("no profile called {host}. Run \"penssh list\" to see them."),
        )),
        Ok(ControlAnswer::NotSupported { message }) => {
            Err(Failure::new(Exit::WrongArguments, message))
        }
        Ok(other) => Err(Failure::new(
            Exit::NotRunning,
            format!("PenSSH could not be reached: it answered {other:?}."),
        )),
        Err(ControlError::NotRunning) => Err(Failure::new(Exit::NotRunning, NOT_RUNNING)),
        Err(error) => Err(Failure::new(
            Exit::NotRunning,
            format!("PenSSH could not be reached: {error}"),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::{BUSY, NOT_RUNNING};
    use crate::ssh::WAITING;
    use crate::test_support::{Call, TestSetup, profile};
    use penssh_core::other_programs::control::{
        AccessAnswer, AccessAnswerResult, ControlAnswer, ControlRequest,
    };
    use penssh_core::profiles::Login;

    fn access(result: AccessAnswerResult, ticket: Option<u64>) -> ControlAnswer {
        ControlAnswer::Access(AccessAnswer {
            result,
            ticket,
            program: "claude.exe".to_owned(),
            profile: "web-01".to_owned(),
            key: Some("servers_ed25519".to_owned()),
        })
    }

    fn setup(name: &str) -> TestSetup {
        let setup = TestSetup::new(name);
        let key = setup.write_key("servers_ed25519");
        setup.write_profiles(&[
            profile("web-01", Login::Key, &key),
            profile("db", Login::Password, ""),
        ]);
        setup.system.set_running(true);
        setup
    }

    #[test]
    fn ready_at_once_or_after_the_user_allows() {
        let setup = setup("request-ready");
        setup
            .system
            .push_answer(access(AccessAnswerResult::Ready, None));
        let result = setup.run(&["request", "WEB-01"]);
        assert_eq!(result.code, 0);
        assert_eq!(
            result.err,
            "penssh: web-01 is ready. Connect with \"penssh ssh web-01\".\n"
        );
        assert_eq!(
            setup.system.calls(),
            [Call::Ask(ControlRequest::Access {
                host: "web-01".to_owned()
            })]
        );

        // A prompt opens: the waiting line, then the answer.
        setup
            .system
            .push_answer(access(AccessAnswerResult::Waiting, Some(7)));
        setup
            .system
            .push_answer(access(AccessAnswerResult::Ready, None));
        let result = setup.run(&["request", "web-01", "--json"]);
        assert_eq!(result.code, 0);
        assert_eq!(
            result.err,
            format!(
                "penssh: {WAITING}\npenssh: web-01 is ready. Connect with \"penssh ssh web-01\".\n"
            )
        );
        assert_eq!(
            result.out,
            "{\n  \"format\": 1,\n  \"host\": \"web-01\",\n  \"ready\": true,\n  \"result\": \"ready\"\n}\n"
        );
        assert!(matches!(
            setup.system.calls().last(),
            Some(Call::Ask(ControlRequest::AccessWait { ticket: 7 }))
        ));
    }

    #[test]
    fn each_answer_has_its_exit_code_and_line() {
        let setup = setup("request-answers");
        let cases = [
            (
                AccessAnswerResult::Denied,
                9,
                "denied",
                "The user denied claude.exe access to web-01 in PenSSH. Ask the user before trying again.",
            ),
            (
                AccessAnswerResult::NoAnswer,
                11,
                "no_answer",
                "PenSSH is waiting for the user to approve access to web-01. Ask the user to confirm in PenSSH, then retry.",
            ),
            (
                AccessAnswerResult::Locked,
                8,
                "locked",
                "PenSSH is waiting for the user to unlock key servers_ed25519. Ask the user to unlock it in PenSSH, then retry.",
            ),
            (AccessAnswerResult::Busy, 11, "no_answer", BUSY),
            (
                AccessAnswerResult::NoPassword,
                11,
                "no_answer",
                "PenSSH is waiting for the user to type the password of web-01. Ask the user to type it in PenSSH, then retry.",
            ),
        ];
        for (answer, code, word, line) in cases {
            setup
                .system
                .push_answer(access(AccessAnswerResult::Waiting, Some(3)));
            setup.system.push_answer(access(answer, None));
            let result = setup.run(&["request", "web-01", "--json"]);
            assert_eq!(result.code, code, "{answer:?}");
            assert_eq!(
                result.err,
                format!("penssh: {WAITING}\npenssh: {line}\n"),
                "{answer:?}"
            );
            assert!(result.err.is_ascii());
            let value: serde_json::Value = serde_json::from_str(&result.out).unwrap();
            assert_eq!(value["format"], 1);
            assert_eq!(value["ready"], false);
            assert_eq!(value["result"], word);
        }
    }

    #[test]
    fn a_password_profile_is_asked_for_like_a_key_profile() {
        let setup = setup("request-password");
        setup
            .system
            .push_answer(ControlAnswer::Access(AccessAnswer {
                result: AccessAnswerResult::Ready,
                ticket: None,
                program: "claude.exe".to_owned(),
                profile: "db".to_owned(),
                key: None,
            }));
        let result = setup.run(&["request", "db"]);
        assert_eq!(result.code, 0, "{}", result.err);
        assert_eq!(
            result.err,
            "penssh: db is ready. Connect with \"penssh ssh db\".\n"
        );
        assert_eq!(
            setup.system.calls(),
            [Call::Ask(ControlRequest::Access {
                host: "db".to_owned()
            })]
        );
    }

    #[test]
    fn it_never_starts_penssh_and_checks_the_profile_first() {
        let setup = setup("request-not-running");
        setup.system.set_running(false);
        setup.system.start_makes_running(true);
        let result = setup.run(&["request", "web-01"]);
        assert_eq!(result.code, 3);
        assert_eq!(result.err, format!("penssh: {NOT_RUNNING}\n"));
        assert!(
            !setup
                .system
                .calls()
                .iter()
                .any(|call| matches!(call, Call::StartApp(..) | Call::LockStart))
        );
        for (args, code) in [
            (&["request"][..], 2),
            (&["request", "nowhere"][..], 4),
            (&["request", "web-01", "--x"][..], 2),
        ] {
            let result = setup.run(args);
            assert_eq!(result.code, code, "{args:?}");
            assert!(result.err.starts_with("penssh: "), "{}", result.err);
        }
    }
}
