//! The agent's task on the engine thread: opens its two pipes, runs the UI's commands on the
//! agent's state, runs the lock timer and publishes the snapshot.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::sync::mpsc;

use super::pipe::AgentPipe;
use super::state::AgentCore;
use super::{AgentCommand, AgentSnapshot, AgentStatus, Notify};

/// How often the lock timer runs.
const TICK: Duration = Duration::from_secs(1);

/// Runs the agent on the engine thread until the UI's handle is dropped.
///
/// @param core the agent's state.
/// @param commands the UI's commands.
/// @param shared where the snapshot is published.
/// @param pipe_name the agent pipe for other programs; the terminals' pipe comes from `core`.
/// @param programs_slot the gate of the pipe for other programs.
/// @param notify called after each publish.
pub(crate) async fn run(
    mut core: AgentCore,
    mut commands: mpsc::UnboundedReceiver<AgentCommand>,
    shared: Arc<Mutex<AgentSnapshot>>,
    pipe_name: String,
    programs_slot: super::ProgramsSlot,
    notify: Notify,
) {
    // The pipe for other programs first: its name is fixed, so it tells whether another PenSSH
    // runs. Both serve the same unlocked keys; the pipe for other programs asks its gate first
    // (docs/spec.md, Milestone 11, "Keys on the pipe for other programs").
    let pipes = AgentPipe::create(&pipe_name)
        .and_then(|programs| Ok((programs, AgentPipe::create(core.terminal_pipe())?)));
    // A pipe that stops for good (no new instance can be made) sends its error here.
    let (lost_sender, mut lost) = mpsc::unbounded_channel::<(LostPipe, std::io::Error)>();
    let mut health = match pipes {
        Ok((programs, terminals)) => {
            let programs_lost = lost_sender.clone();
            let ring = core.ring();
            tokio::spawn(async move {
                if let Err(error) = programs.run_for_programs(ring, programs_slot).await {
                    let _ = programs_lost.send((LostPipe::Programs, error));
                }
            });
            let ring = core.ring();
            tokio::spawn(async move {
                if let Err(error) = terminals.run(ring).await {
                    let _ = lost_sender.send((LostPipe::Terminals, error));
                }
            });
            PipeHealth::running()
        }
        Err(error) => PipeHealth::not_running(pipe_error_text(&error)),
    };
    let publish = |core: &AgentCore, health: &PipeHealth| {
        if let Ok(mut snapshot) = shared.lock() {
            *snapshot = health.snapshot(core, &pipe_name);
        }
        notify();
    };
    publish(&core, &health);
    let mut timer = tokio::time::interval(TICK);
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            command = commands.recv() => {
                let Some(command) = command else {
                    break;
                };
                let mut next = core.handle(command, Instant::now());
                while let Some(job) = next {
                    // Show "checking" while the key is decrypted.
                    publish(&core, &health);
                    let (job, result) = match tokio::task::spawn_blocking(move || {
                        let result = job.run();
                        (job, result)
                    })
                    .await
                    {
                        Ok(done) => done,
                        Err(_) => break,
                    };
                    next = core.finish(job, result, Instant::now());
                }
                publish(&core, &health);
            }
            Some((pipe, error)) = lost.recv() => {
                health.lost(pipe, &error, &mut core);
                publish(&core, &health);
            }
            _ = timer.tick() => {
                if core.tick(Instant::now()) {
                    publish(&core, &health);
                }
            }
        }
    }
    // The UI is gone: wipe every key before the task ends.
    core.handle(super::AgentCommand::LockAll, Instant::now());
}

/// One of the agent's two pipes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LostPipe {
    /// The pipe for other programs.
    Programs,
    /// The pipe of PenSSH's own terminals.
    Terminals,
}

/// Whether the agent's pipes serve (docs/spec.md, "The pipe"): both, one of them, or none.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PipeHealth {
    status: AgentStatus,
    programs_stopped: bool,
    terminals_stopped: bool,
}

impl PipeHealth {
    /// Both pipes serve.
    ///
    /// @return the health.
    fn running() -> PipeHealth {
        PipeHealth {
            status: AgentStatus::Running,
            programs_stopped: false,
            terminals_stopped: false,
        }
    }

    /// The pipes could not be created.
    ///
    /// @param reason why.
    /// @return the health.
    fn not_running(reason: String) -> PipeHealth {
        PipeHealth {
            status: AgentStatus::NotRunning(reason),
            programs_stopped: true,
            terminals_stopped: true,
        }
    }

