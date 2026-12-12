//! Window positions: `%LOCALAPPDATA%\penssh\windows.toml`, where a window opens, and when a
//! change is worth saving.
//!
//! Core owns the file and the rules; the app measures (egui's `ViewportInfo`, the Windows
//! monitors) and turns what it measured into the plain types here. All rectangles are in
//! physical pixels on the virtual screen; inner sizes are in points. See "Window positions" in
//! `docs/spec.md`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::file_write::write_replacing;

/// The first line of the file.
const HEADER: &str =
    "# Window positions of PenSSH. Written by PenSSH; delete the file to reset them.\n";

/// How far a cascaded window is moved right and down, in points.
const CASCADE_OFFSET: f32 = 24.0;

/// The height of the title bar that must stay reachable, in points.
const TITLE_BAR_HEIGHT: f32 = 16.0;

/// How long a layout must stay the same before it is saved.
pub const SAVE_DELAY: Duration = Duration::from_secs(1);

/// How many frames a new window gets to reach its opened place before its layout counts as the
/// opened one anyway.
const SETTLE_FRAMES: u32 = 10;

/// A rectangle in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    /// The left edge.
    pub x: i32,
    /// The top edge.
    pub y: i32,
    /// The width.
    pub width: i32,
    /// The height.
    pub height: i32,
}

impl Rect {
    /// The right edge (not inside the rectangle).
    ///
    /// @return `x + width`, in 64 bits so it cannot overflow.
    fn right(&self) -> i64 {
        i64::from(self.x) + i64::from(self.width)
    }

    /// The bottom edge (not inside the rectangle).
    ///
    /// @return `y + height`, in 64 bits so it cannot overflow.
    fn bottom(&self) -> i64 {
        i64::from(self.y) + i64::from(self.height)
    }

    /// The area of the part this rectangle shares with another.
    ///
    /// @param other the other rectangle.
    /// @return the shared area in square pixels; 0 when they do not touch.
    fn overlap(&self, other: &Rect) -> i64 {
        let left = i64::from(self.x).max(i64::from(other.x));
        let top = i64::from(self.y).max(i64::from(other.y));
        let right = self.right().min(other.right());
        let bottom = self.bottom().min(other.bottom());
        (right - left).max(0) * (bottom - top).max(0)
    }

    /// The area of the rectangle.
    ///
    /// @return width times height; 0 for an empty or negative rectangle.
    fn area(&self) -> i64 {
        i64::from(self.width).max(0) * i64::from(self.height).max(0)
    }

    /// Whether a point is inside the rectangle.
    ///
    /// @param px the point's x.
    /// @param py the point's y.
    /// @return true when the point is inside.
    fn contains(&self, px: i64, py: i64) -> bool {
        px >= i64::from(self.x)
            && px < self.right()
            && py >= i64::from(self.y)
            && py < self.bottom()
    }
}

/// A size in points (egui's unit).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Size {
    /// The width.
    pub width: f32,
    /// The height.
    pub height: f32,
}

/// One monitor, as the app reads it from Windows each time a window opens.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Monitor {
    /// The monitor without the taskbar, in physical pixels on the virtual screen.
    pub work_area: Rect,
    /// Native pixels per point (the monitor's DPI / 96).
    pub scale: f32,
    /// Whether this is the primary monitor.
    pub primary: bool,
}

/// The kind of a window that has a saved position.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowKind {
    /// The main window.
    Main,
    /// Every SFTP window (they share one entry).
    Sftp,
}

/// One entry of the file: the normal (not maximized, not minimized) rectangle of a window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SavedWindow {
    /// The outer left edge, physical pixels.
    pub x: i32,
    /// The outer top edge, physical pixels.
    pub y: i32,
    /// The outer width in physical pixels (with the title bar and borders).
    pub outer_width: i32,
    /// The outer height in physical pixels.
    pub outer_height: i32,
    /// The inner (client) width in points.
    pub width: f32,
    /// The inner (client) height in points.
    pub height: f32,
    /// The monitor's scale when saved.
    pub scale: f32,
    /// Whether the window was maximized.
    pub maximized: bool,
}

/// The minimum inner sizes of the two kinds of windows, in points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindowMinimums {
    /// The main window's minimum.
    pub main: Size,
    /// An SFTP window's minimum.
    pub sftp: Size,
}

/// What the file holds.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct WindowLayout {
    /// The `[main]` entry.
    pub main: Option<SavedWindow>,
    /// The `[sftp]` entry.
    pub sftp: Option<SavedWindow>,
}

