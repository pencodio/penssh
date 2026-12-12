//! The agent's task on the engine thread: opens its two pipes, runs the UI's commands on the
//! agent's state, runs the lock timer and publishes the snapshot. The commands read key files and
//! Credential Manager, so they run on a blocking thread: the engine thread also serves the pipes
//! and every SFTP window's transfers.

use std::sync::Arc;
use std::time::Instant;

use tokio::sync::mpsc;

use super::pipe::AgentPipe;
use super::state::AgentCore;
use super::{AgentCommand, AgentSnapshot, AgentStatus, KeyRing, Notify, SharedSnapshot};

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
    shared: SharedSnapshot,
    pipe_name: String,
    programs_slot: super::ProgramsSlot,
    notify: Notify,
) {
    // A pipe that stops for good (no new instance can be made) sends its error here.
    let (lost_sender, mut lost) = mpsc::unbounded_channel::<(LostPipe, std::io::Error)>();
    let mut health = start_pipes(&core, &pipe_name, programs_slot, lost_sender);
    let publish = |core: &AgentCore, health: &PipeHealth| {
        if let Ok(mut snapshot) = shared.lock() {
            *snapshot = Arc::new(health.snapshot(core, &pipe_name));
        }
        notify();
    };
    publish(&core, &health);
    let ring = core.ring();
    loop {
        // The timer sleeps until the next key locks itself; with no key to lock it never wakes.
        let lock_timer = sleep_until_lock(core.next_lock());
        tokio::select! {
            command = commands.recv() => {
                let Some(command) = command else {
                    break;
                };
                let step = off_thread(core, move |core| core.handle(command, Instant::now())).await;
                let Some((stepped, mut next)) = step else {
                    stop_after_failure(&ring, &shared, &notify);
                    return;
                };
                core = stepped;
                while let Some(job) = next {
                    // Show "checking" while the key is decrypted.
                    publish(&core, &health);
                    let step = off_thread(core, move |core| {
                        let result = job.run();
                        core.finish(job, result, Instant::now())
                    })
                    .await;
                    let Some((stepped, following)) = step else {
                        stop_after_failure(&ring, &shared, &notify);
                        return;
                    };
                    core = stepped;
                    next = following;
                }
                publish(&core, &health);
            }
            Some((pipe, error)) = lost.recv() => {
                health.lost(pipe, &error, &mut core);
                publish(&core, &health);
            }
            () = lock_timer => {
                if core.tick(Instant::now()) {
                    publish(&core, &health);
                }
            }
        }
    }
    // The UI is gone: wipe every key before the task ends.
    core.handle(super::AgentCommand::LockAll, Instant::now());
}

/// Creates the agent's two pipes and serves them on tasks of their own.
///
/// @param core the agent's state: its keys and the terminals' pipe name.
/// @param pipe_name the agent pipe for other programs.
/// @param programs_slot the gate of the pipe for other programs.
/// @param lost_sender where a pipe that stops for good sends its error.
/// @return whether the pipes run.
fn start_pipes(
    core: &AgentCore,
    pipe_name: &str,
    programs_slot: super::ProgramsSlot,
    lost_sender: mpsc::UnboundedSender<(LostPipe, std::io::Error)>,
) -> PipeHealth {
    // The pipe for other programs first: its name is fixed, so it tells whether another PenSSH
    // runs. Both serve the same unlocked keys; the pipe for other programs asks its gate first
    // (docs/spec.md, Milestone 11, "Keys on the pipe for other programs").
    let pipes = AgentPipe::create(pipe_name)
        .and_then(|programs| Ok((programs, AgentPipe::create(core.terminal_pipe())?)));
    match pipes {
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
    }
}

/// Sleeps until a key's lock time.
///
/// @param next_lock when the next key locks itself, or None when no key will.
async fn sleep_until_lock(next_lock: Option<Instant>) {
    match next_lock {
        Some(at) => tokio::time::sleep_until(tokio::time::Instant::from_std(at)).await,
        None => std::future::pending::<()>().await,
    }
}

