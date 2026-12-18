//! Window positions in the app: measures the windows (egui's `ViewportInfo`) and the monitors,
//! hands both to core's rules (`penssh_core::window_layout`) and sends egui the resulting
//! `ViewportCommand`s. Draws nothing. See "Window positions" in `docs/spec.md`.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use eframe::egui;
use penssh_core::window_layout::{
    HostColumns, LayoutSaver, Monitor, Placement, Rect, SavedWindow, Size, WindowKind,
    WindowLayout, WindowMinimums, WindowSample, WindowTracker, cascade, place, read_layout,
    scale_pixels,
};

use crate::main_window::Banner;
use crate::win::monitors;

/// How far (in pixels) the opened window may be from its placement before the first frame moves
/// it there.
const POSITION_TOLERANCE: i64 = 2;

/// Turns a size of `main.rs` into core's size.
///
/// @param points the width and height in points.
/// @return the size.
fn size_from(points: [f32; 2]) -> Size {
    Size {
        width: points[0],
        height: points[1],
    }
}

/// The smallest inner sizes of the windows, which are also their default sizes.
///
/// @return the main and SFTP window minimums.
pub fn minimums() -> WindowMinimums {
    WindowMinimums {
        main: size_from(crate::MAIN_WINDOW_SIZE),
        sftp: size_from(crate::SFTP_WINDOW_SIZE),
    }
}

/// What `main()` reads before the main window exists.
pub struct LayoutStart {
    /// The file's entries (empty when it was missing or broken).
    pub layout: WindowLayout,
    /// Why the file could not be read, for the banner.
    pub read_error: Option<String>,
    /// The file, or None when `LOCALAPPDATA` is not set (then nothing is saved).
    pub path: Option<PathBuf>,
    /// Where the main window opens.
    pub main: Placement,
}

impl LayoutStart {
    /// Makes the process DPI aware, then reads the file and the monitors and places the main
    /// window. Call once, before the main window is created.
    ///
    /// @return the layout and the main window's placement.
    pub fn read() -> LayoutStart {
        monitors::make_dpi_aware();
        let path = penssh_core::paths::window_layout_file();
        let read = read_layout(path.as_deref(), &minimums());
        let monitors = monitors::monitors();
        let minimum = minimums().main;
        let main = place(read.layout.main.as_ref(), &monitors, minimum, minimum);
        LayoutStart {
            layout: read.layout,
            read_error: read.error,
            path,
            main,
        }
    }
}

/// The banner shown when the file could not be read.
///
/// @param error `<path>: <reason>.` from core.
/// @return the banner.
pub fn read_error_banner(error: &str) -> Banner {
    Banner {
        title: "Window positions could not be read.".to_owned(),
        detail: format!(
            "{error} PenSSH uses the default positions and writes a new file when a window moves."
        ),
    }
}

/// The banner shown the first time the file could not be written in a run.
///
/// @param error `<path>: <reason>` from core.
/// @return the banner.
pub fn save_error_banner(error: &str) -> Banner {
    Banner {
        title: "Window positions could not be saved.".to_owned(),
        detail: error.to_owned(),
    }
}

/// Puts a placement into a window's builder: the position (when known) and the inner size. The
/// maximized state is sent on the first frame instead, because a position clears it.
///
/// @param builder the window's builder.
/// @param placement where the window opens.
/// @param zoom egui's zoom factor (1 unless the user zoomed); builder values are in zoomed
///   points.
/// @return the builder.
pub fn placed_builder(
    builder: egui::ViewportBuilder,
    placement: &Placement,
    zoom: f32,
) -> egui::ViewportBuilder {
    let builder = builder.with_inner_size([
        placement.inner_size.width / zoom,
        placement.inner_size.height / zoom,
    ]);
    match placement.position {
        Some((x, y)) => {
            let pixels_per_point = placement.scale * zoom;
            builder.with_position([
                pixel_to_float(x) / pixels_per_point,
                pixel_to_float(y) / pixels_per_point,
            ])
        }
        None => builder,
    }
}

