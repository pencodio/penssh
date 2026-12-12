//! Changes to the gate's state, without polling: each change made through [`Gate::state`] counts
//! a new generation (the UI's view and log are built again only then), wakes the requests that
//! wait for an ssh note, an opened prompt or a ticket, and wakes the timer so it works out when it
//! must run next.

use std::ops::{Deref, DerefMut};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

use super::{AccessState, AccessView, Gate, LogLine};

/// What a change to the state wakes.
#[derive(Default)]
pub(super) struct Changes {
    /// Counts the changes to the state.
    generation: AtomicU64,
    /// Requests waiting for something in the state (see [`Gate::wait_for`]).
    waiters: tokio::sync::Notify,
    /// The timer (see `tick_loop`).
    pub(super) timer: tokio::sync::Notify,
}

impl Changes {
    /// Counts a change and wakes the waiting requests, and the timer when asked to.
    ///
    /// @param wake_timer false for the timer's own changes, so it does not wake itself.
    pub(super) fn mark(&self, wake_timer: bool) {
        self.generation.fetch_add(1, Ordering::AcqRel);
        self.waiters.notify_waiters();
        if wake_timer {
            self.timer.notify_one();
        }
    }

    /// The count of changes so far.
    ///
    /// @return the generation.
    fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }
}

/// The locked state. Any use that can change it (a `&mut` borrow) counts as a change when the
/// guard is dropped.
pub(super) struct StateGuard<'a> {
    guard: MutexGuard<'a, AccessState>,
    changes: &'a Changes,
    changed: bool,
}

impl Deref for StateGuard<'_> {
    type Target = AccessState;

    fn deref(&self) -> &AccessState {
        &self.guard
    }
}

impl DerefMut for StateGuard<'_> {
    fn deref_mut(&mut self) -> &mut AccessState {
        self.changed = true;
        &mut self.guard
    }
}

impl Drop for StateGuard<'_> {
    fn drop(&mut self) {
        if self.changed {
            self.changes.mark(true);
        }
    }
}

/// Locks the state for a guard.
///
/// @param state the state.
/// @param changes what a change wakes.
/// @return the guard.
pub(super) fn lock_state<'a>(
    state: &'a Mutex<AccessState>,
    changes: &'a Changes,
) -> StateGuard<'a> {
    let guard = match state.lock() {
        Ok(state) => state,
        Err(poisoned) => poisoned.into_inner(),
    };
    StateGuard {
        guard,
        changes,
        changed: false,
    }
}

/// The view and log the UI read last, and the generation they were built at.
#[derive(Default)]
pub(super) struct ViewCache {
    built: Mutex<Option<BuiltView>>,
}

/// One build of the view and the log.
struct BuiltView {
    generation: u64,
    view: Arc<AccessView>,
    log: Arc<[LogLine]>,
}

impl Gate {
    /// The view and log, built again only when the state changed since the last build.
    ///
    /// @return the view and the log.
    fn built_view(&self) -> (Arc<AccessView>, Arc<[LogLine]>) {
        let mut built = match self.inner.views.built.lock() {
            Ok(built) => built,
            Err(poisoned) => poisoned.into_inner(),
        };
        let current = self.inner.changes.generation();
        if let Some(cached) = built.as_ref()
            && cached.generation == current
        {
            return (cached.view.clone(), cached.log.clone());
        }
        let state = self.state();
        // Read under the state's lock, so the view matches its generation.
        let generation = self.inner.changes.generation();
        let view = Arc::new(state.view());
        let log: Arc<[LogLine]> = Arc::from(state.log_lines());
        drop(state);
        *built = Some(BuiltView {
            generation,
            view: view.clone(),
            log: log.clone(),
        });
        (view, log)
    }

    /// What the UI shows; cheap while nothing changed.
    ///
    /// @return the view.
    pub fn view(&self) -> Arc<AccessView> {
        self.built_view().0
    }

    /// The Program access log, newest first; cheap while nothing changed.
    ///
    /// @return the lines.
    pub fn log_lines(&self) -> Arc<[LogLine]> {
        self.built_view().1
    }

    /// Waits until `check` finds what it looks for in the state: it is asked at once and again
    /// after each change, never by polling.
    ///
    /// @param deadline when to give up, or None to wait as long as it takes.
    /// @param check looks at the state; Some ends the wait.
    /// @return what `check` found, or None when the deadline passed first.
    pub(super) async fn wait_for<T>(
        &self,
        deadline: Option<Instant>,
        mut check: impl FnMut(&AccessState) -> Option<T>,
    ) -> Option<T> {
        loop {
            // Registered before the look, so a change right after it is not missed.
            let notified = self.inner.changes.waiters.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if let Some(found) = check(&self.state()) {
                return Some(found);
            }
            match deadline {
                None => notified.await,
                Some(deadline) => {
                    if Instant::now() >= deadline {
                        return None;
                    }
                    let until = tokio::time::Instant::from_std(deadline);
                    tokio::select! {
                        () = &mut notified => {}
                        () = tokio::time::sleep_until(until) => {}
                    }
                }
            }
        }
    }

    /// Waits for `penssh ssh`'s note about exactly one `ssh.exe` (its id and start time).
    ///
    /// @param ssh_pid the ssh's process id.
    /// @param started when that process started.
    /// @param deadline when to give up.
    /// @return the note's profile id and remote command, or None when none came in time.
    pub(super) async fn wait_for_note(
        &self,
        ssh_pid: u32,
        started: Option<u64>,
        deadline: Instant,
    ) -> Option<(String, Option<String>)> {
        self.wait_for(Some(deadline), |state| {
            state
                .ssh_note_of(ssh_pid, started)
                .map(|note| (note.profile_id, note.command))
        })
        .await
    }
}
