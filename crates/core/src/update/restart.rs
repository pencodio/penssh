//! What the old PenSSH does after its window closed for an update: it starts the new version,
//! watches it, and puts the old files back when it does not start (docs/spec.md, Milestone 19,
//! "Restart and watch").

use std::io;
use std::path::Path;
use std::process::Child;
use std::time::{Duration, Instant};

use super::UpdatePlaces;
use super::disk::WindowsDisk;
use super::pending::Pending;
use super::release::Version;
use super::swap::undo_files_on;
use crate::errors::io_reason;
use crate::named_lock::NamedLock;
use crate::other_programs::control::{ControlAnswer, ControlRequest, ask_blocking, pipe_taken};
use crate::other_programs::start_app::start_app;

const PIPE_FREE_WAIT: Duration = Duration::from_secs(10);
/// The `penssh` command holds the start mutex for up to 15 s while it starts PenSSH.
const START_LOCK_WAIT: Duration = Duration::from_secs(20);
const POLL_TIME: Duration = Duration::from_millis(250);
const MUST_ANSWER_FOR: Duration = Duration::from_secs(3);
const WAIT_AFTER_EXIT: Duration = Duration::from_secs(10);
const START_WAIT: Duration = Duration::from_secs(120);
const END_WAIT: Duration = Duration::from_secs(10);
const STATUS_WAIT: Duration = Duration::from_secs(2);

/// What a good install hands to `main()`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestartPlan {
    pub places: UpdatePlaces,
    pub pending: Pending,
}

/// Starts the new version and watches it. Call it when the engine and its pipes are gone.
///
/// @return what the user has to know because nothing else can show it; empty when all went well.
pub fn run(plan: &RestartPlan) -> Vec<String> {
    let system = WindowsSystem {
        pipe: crate::pipe_names::control_pipe(),
        started: Instant::now(),
    };
    run_on(&system, plan)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Answering {
    version: String,
    pid: u32,
}

trait System {
    fn lock_start(&self) -> Option<NamedLock>;
    fn pipe_is_taken(&self) -> bool;
    fn who_answers(&self) -> Option<Answering>;
    fn start(&self, exe: &Path) -> io::Result<Box<dyn Started>>;
    fn now(&self) -> Duration;
    fn sleep(&self, time: Duration);
}

trait Started {
    fn exit_code(&mut self) -> Option<i32>;

    fn end(&mut self) -> bool;
}

fn run_on(system: &dyn System, plan: &RestartPlan) -> Vec<String> {
    let RestartPlan { places, pending } = plan;
    // A `penssh ssh` or `penssh open` in the gap waits for this start instead of making its own:
    // two PenSSH that start at once do not see each other. Without the lock the update goes on.
    let _start_lock = system.lock_start();
    wait_until_pipe_is_free(system);
    let reason = match system.start(&places.exe) {
        Err(error) => cannot_start(pending.to, &error),
        Ok(mut started) => {
            let Err(reason) = watch(system, started.as_mut(), pending.to) else {
                return Vec::new();
            };
            if !started.end() {
                return vec![format!(
                    "{reason} It could not be ended either, so the old files were not put back."
                )];
            }
            reason
        }
    };
    let mut undone = undo_files_on(&WindowsDisk, places, pending, &reason);
    // A penssh.exe that is still the new one would only fail again, and while it runs the user
    // cannot rename the files by hand.
    if undone.old_app_is_back
        && let Err(error) = system.start(&places.exe)
    {
        undone.problems.push(cannot_start(pending.from, &error));
    }
    if !undone.problems.is_empty() {
        undone.problems.insert(0, reason);
    }
    undone.problems
}

fn wait_until_pipe_is_free(system: &dyn System) {
    let begun = system.now();
    while system.pipe_is_taken() && system.now().saturating_sub(begun) < PIPE_FREE_WAIT {
        system.sleep(POLL_TIME);
    }
}

fn cannot_start(version: Version, error: &io::Error) -> String {
    format!(
        "Windows could not start PenSSH {version}: {}.",
        io_reason(error)
    )
}

fn watch(system: &dyn System, started: &mut dyn Started, to: Version) -> Result<(), String> {
    let to_text = to.to_string();
    let begun = system.now();
    let mut answers_since: Option<(u32, Duration)> = None;
    let mut ended: Option<(i32, Duration)> = None;
    loop {
        let answering = system.who_answers();
        let now = system.now();
        let new_pid = answering
            .as_ref()
            .filter(|answer| answer.version == to_text)
            .map(|answer| answer.pid);
        answers_since = match (new_pid, answers_since) {
            (Some(pid), Some((same_pid, since))) if pid == same_pid => Some((pid, since)),
            (Some(pid), _) => Some((pid, now)),
            (None, _) => None,
        };
        if let Some((_, since)) = answers_since
            && now.saturating_sub(since) >= MUST_ANSWER_FOR
        {
            return Ok(());
        }
        if ended.is_none() {
            ended = started.exit_code().map(|code| (code, now));
        }
        if let Some((code, since)) = ended {
            let found_a_running_penssh = code == 0 && answering.is_some() && new_pid.is_none();
            if found_a_running_penssh {
                return Ok(());
            }
            if answering.is_none() && now.saturating_sub(since) >= WAIT_AFTER_EXIT {
                return Err(format!("PenSSH {to} ended with exit code {code}."));
            }
        }
        if answers_since.is_none() && now.saturating_sub(begun) >= START_WAIT {
            return Err(format!(
                "PenSSH {to} did not finish starting in {} seconds.",
                START_WAIT.as_secs()
            ));
        }
        system.sleep(POLL_TIME);
    }
}

struct WindowsSystem {
    pipe: String,
    started: Instant,
}

impl System for WindowsSystem {
    fn lock_start(&self) -> Option<NamedLock> {
        NamedLock::take(&crate::pipe_names::start_mutex(), START_LOCK_WAIT)
    }

    fn pipe_is_taken(&self) -> bool {
        pipe_taken(&self.pipe)
    }

    fn who_answers(&self) -> Option<Answering> {
        match ask_blocking(&self.pipe, &ControlRequest::Status, STATUS_WAIT) {
            Ok(ControlAnswer::Status(status)) => Some(Answering {
                version: status.version,
                pid: status.pid,
            }),
            _ => None,
        }
    }

    fn start(&self, exe: &Path) -> io::Result<Box<dyn Started>> {
        Ok(Box::new(start_app(exe, false)?))
    }

    fn now(&self) -> Duration {
        self.started.elapsed()
    }

    fn sleep(&self, time: Duration) {
        std::thread::sleep(time);
    }
}

impl Started for Child {
    fn exit_code(&mut self) -> Option<i32> {
        self.try_wait().ok()??.code()
    }

    fn end(&mut self) -> bool {
        // Fails when the process has ended by itself, which the loop sees.
        let _ = self.kill();
        let begun = Instant::now();
        loop {
            if matches!(self.try_wait(), Ok(Some(_))) {
                return true;
            }
            if begun.elapsed() >= END_WAIT {
                return false;
            }
            std::thread::sleep(POLL_TIME);
        }
    }
}

#[cfg(test)]
mod tests;
