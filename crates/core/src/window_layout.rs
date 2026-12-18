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

mod placement;
mod saving;

pub use placement::*;
pub use saving::*;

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

/// The narrowest a Name or Login column of the host lists can be, in points.
pub const HOST_COLUMN_MIN_WIDTH: f32 = 80.0;

/// The widest a Name or Login column of the host lists is read from the file, in points.
pub const HOST_COLUMN_MAX_WIDTH: f32 = 2000.0;

/// The widths the user gave the columns of the host lists on the Hosts page (the `[hosts]`
/// table). Both cards share them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HostColumns {
    /// The Name column, in points.
    pub name_width: f32,
    /// The Login column, in points.
    pub login_width: f32,
}

impl Default for HostColumns {
    fn default() -> HostColumns {
        HostColumns {
            name_width: 136.0,
            login_width: 124.0,
        }
    }
}

/// The default height of the bottom panel (Queue and Log) of an SFTP window, in points.
pub const SFTP_BOTTOM_DEFAULT_HEIGHT: f32 = 172.0;

/// The lowest height of the bottom panel read from the file, in points.
pub const SFTP_BOTTOM_MIN_HEIGHT: f32 = 60.0;

/// The highest height of the bottom panel read from the file, in points.
pub const SFTP_BOTTOM_MAX_HEIGHT: f32 = 4000.0;

/// What the user set in the SFTP windows (the `[sftp_panel]` table). All windows share it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SftpPanel {
    /// The height of the bottom panel with its border, in points.
    pub bottom_height: f32,
}

impl Default for SftpPanel {
    fn default() -> SftpPanel {
        SftpPanel {
            bottom_height: SFTP_BOTTOM_DEFAULT_HEIGHT,
        }
    }
}

/// What the file holds.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct WindowLayout {
    /// The `[main]` entry.
    pub main: Option<SavedWindow>,
    /// The `[sftp]` entry.
    pub sftp: Option<SavedWindow>,
    /// The `[hosts]` table: the column widths of the host lists.
    pub hosts: HostColumns,
    /// The `[sftp_panel]` table: the height of the SFTP windows' bottom panel.
    pub sftp_panel: SftpPanel,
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
    /// @return the header line, one table per entry, the `[hosts]` and the `[sftp_panel]` table.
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
        text.push_str(&format!(
            "\n[hosts]\nname_width = {:?}\nlogin_width = {:?}\n",
            self.hosts.name_width, self.hosts.login_width,
        ));
        text.push_str(&format!(
            "\n[sftp_panel]\nbottom_height = {:?}\n",
            self.sftp_panel.bottom_height,
        ));
        text
    }

    /// Reads the text of the file. A window table that is missing or wrong gives None for that
    /// kind only; a missing or wrong `[hosts]` value gives that value's default; unknown tables
    /// and keys are ignored.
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
            hosts: read_host_columns(root.get("hosts")),
            sftp_panel: read_sftp_panel(root.get("sftp_panel")),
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

/// Reads the `[hosts]` table.
///
/// @param value the table's value, or None when the file has no such table.
/// @return the widths; a width that is missing, not a number, not finite or below
///   [`HOST_COLUMN_MIN_WIDTH`] is its default, one above [`HOST_COLUMN_MAX_WIDTH`] is held there.
fn read_host_columns(value: Option<&toml::Value>) -> HostColumns {
    let defaults = HostColumns::default();
    let Some(table) = value.and_then(toml::Value::as_table) else {
        return defaults;
    };
    let width = |key: &str, default: f32| match number(table, key) {
        Some(width) if width >= f64::from(HOST_COLUMN_MIN_WIDTH) => {
            to_points(width.min(f64::from(HOST_COLUMN_MAX_WIDTH)))
        }
        _ => default,
    };
    HostColumns {
        name_width: width("name_width", defaults.name_width),
        login_width: width("login_width", defaults.login_width),
    }
}

/// Reads the `[sftp_panel]` table.
///
/// @param value the table's value, or None when the file has no such table.
/// @return the panel; a height that is missing, not a number, not finite or outside
///   [`SFTP_BOTTOM_MIN_HEIGHT`] to [`SFTP_BOTTOM_MAX_HEIGHT`] is the default.
fn read_sftp_panel(value: Option<&toml::Value>) -> SftpPanel {
    let bottom_height = value
        .and_then(toml::Value::as_table)
        .and_then(|table| number(table, "bottom_height"))
        .filter(|height| {
            (f64::from(SFTP_BOTTOM_MIN_HEIGHT)..=f64::from(SFTP_BOTTOM_MAX_HEIGHT)).contains(height)
        })
        .map_or(SFTP_BOTTOM_DEFAULT_HEIGHT, to_points);
    SftpPanel { bottom_height }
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

#[cfg(test)]
mod tests;
