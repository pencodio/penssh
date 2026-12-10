//! The engine thread: one thread with a tokio runtime for the work that must not block the UI
//! (the agent's pipe and key commands, the SFTP windows' tasks).
//!
//! Dropping the engine stops the runtime, which drops every task it runs; the agent's unlocked
//! keys are wiped as they are dropped. Tasks started with [`Engine::spawn_kept`] (the SFTP
//! windows) first get up to [`QUIT_WAIT`] to end, so a window whose handle was dropped can still
//! delete its unfinished files before the app exits.

use std::future::Future;
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::Duration;

use tokio::runtime::Handle;
use tokio::sync::oneshot;

/// How long a stopping engine waits for its kept tasks (a closing window waits at most 5 s for
/// its transfers and 1 s for the goodbye).
pub const QUIT_WAIT: Duration = Duration::from_secs(8);

/// Tasks the engine waits for before it stops.
type Kept = Arc<Mutex<Vec<tokio::task::JoinHandle<()>>>>;

/// Locks the kept tasks, also after a panic elsewhere.
///
/// @param kept the tasks.
/// @return the guard.
fn lock(kept: &Kept) -> MutexGuard<'_, Vec<tokio::task::JoinHandle<()>>> {
    match kept.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

/// The running engine thread.
pub struct Engine {
    handle: Handle,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
    kept: Kept,
}

impl Engine {
    /// Starts the engine thread.
    ///
    /// @return the engine, or why the runtime or thread could not start.
    pub fn start() -> io::Result<Engine> {
        Engine::start_with_wait(QUIT_WAIT)
    }

    /// Starts the engine thread with another wait for the kept tasks (tests).
    ///
    /// @param wait how long stopping waits for the kept tasks.
    /// @return the engine, or why the runtime or thread could not start.
    fn start_with_wait(wait: Duration) -> io::Result<Engine> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let handle = runtime.handle().clone();
        let (stop, stopped) = oneshot::channel::<()>();
        let kept: Kept = Arc::new(Mutex::new(Vec::new()));
        let waited = kept.clone();
        let thread = std::thread::Builder::new()
            .name(format!("{}-engine", crate::APP_NAME))
            .spawn(move || {
                // Runs the spawned tasks until the engine is dropped (an error only means the
                // sender is gone, which also means stop), then lets the kept tasks end.
                runtime.block_on(async move {
                    let _ = stopped.await;
                    let tasks = std::mem::take(&mut *lock(&waited));
                    let _ = tokio::time::timeout(wait, async {
                        for task in tasks {
                            let _ = task.await;
                        }
                    })
                    .await;
                });
                drop(runtime);
            })?;
        Ok(Engine {
            handle,
            stop: Some(stop),
            thread: Some(thread),
            kept,
        })
    }

    /// The runtime, to spawn tasks on the engine thread.
    ///
    /// @return the runtime handle.
    pub fn handle(&self) -> &Handle {
        &self.handle
    }

    /// Spawns a task that the engine lets end (at most [`QUIT_WAIT`]) before it stops. The task
    /// must end by itself once its owner is gone (an SFTP window's task ends when its handle is
    /// dropped).
    ///
    /// @param task the task.
    pub fn spawn_kept<F>(&self, task: F)
    where
        F: Future<Output = ()> + Send + 'static,
    {
        let running = self.handle.spawn(task);
        let mut kept = lock(&self.kept);
        kept.retain(|task| !task.is_finished());
        kept.push(running);
    }

    /// Empties the temp folder of opened remote files on a blocking thread of the engine:
    /// copies a closed window could not delete (their app still held them) go at start.
    ///
    /// @param root the temp folder (`%LOCALAPPDATA%\penssh\temp`); it is kept.
    pub fn empty_edit_temp(&self, root: PathBuf) {
        self.handle.spawn_blocking(move || {
            crate::transfer::edit::empty_temp_root(&root);
        });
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

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    use tokio::sync::mpsc;

    use super::Engine;

    #[test]
    fn the_temp_folder_of_opened_files_is_emptied_off_the_caller_thread() {
        let root = std::env::temp_dir().join(format!(
            "penssh-engine-test-{}",
            crate::profiles::new_id(&[])
        ));
        let copy_folder = root.join("0123456789abcdef");
        std::fs::create_dir_all(&copy_folder).unwrap();
        std::fs::write(copy_folder.join("config.php"), b"<?php").unwrap();
        let engine = Engine::start().unwrap();
        engine.empty_edit_temp(root.clone());
        let deadline = Instant::now() + Duration::from_secs(5);
        while copy_folder.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!copy_folder.exists(), "the old copy is deleted");
        assert!(root.is_dir(), "the temp folder itself stays");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn stopping_waits_for_a_kept_task_to_clean_up() {
        let engine = Engine::start_with_wait(Duration::from_secs(5)).unwrap();
        let cleaned = Arc::new(AtomicBool::new(false));
        let flag = cleaned.clone();
        let (owner, mut commands) = mpsc::unbounded_channel::<()>();
        engine.spawn_kept(async move {
            // Like an SFTP window: runs until its owner is gone, then cleans up.
            while commands.recv().await.is_some() {}
            tokio::time::sleep(Duration::from_millis(300)).await;
            flag.store(true, Ordering::SeqCst);
        });
        // A plain task is not waited for.
        engine.handle().spawn(async {
            tokio::time::sleep(Duration::from_secs(60)).await;
        });
        drop(owner);
        let started = Instant::now();
        drop(engine);
        assert!(
            cleaned.load(Ordering::SeqCst),
            "the clean-up ran to its end"
        );
        assert!(started.elapsed() < Duration::from_secs(4));
    }

    #[test]
    fn stopping_waits_for_a_stuck_task_only_so_long() {
        let engine = Engine::start_with_wait(Duration::from_millis(300)).unwrap();
        let ended = Arc::new(AtomicBool::new(false));
        let flag = ended.clone();
        engine.spawn_kept(async move {
            tokio::time::sleep(Duration::from_secs(60)).await;
            flag.store(true, Ordering::SeqCst);
        });
        let started = Instant::now();
        drop(engine);
        assert!(!ended.load(Ordering::SeqCst));
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