/// A pixel coordinate as a float, for egui.
///
/// @param pixels the coordinate.
/// @return the same number as an `f32` (exact for any screen coordinate).
fn pixel_to_float(pixels: i32) -> f32 {
    // Screen coordinates stay far below 2^24, where f32 is exact.
    pixels as f32
}

/// Turns what egui knows about a window into core's sample.
///
/// @param info the window's `ViewportInfo`.
/// @param zoom egui's zoom factor; egui's rectangles are in zoomed points.
/// @param at when the sample is taken.
/// @return the sample: the outer rectangle in physical pixels (None while minimized), the inner
///   size in unzoomed points, the scale and the maximized state. None while egui does not know
///   the window's scale or rectangles yet.
pub fn sample_from_info(info: &egui::ViewportInfo, zoom: f32, at: Instant) -> Option<WindowSample> {
    let scale = info.native_pixels_per_point?;
    let maximized = info.maximized.unwrap_or(false);
    if info.minimized.unwrap_or(false) {
        return Some(WindowSample {
            outer: None,
            inner: Size {
                width: 0.0,
                height: 0.0,
            },
            scale,
            maximized,
            at,
        });
    }
    let outer = info.outer_rect?;
    let inner = info.inner_rect?;
    let pixels_per_point = scale * zoom;
    let left = scale_pixels(outer.min.x, pixels_per_point);
    let top = scale_pixels(outer.min.y, pixels_per_point);
    let right = scale_pixels(outer.max.x, pixels_per_point);
    let bottom = scale_pixels(outer.max.y, pixels_per_point);
    Some(WindowSample {
        outer: Some(Rect {
            x: left,
            y: top,
            width: right.saturating_sub(left),
            height: bottom.saturating_sub(top),
        }),
        inner: Size {
            width: inner.width() * zoom,
            height: inner.height() * zoom,
        },
        scale,
        maximized,
        at,
    })
}

/// A sample as an entry, for a window whose placement had no position.
///
/// @param sample the sample.
/// @return the entry, or None while the window is minimized.
fn saved_from_sample(sample: &WindowSample) -> Option<SavedWindow> {
    let outer = sample.outer?;
    Some(SavedWindow {
        x: outer.x,
        y: outer.y,
        outer_width: outer.width,
        outer_height: outer.height,
        width: sample.inner.width,
        height: sample.inner.height,
        scale: sample.scale,
        maximized: sample.maximized,
    })
}

/// One open window: where it was placed, the first-frame correction, and its tracker.
#[derive(Debug, Clone)]
pub struct PlacedWindow {
    /// Where the window was placed when it opened.
    placement: Placement,
    /// Follows the window; None until the first sample when the placement had no position.
    tracker: Option<WindowTracker>,
    /// The first-frame position check and maximize are done.
    corrected: bool,
    /// The newest sample.
    last: Option<WindowSample>,
}

impl PlacedWindow {
    /// Starts following a window that is opening.
    ///
    /// @param placement where it opens.
    /// @return the window's state.
    pub fn new(placement: Placement) -> PlacedWindow {
        PlacedWindow {
            placement,
            tracker: placement.to_saved().map(WindowTracker::new),
            corrected: false,
            last: None,
        }
    }

    /// The placement the window opened with.
    ///
    /// @return the placement.
    #[cfg(test)]
    pub fn placement(&self) -> &Placement {
        &self.placement
    }

    /// Handles one frame of the window. Call it from inside the window's viewport, every frame
    /// from the first. On the first frame with a position it moves the window onto its placement
    /// when Windows put it elsewhere, and maximizes it when the placement says so. While a change
    /// waits to be saved it asks for a repaint when the wait is over.
    ///
    /// @param ctx the egui context, inside the window's viewport.
    /// @param now the time.
    /// @return the layout to save now, if any.
    pub fn frame(&mut self, ctx: &egui::Context, now: Instant) -> Option<SavedWindow> {
        let zoom = ctx.zoom_factor();
        let sample = ctx.input(|input| sample_from_info(input.viewport(), zoom, now))?;
        if !self.corrected {
            self.correct(ctx, &sample, zoom);
        }
        let (due, wait) = self.observe(sample, now);
        if let Some(wait) = wait {
            // Each window has a viewport of its own: the repaint is for the window being followed.
            ctx.request_repaint_after(wait);
        }
        due
    }

