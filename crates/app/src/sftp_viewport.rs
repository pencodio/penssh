// Design screens: 2.1 to 2.15 (every SFTP screen is drawn in this native window), 2.10 (the
// close of a window with work left).

//! The native window of one SFTP window. Each is a deferred egui viewport, so it repaints on its
//! own: a spinner or a mouse move in one SFTP window no longer redraws the main window and every
//! other SFTP window. The window lives in a shared cell that the viewport draws; what it hands
//! back to the app (actions, layouts to save, the close) goes over a channel, and the app reads
//! it in the main window's next frame.
//!
//! egui gives a minimized or covered window no frames of its own. The app follows such a window
//! from the main window's frames (`follow_undrawn`): its layout, and a close from the taskbar.

use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use eframe::egui;
use penssh_core::agent::Notify;
use penssh_core::window_layout::SavedWindow;

use crate::sftp::window::{SftpAction, SftpWindow};
use crate::window_layout::PlacedWindow;

/// What an SFTP window's own frames hand back to the app.
#[derive(Debug)]
pub enum SftpEvent {
    /// Something the main window does (open a terminal).
    Action(SftpAction),
    /// The window's layout is due to be saved.
    Layout(SavedWindow),
    /// The user set the bottom panel's height: the app saves it for all SFTP windows.
    BottomHeight(f32),
    /// The window closed: the app stops showing it.
    Closed,
}

/// The channel end the windows send their events on, each tagged with its viewport.
pub type EventSender = Sender<(egui::ViewportId, SftpEvent)>;

/// The part the viewport's callback and the app share.
struct Shared {
    /// The window; taken out when the app drops it, so it never outlives the app even while
    /// egui still holds the callback.
    window: Option<SftpWindow>,
    /// Where the window opened, and its tracker.
    place: PlacedWindow,
    /// The title the app last gave egui; a change asks the main window for a frame.
    shown_title: String,
    /// The window let a close through; it draws nothing until the app drops it.
    closed: bool,
    /// The window was shown again to ask about a close from the taskbar, and its taskbar button
    /// flashes; cleared by its next frame of its own.
    shown_to_ask: bool,
}

/// One open SFTP window in its own native window.
pub struct SftpViewport {
    id: egui::ViewportId,
    /// The builder made when the window opened, passed unchanged every frame (only the title
    /// follows the window), so egui never pulls a moved window back.
    builder: egui::ViewportBuilder,
    shared: Arc<Mutex<Shared>>,
}

