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
    // A pipe that stops for good (no new instance can be made) sends its error here, so the
    // status bar no longer says the agent runs.
    let (lost_sender, mut lost) = mpsc::unbounded_channel::<std::io::Error>();
    let mut status = match pipes {
        Ok((programs, terminals)) => {
            let programs_lost = lost_sender.clone();
            let ring = core.ring();
            tokio::spawn(async move {
                if let Err(error) = programs.run_for_programs(ring, programs_slot).await {
                    let _ = programs_lost.send(error);
                }
            });
            let ring = core.ring();
            tokio::spawn(async move {
                if let Err(error) = terminals.run(ring).await {
                    let _ = lost_sender.send(error);
                }
            });
            AgentStatus::Running
        }
        Err(error) => AgentStatus::NotRunning(pipe_error_text(&error)),
    };
    let publish = |core: &AgentCore, status: &AgentStatus| {
        if let Ok(mut snapshot) = shared.lock() {
            *snapshot = core.snapshot(&pipe_name, status);
        }
        notify();
    };
    publish(&core, &status);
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
                    publish(&core, &status);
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
                publish(&core, &status);
            }
            Some(error) = lost.recv() => {
                status = AgentStatus::NotRunning(pipe_lost_text(&error));
                publish(&core, &status);
            }
            _ = timer.tick() => {
                if core.tick(Instant::now()) {
                    publish(&core, &status);
                }
            }
        }
    }
    // The UI is gone: wipe every key before the task ends.
    core.handle(super::AgentCommand::LockAll, Instant::now());
}

/// The text for a pipe that stopped while PenSSH ran: Windows refused every new instance.
///
/// @param error the last error.
/// @return the reason.
fn pipe_lost_text(error: &std::io::Error) -> String {
    format!("The agent pipe stopped working: {error}")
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