impl WindowLayout {
    /// The entry of a kind of window.
    ///
    /// @param kind the kind of window.
    /// @return the entry, or None when nothing is saved for it.
    pub fn get(&self, kind: WindowKind) -> Option<SavedWindow> {
        match kind {
            WindowKind::Main => self.main,
            WindowKind::Sftp => self.sftp,
        }
    }

    /// Replaces the entry of a kind of window.
    ///
    /// @param kind the kind of window.
    /// @param window the new entry.
    pub fn set(&mut self, kind: WindowKind, window: SavedWindow) {
        match kind {
            WindowKind::Main => self.main = Some(window),
            WindowKind::Sftp => self.sftp = Some(window),
        }
    }

    /// The text of the file.
    ///
    /// @return the header line and one table per entry.
    pub fn to_toml(&self) -> String {
        let mut text = String::from(HEADER);
        for (name, entry) in [("main", self.main), ("sftp", self.sftp)] {
            if let Some(window) = entry {
                text.push_str(&format!(
                    "\n[{name}]\nx = {}\ny = {}\nouter_width = {}\nouter_height = {}\n\
                     width = {:?}\nheight = {:?}\nscale = {:?}\nmaximized = {}\n",
                    window.x,
                    window.y,
                    window.outer_width,
                    window.outer_height,
                    window.width,
                    window.height,
                    window.scale,
                    window.maximized,
                ));
            }
        }
        text
    }

    /// Reads the text of the file. A table that is missing or wrong gives None for that kind
    /// only; unknown tables and keys are ignored.
    ///
    /// @param text the file's content.
    /// @param minimums the sizes the inner sizes are raised to when smaller.
    /// @return the layout, or the TOML error when the text is not TOML.
    pub fn from_toml(text: &str, minimums: &WindowMinimums) -> Result<WindowLayout, String> {
        let root: toml::Table = text
            .parse()
            .map_err(|error: toml::de::Error| error.message().to_owned())?;
        Ok(WindowLayout {
            main: root
                .get("main")
                .and_then(|table| read_entry(table, minimums.main)),
            sftp: root
                .get("sftp")
                .and_then(|table| read_entry(table, minimums.sftp)),
        })
    }
}

/// Rounds a number of pixels to a whole number.
///
/// @param value the pixels; a value outside the range of an `i32` is held at its edge.
/// @return the rounded pixels.
#[expect(
    clippy::cast_possible_truncation,
    reason = "the value is clamped to the i32 range first"
)]
fn rounded_pixels(value: f64) -> i32 {
    value
        .round()
        .clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32
}

/// Multiplies pixels or points by a factor and rounds to whole pixels.
///
/// @param value the number to scale.
/// @param factor the factor, for example a monitor's scale.
/// @return `value * factor`, rounded; held inside the range of an `i32`.
pub fn scale_pixels(value: f32, factor: f32) -> i32 {
    rounded_pixels(f64::from(value) * f64::from(factor))
}

/// Narrows a number from the file to the `f32` the app's sizes use.
///
/// @param value a size or scale in points.
/// @return the same number as `f32`.
#[expect(
    clippy::cast_possible_truncation,
    reason = "window sizes and scales are small numbers that fit f32"
)]
fn to_points(value: f64) -> f32 {
    value as f32
}

/// Reads a TOML number as a float; integers count too.
///
/// @param table the table with the key.
/// @param key the key.
/// @return the number, or None when it is missing, not a number, or not finite.
fn number(table: &toml::Table, key: &str) -> Option<f64> {
    let value = match table.get(key)? {
        toml::Value::Integer(integer) => *integer as f64,
        toml::Value::Float(float) => *float,
        _ => return None,
    };
    value.is_finite().then_some(value)
}

/// Reads a TOML number as a whole number of pixels.
///
/// @param table the table with the key.
/// @param key the key.
/// @return the pixels, or None when missing, not a number, or outside the range of an `i32`.
fn pixels(table: &toml::Table, key: &str) -> Option<i32> {
    let value = number(table, key)?.round();
    if value < f64::from(i32::MIN) || value > f64::from(i32::MAX) {
        return None;
    }
    Some(rounded_pixels(value))
}

