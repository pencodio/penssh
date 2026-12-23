//! Lets `penssh.exe` processes start one after the other (docs/spec.md, Milestone 11): each looks
//! for a running PenSSH only when the one before it can be seen.

use std::time::{Duration, Instant};

use crate::named_lock::NamedLock;
use crate::other_programs::control::{ANSWER_TIME, ControlError, ControlRequest, ask_blocking};
use crate::update::FILES_LOCK_WAIT;

/// Longer than a start that has to wait for the file work of an update.
const TURN_WAIT: Duration = FILES_LOCK_WAIT.saturating_add(Duration::from_secs(10));
const PIPE_WAIT: Duration = Duration::from_secs(5);
const POLL_TIME: Duration = Duration::from_millis(10);

/// While one process holds it, every other starting `penssh.exe` waits.
pub struct LaunchTurn {
    lock: Option<NamedLock>,
}

impl LaunchTurn {
    /// Waits for the turn. When that takes too long, PenSSH starts without it: a second window is
    /// better than none.
    pub fn wait() -> LaunchTurn {
        LaunchTurn::wait_for(&crate::pipe_names::launch_mutex(), TURN_WAIT)
    }

    fn wait_for(mutex: &str, wait: Duration) -> LaunchTurn {
        LaunchTurn {
            lock: NamedLock::take(mutex, wait),
        }
    }

    /// Ends the turn as soon as this PenSSH can be found by the next one.
    pub fn end_when_pipe_answers(self) {
        let pipe = crate::pipe_names::control_pipe();
        self.end_when(|| {
            !matches!(
                ask_blocking(&pipe, &ControlRequest::Ping, ANSWER_TIME),
                Err(ControlError::NotRunning)
            )
        });
    }

    fn end_when(self, can_be_found: impl Fn() -> bool) {
        if self.lock.is_none() {
            return;
        }
        let begun = Instant::now();
        while !can_be_found() && begun.elapsed() < PIPE_WAIT {
            std::thread::sleep(POLL_TIME);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::LaunchTurn;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::Duration;

    #[test]
    fn of_several_penssh_started_at_once_only_one_stays() {
        let mutex = format!(r"Local\penssh-launch-test-{}", crate::profiles::new_id(&[]));
        let pipe_answers = AtomicBool::new(false);
        let windows = AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    let turn = LaunchTurn::wait_for(&mutex, Duration::from_secs(10));
                    if pipe_answers.load(Ordering::SeqCst) {
                        return;
                    }
                    windows.fetch_add(1, Ordering::SeqCst);
                    scope.spawn(|| {
                        std::thread::sleep(Duration::from_millis(100));
                        pipe_answers.store(true, Ordering::SeqCst);
                    });
                    turn.end_when(|| pipe_answers.load(Ordering::SeqCst));
                });
            }
        });
        assert_eq!(windows.load(Ordering::SeqCst), 1);
    }
}