    /// Follows a window that egui does not draw (minimized or covered), from the main window's
    /// frame, so its layout and its minimized state stay known. Changes nothing on the window.
    ///
    /// @param info the window's viewport info, as the main window's frame sees it.
    /// @param zoom egui's zoom factor.
    /// @param now the time.
    /// @return the layout to save now, if any, and how long until a waiting change is due.
    pub fn follow_undrawn(
        &mut self,
        info: &egui::ViewportInfo,
        zoom: f32,
        now: Instant,
    ) -> (Option<SavedWindow>, Option<Duration>) {
        match sample_from_info(info, zoom, now) {
            Some(sample) => self.observe(sample, now),
            None => (None, None),
        }
    }

    /// Takes a new sample of the window.
    ///
    /// @param sample the sample.
    /// @param now the time.
    /// @return the layout to save now, if any, and how long until a waiting change is due.
    fn observe(
        &mut self,
        sample: WindowSample,
        now: Instant,
    ) -> (Option<SavedWindow>, Option<Duration>) {
        if self.tracker.is_none() {
            self.tracker = saved_from_sample(&sample).map(WindowTracker::new);
        }
        self.last = Some(sample);
        let Some(tracker) = self.tracker.as_mut() else {
            return (None, None);
        };
        tracker.observe(&sample);
        (tracker.take_due(now), tracker.time_until_due(now))
    }

    /// The first-frame corrections: the position check, then maximize.
    ///
    /// @param ctx the egui context, inside the window's viewport.
    /// @param sample the first sample.
    /// @param zoom egui's zoom factor.
    fn correct(&mut self, ctx: &egui::Context, sample: &WindowSample, zoom: f32) {
        let Some(outer) = sample.outer else {
            // Minimized at once: try again on the next frame with a position.
            return;
        };
        self.corrected = true;
        let commands = first_frame_commands(&self.placement, &outer, sample.scale * zoom);
        for command in commands {
            ctx.send_viewport_cmd(command);
        }
    }

    /// The layout to save as the window closes: only when the user changed it since it opened or
    /// was last saved.
    ///
    /// @return the layout, or None.
    pub fn on_close(&mut self) -> Option<SavedWindow> {
        self.tracker.as_mut()?.take_on_close()
    }

    /// Where the window is now, for the cascade of a new SFTP window.
    ///
    /// @return the outer rectangle in pixels and the scale, or None while the window is
    ///   maximized, minimized or not measured yet.
    pub fn normal_rect(&self) -> Option<(Rect, f32)> {
        let last = self.last?;
        if last.maximized {
            return None;
        }
        last.outer.map(|outer| (outer, last.scale))
    }
}

/// The commands that put a newly opened window onto its placement.
///
/// @param placement where the window should be.
/// @param outer where the window is, outer rectangle in pixels.
/// @param pixels_per_point the window's pixels per (zoomed) point.
/// @return `OuterPosition` when the window is more than 2 px off, then `Maximized(true)` when the
///   placement is maximized.
fn first_frame_commands(
    placement: &Placement,
    outer: &Rect,
    pixels_per_point: f32,
) -> Vec<egui::ViewportCommand> {
    let mut commands = Vec::new();
    if let Some((x, y)) = placement.position {
        let off_x = (i64::from(outer.x) - i64::from(x)).abs() > POSITION_TOLERANCE;
        let off_y = (i64::from(outer.y) - i64::from(y)).abs() > POSITION_TOLERANCE;
        if off_x || off_y {
            commands.push(egui::ViewportCommand::OuterPosition(egui::pos2(
                pixel_to_float(x) / pixels_per_point,
                pixel_to_float(y) / pixels_per_point,
            )));
        }
    }
    if placement.maximized {
        commands.push(egui::ViewportCommand::Maximized(true));
    }
    commands
}