/// Runs a step of the agent's state on a blocking thread and hands the state back.
///
/// @param core the agent's state.
/// @param step what to do with it.
/// @return the state and the step's result, or None when the step panicked (the state is lost).
async fn off_thread<T: Send + 'static>(
    mut core: AgentCore,
    step: impl FnOnce(&mut AgentCore) -> T + Send + 'static,
) -> Option<(AgentCore, T)> {
    tokio::task::spawn_blocking(move || {
        let result = step(&mut core);
        (core, result)
    })
    .await
    .ok()
}

/// Ends the agent after a step failed and its state was lost: the pipes serve no key any more
/// and the status bar says why.
///
/// @param ring the keys the pipes serve.
/// @param shared where the snapshot is published.
/// @param notify wakes the UI.
fn stop_after_failure(ring: &KeyRing, shared: &SharedSnapshot, notify: &Notify) {
    match ring.write() {
        Ok(mut keys) => keys.clear(),
        Err(poisoned) => poisoned.into_inner().clear(),
    }
    if let Ok(mut snapshot) = shared.lock() {
        let mut stopped = AgentSnapshot::clone(&snapshot);
        stopped.keys.clear();
        stopped.prompt = None;
        stopped.status = AgentStatus::NotRunning(
            "The agent stopped after an internal error. Restart PenSSH.".to_owned(),
        );
        *snapshot = Arc::new(stopped);
    }
    notify();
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
    use super::{LostPipe, PipeHealth, off_thread, stop_after_failure};
    use crate::agent::list::LockAfter;
    use crate::agent::server::ServedKey;
    use crate::agent::state::AgentCore;
    use crate::agent::{AgentSnapshot, AgentStatus};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex, RwLock};
    use std::time::Duration;

    fn core() -> AgentCore {
        AgentCore::new(LockAfter::Hour1, None, false)
            .with_terminal_pipe(r"\\.\pipe\penssh-agent-dev-0011223344556677".to_owned())
    }

    #[test]
    fn a_step_runs_off_the_engine_thread_while_the_engine_goes_on() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let engine_thread = std::thread::current().id();
        let ticks = Arc::new(AtomicUsize::new(0));
        runtime.block_on(async {
            let counting = ticks.clone();
            let ticker = tokio::spawn(async move {
                loop {
                    counting.fetch_add(1, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            });
            // A slow step, as decrypting a key or asking Credential Manager can be.
            let (_core, step_thread) = off_thread(core(), |_core| {
                std::thread::sleep(Duration::from_millis(300));
                std::thread::current().id()
            })
            .await
            .unwrap();
            ticker.abort();
            assert_ne!(step_thread, engine_thread);
            assert!(
                ticks.load(Ordering::SeqCst) >= 10,
                "the engine went on during the step: {} ticks",
                ticks.load(Ordering::SeqCst)
            );

            // A step that panics loses the state: None.
            let lost = off_thread(core(), |_core| -> u8 { panic!("a broken step") }).await;
            assert!(lost.is_none());
        });
    }

    #[test]
    fn a_failed_step_empties_the_ring_and_says_the_agent_stopped() {
        let key =
            russh::keys::decode_secret_key(crate::agent::keys::tests::ED25519_PLAIN, None).unwrap();
        let ring = Arc::new(RwLock::new(vec![
            ServedKey::new(Arc::new(key), "ed").unwrap(),
        ]));
        let mut running = AgentSnapshot::starting("a", "b");
        running.status = AgentStatus::Running;
        let shared = Arc::new(Mutex::new(Arc::new(running)));
        let woken = Arc::new(AtomicUsize::new(0));
        let counter = woken.clone();
        let notify: crate::agent::Notify = Arc::new(move || {
            counter.fetch_add(1, Ordering::SeqCst);
        });
        stop_after_failure(&ring, &shared, &notify);
        assert!(ring.read().unwrap().is_empty(), "no key is served any more");
        let snapshot = shared.lock().unwrap().clone();
        assert_eq!(
            snapshot.status,
            AgentStatus::NotRunning(
                "The agent stopped after an internal error. Restart PenSSH.".to_owned()
            )
        );
        assert!(snapshot.keys.is_empty());
        assert_eq!(woken.load(Ordering::SeqCst), 1);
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
