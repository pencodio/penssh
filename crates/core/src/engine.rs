//! The engine thread: one thread with a tokio runtime for the work that must not block the UI
//! (the agent's pipe and key commands now, SSH and SFTP later).
//!
//! Dropping the engine stops the runtime, which drops every task it runs; the agent's unlocked
//! keys are wiped as they are dropped.

use std::io;
use std::thread::JoinHandle;

use tokio::runtime::Handle;
use tokio::sync::oneshot;

/// The running engine thread.
pub struct Engine {
    handle: Handle,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Engine {
    /// Starts the engine thread.
    ///
    /// @return the engine, or why the runtime or thread could not start.
    pub fn start() -> io::Result<Engine> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let handle = runtime.handle().clone();
        let (stop, stopped) = oneshot::channel::<()>();
        let thread = std::thread::Builder::new()
            .name(format!("{}-engine", crate::APP_NAME))
            .spawn(move || {
                // Runs the spawned tasks until the engine is dropped; an error only means the
                // sender is gone, which also means stop.
                let _ = runtime.block_on(stopped);
                drop(runtime);
            })?;
        Ok(Engine {
            handle,
            stop: Some(stop),
            thread: Some(thread),
        })
    }

    /// The runtime, to spawn tasks on the engine thread.
    ///
    /// @return the runtime handle.
    pub fn handle(&self) -> &Handle {
        &self.handle
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            // The thread may already have ended; nothing else to do then.
            let _ = stop.send(());
        }
        if let Some(thread) = self.thread.take() {
            // A panic on the engine thread has nothing left to clean up.
            let _ = thread.join();
        }
    }
}