/// The file's entries and the thread that writes them.
pub struct WindowPlaces {
    /// What the file holds now (as written or about to be).
    layout: WindowLayout,
    /// Writes the file; None for the fixtures, without `LOCALAPPDATA`, or after the last frame.
    saver: Option<LayoutSaver>,
    /// Whether new windows ask Windows for the monitors (not for the fixtures, so previews and
    /// tests do not depend on the screens).
    read_monitors: bool,
    /// Every layout handed to the writer, kept for tests because the fixtures have no writer.
    #[cfg(test)]
    recorded: Vec<WindowLayout>,
}

impl WindowPlaces {
    /// The places of the design preview and the tests: nothing is read or written, and windows
    /// open where Windows puts them.
    ///
    /// @return the places.
    #[cfg(any(test, feature = "design-preview"))]
    pub fn fixed() -> WindowPlaces {
        WindowPlaces {
            layout: WindowLayout::default(),
            saver: None,
            read_monitors: false,
            #[cfg(test)]
            recorded: Vec::new(),
        }
    }

    /// The places read at start, written to the file from now on.
    ///
    /// @param layout the file's entries.
    /// @param path the file, or None when nothing is written.
    /// @return the places.
    pub fn new(layout: WindowLayout, path: Option<PathBuf>) -> WindowPlaces {
        WindowPlaces {
            layout,
            saver: path.map(LayoutSaver::new),
            read_monitors: true,
            #[cfg(test)]
            recorded: Vec::new(),
        }
    }

    /// Whether changes are written to a file.
    ///
    /// @return true when a writer runs.
    #[cfg(test)]
    pub fn saves(&self) -> bool {
        self.saver.is_some()
    }

    /// The entries now (tests).
    ///
    /// @return the layout.
    #[cfg(test)]
    pub fn layout(&self) -> WindowLayout {
        self.layout
    }

    /// Records a window's new layout and hands the whole file to the writer.
    ///
    /// @param kind the kind of window.
    /// @param window its layout.
    pub fn store(&mut self, kind: WindowKind, window: SavedWindow) {
        self.layout.set(kind, window);
        self.save();
    }

    /// The height of the SFTP windows' bottom panel now.
    ///
    /// @return the height in points.
    pub fn sftp_bottom_height(&self) -> f32 {
        self.layout.sftp_panel.bottom_height
    }

    /// Records the SFTP windows' bottom panel height and hands the whole file to the writer.
    ///
    /// @param height the height in points.
    pub fn store_sftp_bottom_height(&mut self, height: f32) {
        self.layout.sftp_panel.bottom_height = height;
        self.save();
    }

    /// Records the host list column widths and hands the whole file to the writer.
    ///
    /// @param hosts the widths.
    pub fn store_hosts(&mut self, hosts: HostColumns) {
        self.layout.hosts = hosts;
        self.save();
    }

    /// Hands the layout to the writer; the fixtures have none, so tests read what would be
    /// written from `saved_layouts`.
    fn save(&mut self) {
        #[cfg(test)]
        self.recorded.push(self.layout);
        if let Some(saver) = self.saver.as_ref() {
            saver.save(self.layout);
        }
    }

    /// The layouts handed to the writer so far (tests).
    ///
    /// @return the layouts, oldest first.
    #[cfg(test)]
    pub fn saved_layouts(&self) -> &[WindowLayout] {
        &self.recorded
    }

    /// The first write error of this run, once.
    ///
    /// @return the banner to show, or None.
    pub fn take_save_error(&self) -> Option<Banner> {
        let error = self.saver.as_ref()?.take_error()?;
        Some(save_error_banner(&error))
    }

