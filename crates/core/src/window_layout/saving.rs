//! Saving the layout: following a window's position as it moves, and writing the file on a
//! thread of its own.

use super::{
    Arc, Condvar, Duration, Instant, JoinHandle, Mutex, MutexGuard, Path, PathBuf, PoisonError,
    Rect, SAVE_DELAY, SETTLE_FRAMES, SavedWindow, Size, WindowLayout, write_replacing,
};

/// What the app measures about a window each frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindowSample {
    /// The outer rectangle in physical pixels; None while the window is minimized.
    pub outer: Option<Rect>,
    /// The inner size in points.
    pub inner: Size,
    /// The window's scale (native pixels per point).
    pub scale: f32,
    /// Whether the window is maximized.
    pub maximized: bool,
    /// When the sample was taken (the tests pass their own clock).
    pub at: Instant,
}

/// Follows one window and says when its layout is worth saving.
#[derive(Debug, Clone)]
pub struct WindowTracker {
    /// The last normal rectangle and the current maximized state.
    current: SavedWindow,
    /// The last saved or opened layout.
    baseline: SavedWindow,
    /// When `current` last changed, while it differs from `baseline`.
    changed_at: Option<Instant>,
    /// Frames still to wait for the window to reach its opened place; 0 once settled.
    settling_frames_left: u32,
}
/// Whether two pixel values are more than 1 px apart (in 64 bits, so extreme file values cannot
/// overflow).
///
/// @param a one value.
/// @param b the other value.
/// @return true when they are more than 1 px apart.
pub(super) fn apart(a: i32, b: i32) -> bool {
    i64::from(a).abs_diff(i64::from(b)) > 1
}

/// Whether two layouts differ enough to count as a change: more than 1 px in the position or the
/// outer size, more than 0.5 points in the inner size, or another maximized state.
///
/// @param a one layout.
/// @param b the other layout.
/// @return true when they differ.
pub(super) fn differs(a: &SavedWindow, b: &SavedWindow) -> bool {
    apart(a.x, b.x)
        || apart(a.y, b.y)
        || apart(a.outer_width, b.outer_width)
        || apart(a.outer_height, b.outer_height)
        || (a.width - b.width).abs() > 0.5
        || (a.height - b.height).abs() > 0.5
        || a.maximized != b.maximized
}

impl WindowTracker {
    /// Starts following a window that is still opening. Samples are ignored until the window
    /// has settled: the first frame whose outer top-left is within 2 px of `opened` (and, when
    /// `opened` is maximized, that is maximized), or the `SETTLE_FRAMES`th frame if it never gets
    /// there. That sample then counts as the opened layout, so the app's own corrections
    /// (position check after a monitor of another scale, maximize) are not a change. Minimized
    /// samples use up a frame but settle nothing.
    ///
    /// @param opened the layout the window opens with (`Placement::to_saved`, or the first
    ///   sample when the position was unknown).
    /// @return the tracker, with nothing pending.
    pub fn new(opened: SavedWindow) -> WindowTracker {
        WindowTracker {
            current: opened,
            baseline: opened,
            changed_at: None,
            settling_frames_left: SETTLE_FRAMES,
        }
    }

    /// Starts following a window whose opened layout is already measured: no settling.
    ///
    /// @param opened the layout the window has now.
    /// @return the tracker, with nothing pending.
    pub fn settled(opened: SavedWindow) -> WindowTracker {
        WindowTracker {
            settling_frames_left: 0,
            ..WindowTracker::new(opened)
        }
    }

    /// Applies a sample to `current`.
    ///
    /// @param sample the measurement.
    pub(super) fn apply(&mut self, sample: &WindowSample) {
        let Some(outer) = sample.outer else {
            // Minimized: nothing about the layout changed.
            return;
        };
        if sample.maximized {
            self.current.maximized = true;
            return;
        }
        self.current = SavedWindow {
            x: outer.x,
            y: outer.y,
            outer_width: outer.width,
            outer_height: outer.height,
            width: sample.inner.width,
            height: sample.inner.height,
            scale: sample.scale,
            maximized: false,
        };
    }

    /// Handles a frame while the window is still opening.
    ///
    /// @param sample the measurement.
    pub(super) fn settle(&mut self, sample: &WindowSample) {
        self.settling_frames_left = self.settling_frames_left.saturating_sub(1);
        let at_place = match sample.outer {
            None => false,
            Some(outer) => {
                let near = i64::from(outer.x).abs_diff(i64::from(self.current.x)) <= 2
                    && i64::from(outer.y).abs_diff(i64::from(self.current.y)) <= 2;
                if self.baseline.maximized {
                    sample.maximized
                } else {
                    near && !sample.maximized
                }
            }
        };
        if at_place || self.settling_frames_left == 0 {
            self.apply(sample);
            self.baseline = self.current;
            self.changed_at = None;
            self.settling_frames_left = 0;
        }
    }

    /// Feeds one frame.
    ///
    /// @param sample the measurement.
    pub fn observe(&mut self, sample: &WindowSample) {
        if self.settling_frames_left > 0 {
            self.settle(sample);
            return;
        }
        let before = self.current;
        self.apply(sample);
        if !differs(&self.current, &self.baseline) {
            self.changed_at = None;
        } else if self.current != before || self.changed_at.is_none() {
            self.changed_at = Some(sample.at);
        }
    }

