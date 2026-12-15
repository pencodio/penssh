//! Making sure PenSSH runs: asking its control pipe, starting `penssh.exe` when no PenSSH has
//! it, and waiting for the started one (docs/spec.md, Milestone 11, `penssh ssh`, `penssh open`).

use std::time::{Duration, Instant};

use penssh_core::other_programs::control::{
    ANSWER_TIME, ControlAnswer, ControlError, ControlRequest, PongAnswer,
};

use crate::context::{AppLookup, Context};
use crate::exit::{Exit, Failure};

/// The line printed before PenSSH is started.
pub const STARTING: &str = "starting PenSSH...";

/// The failure when PenSSH did not come up.
pub const NOT_STARTED: &str = "PenSSH could not be started. Ask the user to start it.";

/// The failure when this command does not know where PenSSH is (the copy has no usable note).
pub const NO_APP_NOTE: &str = "this penssh command does not know where PenSSH is. Ask the user to start PenSSH; it updates the penssh command.";

/// The failure when the PenSSH this command knows is not there any more.
///
/// @param app the app's path.
/// @return the line after `penssh: `.
pub fn app_gone_text(app: &std::path::Path) -> String {
    format!(
        "PenSSH was not found at {}. Ask the user to start PenSSH; it updates the penssh command.",
        app.display()
    )
}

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
///   3 failure (also when this command does not know where PenSSH is, without starting anything).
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
    let exe = match &context.places.app_exe {
        AppLookup::Found(exe) => exe.clone(),
        AppLookup::Gone(app) => return Err(Failure::new(Exit::NotRunning, app_gone_text(app))),
        AppLookup::NoNote => return Err(Failure::new(Exit::NotRunning, NO_APP_NOTE)),
    };
    context.say(STARTING);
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
    use super::{NO_APP_NOTE, NOT_STARTED, app_gone_text};
    use crate::context::AppLookup;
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

    #[test]
    fn an_app_that_is_gone_or_unknown_is_not_started_by_open_or_ssh() {
        let gone = std::path::PathBuf::from(r"D:\Old\PenSSH\penssh.exe");
        let cases = [
            (AppLookup::Gone(gone.clone()), app_gone_text(&gone)),
            (AppLookup::NoNote, NO_APP_NOTE.to_owned()),
        ];
        for (lookup, text) in cases {
            for args in [&["open"][..], &["ssh", "db"][..]] {
                let setup = TestSetup::new("running-no-app");
                setup.write_profiles(&[crate::test_support::profile(
                    "db",
                    penssh_core::profiles::Login::Password,
                    "",
                )]);
                setup.system.start_makes_running(true);
                setup.set_places(|places| places.app_exe = lookup.clone());
                let result = setup.run(args);
                assert_eq!(result.code, 3, "{args:?}: {}", result.err);
                // No "starting PenSSH..." line and no start.
                assert_eq!(result.err, format!("penssh: {text}\n"), "{args:?}");
                // `penssh ssh` asks PenSSH once more before (for the ssh version); both end
                // after the second look under the start lock.
                let calls = setup.system.calls();
                assert!(
                    calls.ends_with(&[
                        Call::Ask(ControlRequest::Ping),
                        Call::LockStart,
                        Call::Ask(ControlRequest::Ping),
                    ]),
                    "{args:?}: {calls:?}"
                );
                assert!(
                    !calls
                        .iter()
                        .any(|call| matches!(call, Call::StartApp(..) | Call::Ssh(..))),
                    "{args:?}: {calls:?}"
                );
            }
        }
    }
}