    /// Works out where a new SFTP window opens.
    ///
    /// @param newest_open the newest open SFTP window that is neither maximized nor minimized:
    ///   its outer rectangle and scale.
    /// @return the placement, cascaded from that window when there is one.
    pub fn place_sftp(&self, newest_open: Option<(Rect, f32)>) -> Placement {
        let monitors: Vec<Monitor> = if self.read_monitors {
            monitors::monitors()
        } else {
            Vec::new()
        };
        let minimum = minimums().sftp;
        let placement = place(self.layout.sftp.as_ref(), &monitors, minimum, minimum);
        match newest_open {
            Some((rect, scale)) => cascade(&placement, &rect, scale, &monitors),
            None => placement,
        }
    }

    /// Writes what is still pending and stops the writer. Called after the last frame.
    pub fn finish(&mut self) {
        // Dropping the saver writes the pending layout and joins its thread.
        self.saver = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A window's info as egui-winit fills it.
    ///
    /// @param outer the outer rectangle in points.
    /// @param inner the inner rectangle in points.
    /// @param scale native pixels per point.
    /// @return the info.
    fn info(outer: egui::Rect, inner: egui::Rect, scale: f32) -> egui::ViewportInfo {
        egui::ViewportInfo {
            native_pixels_per_point: Some(scale),
            outer_rect: Some(outer),
            inner_rect: Some(inner),
            minimized: Some(false),
            maximized: Some(false),
            ..Default::default()
        }
    }

    /// A rectangle in points.
    ///
    /// @param x the left edge.
    /// @param y the top edge.
    /// @param width the width.
    /// @param height the height.
    /// @return the rectangle.
    fn rect(x: f32, y: f32, width: f32, height: f32) -> egui::Rect {
        egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(width, height))
    }

    #[test]
    fn a_sample_turns_points_into_pixels_with_the_scale() {
        let at = Instant::now();
        let info = info(
            rect(200.0, 100.0, 1116.0, 679.0),
            rect(208.0, 131.0, 1100.0, 640.0),
            1.5,
        );
        let sample = sample_from_info(&info, 1.0, at).expect("a sample");
        assert_eq!(
            sample.outer,
            Some(Rect {
                x: 300,
                y: 150,
                width: 1674,
                height: 1019,
            })
        );
        assert_eq!(
            sample.inner,
            Size {
                width: 1100.0,
                height: 640.0,
            }
        );
        assert!((sample.scale - 1.5).abs() < f32::EPSILON);
        assert!(!sample.maximized);
        assert_eq!(sample.at, at);
    }

    #[test]
    fn a_sample_undoes_the_zoom() {
        // Zoomed in twice: egui's points are half as many, each twice as large.
        let info = info(
            rect(100.0, 50.0, 558.0, 339.5),
            rect(104.0, 65.5, 550.0, 320.0),
            1.0,
        );
        let sample = sample_from_info(&info, 2.0, Instant::now()).expect("a sample");
        assert_eq!(
            sample.outer,
            Some(Rect {
                x: 200,
                y: 100,
                width: 1116,
                height: 679,
            })
        );
        assert_eq!(
            sample.inner,
            Size {
                width: 1100.0,
                height: 640.0,
            }
        );
    }

    #[test]
    fn a_minimized_window_gives_no_rectangle() {
        let info = egui::ViewportInfo {
            native_pixels_per_point: Some(1.25),
            outer_rect: None,
            inner_rect: None,
            minimized: Some(true),
            maximized: Some(false),
            ..Default::default()
        };
        let sample = sample_from_info(&info, 1.0, Instant::now()).expect("a sample");
        assert_eq!(sample.outer, None);
        assert!((sample.scale - 1.25).abs() < f32::EPSILON);
    }

    #[test]
    fn a_maximized_window_says_so() {
        let mut info = info(
            rect(-5.0, -5.0, 1930.0, 1050.0),
            rect(0.0, 23.0, 1920.0, 1017.0),
            1.0,
        );
        info.maximized = Some(true);
        let sample = sample_from_info(&info, 1.0, Instant::now()).expect("a sample");
        assert!(sample.maximized);
    }