    /// A pipe stopped for good. While the other one still serves, the agent runs and the
    /// main window's banner names the pipe that stopped; when both have stopped, the agent
    /// does not run and the status bar gives the reason.
    ///
    /// @param pipe the pipe that stopped.
    /// @param error its last error.
    /// @param core the agent's state, which carries the banner message.
    fn lost(&mut self, pipe: LostPipe, error: &std::io::Error, core: &mut AgentCore) {
        match pipe {
            LostPipe::Programs => self.programs_stopped = true,
            LostPipe::Terminals => self.terminals_stopped = true,
        }
        if self.programs_stopped && self.terminals_stopped {
            self.status =
                AgentStatus::NotRunning(format!("Both agent pipes stopped working: {error}"));
            return;
        }
        let message = match pipe {
            LostPipe::Programs => format!(
                "The agent pipe for other programs stopped working: {error}. PenSSH's own \
                 terminals still use the agent."
            ),
            LostPipe::Terminals => format!(
                "The agent pipe of PenSSH's terminals stopped working: {error}. New terminals \
                 ask for passphrases; other programs still use the agent."
            ),
        };
        core.report(message);
    }

    /// The agent's snapshot with the pipes' state.
    ///
    /// @param core the agent's state.
    /// @param pipe_name the pipe for other programs.
    /// @return the snapshot.
    fn snapshot(&self, core: &AgentCore, pipe_name: &str) -> AgentSnapshot {
        let mut snapshot = core.snapshot(pipe_name, &self.status);
        snapshot.terminal_pipe_stopped = self.terminals_stopped;
        snapshot
    }
}

/// The text for a pipe that could not be created.
///
/// @param error the error.
/// @return the reason.
fn pipe_error_text(error: &std::io::Error) -> String {
    // ERROR_ACCESS_DENIED and ERROR_PIPE_BUSY: the name is already taken.
    match error.raw_os_error() {
        Some(5 | 231) => {
            "Another PenSSH (or another program) already uses the agent pipe.".to_owned()
        }
        _ => format!("The agent pipe could not be created: {error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::{LostPipe, PipeHealth};
    use crate::agent::AgentStatus;
    use crate::agent::list::LockAfter;
    use crate::agent::state::AgentCore;

    fn core() -> AgentCore {
        AgentCore::new(LockAfter::Hour1, None, false)
            .with_terminal_pipe(r"\\.\pipe\penssh-agent-dev-0011223344556677".to_owned())
    }

    #[test]
    fn a_lost_terminal_pipe_keeps_the_agent_running_and_names_the_pipe() {
        let mut core = core();
        let mut health = PipeHealth::running();
        let snapshot = health.snapshot(&core, r"\\.\pipe\penssh-agent-dev");
        assert!(snapshot.terminal_pipe().is_some());
        health.lost(
            LostPipe::Terminals,
            &std::io::Error::other("refused"),
            &mut core,
        );
        let snapshot = health.snapshot(&core, r"\\.\pipe\penssh-agent-dev");
        assert_eq!(snapshot.status, AgentStatus::Running);
        assert_eq!(snapshot.terminal_pipe(), None, "new terminals get no agent");
        let message = snapshot.message.unwrap();
        assert!(
            message.starts_with("The agent pipe of PenSSH's terminals stopped working: refused."),
            "{message}"
        );
    }

    #[test]
    fn a_lost_pipe_for_other_programs_keeps_the_terminals_pipe() {
        let mut core = core();
        let mut health = PipeHealth::running();
        health.lost(
            LostPipe::Programs,
            &std::io::Error::other("refused"),
            &mut core,
        );
        let snapshot = health.snapshot(&core, r"\\.\pipe\penssh-agent-dev");
        assert_eq!(snapshot.status, AgentStatus::Running);
        assert!(snapshot.terminal_pipe().is_some());
        let message = snapshot.message.unwrap();
        assert!(
            message.starts_with("The agent pipe for other programs stopped working: refused."),
            "{message}"
        );
    }

    #[test]
    fn both_pipes_lost_means_the_agent_does_not_run() {
        let mut core = core();
        let mut health = PipeHealth::running();
        health.lost(
            LostPipe::Programs,
            &std::io::Error::other("refused"),
            &mut core,
        );
        health.lost(
            LostPipe::Terminals,
            &std::io::Error::other("gone"),
            &mut core,
        );
        let snapshot = health.snapshot(&core, r"\\.\pipe\penssh-agent-dev");
        assert_eq!(
            snapshot.status,
            AgentStatus::NotRunning("Both agent pipes stopped working: gone".to_owned())
        );
        assert_eq!(snapshot.terminal_pipe(), None);
    }
}
