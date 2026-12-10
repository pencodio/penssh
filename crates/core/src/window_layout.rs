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
mod tests {
    use super::*;

    const MINIMUMS: WindowMinimums = WindowMinimums {
        main: Size {
            width: 900.0,
            height: 600.0,
        },
        sftp: Size {
            width: 1100.0,
            height: 640.0,
        },
    };

    fn rect(x: i32, y: i32, width: i32, height: i32) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    fn monitor(work_area: Rect, scale: f32, primary: bool) -> Monitor {
        Monitor {
            work_area,
            scale,
            primary,
        }
    }

    /// The primary monitor: 1920x1080 with a taskbar of 40 px at the bottom.
    fn primary() -> Monitor {
        monitor(rect(0, 0, 1920, 1040), 1.0, true)
    }

    /// A window with a 30x40 px frame at scale 1: outer 1000x700, inner 970x660.
    fn saved_at(x: i32, y: i32) -> SavedWindow {
        SavedWindow {
            x,
            y,
            outer_width: 1000,
            outer_height: 700,
            width: 970.0,
            height: 660.0,
            scale: 1.0,
            maximized: false,
        }
    }

    /// A saved window that is above both minimums, so reading it back changes nothing.
    fn roomy(x: i32, y: i32) -> SavedWindow {
        SavedWindow {
            outer_width: 1130,
            width: 1100.0,
            ..saved_at(x, y)
        }
    }

    const SMALL: Size = Size {
        width: 900.0,
        height: 600.0,
    };

    fn placed(saved: Option<&SavedWindow>, monitors: &[Monitor]) -> Placement {
        place(saved, monitors, SMALL, SMALL)
    }

    struct TempFolder(PathBuf);

