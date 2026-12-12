//! Making sure PenSSH runs: asking its control pipe, starting `penssh.exe` when no PenSSH has
//! it, and waiting for the started one (docs/spec.md, Milestone 11, `penssh ssh`, `penssh open`).

use std::time::{Duration, Instant};

use penssh_core::other_programs::control::{
    ANSWER_TIME, ControlAnswer, ControlError, ControlRequest, PongAnswer,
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

/// Asks PenSSH whether it runs (`ping`: cheaper than `status`, it reads no file).
///
/// @param context the command's context.
/// @return Ok(Some(answer)) with its process id and the ssh version it knows when PenSSH
///   answered, Ok(None) when no PenSSH has the pipe, or the failure for a pipe that cannot be
///   used (another account's, no answer in time).
pub fn ping(context: &mut Context) -> Result<Option<PongAnswer>, Failure> {
    let answer = context.system.ask(
        &context.places.control_pipe,
        &ControlRequest::Ping,
        ANSWER_TIME,
    );
    match answer {
        Ok(ControlAnswer::Pong(pong)) => Ok(Some(pong)),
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

/// Makes sure PenSSH runs, starting it when no PenSSH has the control pipe. The start happens
/// under the per-user start lock, so two commands at once start one PenSSH: the second finds
/// it running once it gets the lock.
///
/// @param context the command's context.
/// @param start_as how to start PenSSH when it does not run.
/// @return PenSSH's process id once it answers (at once, or after it was started), or the exit
///   3 failure.
pub fn ensure_running(context: &mut Context, start_as: StartAs) -> Result<u32, Failure> {
    if let Some(pong) = ping(context)? {
        return Ok(pong.pid);
    }
    let not_started = || Failure::new(Exit::NotRunning, NOT_STARTED);
    let lock_wait = context.places.start_wait + ANSWER_TIME;
    let lock = context
        .system
        .lock_start(&context.places.start_mutex, lock_wait)
        .map_err(|_| not_started())?;
    let Some(_lock) = lock else {
        return Err(not_started());
    };
    // Another command may have started PenSSH while this one waited for the lock.
    if let Some(pong) = ping(context)? {
        return Ok(pong.pid);
    }
    context.say(STARTING);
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
        if let Some(pong) = ping(context)? {
            return Ok(pong.pid);
        }
        if Instant::now() >= deadline {
            return Err(not_started());
        }
        context.system.sleep(POLL_TIME);
    }
}

#[cfg(test)]
mod tests {
    use super::NOT_STARTED;
    use crate::test_support::{Call, TestSetup};
    use penssh_core::other_programs::control::ControlRequest;

    #[test]
    fn a_penssh_started_by_another_command_during_the_lock_wait_is_not_started_again() {
        let setup = TestSetup::new("running-lock-started");
        setup.system.lock_makes_running(true);
        let result = setup.run(&["open"]);
        assert_eq!(result.code, 0, "{}", result.err);
        // No "starting PenSSH..." line: this command did not start it.
        assert_eq!(result.err, "");
        assert_eq!(
            setup.system.calls(),
            vec![
                Call::Ask(ControlRequest::Ping),
                Call::LockStart,
                Call::Ask(ControlRequest::Ping),
                Call::AllowForeground(4812),
                Call::Ask(ControlRequest::Open),
            ]
        );
    }

    #[test]
    fn a_start_lock_that_stays_taken_ends_with_3_and_starts_nothing() {
        let setup = TestSetup::new("running-lock-taken");
        setup.system.set_lock_taken(true);
        setup.system.start_makes_running(true);
        let result = setup.run(&["open"]);
        assert_eq!(result.code, 3);
        assert_eq!(result.err, format!("penssh: {NOT_STARTED}\n"));
        assert_eq!(
            setup.system.calls(),
            vec![Call::Ask(ControlRequest::Ping), Call::LockStart]
        );
    }
}