    #[test]
    fn no_sample_before_egui_knows_the_window() {
        let info = egui::ViewportInfo::default();
        assert_eq!(sample_from_info(&info, 1.0, Instant::now()), None);
    }

    /// An SFTP window placement on a monitor of scale 1.5.
    ///
    /// @param position the outer top-left, or None.
    /// @param maximized whether it opens maximized.
    /// @return the placement.
    fn placement(position: Option<(i32, i32)>, maximized: bool) -> Placement {
        Placement {
            position,
            outer_size: (1674, 1019),
            inner_size: Size {
                width: 1100.0,
                height: 640.0,
            },
            scale: 1.5,
            maximized,
        }
    }

    /// The outer rectangle of that window at a position.
    ///
    /// @param x the left edge in pixels.
    /// @param y the top edge in pixels.
    /// @return the rectangle.
    fn outer_at(x: i32, y: i32) -> Rect {
        Rect {
            x,
            y,
            width: 1674,
            height: 1019,
        }
    }

    #[test]
    fn the_first_frame_leaves_a_window_that_opened_in_place() {
        let commands = first_frame_commands(
            &placement(Some((300, 150)), false),
            &outer_at(302, 148),
            1.5,
        );
        assert!(commands.is_empty());
    }

    #[test]
    fn the_first_frame_moves_a_window_that_opened_elsewhere() {
        let commands = first_frame_commands(
            &placement(Some((300, 150)), false),
            &outer_at(200, 100),
            1.5,
        );
        assert_eq!(
            commands,
            vec![egui::ViewportCommand::OuterPosition(egui::pos2(
                200.0, 100.0
            ))]
        );
    }

    #[test]
    fn the_first_frame_maximizes_after_the_position() {
        let commands =
            first_frame_commands(&placement(Some((300, 150)), true), &outer_at(0, 0), 1.0);
        assert_eq!(
            commands,
            vec![
                egui::ViewportCommand::OuterPosition(egui::pos2(300.0, 150.0)),
                egui::ViewportCommand::Maximized(true),
            ]
        );
    }

    #[test]
    fn the_first_frame_without_a_position_moves_nothing() {
        let commands = first_frame_commands(&placement(None, false), &outer_at(0, 0), 1.0);
        assert!(commands.is_empty());
    }

    #[test]
    fn the_builder_gets_the_position_in_points_of_the_target_monitor() {
        let builder = placed_builder(
            egui::ViewportBuilder::default(),
            &placement(Some((300, 150)), false),
            1.0,
        );
        assert_eq!(builder.position, Some(egui::pos2(200.0, 100.0)));
        assert_eq!(builder.inner_size, Some(egui::vec2(1100.0, 640.0)));
        assert_eq!(builder.maximized, None);
    }

    #[test]
    fn the_builder_leaves_an_unknown_position_to_windows() {
        let builder = placed_builder(
            egui::ViewportBuilder::default(),
            &placement(None, false),
            1.0,
        );
        assert_eq!(builder.position, None);
    }

    #[test]
    fn the_fixture_places_save_nothing_and_ignore_the_monitors() {
        let places = WindowPlaces::fixed();
        assert!(!places.saves());
        // No monitor list and nothing saved: Windows chooses, at the default size.
        let first = places.place_sftp(None);
        assert_eq!(first.position, None);
        assert_eq!(first.inner_size, minimums().sftp);
        assert!(!first.maximized);
    }

    #[test]
    fn the_banners_have_the_spec_texts() {
        let read = read_error_banner("C:\\x\\windows.toml: expected `=`.");
        assert_eq!(read.title, "Window positions could not be read.");
        assert_eq!(
            read.detail,
            "C:\\x\\windows.toml: expected `=`. PenSSH uses the default positions and writes a new file when a window moves."
        );
        let saved = save_error_banner("C:\\x\\windows.toml: Access is denied. (os error 5)");
        assert_eq!(saved.title, "Window positions could not be saved.");
        assert_eq!(
            saved.detail,
            "C:\\x\\windows.toml: Access is denied. (os error 5)"
        );
    }
}
