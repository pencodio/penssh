//! The command that comes in a later step of Milestone 11 (docs/spec.md, "Steps"): `status`
//! (step 4). It is in the command list already, so the help is whole; until then it says it is
//! not available and exits with 2.

use crate::commands::{Audience, Command};
use crate::context::Context;
use crate::exit::{Exit, Failure, Outcome};

/// `penssh status [<host>] [--json]`.
pub const STATUS: Command = Command {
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

/// The failure of a command this build does not have yet.
///
/// @param name the command's name.
/// @return the exit 2 failure.
fn not_yet(name: &str) -> Failure {
    Failure::new(
        Exit::WrongArguments,
        format!("\"penssh {name}\" is not available in this version of penssh yet."),
    )
}

/// `penssh status`: not available yet.
///
/// @param _context the command's context.
/// @param _args the words after `status`.
/// @return the exit 2 failure.
fn run_status(_context: &mut Context, _args: &[String]) -> Outcome {
    Err(not_yet(STATUS.name))
}