/// Reads one table of the file.
///
/// @param value the table's value.
/// @param minimum the minimum inner size of this kind of window.
/// @return the entry, or None when a key is missing or wrong, or a size or the scale is not
///   positive.
fn read_entry(value: &toml::Value, minimum: Size) -> Option<SavedWindow> {
    let table = value.as_table()?;
    let x = pixels(table, "x")?;
    let y = pixels(table, "y")?;
    let outer_width = pixels(table, "outer_width")?;
    let outer_height = pixels(table, "outer_height")?;
    let width = to_points(number(table, "width")?);
    let height = to_points(number(table, "height")?);
    let scale = to_points(number(table, "scale")?);
    let maximized = table.get("maximized")?.as_bool()?;
    let positive =
        outer_width > 0 && outer_height > 0 && width > 0.0 && height > 0.0 && scale > 0.0;
    if !positive || !width.is_finite() || !height.is_finite() || !scale.is_finite() {
        return None;
    }
    let mut window = SavedWindow {
        x,
        y,
        outer_width,
        outer_height,
        width,
        height,
        scale,
        maximized,
    };
    // A window smaller than its minimum grows by the same amount inner and outer.
    if window.width < minimum.width {
        let grow = minimum.width - window.width;
        window.outer_width = window.outer_width.saturating_add(scale_pixels(grow, scale));
        window.width = minimum.width;
    }
    if window.height < minimum.height {
        let grow = minimum.height - window.height;
        window.outer_height = window
            .outer_height
            .saturating_add(scale_pixels(grow, scale));
        window.height = minimum.height;
    }
    Some(window)
}

/// The result of reading the file.
#[derive(Debug, Clone, PartialEq)]
pub struct LayoutRead {
    /// What the file held; empty when it was missing or broken.
    pub layout: WindowLayout,
    /// `<path>: <reason>` when the file exists but could not be read or is not TOML (the reason
    /// ends with a full stop). The app shows "PenSSH uses the default positions and writes a new
    /// file when a window moves." after it. None when all is well or the file is missing.
    pub error: Option<String>,
}

/// Reads the file once, at start. Never fails and never panics.
///
/// @param path the file, or None when `LOCALAPPDATA` is not set (then nothing is read).
/// @param minimums the sizes the inner sizes are raised to when smaller.
/// @return the layout and the error to show, if any.
pub fn read_layout(path: Option<&Path>, minimums: &WindowMinimums) -> LayoutRead {
    let Some(path) = path else {
        return LayoutRead {
            layout: WindowLayout::default(),
            error: None,
        };
    };
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return LayoutRead {
                layout: WindowLayout::default(),
                error: None,
            };
        }
        Err(error) => return broken(path, &error.to_string()),
    };
    match WindowLayout::from_toml(&text, minimums) {
        Ok(layout) => LayoutRead {
            layout,
            error: None,
        },
        Err(reason) => broken(path, &reason),
    }
}

/// Builds the answer for a file that could not be read.
///
/// @param path the file.
/// @param reason why, in a few words.
/// @return empty defaults and the error text.
fn broken(path: &Path, reason: &str) -> LayoutRead {
    let reason = reason.trim();
    let stop = if reason.ends_with('.') { "" } else { "." };
    LayoutRead {
        layout: WindowLayout::default(),
        error: Some(format!("{}: {reason}{stop}", path.display())),
    }
}

/// Where and how a window opens.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placement {
    /// The outer top-left in physical pixels; None when there is no monitor list and no saved
    /// entry, so the app leaves the position to Windows.
    pub position: Option<(i32, i32)>,
    /// The outer size in physical pixels (a guess without frame when nothing was saved).
    pub outer_size: (i32, i32),
    /// The inner size in points, for `with_inner_size`.
    pub inner_size: Size,
    /// The scale of the monitor the window is placed on; the builder's position is
    /// `position / scale`.
    pub scale: f32,
    /// Whether to maximize the window after it opens.
    pub maximized: bool,
}

impl Placement {
    /// The placement as an entry, for starting a `WindowTracker`.
    ///
    /// @return the entry, or None when the position is unknown.
    pub fn to_saved(&self) -> Option<SavedWindow> {
        let (x, y) = self.position?;
        Some(SavedWindow {
            x,
            y,
            outer_width: self.outer_size.0,
            outer_height: self.outer_size.1,
            width: self.inner_size.width,
            height: self.inner_size.height,
            scale: self.scale,
            maximized: self.maximized,
        })
    }
}

/// Picks the monitor a rectangle belongs to.
///
/// @param rect the rectangle in physical pixels.
/// @param monitors the monitors.
/// @return the monitor whose work area overlaps the rectangle most, else the primary one, else
///   the first; None when the list is empty.
fn best_monitor<'a>(rect: &Rect, monitors: &'a [Monitor]) -> Option<&'a Monitor> {
    let mut best: Option<(&Monitor, i64)> = None;
    for monitor in monitors {
        let shared = rect.overlap(&monitor.work_area);
        if shared > 0 && best.is_none_or(|(_, most)| shared > most) {
            best = Some((monitor, shared));
        }
    }
    if let Some((monitor, _)) = best {
        return Some(monitor);
    }
    monitors
        .iter()
        .find(|monitor| monitor.primary)
        .or_else(|| monitors.first())
}