    impl TempFolder {
        fn new(name: &str) -> TempFolder {
            let unique = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_nanos())
                .unwrap_or(0);
            let path = std::env::temp_dir().join(format!(
                "penssh-layout-{name}-{}-{unique}",
                std::process::id()
            ));
            std::fs::create_dir_all(&path).unwrap();
            TempFolder(path)
        }
    }

    impl Drop for TempFolder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn the_file_is_written_and_read_back() {
        let layout = WindowLayout {
            main: Some(SavedWindow {
                x: -312,
                y: 140,
                outer_width: 1414,
                outer_height: 925,
                width: 1100.5,
                height: 700.0,
                scale: 1.25,
                maximized: true,
            }),
            sftp: Some(roomy(10, 20)),
        };
        let text = layout.to_toml();
        assert!(text.starts_with(
            "# Window positions of PenSSH. Written by PenSSH; delete the file to reset them.\n"
        ));
        assert!(text.contains("[main]") && text.contains("[sftp]"));
        assert_eq!(WindowLayout::from_toml(&text, &MINIMUMS), Ok(layout));
    }

    #[test]
    fn a_missing_file_is_defaults_without_a_warning() {
        let folder = TempFolder::new("missing");
        let result = read_layout(Some(&folder.0.join("windows.toml")), &MINIMUMS);
        assert_eq!(result.layout, WindowLayout::default());
        assert_eq!(result.error, None);
        assert_eq!(read_layout(None, &MINIMUMS).error, None);
    }

    #[test]
    fn a_broken_file_is_defaults_and_a_warning_with_the_path() {
        let folder = TempFolder::new("broken");
        let path = folder.0.join("windows.toml");
        std::fs::write(&path, "[main\nx = = 1").unwrap();
        let result = read_layout(Some(&path), &MINIMUMS);
        assert_eq!(result.layout, WindowLayout::default());
        let error = result.error.unwrap();
        assert!(
            error.starts_with(&format!("{}: ", path.display())),
            "{error}"
        );
        assert!(error.ends_with('.'), "{error}");
        // Bytes that are not text.
        std::fs::write(&path, [0xff, 0xfe, 0x00, 0x80]).unwrap();
        let result = read_layout(Some(&path), &MINIMUMS);
        assert_eq!(result.layout, WindowLayout::default());
        assert!(result.error.is_some());
    }

    #[test]
    fn a_wrong_value_in_sftp_keeps_main() {
        let good = saved_at(1, 2);
        let mut text = WindowLayout {
            main: Some(good),
            sftp: Some(good),
        }
        .to_toml();
        text = text.replace("[sftp]\nx = 1", "[sftp]\nx = \"left\"");
        let layout = WindowLayout::from_toml(&text, &MINIMUMS).unwrap();
        assert_eq!(layout.main, Some(good));
        assert_eq!(layout.sftp, None);
    }

    #[test]
    fn bad_numbers_and_missing_keys_drop_only_that_entry() {
        let cases = [
            "scale = 0.0",
            "scale = -1.0",
            "width = 0.0",
            "width = nan",
            "outer_height = 0",
            "maximized = 1",
        ];
        for bad_line in cases {
            let key = bad_line.split(' ').next().unwrap();
            let mut text = String::new();
            let good = WindowLayout {
                main: Some(saved_at(0, 0)),
                sftp: None,
            }
            .to_toml();
            for line in good.lines() {
                if line.starts_with(&format!("{key} =")) {
                    text.push_str(bad_line);
                } else {
                    text.push_str(line);
                }
                text.push('\n');
            }
            text.push_str("[sftp]\nx = 5\n");
            let layout = WindowLayout::from_toml(&text, &MINIMUMS).unwrap();
            assert_eq!(layout.main, None, "{bad_line}");
            assert_eq!(layout.sftp, None, "missing keys: {bad_line}");
        }
    }

    #[test]
    fn sizes_below_the_minimum_are_raised() {
        let mut small = saved_at(0, 0);
        small.width = 500.0;
        small.height = 300.0;
        small.outer_width = 530;
        small.outer_height = 340;
        let layout = WindowLayout {
            main: Some(small),
            sftp: Some(small),
        };
        let read = WindowLayout::from_toml(&layout.to_toml(), &MINIMUMS).unwrap();
        let main = read.main.unwrap();
        assert_eq!((main.width, main.height), (900.0, 600.0));
        assert_eq!((main.outer_width, main.outer_height), (930, 640));
        let sftp = read.sftp.unwrap();
        assert_eq!((sftp.width, sftp.height), (1100.0, 640.0));
    }

    #[test]
    fn unknown_tables_and_keys_are_ignored() {
        let mut text = WindowLayout {
            main: Some(saved_at(3, 4)),
            sftp: None,
        }
        .to_toml();
        text.push_str("future = true\n[terminal]\nx = 1\n");
        let layout = WindowLayout::from_toml(&text, &MINIMUMS).unwrap();
        assert_eq!(layout.main, Some(saved_at(3, 4)));
    }

    #[test]
    fn no_entry_is_centred_on_the_primary_work_area() {
        let second = monitor(rect(1920, 0, 1920, 1080), 1.0, false);
        let result = placed(None, &[second, primary()]);
        let (width, height) = result.outer_size;
        assert_eq!(
            result.position,
            Some(((1920 - width) / 2, (1040 - height) / 2))
        );
        assert!(!result.maximized);
        assert_eq!(result.inner_size, SMALL);
    }

    #[test]
    fn a_window_on_a_monitor_that_is_gone_moves_to_the_primary() {
        let result = placed(Some(&saved_at(2500, 100)), &[primary()]);
        assert_eq!(result.position, Some((920, 100)));
    }

    #[test]
    fn half_off_the_right_edge_is_kept_and_three_quarters_is_moved() {
        let kept = placed(Some(&saved_at(1400, 100)), &[primary()]);
        assert_eq!(kept.position, Some((1400, 100)));
        let moved = placed(Some(&saved_at(1670, 100)), &[primary()]);
        assert_eq!(moved.position, Some((920, 100)));
    }

    #[test]
    fn a_title_bar_above_the_top_edge_is_moved() {
        let result = placed(Some(&saved_at(100, -300)), &[primary()]);
        assert_eq!(result.position, Some((100, 0)));
    }

    #[test]
    fn a_window_across_two_monitors_is_kept() {
        let second = monitor(rect(1920, 0, 1920, 1040), 1.0, false);
        let result = placed(Some(&saved_at(1500, 100)), &[primary(), second]);
        assert_eq!(result.position, Some((1500, 100)));
    }

    #[test]
    fn a_window_bigger_than_the_work_area_is_shrunk() {
        let mut huge = saved_at(-50, -50);
        huge.outer_width = 3000;
        huge.outer_height = 2000;
        huge.width = 2970.0;
        huge.height = 1960.0;
        let result = placed(Some(&huge), &[primary()]);
        assert_eq!(result.position, Some((0, 0)));
        assert_eq!(result.outer_size, (1920, 1040));
        assert_eq!(
            result.inner_size,
            Size {
                width: 1890.0,
                height: 1000.0
            }
        );
    }

    #[test]
    fn a_minimum_bigger_than_the_work_area_sits_at_the_top_left() {
        let mut huge = saved_at(500, 500);
        huge.outer_width = 3000;
        huge.outer_height = 2000;
        huge.width = 2970.0;
        huge.height = 1960.0;
        let minimum = Size {
            width: 2000.0,
            height: 1200.0,
        };
        let result = place(Some(&huge), &[primary()], minimum, minimum);
        assert_eq!(result.position, Some((0, 0)));
        assert_eq!(result.inner_size, minimum);
    }

    #[test]
    fn the_pixel_size_follows_the_new_monitor_scale() {
        let big = monitor(rect(0, 0, 3840, 2080), 1.5, true);
        let result = placed(Some(&saved_at(100, 100)), &[big]);
        assert_eq!(result.position, Some((100, 100)));
        assert_eq!(result.outer_size, (1500, 1050));
        assert_eq!(
            result.inner_size,
            Size {
                width: 970.0,
                height: 660.0
            }
        );
        assert_eq!(result.scale, 1.5);
    }

    #[test]
    fn a_taskbar_on_the_left_moves_the_work_area() {
        let left_taskbar = monitor(rect(48, 0, 1872, 1080), 1.0, true);
        let centred = placed(None, &[left_taskbar]);
        let (width, height) = centred.outer_size;
        assert_eq!(
            centred.position,
            Some((48 + (1872 - width) / 2, (1080 - height) / 2))
        );
        let moved = placed(Some(&saved_at(-600, 100)), &[left_taskbar]);
        assert_eq!(moved.position, Some((48, 100)));
    }

    #[test]
    fn monitors_left_of_and_above_the_primary_have_negative_coordinates() {
        let left = monitor(rect(-1920, 0, 1920, 1080), 1.0, false);
        let above = monitor(rect(0, -1080, 1920, 1080), 1.0, false);
        let all = [primary(), left, above];
        assert_eq!(
            placed(Some(&saved_at(-1500, 100)), &all).position,
            Some((-1500, 100))
        );
        assert_eq!(
            placed(Some(&saved_at(300, -900)), &all).position,
            Some((300, -900))
        );
        // The left monitor is unplugged: the window comes back inside the primary.
        assert_eq!(
            placed(Some(&saved_at(-1500, 100)), &[primary()]).position,
            Some((0, 100))
        );
    }

    #[test]
    fn the_invisible_border_at_an_edge_is_kept() {
        let at_left = placed(Some(&saved_at(-7, 100)), &[primary()]);
        assert_eq!(at_left.position, Some((-7, 100)));
        let at_bottom_right = placed(Some(&saved_at(1927 - 1000, 1047 - 700)), &[primary()]);
        assert_eq!(at_bottom_right.position, Some((927, 347)));
    }

    #[test]
    fn maximized_stays_maximized_with_a_moved_normal_rectangle() {
        let mut saved = saved_at(2500, 100);
        saved.maximized = true;
        let result = placed(Some(&saved), &[primary()]);
        assert!(result.maximized);
        assert_eq!(result.position, Some((920, 100)));
    }

    #[test]
    fn without_monitors_the_saved_position_is_used_as_it_is() {
        let result = placed(Some(&saved_at(2500, -40)), &[]);
        assert_eq!(result.position, Some((2500, -40)));
        assert_eq!(result.outer_size, (1000, 700));
        assert_eq!(placed(None, &[]).position, None);
    }

    fn placement_at(x: i32, y: i32, scale: f32) -> Placement {
        Placement {
            position: Some((x, y)),
            outer_size: (1000, 700),
            inner_size: SMALL,
            scale,
            maximized: false,
        }
    }

    #[test]
    fn the_cascade_moves_24_points_right_and_down() {
        let newest = rect(100, 100, 1000, 700);
        let one = cascade(&placement_at(0, 0, 1.0), &newest, 1.0, &[primary()]);
        assert_eq!(one.position, Some((124, 124)));
        let big = monitor(rect(0, 0, 3840, 2080), 1.5, true);
        let one_and_a_half = cascade(&placement_at(0, 0, 1.5), &newest, 1.5, &[big]);
        assert_eq!(one_and_a_half.position, Some((136, 136)));
    }

    #[test]
    fn the_cascade_wraps_at_the_right_and_bottom_edge() {
        let at_right = rect(900, 100, 1000, 700);
        let wrapped = cascade(&placement_at(0, 0, 1.0), &at_right, 1.0, &[primary()]);
        assert_eq!(wrapped.position, Some((0, 0)));
        let at_bottom = rect(100, 320, 1000, 700);
        let wrapped = cascade(&placement_at(0, 0, 1.0), &at_bottom, 1.0, &[primary()]);
        assert_eq!(wrapped.position, Some((0, 0)));
        // Exactly touching the edge still fits.
        let touching = rect(896, 316, 1000, 700);
        let fits = cascade(&placement_at(0, 0, 1.0), &touching, 1.0, &[primary()]);
        assert_eq!(fits.position, Some((920, 340)));
    }

    #[test]
    fn a_maximized_placement_is_not_cascaded() {
        let mut maximized = placement_at(5, 6, 1.0);
        maximized.maximized = true;
        let result = cascade(&maximized, &rect(100, 100, 1000, 700), 1.0, &[primary()]);
        assert_eq!(result, maximized);
    }

    fn sample(at: Instant, x: i32, maximized: bool) -> WindowSample {
        WindowSample {
            outer: Some(rect(x, 100, 1000, 700)),
            inner: Size {
                width: 970.0,
                height: 660.0,
            },
            scale: 1.0,
            maximized,
            at,
        }
    }

    fn ms(base: Instant, millis: u64) -> Instant {
        base + Duration::from_millis(millis)
    }

    #[test]
    fn a_drag_saves_once_one_second_after_the_last_move() {
        let base = Instant::now();
        let mut tracker = WindowTracker::settled(saved_at(100, 100));
        let mut saved_during_drag = 0;
        for step in 1..=50 {
            let at = ms(base, step * 16);
            tracker.observe(&sample(
                at,
                100 + i32::try_from(step).unwrap_or(0) * 4,
                false,
            ));
            if tracker.take_due(at).is_some() {
                saved_during_drag += 1;
            }
        }
        assert_eq!(saved_during_drag, 0);
        let last = 50 * 16;
        assert_eq!(tracker.take_due(ms(base, last + 999)), None);
        assert_eq!(
            tracker.time_until_due(ms(base, last + 400)),
            Some(Duration::from_millis(600))
        );
        let saved = tracker.take_due(ms(base, last + 1000)).unwrap();
        assert_eq!(saved.x, 300);
        assert_eq!(tracker.take_due(ms(base, last + 5000)), None);
        assert_eq!(tracker.time_until_due(ms(base, last + 5000)), None);
    }

    #[test]
    fn steady_frames_do_not_delay_the_save() {
        let base = Instant::now();
        let mut tracker = WindowTracker::settled(saved_at(100, 100));
        tracker.observe(&sample(base, 200, false));
        tracker.observe(&sample(ms(base, 500), 200, false));
        tracker.observe(&sample(ms(base, 900), 200, false));
        assert!(tracker.take_due(ms(base, 1000)).is_some());
    }

    #[test]
    fn maximize_keeps_the_normal_rectangle() {
        let base = Instant::now();
        let mut tracker = WindowTracker::settled(saved_at(100, 100));
        tracker.observe(&sample(base, 250, false));
        let mut full = sample(ms(base, 100), 0, true);
        full.outer = Some(rect(0, 0, 1920, 1040));
        full.inner = Size {
            width: 1920.0,
            height: 1000.0,
        };
        tracker.observe(&full);
        let saved = tracker.take_due(ms(base, 1100)).unwrap();
        assert!(saved.maximized);
        assert_eq!((saved.x, saved.outer_width), (250, 1000));
        assert_eq!(saved.width, 970.0);
    }

    #[test]
    fn minimize_is_not_a_change() {
        let base = Instant::now();
        let mut tracker = WindowTracker::settled(saved_at(100, 100));
        let mut minimized = sample(base, 0, false);
        minimized.outer = None;
        tracker.observe(&minimized);
        assert_eq!(tracker.take_due(ms(base, 5000)), None);
        assert_eq!(tracker.take_on_close(), None);
    }

    #[test]
    fn close_saves_at_once_and_only_once() {
        let base = Instant::now();
        let mut tracker = WindowTracker::settled(saved_at(100, 100));
        tracker.observe(&sample(base, 400, false));
        assert_eq!(tracker.take_on_close().map(|saved| saved.x), Some(400));
        assert_eq!(tracker.take_on_close(), None);
    }

    #[test]
    fn an_untouched_cascaded_window_saves_nothing_on_close() {
        let base = Instant::now();
        // The cascade asked for 124; on a monitor of another scale the first frames are
        // elsewhere until the position correction lands.
        let mut tracker = WindowTracker::new(saved_at(124, 124));
        tracker.observe(&sample(base, 300, false));
        tracker.observe(&sample(ms(base, 16), 300, false));
        assert_eq!(tracker.take_due(ms(base, 1500)), None);
        tracker.observe(&sample(ms(base, 32), 125, false));
        tracker.observe(&sample(ms(base, 48), 125, false));
        assert_eq!(tracker.take_due(ms(base, 5000)), None);
        assert_eq!(tracker.take_on_close(), None);
    }

    #[test]
    fn a_window_that_never_reaches_its_place_settles_after_ten_frames() {
        let base = Instant::now();
        let mut tracker = WindowTracker::new(saved_at(124, 124));
        for frame in 0..10 {
            tracker.observe(&sample(ms(base, frame * 16), 300, false));
        }
        // The tenth frame counted as the opened layout, so this is no change.
        assert_eq!(tracker.take_on_close(), None);
        tracker.observe(&sample(ms(base, 200), 400, false));
        assert_eq!(tracker.take_on_close().map(|saved| saved.x), Some(400));
    }

    #[test]
    fn a_window_opened_maximized_settles_when_it_is_maximized() {
        let base = Instant::now();
        let mut opened = saved_at(124, 124);
        opened.maximized = true;
        let mut tracker = WindowTracker::new(opened);
        // The first frame is at the normal place but not yet maximized: not settled.
        tracker.observe(&sample(base, 124, false));
        tracker.observe(&sample(ms(base, 16), 0, true));
        assert_eq!(tracker.take_due(ms(base, 5000)), None);
        assert_eq!(tracker.take_on_close(), None);
    }

    #[test]
    fn extreme_values_from_the_file_do_not_overflow() {
        let low = saved_at(i32::MIN, i32::MIN);
        let high = saved_at(i32::MAX, i32::MAX);
        assert!(differs(&low, &high));
        assert!(!differs(&low, &low));
        let mut tracker = WindowTracker::settled(low);
        tracker.observe(&sample(Instant::now(), i32::MAX, false));
        assert!(tracker.take_on_close().is_some());
    }

    #[test]
    fn moving_back_to_where_it_opened_is_not_a_change() {
        let base = Instant::now();
        let mut tracker = WindowTracker::settled(saved_at(100, 100));
        tracker.observe(&sample(base, 300, false));
        tracker.observe(&sample(ms(base, 50), 100, false));
        assert_eq!(tracker.take_due(ms(base, 5000)), None);
        assert_eq!(tracker.take_on_close(), None);
    }

    #[test]
    fn the_saver_writes_the_newest_layout() {
        let folder = TempFolder::new("newest");
        let path = folder.0.join("windows.toml");
        let saver = LayoutSaver::new(path.clone());
        for step in 0..50 {
            saver.save(WindowLayout {
                main: Some(saved_at(step, 0)),
                sftp: None,
            });
        }
        drop(saver);
        let read = read_layout(Some(&path), &MINIMUMS);
        assert_eq!(read.error, None);
        assert_eq!(read.layout.main.map(|saved| saved.x), Some(49));
    }

    #[test]
    fn dropping_the_saver_writes_what_is_pending() {
        let folder = TempFolder::new("drop");
        let path = folder.0.join("sub").join("windows.toml");
        let saver = LayoutSaver::new(path.clone());
        saver.save(WindowLayout {
            main: None,
            sftp: Some(roomy(7, 8)),
        });
        drop(saver);
        let read = read_layout(Some(&path), &MINIMUMS);
        assert_eq!(read.layout.sftp, Some(roomy(7, 8)));
        assert!(!path.with_extension("toml.tmp").exists());
    }

    #[test]
    fn a_failed_write_is_reported_once() {
        let folder = TempFolder::new("failed");
        // The "folder" of the file is a file, so every write fails.
        let blocker = folder.0.join("blocker");
        std::fs::write(&blocker, "x").unwrap();
        let path = blocker.join("windows.toml");
        let saver = LayoutSaver::new(path.clone());
        let layout = WindowLayout {
            main: Some(saved_at(1, 1)),
            sftp: None,
        };
        saver.save(layout);
        let first = wait_for_error(&saver).unwrap();
        assert!(
            first.starts_with(&format!("{}: ", path.display())),
            "{first}"
        );
        saver.save(layout);
        saver.save(layout);
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(saver.take_error(), None);
    }

    fn wait_for_error(saver: &LayoutSaver) -> Option<String> {
        for _ in 0..200 {
            if let Some(error) = saver.take_error() {
                return Some(error);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        None
    }
}
