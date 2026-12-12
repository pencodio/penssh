//! Placing a window: finding the monitor, fitting the saved rectangle inside it, the default
//! place and the cascade of a new window.

use super::{CASCADE_OFFSET, Monitor, Rect, SavedWindow, Size, TITLE_BAR_HEIGHT, scale_pixels};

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
pub(super) fn best_monitor<'a>(rect: &Rect, monitors: &'a [Monitor]) -> Option<&'a Monitor> {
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
pub(super) fn fit_inside(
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
pub(super) fn clamp_to_i32(value: i64) -> i32 {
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
pub(super) fn place_default(monitors: &[Monitor], minimum: Size, default_size: Size) -> Placement {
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