/// Moves a window the least distance that puts it inside a work area, shrinking it first when it
/// is bigger. A window that cannot fit (its minimum is bigger) is put at the top-left corner.
///
/// @param work the work area.
/// @param scale the monitor's scale.
/// @param position the wanted outer top-left.
/// @param outer_size the outer size in pixels.
/// @param inner the inner size in points.
/// @param minimum the smallest inner size.
/// @param maximized the maximized state to carry into the placement.
/// @return the placement, fully inside the work area when it fits.
fn fit_inside(
    work: &Rect,
    scale: f32,
    position: (i64, i64),
    outer_size: (i32, i32),
    inner: Size,
    minimum: Size,
    maximized: bool,
) -> Placement {
    let (mut outer_width, mut outer_height) = outer_size;
    let mut inner = inner;
    let frame_width = (outer_width - scale_pixels(inner.width, scale)).max(0);
    let frame_height = (outer_height - scale_pixels(inner.height, scale)).max(0);
    if outer_width > work.width {
        let fits = (work.width - frame_width) as f32 / scale;
        inner.width = fits.min(inner.width).max(minimum.width);
        outer_width = scale_pixels(inner.width, scale) + frame_width;
    }
    if outer_height > work.height {
        let fits = (work.height - frame_height) as f32 / scale;
        inner.height = fits.min(inner.height).max(minimum.height);
        outer_height = scale_pixels(inner.height, scale) + frame_height;
    }
    // Pull in from the right and bottom first, then from the left and top, so a window that is
    // still too big ends at the top-left corner.
    let x = position
        .0
        .min(work.right() - i64::from(outer_width))
        .max(i64::from(work.x));
    let y = position
        .1
        .min(work.bottom() - i64::from(outer_height))
        .max(i64::from(work.y));
    Placement {
        position: Some((clamp_to_i32(x), clamp_to_i32(y))),
        outer_size: (outer_width, outer_height),
        inner_size: inner,
        scale,
        maximized,
    }
}

/// Narrows a 64-bit pixel value.
///
/// @param value the value.
/// @return the value, held inside the range of an `i32`.
fn clamp_to_i32(value: i64) -> i32 {
    i32::try_from(value).unwrap_or(if value < 0 { i32::MIN } else { i32::MAX })
}

/// Works out where a window opens.
///
/// @param saved the saved entry of this kind of window, if any.
/// @param monitors the monitors now; may be empty when Windows could not be asked.
/// @param minimum the smallest inner size, in points.
/// @param default_size the inner size when nothing is saved, in points.
/// @return the placement. No entry: the default size centred in the primary work area. A saved
///   entry: kept when at least half of it is on a work area and the middle of its title bar is
///   too, otherwise moved fully inside the work area of the monitor it overlaps most (the primary
///   when none). Without monitors the saved entry is used as it is.
pub fn place(
    saved: Option<&SavedWindow>,
    monitors: &[Monitor],
    minimum: Size,
    default_size: Size,
) -> Placement {
    let Some(saved) = saved else {
        return place_default(monitors, minimum, default_size);
    };
    let kept_as_saved = Placement {
        position: Some((saved.x, saved.y)),
        outer_size: (saved.outer_width, saved.outer_height),
        inner_size: Size {
            width: saved.width,
            height: saved.height,
        },
        scale: saved.scale,
        maximized: saved.maximized,
    };
    let saved_rect = Rect {
        x: saved.x,
        y: saved.y,
        width: saved.outer_width,
        height: saved.outer_height,
    };
    let Some(target) = best_monitor(&saved_rect, monitors) else {
        return kept_as_saved;
    };
    let ratio = target.scale / saved.scale;
    let outer_width = scale_pixels(saved.outer_width as f32, ratio);
    let outer_height = scale_pixels(saved.outer_height as f32, ratio);
    let scaled = Rect {
        x: saved.x,
        y: saved.y,
        width: outer_width,
        height: outer_height,
    };
    let on_screen: i64 = monitors
        .iter()
        .map(|monitor| scaled.overlap(&monitor.work_area))
        .sum();
    let title_x = i64::from(saved.x) + i64::from(outer_width) / 2;
    let title_y = i64::from(saved.y) + i64::from(scale_pixels(TITLE_BAR_HEIGHT, target.scale));
    let title_reachable = monitors
        .iter()
        .any(|monitor| monitor.work_area.contains(title_x, title_y));
    if on_screen * 2 >= scaled.area() && title_reachable {
        return Placement {
            position: Some((saved.x, saved.y)),
            outer_size: (outer_width, outer_height),
            inner_size: kept_as_saved.inner_size,
            scale: target.scale,
            maximized: saved.maximized,
        };
    }
    fit_inside(
        &target.work_area,
        target.scale,
        (i64::from(saved.x), i64::from(saved.y)),
        (outer_width, outer_height),
        kept_as_saved.inner_size,
        minimum,
        saved.maximized,
    )
}