    /// The layout to save now, when it has stayed the same for `SAVE_DELAY` after a change. The
    /// layout then counts as saved.
    ///
    /// @param now the time.
    /// @return the layout to write, or None.
    pub fn take_due(&mut self, now: Instant) -> Option<SavedWindow> {
        let changed_at = self.changed_at?;
        if now.saturating_duration_since(changed_at) < SAVE_DELAY {
            return None;
        }
        self.mark_saved()
    }

    /// How long until `take_due` will give a layout, so the app can ask for a repaint.
    ///
    /// @param now the time.
    /// @return the wait, or None when nothing is pending.
    pub fn time_until_due(&self, now: Instant) -> Option<Duration> {
        let changed_at = self.changed_at?;
        Some(SAVE_DELAY.saturating_sub(now.saturating_duration_since(changed_at)))
    }

    /// The layout to save when the window closes, at once. Only a window the user changed since
    /// it opened (or since the last save) gives one, so an untouched cascaded window does not
    /// overwrite the entry.
    ///
    /// @return the layout to write, or None.
    pub fn take_on_close(&mut self) -> Option<SavedWindow> {
        if !differs(&self.current, &self.baseline) {
            return None;
        }
        self.mark_saved()
    }

    /// Makes the current layout the saved one.
    ///
    /// @return the current layout.
    pub(super) fn mark_saved(&mut self) -> Option<SavedWindow> {
        self.baseline = self.current;
        self.changed_at = None;
        Some(self.current)
    }
}

/// What the writer thread and its owner share.
#[derive(Debug, Default)]
pub(super) struct SaverState {
    /// The newest layout not written yet.
    pending: Option<WindowLayout>,
    /// Set when the saver is dropped.
    closing: bool,
    /// The first write error of this run, until the app takes it.
    error: Option<String>,
    /// Whether an error was already reported in this run.
    reported: bool,
}

/// Writes the window file on its own thread, off the UI thread.
#[derive(Debug)]
pub struct LayoutSaver {
    /// The state shared with the writer thread, and the signal that wakes it.
    shared: Arc<(Mutex<SaverState>, Condvar)>,
    /// The writer thread; None when it could not be started or was already joined.
    thread: Option<JoinHandle<()>>,
}

/// Locks the shared state; a poisoned lock still gives the data.
///
/// @param mutex the lock.
/// @return the guard.
pub(super) fn lock(mutex: &Mutex<SaverState>) -> MutexGuard<'_, SaverState> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl LayoutSaver {
    /// Starts the writer thread.
    ///
    /// @param path the file to write (`paths::window_layout_file()`).
    /// @return the saver. If the thread cannot start, `take_error` gives the reason once and
    ///   `save` does nothing.
    pub fn new(path: PathBuf) -> LayoutSaver {
        let shared = Arc::new((Mutex::new(SaverState::default()), Condvar::new()));
        let for_thread = Arc::clone(&shared);
        let error_path = path.display().to_string();
        let spawned = std::thread::Builder::new()
            .name("window-layout-writer".to_owned())
            .spawn(move || write_loop(&for_thread, &path));
        let thread = match spawned {
            Ok(handle) => Some(handle),
            Err(error) => {
                let mut state = lock(&shared.0);
                state.reported = true;
                state.error = Some(format!("{error_path}: {error}"));
                drop(state);
                None
            }
        };
        LayoutSaver { shared, thread }
    }

    /// Hands over the newest layout. A layout still waiting is replaced, so only the newest is
    /// written.
    ///
    /// @param layout the whole layout (both entries).
    pub fn save(&self, layout: WindowLayout) {
        let (mutex, wake) = &*self.shared;
        lock(mutex).pending = Some(layout);
        wake.notify_one();
    }

    /// The write error to show in the banner "Window positions could not be saved." Only the
    /// first failure of a run is ever given; later ones stay quiet and each save tries again.
    ///
    /// @return `<path>: <reason>` once, then None.
    pub fn take_error(&self) -> Option<String> {
        lock(&self.shared.0).error.take()
    }
}

impl Drop for LayoutSaver {
    /// Writes the layout still pending and ends the thread.
    fn drop(&mut self) {
        let (mutex, wake) = &*self.shared;
        lock(mutex).closing = true;
        wake.notify_one();
        if let Some(thread) = self.thread.take() {
            // A panic in the writer has nothing left to report to.
            let _ = thread.join();
        }
    }
}

/// The writer thread: waits for a layout, writes it, repeats; ends when closing and nothing is
/// pending.
///
/// @param shared the state shared with the saver.
/// @param path the file.
pub(super) fn write_loop(shared: &(Mutex<SaverState>, Condvar), path: &Path) {
    let (mutex, wake) = shared;
    loop {
        let layout = {
            let mut state = lock(mutex);
            loop {
                if let Some(layout) = state.pending.take() {
                    break layout;
                }
                if state.closing {
                    return;
                }
                state = wake.wait(state).unwrap_or_else(PoisonError::into_inner);
            }
        };
        if let Err(error) = write_replacing(path, &layout.to_toml()) {
            let mut state = lock(mutex);
            if !state.reported {
                state.reported = true;
                state.error = Some(format!("{}: {error}", path.display()));
            }
        }
    }
}
