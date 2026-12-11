//! `penssh open` (docs/spec.md, Milestone 11): starts `penssh.exe` and waits until it answers,
//! or asks a running PenSSH to bring its main window to the front.

use penssh_core::other_programs::control::{ANSWER_TIME, ControlAnswer, ControlRequest};

use crate::commands::{Audience, Command, no_arguments};
use crate::context::Context;
use crate::exit::{Exit, Failure, Outcome};
use crate::running::{StartAs, ensure_running};

/// The failure when the running PenSSH does not answer `opened` (an older version).
pub const NOT_OPENED: &str =
    "the running PenSSH did not come to the front. Update PenSSH, or open its window by hand.";

/// `penssh open`.
pub const COMMAND: Command = Command {
    name: "open",
    usage: "penssh open",
    description: &["Starts the PenSSH app, or brings it to the front."],
    audience: Audience::People,
    run: run_open,
};

/// Brings PenSSH to the front, starting it when it does not run. Windows lets a program take
/// the foreground only when the foreground program allows it, so this command (in the console
/// the user works in) allows PenSSH first.
///
/// @param context the command's context.
/// @param args the words after `open`: none.
/// @return 0, or the failure (2 for extra words, 3 when PenSSH could not be started or
///   reached).
fn run_open(context: &mut Context, args: &[String]) -> Outcome {
    no_arguments(COMMAND.name, args)?;
    let pid = ensure_running(context, StartAs::Normal)?;
    context.system.allow_foreground(pid);
    let answer = context
        .system
        .ask(
            &context.places.control_pipe,
            &ControlRequest::Open,
            ANSWER_TIME,
        )
        .map_err(|error| {
            Failure::new(
                Exit::NotRunning,
                format!("PenSSH could not be reached: {error}"),
            )
        })?;
    match answer {
        ControlAnswer::Opened => Ok(0),
        // An older PenSSH answers `bad_request`: it cannot come to the front on request.
        _ => Err(Failure::new(Exit::NotRunning, NOT_OPENED)),
    }
}

#[cfg(test)]
mod tests {
    use super::NOT_OPENED;
    use crate::running::{NOT_STARTED, STARTING};
    use crate::test_support::{Call, TestSetup};
    use penssh_core::other_programs::control::{ControlAnswer, ControlRequest};

    #[test]
    fn an_answer_other_than_opened_is_a_failure() {
        let setup = TestSetup::new("open-old-penssh");
        setup.system.set_running(true);
        setup.system.set_open_answer(ControlAnswer::BadRequest {
            message: "unknown request".to_owned(),
        });
        let result = setup.run(&["open"]);
        assert_eq!(result.code, 3);
        assert_eq!(result.err, format!("penssh: {NOT_OPENED}\n"));
    }

    #[test]
    fn a_running_penssh_is_allowed_the_foreground_and_asked_to_come_to_it() {
        let setup = TestSetup::new("open-running");
        setup.system.set_running(true);
        let result = setup.run(&["open"]);
        assert_eq!(result.code, 0);
        assert_eq!(result.err, "");
        assert_eq!(
            setup.system.calls(),
            vec![
                Call::Ask(ControlRequest::Status),
                Call::AllowForeground(4812),
                Call::Ask(ControlRequest::Open),
            ]
        );
    }

    #[test]
    fn a_closed_penssh_is_started_normally_then_asked() {
        let setup = TestSetup::new("open-start");
        setup.system.start_makes_running(true);
        let result = setup.run(&["open"]);
        assert_eq!(result.code, 0, "{}", result.err);
        assert_eq!(result.err, format!("penssh: {STARTING}\n"));
        assert_eq!(
            setup.system.calls(),
            vec![
                Call::Ask(ControlRequest::Status),
                Call::LockStart,
                Call::Ask(ControlRequest::Status),
                Call::StartApp(setup.app_exe(), false),
                Call::Ask(ControlRequest::Status),
                Call::AllowForeground(4812),
                Call::Ask(ControlRequest::Open),
            ]
        );

        let setup = TestSetup::new("open-fails");
        let result = setup.run(&["open"]);
        assert_eq!(result.code, 3);
        assert_eq!(
            result.err,
            format!("penssh: {STARTING}\npenssh: {NOT_STARTED}\n")
        );

        let result = setup.run(&["open", "now"]);
        assert_eq!(result.code, 2);
        assert_eq!(
            result.err,
            "penssh: \"penssh open\" does not take \"now\". Run \"penssh --help\" to see the commands.\n"
        );
    }
}
