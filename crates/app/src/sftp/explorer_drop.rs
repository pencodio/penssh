// Design screens: 2.9.

//! Finding where files dragged in from Explorer are. winit sends no pointer position while files
//! hover a window, so the window reads the pointer with Win32 `GetCursorPos` (physical screen
//! pixels, `crate::win::cursor_position`) and turns it into a point of its own (egui points) with
//! the window's position and scale. Each SFTP window is its own viewport, so each one uses its
//! own position and scale; a window on a second monitor with another DPI works the same way.

use eframe::egui::{Pos2, Rect};

/// Turns a point on the screen, in physical pixels, into a point of a window, in egui points.
///
/// @param screen the point, in physical screen pixels (may be negative on a monitor left of or
///   above the main one).
/// @param inner the window's client area on the screen, in points (egui's
///   `ViewportInfo::inner_rect`: its physical position divided by the scale).
/// @param pixels_per_point the window's scale (1.5 at 150 %).
/// @return the point, relative to the window's top-left corner.
pub fn screen_to_window(screen: (i32, i32), inner: Rect, pixels_per_point: f32) -> Pos2 {
    // Screen coordinates are far below 2^24, so they fit in an f32 exactly.
    let (x, y) = (screen.0 as f32, screen.1 as f32);
    Pos2::new(
        x / pixels_per_point - inner.min.x,
        y / pixels_per_point - inner.min.y,
    )
}

/// Tells whether the pointer is over a pane.
///
/// @param screen the pointer, in physical screen pixels, or None when Windows does not say.
/// @param inner the window's client area on the screen, in points, or None when egui does not
///   know it (a minimised window).
/// @param pixels_per_point the window's scale.
/// @param pane the pane, in window points.
/// @return true when the pointer is inside the pane.
pub fn pointer_over(
    screen: Option<(i32, i32)>,
    inner: Option<Rect>,
    pixels_per_point: f32,
    pane: Rect,
) -> bool {
    match (screen, inner) {
        (Some(screen), Some(inner)) => {
            pane.contains(screen_to_window(screen, inner, pixels_per_point))
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::{pointer_over, screen_to_window};
    use eframe::egui::{Pos2, Rect, Vec2};

    /// The client area of a window whose top-left corner is at a physical pixel, as egui reports
    /// it: in points.
    fn inner_at(left_px: f32, top_px: f32, pixels_per_point: f32) -> Rect {
        Rect::from_min_size(
            Pos2::new(left_px, top_px) / pixels_per_point,
            Vec2::new(1100.0, 640.0),
        )
    }

    #[test]
    fn a_window_at_100_percent_subtracts_its_position() {
        let point = screen_to_window((900, 500), inner_at(100.0, 50.0, 1.0), 1.0);
        assert_eq!(point, Pos2::new(800.0, 450.0));
    }

    #[test]
    fn a_window_at_150_percent_divides_by_its_scale() {
        // 300 physical pixels right of the window's corner are 200 points.
        let point = screen_to_window((1300, 750), inner_at(1000.0, 600.0, 1.5), 1.5);
        assert!((point.x - 200.0).abs() < 0.01, "{point:?}");
        assert!((point.y - 100.0).abs() < 0.01, "{point:?}");
    }

    #[test]
    fn a_window_on_a_monitor_left_of_the_main_one_has_negative_coordinates() {
        // A 125 % monitor left of the main one: x runs from -2400 to -1.
        let point = screen_to_window((-1900, 300), inner_at(-2400.0, 100.0, 1.25), 1.25);
        assert!((point.x - 400.0).abs() < 0.01, "{point:?}");
        assert!((point.y - 160.0).abs() < 0.01, "{point:?}");
    }

    #[test]
    fn the_pane_under_the_pointer_is_found_with_the_windows_own_scale() {
        let remote = Rect::from_min_max(Pos2::new(556.0, 65.0), Pos2::new(1088.0, 444.0));
        let inner = inner_at(1000.0, 600.0, 1.5);
        // 1000 + 700 * 1.5: 700 points into the window, over the remote pane.
        assert!(pointer_over(Some((2050, 1000)), Some(inner), 1.5, remote));
        // 750 physical pixels in are 500 points at 150 % (the local pane), but 750 points at
        // 100 % (the remote pane): the scale decides.
        assert!(!pointer_over(Some((1750, 1000)), Some(inner), 1.5, remote));
        let at_100 = inner_at(1000.0, 600.0, 1.0);
        assert!(pointer_over(Some((1750, 1000)), Some(at_100), 1.0, remote));
        // Outside the window entirely.
        assert!(!pointer_over(Some((100, 100)), Some(inner), 1.5, remote));
    }

    #[test]
    fn without_a_pointer_or_a_window_position_nothing_is_under_it() {
        let remote = Rect::from_min_max(Pos2::new(556.0, 65.0), Pos2::new(1088.0, 444.0));
        assert!(!pointer_over(
            None,
            Some(inner_at(0.0, 0.0, 1.0)),
            1.0,
            remote
        ));
        assert!(!pointer_over(Some((700, 200)), None, 1.0, remote));
        assert!(pointer_over(
            Some((700, 200)),
            Some(inner_at(0.0, 0.0, 1.0)),
            1.0,
            remote
        ));
    }
}