/// The placement of a window with no saved entry.
///
/// @param monitors the monitors now.
/// @param minimum the smallest inner size.
/// @param default_size the inner size.
/// @return the default size centred in the primary work area; without monitors, no position.
fn place_default(monitors: &[Monitor], minimum: Size, default_size: Size) -> Placement {
    let Some(primary) = monitors
        .iter()
        .find(|monitor| monitor.primary)
        .or_else(|| monitors.first())
    else {
        return Placement {
            position: None,
            outer_size: (
                scale_pixels(default_size.width, 1.0),
                scale_pixels(default_size.height, 1.0),
            ),
            inner_size: default_size,
            scale: 1.0,
            maximized: false,
        };
    };
    let outer_width = scale_pixels(default_size.width, primary.scale);
    let outer_height = scale_pixels(default_size.height, primary.scale);
    let work = &primary.work_area;
    let x = i64::from(work.x) + (i64::from(work.width) - i64::from(outer_width)) / 2;
    let y = i64::from(work.y) + (i64::from(work.height) - i64::from(outer_height)) / 2;
    fit_inside(
        work,
        primary.scale,
        (x, y),
        (outer_width, outer_height),
        default_size,
        minimum,
        false,
    )
}

/// Moves a new window down and right from the newest open window of the same kind.
///
/// @param placement the placement from `place` (not maximized; a maximized one is returned as it
///   is).
/// @param newest the newest open window's outer rectangle, physical pixels.
/// @param newest_scale that window's monitor scale.
/// @param monitors the monitors now.
/// @return the placement 24 points (times `newest_scale`) right and down from `newest`; at the
///   top-left corner of that monitor's work area when its outer rectangle would pass the right or
///   bottom edge.
pub fn cascade(
    placement: &Placement,
    newest: &Rect,
    newest_scale: f32,
    monitors: &[Monitor],
) -> Placement {
    if placement.maximized {
        return *placement;
    }
    let offset = scale_pixels(CASCADE_OFFSET, newest_scale);
    let mut moved = *placement;
    let mut position = (
        newest.x.saturating_add(offset),
        newest.y.saturating_add(offset),
    );
    if let Some(monitor) = best_monitor(newest, monitors) {
        // The new window may be placed for another scale than the newest window's monitor.
        let ratio = monitor.scale / placement.scale;
        moved.outer_size = (
            scale_pixels(placement.outer_size.0 as f32, ratio),
            scale_pixels(placement.outer_size.1 as f32, ratio),
        );
        moved.scale = monitor.scale;
        let work = &monitor.work_area;
        let passes_right = i64::from(position.0) + i64::from(moved.outer_size.0) > work.right();
        let passes_bottom = i64::from(position.1) + i64::from(moved.outer_size.1) > work.bottom();
        if passes_right || passes_bottom {
            position = (work.x, work.y);
        }
    }
    moved.position = Some(position);
    moved
}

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
fn apart(a: i32, b: i32) -> bool {
    i64::from(a).abs_diff(i64::from(b)) > 1
}

/// Whether two layouts differ enough to count as a change: more than 1 px in the position or the
/// outer size, more than 0.5 points in the inner size, or another maximized state.
///
/// @param a one layout.
/// @param b the other layout.
/// @return true when they differ.
fn differs(a: &SavedWindow, b: &SavedWindow) -> bool {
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
    fn apply(&mut self, sample: &WindowSample) {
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
    fn settle(&mut self, sample: &WindowSample) {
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
    fn mark_saved(&mut self) -> Option<SavedWindow> {
        self.baseline = self.current;
        self.changed_at = None;
        Some(self.current)
    }
}

/// What the writer thread and its owner share.
#[derive(Debug, Default)]
struct SaverState {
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
fn lock(mutex: &Mutex<SaverState>) -> MutexGuard<'_, SaverState> {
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
fn write_loop(shared: &(Mutex<SaverState>, Condvar), path: &Path) {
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

#[cfg(test)]
mod tests;
