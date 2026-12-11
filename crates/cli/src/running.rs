//! Making sure PenSSH runs: asking its control pipe, starting `penssh.exe` when no PenSSH has
//! it, and waiting for the started one (docs/spec.md, Milestone 11, `penssh ssh`, `penssh open`).

use std::time::{Duration, Instant};

use penssh_core::other_programs::control::{
    ANSWER_TIME, ControlAnswer, ControlError, ControlRequest,
};

use crate::context::Context;
use crate::exit::{Exit, Failure};

/// The line printed before PenSSH is started.
pub const STARTING: &str = "starting PenSSH...";

/// The failure when PenSSH did not come up.
pub const NOT_STARTED: &str = "PenSSH could not be started. Ask the user to start it.";

/// How long to wait between two looks at the control pipe of a starting PenSSH.
const POLL_TIME: Duration = Duration::from_millis(100);

/// How PenSSH is started when it does not run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartAs {
    /// Minimized, without taking the focus (`penssh ssh`).
    Minimized,
    /// As the user would start it (`penssh open`).
    Normal,
}

/// Asks PenSSH for its status.
///
/// @param context the command's context.
/// @return Ok(Some(process id)) when PenSSH answered, Ok(None) when no PenSSH has the pipe, or
///   the failure for a pipe that cannot be used (another account's, no answer in time).
fn status(context: &mut Context) -> Result<Option<u32>, Failure> {
    let answer = context.system.ask(
        &context.places.control_pipe,
        &ControlRequest::Status,
        ANSWER_TIME,
    );
    match answer {
        Ok(ControlAnswer::Status(status)) => Ok(Some(status.pid)),
        Ok(other) => Err(Failure::new(
            Exit::NotRunning,
            format!("PenSSH could not be reached: it answered {other:?}."),
        )),
        Err(ControlError::NotRunning) => Ok(None),
        Err(error) => Err(Failure::new(
            Exit::NotRunning,
            format!("PenSSH could not be reached: {error}"),
        )),
    }
}

/// Makes sure PenSSH runs, starting it when no PenSSH has the control pipe.
///
/// @param context the command's context.
/// @param start_as how to start PenSSH when it does not run.
/// @return PenSSH's process id once it answers (at once, or after it was started), or the exit
///   3 failure.
pub fn ensure_running(context: &mut Context, start_as: StartAs) -> Result<u32, Failure> {
    if let Some(pid) = status(context)? {
        return Ok(pid);
    }
    context.say(STARTING);
    let not_started = || Failure::new(Exit::NotRunning, NOT_STARTED);
    let Some(exe) = context.places.app_exe.clone() else {
        return Err(not_started());
    };
    if context
        .system
        .start_app(&exe, start_as == StartAs::Minimized)
        .is_err()
    {
        return Err(not_started());
    }
    let deadline = Instant::now() + context.places.start_wait;
    loop {
        if let Some(pid) = status(context)? {
            return Ok(pid);
        }
        if Instant::now() >= deadline {
            return Err(not_started());
        }
        context.system.sleep(POLL_TIME);
    }
}