/// Locks the shared part; a panic in an earlier frame does not stop the window.
///
/// @param shared the shared part.
/// @return the guard.
fn lock(shared: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What wakes an SFTP window when core changed something for it: a repaint of that window only.
///
/// @param ctx the egui context.
/// @param id the window's viewport.
/// @return the wake-up for core.
pub fn window_notify(ctx: egui::Context, id: egui::ViewportId) -> Notify {
    Arc::new(move || ctx.request_repaint_of(id))
}

impl SftpViewport {
    /// Wraps a window that is opening.
    ///
    /// @param id the window's viewport.
    /// @param window the window.
    /// @param builder the native window's settings.
    /// @param place where it opens, and its tracker.
    /// @return the open window.
    pub fn new(
        id: egui::ViewportId,
        window: SftpWindow,
        builder: egui::ViewportBuilder,
        place: PlacedWindow,
    ) -> SftpViewport {
        let shown_title = window.title.clone();
        SftpViewport {
            id,
            builder,
            shared: Arc::new(Mutex::new(Shared {
                window: Some(window),
                place,
                shown_title,
                closed: false,
                shown_to_ask: false,
            })),
        }
    }

    /// The window's viewport.
    ///
    /// @return the id.
    pub fn id(&self) -> egui::ViewportId {
        self.id
    }

    /// The builder the window opened with (tests).
    ///
    /// @return the builder.
    #[cfg(test)]
    pub fn builder(&self) -> &egui::ViewportBuilder {
        &self.builder
    }

    /// Runs something on the window.
    ///
    /// @param work what to run.
    /// @return its result, or None after the window was dropped.
    pub fn with_window<R>(&self, work: impl FnOnce(&mut SftpWindow) -> R) -> Option<R> {
        lock(&self.shared).window.as_mut().map(work)
    }

    /// Runs something on the window's placement and tracker.
    ///
    /// @param work what to run.
    /// @return its result.
    pub fn with_place<R>(&self, work: impl FnOnce(&mut PlacedWindow) -> R) -> R {
        work(&mut lock(&self.shared).place)
    }

    /// Keeps the native window open for this frame of the main window. Call it every frame of
    /// the main window while the window is open: egui closes a viewport that is left out.
    ///
    /// @param ctx the egui context, in the main window's frame.
    /// @param events where the window sends what it hands back.
    pub fn show(&self, ctx: &egui::Context, events: &EventSender) {
        let title = {
            let mut shared = lock(&self.shared);
            if let Some(title) = shared.window.as_ref().map(|window| window.title.clone()) {
                shared.shown_title.clone_from(&title);
            }
            shared.shown_title.clone()
        };
        let builder = self.builder.clone().with_title(title);
        let shared = Arc::clone(&self.shared);
        let events = events.clone();
        let id = self.id;
        ctx.show_viewport_deferred(id, builder, move |ui, _class| {
            draw_window(ui, id, &shared, &events);
        });
    }

    /// Follows the window from a frame of the main window while egui gives it no frames of its
    /// own (minimized or covered): its layout and minimized state, and a close request from the
    /// taskbar. A window with nothing left to do closes; one with work left is shown again, and
    /// its own frame sees the close and asks first (screen 2.10). Does nothing while the window
    /// is drawn. Call it every frame of the main window, also while the main window is minimized.
    /// A window shown again to ask also flashes its taskbar button, once per close: Windows may
    /// keep it behind the window in front.
    ///
    /// @param ctx the egui context, in the main window's frame.
    /// @param events where the window sends what it hands back.
    /// @return true when this frame showed the window again to ask and flashed it.
    pub fn follow_undrawn(&self, ctx: &egui::Context, events: &EventSender) -> bool {
        let id = self.id;
        let Some(info) = ctx.input(|input| input.raw.viewports.get(&id).cloned()) else {
            return false;
        };
        if info.visible() != Some(false) {
            return false;
        }
        let mut flash_title = None;
        let now = Instant::now();
        let time = ctx.input(|input| input.time);
        let mut handed_back = Vec::new();
        {
            let mut guard = lock(&self.shared);
            let shared = &mut *guard;
            if shared.closed {
                return false;
            }
            let Some(window) = shared.window.as_mut() else {
                return false;
            };
            let (due, wait) = shared.place.follow_undrawn(&info, ctx.zoom_factor(), now);
            if let Some(saved) = due {
                handed_back.push(SftpEvent::Layout(saved));
            }
            if let Some(wait) = wait {
                ctx.request_repaint_after_for(wait, egui::ViewportId::ROOT);
            }
            if info.close_requested() {
                window.sync(time);
                if window.may_close_now() {
                    shared.closed = true;
                    if let Some(saved) = shared.place.on_close() {
                        handed_back.push(SftpEvent::Layout(saved));
                    }
                    handed_back.push(SftpEvent::Closed);
                    ctx.send_viewport_cmd_to(id, egui::ViewportCommand::Visible(false));
                } else {
                    // The close stays in the window's input until its next frame.
                    ctx.send_viewport_cmd_to(id, egui::ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd_to(id, egui::ViewportCommand::Focus);
                    if !shared.shown_to_ask {
                        shared.shown_to_ask = true;
                        flash_title = Some(shared.shown_title.clone());
                    }
                }
            }
        }
        for event in handed_back {
            let _ = events.send((id, event));
        }
        match flash_title {
            Some(title) => {
                crate::win::flash_sftp_taskbar(&title);
                true
            }
            None => false,
        }
    }
}

impl Drop for SftpViewport {
    /// Drops the window at once, which ends its task in core, even while egui still holds the
    /// viewport's callback until the end of the frame.
    fn drop(&mut self) {
        let window = lock(&self.shared).window.take();
        drop(window);
    }
}

/// Draws one frame of an SFTP window, inside its own viewport, and sends what it hands back.
///
/// @param ui the viewport's ui.
/// @param id the viewport.
/// @param shared the shared part.
/// @param events where to send what the window hands back.
fn draw_window(
    ui: &mut egui::Ui,
    id: egui::ViewportId,
    shared: &Mutex<Shared>,
    events: &EventSender,
) {
    let mut handed_back = Vec::new();
    let title_changed;
    {
        let mut guard = lock(shared);
        let shared = &mut *guard;
        if shared.closed {
            return;
        }
        shared.shown_to_ask = false;
        let Some(window) = shared.window.as_mut() else {
            return;
        };
        if let Some(saved) = shared.place.frame(ui.ctx(), Instant::now()) {
            handed_back.push(SftpEvent::Layout(saved));
        }
        if let Some(action) = window.show(ui) {
            handed_back.push(SftpEvent::Action(action));
        }
        if let Some(height) = window.take_bottom_height_to_save() {
            handed_back.push(SftpEvent::BottomHeight(height));
        }
        // With work left, the close request is cancelled and the window asks first (screen
        // 2.10). The app drops a closed window, which ends the connection.
        let close_requested = ui.input(|input| input.viewport().close_requested());
        if close_requested && window.allow_close(ui.ctx()) {
            shared.closed = true;
            if let Some(saved) = shared.place.on_close() {
                handed_back.push(SftpEvent::Layout(saved));
            }
            handed_back.push(SftpEvent::Closed);
        }
        title_changed = window.title != shared.shown_title;
    }
    if handed_back.is_empty() && !title_changed {
        return;
    }
    for event in handed_back {
        // The app is gone only while it quits; nothing is left to tell then.
        let _ = events.send((id, event));
    }
    ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::window_layout::WindowPlaces;
    use std::sync::mpsc::channel;

    /// A fixture window in its viewport.
    ///
    /// @param id the viewport.
    /// @return the open window.
    fn fixture_viewport(id: egui::ViewportId) -> SftpViewport {
        let window = SftpWindow::with_fixtures("web-01");
        let builder = egui::ViewportBuilder::default().with_title("web-01");
        let place = PlacedWindow::new(WindowPlaces::fixed().place_sftp(None));
        SftpViewport::new(id, window, builder, place)
    }

    /// Runs one frame of the main window that keeps the windows open.
    ///
    /// @param ctx the egui context.
    /// @param input the frame's input.
    /// @param windows the windows to show.
    /// @param events where they send what they hand back.
    /// @return the frame's output.
    fn main_frame(
        ctx: &egui::Context,
        input: egui::RawInput,
        windows: &[SftpViewport],
        events: &EventSender,
    ) -> egui::FullOutput {
        let mut output = ctx.run_pass(input, |ctx| {
            for window in windows {
                window.show(ctx, events);
            }
        });
        // No painter here: the font textures are not uploaded.
        output.textures_delta.clear();
        output
    }

    #[test]
    fn an_sftp_window_is_a_deferred_viewport_that_repaints_on_its_own() {
        let ctx = egui::Context::default();
        ctx.set_embed_viewports(false);
        let id = egui::ViewportId::from_hash_of("sftp-test");
        let windows = vec![fixture_viewport(id)];
        let (sender, _receiver) = channel();
        let output = main_frame(&ctx, egui::RawInput::default(), &windows, &sender);
        let viewport = output
            .viewport_output
            .get(&id)
            .expect("the window is shown");
        assert!(matches!(viewport.class, egui::ViewportClass::Deferred));
        assert!(viewport.viewport_ui_cb.is_some(), "egui draws it by itself");
        let title = windows
            .first()
            .and_then(|open| open.with_window(|window| window.title.clone()));
        assert_eq!(
            viewport.builder.title, title,
            "the title follows the window"
        );
    }

    #[test]
    fn core_wakes_only_its_own_window() {
        let ctx = egui::Context::default();
        let woken = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&woken);
        ctx.set_request_repaint_callback(move |info| {
            seen.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(info.viewport_id);
        });
        let id = egui::ViewportId::from_hash_of("sftp-test");
        let notify = window_notify(ctx, id);
        notify();
        let woken = woken.lock().unwrap_or_else(PoisonError::into_inner).clone();
        assert!(woken.contains(&id));
        assert!(!woken.contains(&egui::ViewportId::ROOT));
    }

    #[test]
    fn a_window_that_closes_tells_the_app_and_draws_no_more() {
        // Embedded, as in a context without native windows: the callback runs in the frame.
        let ctx = egui::Context::default();
        let id = egui::ViewportId::from_hash_of("sftp-test");
        let windows = vec![fixture_viewport(id)];
        let (sender, receiver) = channel();
        main_frame(&ctx, egui::RawInput::default(), &windows, &sender);
        assert!(receiver.try_recv().is_err(), "nothing to hand back yet");

        let mut input = egui::RawInput::default();
        input
            .viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .events
            .push(egui::ViewportEvent::Close);
        main_frame(&ctx, input, &windows, &sender);
        let closed: Vec<_> = receiver.try_iter().collect();
        assert!(
            closed
                .iter()
                .any(|(from, event)| *from == id && matches!(event, SftpEvent::Closed)),
            "the app hears of the close: {closed:?}"
        );
        // Another frame before the app drops it sends nothing more.
        main_frame(&ctx, egui::RawInput::default(), &windows, &sender);
        assert!(receiver.try_recv().is_err());
    }

    #[test]
    fn dropping_the_window_ends_it_even_while_egui_holds_the_callback() {
        let ctx = egui::Context::default();
        ctx.set_embed_viewports(false);
        let id = egui::ViewportId::from_hash_of("sftp-test");
        let windows = vec![fixture_viewport(id)];
        let shared = windows
            .first()
            .map(|window| Arc::clone(&window.shared))
            .expect("one window");
        let (sender, _receiver) = channel();
        let output = main_frame(&ctx, egui::RawInput::default(), &windows, &sender);
        assert!(
            output.viewport_output.contains_key(&id),
            "egui holds the callback"
        );
        drop(windows);
        assert!(lock(&shared).window.is_none());
    }

    /// The viewport info the main window's frame sees for a window egui does not draw.
    ///
    /// @param minimized true for a minimized window, false for one covered by other windows.
    /// @param close true when the user asked it to close (from the taskbar).
    /// @return the info.
    fn undrawn_info(minimized: bool, close: bool) -> egui::ViewportInfo {
        let outer = egui::Rect::from_min_size(
            egui::Pos2::new(200.0, 120.0),
            egui::Vec2::new(1100.0, 680.0),
        );
        let events = if close {
            vec![egui::ViewportEvent::Close]
        } else {
            Vec::new()
        };
        egui::ViewportInfo {
            native_pixels_per_point: Some(1.0),
            minimized: Some(minimized),
            occluded: Some(!minimized),
            maximized: Some(false),
            outer_rect: Some(outer),
            inner_rect: Some(outer.shrink(8.0)),
            events,
            ..Default::default()
        }
    }

    /// Runs one frame of the main window as the app does: undrawn windows are followed, then all
    /// are kept open. Native windows, so egui draws none of them in this frame.
    ///
    /// @param ctx the egui context.
    /// @param window the window.
    /// @param info its viewport info as the main window sees it.
    /// @param events where it sends what it hands back.
    /// @return the commands the frame sent to the window.
    fn undrawn_frame(
        ctx: &egui::Context,
        window: &SftpViewport,
        info: egui::ViewportInfo,
        events: &EventSender,
    ) -> Vec<egui::ViewportCommand> {
        let mut input = egui::RawInput::default();
        input.viewports.insert(window.id(), info);
        let mut output = ctx.run_pass(input, |ctx| {
            window.follow_undrawn(ctx, events);
            window.show(ctx, events);
        });
        output.textures_delta.clear();
        output
            .viewport_output
            .get(&window.id())
            .map(|viewport| viewport.commands.clone())
            .unwrap_or_default()
    }

    /// A native-window context and a fixture window in it.
    ///
    /// @return the context and the window.
    fn native_window() -> (egui::Context, SftpViewport) {
        let ctx = egui::Context::default();
        ctx.set_embed_viewports(false);
        let window = fixture_viewport(egui::ViewportId::from_hash_of("sftp-test"));
        (ctx, window)
    }

    #[test]
    fn a_minimized_window_with_nothing_to_do_closes_from_the_taskbar() {
        let (ctx, window) = native_window();
        let (sender, receiver) = channel();
        let commands = undrawn_frame(&ctx, &window, undrawn_info(true, true), &sender);
        let events: Vec<_> = receiver.try_iter().collect();
        assert!(
            events
                .iter()
                .any(|(_, event)| matches!(event, SftpEvent::Closed)),
            "the app drops it: {events:?}"
        );
        assert!(commands.contains(&egui::ViewportCommand::Visible(false)));
        // Later frames do not close it twice.
        undrawn_frame(&ctx, &window, undrawn_info(true, true), &sender);
        assert!(receiver.try_recv().is_err());
    }

    #[test]
    fn a_minimized_window_with_work_left_is_shown_again_to_ask_first() {
        let (ctx, window) = native_window();
        let (sender, receiver) = channel();
        // Core started a transfer while the window was minimized: the window has not seen it.
        window.with_window(|window| {
            window.change_core_snapshot(|snapshot| snapshot.busy.running = 1);
        });
        let commands = undrawn_frame(&ctx, &window, undrawn_info(true, true), &sender);
        assert!(receiver.try_recv().is_err(), "it does not close");
        assert!(commands.contains(&egui::ViewportCommand::Minimized(false)));
        assert!(commands.contains(&egui::ViewportCommand::Focus));
    }

    /// Runs one frame of the main window that only follows an undrawn window.
    ///
    /// @param ctx the egui context.
    /// @param window the window.
    /// @param info its viewport info as the main window sees it.
    /// @param events where it sends what it hands back.
    /// @return true when the frame flashed the window's taskbar button.
    fn follow_frame(
        ctx: &egui::Context,
        window: &SftpViewport,
        info: egui::ViewportInfo,
        events: &EventSender,
    ) -> bool {
        let mut input = egui::RawInput::default();
        input.viewports.insert(window.id(), info);
        let mut flashed = false;
        let mut output = ctx.run_pass(input, |ctx| {
            flashed = window.follow_undrawn(ctx, events);
            window.show(ctx, events);
        });
        output.textures_delta.clear();
        flashed
    }

    #[test]
    fn a_window_shown_again_to_ask_flashes_once_per_close() {
        let (ctx, window) = native_window();
        let (sender, _receiver) = channel();
        let busy = undrawn_info(true, true);
        // Nothing to do: it closes, nothing flashes.
        let (idle_ctx, idle) = native_window();
        assert!(!follow_frame(&idle_ctx, &idle, busy.clone(), &sender));

        window.with_window(|window| {
            window.change_core_snapshot(|snapshot| snapshot.busy.running = 1);
        });
        assert!(follow_frame(&ctx, &window, busy.clone(), &sender));
        // Main window frames until the window draws again do not flash it again.
        assert!(!follow_frame(&ctx, &window, busy.clone(), &sender));
        // Its own frame shows the 2.10 dialog; a later close from the taskbar flashes again.
        // (Drawn here inside the main window, as a context without native windows does.)
        ctx.set_embed_viewports(true);
        let mut output = ctx.run_pass(egui::RawInput::default(), |ctx| {
            window.show(ctx, &sender);
        });
        output.textures_delta.clear();
        ctx.set_embed_viewports(false);
        assert!(follow_frame(&ctx, &window, busy, &sender));
        // A window that is drawn is not followed from the main window.
        let mut drawn = undrawn_info(false, true);
        drawn.occluded = Some(false);
        assert!(!follow_frame(&ctx, &window, drawn, &sender));
    }

    #[test]
    fn a_drawn_window_handles_its_own_close() {
        let (ctx, window) = native_window();
        let (sender, receiver) = channel();
        let mut info = undrawn_info(false, true);
        info.occluded = Some(false);
        let commands = undrawn_frame(&ctx, &window, info, &sender);
        assert!(receiver.try_recv().is_err());
        assert!(commands.is_empty(), "{commands:?}");
    }

    #[test]
    fn a_minimized_window_is_no_place_to_cascade_from() {
        let (ctx, window) = native_window();
        let (sender, _receiver) = channel();
        undrawn_frame(&ctx, &window, undrawn_info(false, false), &sender);
        assert!(window.with_place(|place| place.normal_rect()).is_some());
        undrawn_frame(&ctx, &window, undrawn_info(true, false), &sender);
        assert!(window.with_place(|place| place.normal_rect()).is_none());
    }
}
