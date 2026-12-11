//! The commands that come in later steps of Milestone 11 (docs/spec.md, "Steps"): `status` and
//! `request` (steps 3 and 4) and `host-key` (step 3). They are in the command list already, so
//! the help is whole; until then each says it is not available and exits with 2.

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

/// `penssh request <host> [--json]`.
pub const REQUEST: Command = Command {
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

/// `penssh host-key`, run by ssh as its `KnownHostsCommand`.
pub const HOST_KEY: Command = Command {
    name: "host-key",
    usage: "penssh host-key <reason> <host> <port> [<type> <key>]",
    description: &[],
    audience: Audience::Ssh,
    run: run_host_key,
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

/// `penssh request`: not available yet.
///
/// @param _context the command's context.
/// @param _args the words after `request`.
/// @return the exit 2 failure.
fn run_request(_context: &mut Context, _args: &[String]) -> Outcome {
    Err(not_yet(REQUEST.name))
}

/// `penssh host-key`: not available yet.
///
/// @param _context the command's context.
/// @param _args the words after `host-key`.
/// @return the exit 2 failure.
fn run_host_key(_context: &mut Context, _args: &[String]) -> Outcome {
    Err(not_yet(HOST_KEY.name))
}
