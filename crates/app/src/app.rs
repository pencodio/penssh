//! The app: the main window and the SFTP windows opened from it. Each SFTP window is a native
//! window of its own (a deferred egui viewport, `sftp_viewport`), so it repaints on its own. The
//! app also remembers where its windows were (`window_layout`).

use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::Instant;

use eframe::egui;
use penssh_core::agent::{AgentSnapshot, AgentStatus, KeyAgent, Notify};
use penssh_core::engine::Engine;
use penssh_core::other_programs::settings_rows::{RowsPlaces, SettingsRows};
use penssh_core::other_programs::{OtherPrograms, OtherProgramsSetup};
use penssh_core::places::Places;
use penssh_core::sftp::Side;
use penssh_core::ssh::plan::HostRef;
use penssh_core::transfer::journal::Instances;
use penssh_core::window_layout::{SavedWindow, WindowKind};

use crate::main_window::folder_terminal::TerminalOrigin;
use crate::main_window::quit::BusyWindow;
use crate::main_window::{Banner, MainAction, MainWindow};
use crate::sftp::clipboard::Clipboard;
use crate::sftp::window::{SftpAction, SftpWindow};
use crate::sftp_viewport::{EventSender, SftpEvent, SftpViewport};
use crate::win::clipboard::WindowsClipboard;
use crate::window_layout::{LayoutStart, PlacedWindow, WindowPlaces};

/// Everything the app shows.
pub struct PensshApp {
    pub main: MainWindow,
    sftp_windows: Vec<SftpViewport>,
    /// Where the SFTP windows send what they hand back to the app, and where the app reads it.
    sftp_sender: EventSender,
    sftp_events: Receiver<(egui::ViewportId, SftpEvent)>,
    /// The window position file and its writer.
    places: WindowPlaces,
    /// The main window's placement and tracker; None for the fixtures (preview and tests).
    main_place: Option<PlacedWindow>,
    /// Window position errors waiting for the Hosts page's banner to be free.
    layout_banners: Vec<Banner>,
    /// Counts the SFTP windows opened, for their ids.
    opened: u64,
    /// What Cut and Copy put aside, shared by every SFTP window.
    clipboard: Clipboard,
    /// The user answered Quit in the 1.5 dialog (or nothing was left to stop): the next close
    /// request of the main window goes through.
    quit_confirmed: bool,
    /// The design preview of an SFTP screen draws that window in the main window's place.
    #[cfg(feature = "design-preview")]
    pub root_sftp: Option<SftpWindow>,
    /// Started with `--minimized` (by `penssh ssh`): the first frame minimizes the main window.
    pub minimize_at_start: bool,
    /// Wakes the UI when core changes something (an SFTP window, the agent).
    repaint: Option<egui::Context>,
    /// The engine thread (the agent's pipe, the SFTP windows' tasks). Declared last, so it stops
    /// after the windows are gone and waits for their clean-up; stopping it wipes the unlocked
    /// keys.
    _engine: Option<Engine>,
}

impl PensshApp {
    /// The app with the fixture data of the design screens.
    ///
    /// @return the app. It reads and writes no window positions.
    #[cfg(any(test, feature = "design-preview"))]
    pub fn with_fixtures() -> PensshApp {
        let (sftp_sender, sftp_events) = channel();
        PensshApp {
            main: MainWindow::with_fixtures(),
            sftp_windows: Vec::new(),
            sftp_sender,
            sftp_events,
            places: WindowPlaces::fixed(),
            main_place: None,
            layout_banners: Vec::new(),
            opened: 0,
            clipboard: Clipboard::new(),
            quit_confirmed: false,
            #[cfg(feature = "design-preview")]
            root_sftp: None,
            minimize_at_start: false,
            repaint: None,
            _engine: None,
        }
    }

    /// The app with the user's profiles, `~/.ssh/config` and the built-in agent.
    ///
    /// @param ctx the egui context, redrawn when the agent changes.
    /// @param layout the window positions `main()` read, and where the main window was placed.
    /// @return the app.
    pub fn load(ctx: &egui::Context, layout: LayoutStart) -> PensshApp {
        // The lock time and the default terminal; the old keys.toml gives its lock time once.
        let settings = penssh_core::settings::read_at_start(
            penssh_core::paths::settings_file().as_deref(),
            penssh_core::paths::keys_file().as_deref(),
        );
        let (engine, agent) = match Engine::start() {
            Ok(mut engine) => {
                // Without its folder, opening a remote file says why.
                if let Some(temp) = penssh_core::paths::edit_temp_dir() {
                    let _ = engine.open_edit_temp(temp);
                }
                let repaint = ctx.clone();
                let notify = Arc::new(move || repaint.request_repaint_of(egui::ViewportId::ROOT));
                let agent =
                    KeyAgent::start(&engine, settings.lock_after.unwrap_or_default(), notify);
                (Some(engine), agent)
            }
            Err(error) => {
                let pipe = penssh_core::agent::pipe::pipe_name();
                let terminal_pipe = penssh_core::pipe_names::terminal_pipe_for(&pipe);
                let mut snapshot = AgentSnapshot::starting(&pipe, &terminal_pipe);
                snapshot.status =
                    AgentStatus::NotRunning(format!("The engine thread did not start: {error}."));
                (None, KeyAgent::fixed(snapshot))
            }
        };
        let layout_banners = layout
            .read_error
            .as_deref()
            .map(crate::window_layout::read_error_banner)
            .into_iter()
            .collect();
        // The last folders and bookmarks are read on a thread of their own.
        let places = Places::open(penssh_core::paths::places_file());
        let mut main = MainWindow::load(
            agent,
            settings.default_terminal,
            {
                let repaint = ctx.clone();
                Arc::new(move || repaint.request_repaint_of(egui::ViewportId::ROOT))
            },
            places,
        );
        main.set_host_columns(layout.layout.hosts);
        // The control pipe and the generated ssh config for other programs.
        if let Some(engine) = engine.as_ref() {
            let repaint = ctx.clone();
            let mut setup = OtherProgramsSetup::from_environment();
            setup.toast_icon = Some(crate::WINDOW_ICON);
            let mut programs = OtherPrograms::start(
                engine,
                main.agent.link(),
                setup,
                Arc::new(move || repaint.request_repaint_of(egui::ViewportId::ROOT)),
            );
            // The rows of Settings › Other programs: the Include in ~/.ssh/config and the PATH.
            let repaint = ctx.clone();
            programs.set_settings_rows(SettingsRows::start(
                RowsPlaces::from_environment(),
                Arc::new(move || repaint.request_repaint_of(egui::ViewportId::ROOT)),
            ));
            main.set_other_programs(programs);
        }
        // The journals of earlier runs are read on a thread of their own.
        let instances = engine
            .as_ref()
            .and_then(Engine::edit_temp)
            .and_then(|folder| Instances::of_folder(&folder));
        if let Some(instances) = instances {
            let repaint = ctx.clone();
            main.scan_unfinished(
                instances,
                Arc::new(move || repaint.request_repaint_of(egui::ViewportId::ROOT)),
            );
        }
        let (sftp_sender, sftp_events) = channel();
        PensshApp {
            main,
            sftp_windows: Vec::new(),
            sftp_sender,
            sftp_events,
            places: WindowPlaces::new(layout.layout, layout.path),
            main_place: Some(PlacedWindow::new(layout.main)),
            layout_banners,
            opened: 0,
            clipboard: Clipboard::with_system(Box::new(WindowsClipboard)),
            quit_confirmed: false,
            #[cfg(feature = "design-preview")]
            root_sftp: None,
            minimize_at_start: false,
            repaint: Some(ctx.clone()),
            _engine: engine,
        }
    }

    /// Opens an SFTP window for a profile or config host; it starts connecting at once.
    ///
    /// @param target the profile or config host.
    pub fn open_sftp(&mut self, target: &HostRef) {
        self.opened += 1;
        let id = egui::ViewportId::from_hash_of(("sftp", self.opened));
        let (title, plan) = self.main.sftp_plan(target);
        let places = self.main.places.clone();
        // Core's changes for this window repaint this window only.
        let notify: Option<Notify> = self
            .repaint
            .clone()
            .map(|repaint| crate::sftp_viewport::window_notify(repaint, id));
        let mut window = match (plan, self._engine.as_ref(), notify.clone()) {
            (Ok(plan), Some(engine), Some(notify)) => {
                SftpWindow::connect(engine, plan, self.main.agent.keys(), places, notify)
            }
            (Err(reason), _, notify) => {
                SftpWindow::failed(&title, Some(target.clone()), &reason, places, notify)
            }
            (Ok(_), _, notify) => SftpWindow::failed(
                &title,
                Some(target.clone()),
                "The engine thread did not start.",
                places,
                notify,
            ),
        };
        window.share_clipboard(self.clipboard.clone(), notify);
        window.set_bottom_height(self.places.sftp_bottom_height());
        let newest_open = self
            .sftp_windows
            .iter()
            .rev()
            .find_map(|open| open.with_place(|place| place.normal_rect()));
        let placement = self.places.place_sftp(newest_open);
        let zoom = self
            .repaint
            .as_ref()
            .map_or(1.0, egui::Context::zoom_factor);
        let builder = crate::window_layout::placed_builder(
            crate::main_viewport(crate::SFTP_WINDOW_SIZE, &window.title),
            &placement,
            zoom,
        );
        self.sftp_windows.push(SftpViewport::new(
            id,
            window,
            builder,
            PlacedWindow::new(placement),
        ));
    }

    /// Records a window's layout in the file.
    ///
    /// @param kind the kind of window.
    /// @param saved the layout to write; nothing happens for None.
    fn store_layout(&mut self, kind: WindowKind, saved: Option<SavedWindow>) {
        if let Some(saved) = saved {
            self.places.store(kind, saved);
        }
    }

    /// Records the host list column widths a finished drag changed, and hands the whole file to
    /// the writer once.
    fn store_host_columns(&mut self) {
        if let Some(columns) = self.main.take_host_columns_to_save() {
            self.places.store_hosts(columns);
        }
    }

    /// Saves the layout of every window the user changed, as the app closes. Closing the app
    /// counts as closing each SFTP window.
    fn store_layouts_on_close(&mut self) {
        let mut sftp_layouts = Vec::new();
        for open in &self.sftp_windows {
            sftp_layouts.push(open.with_place(PlacedWindow::on_close));
        }
        for saved in sftp_layouts {
            self.store_layout(WindowKind::Sftp, saved);
        }
        let main = self.main_place.as_mut().and_then(PlacedWindow::on_close);
        self.store_layout(WindowKind::Main, main);
    }

    /// Follows the main window and saves its layout when it is due.
    ///
    /// @param ctx the egui context of the main window.
    /// @param now the time.
    fn track_main_window(&mut self, ctx: &egui::Context, now: Instant) {
        let due = self
            .main_place
            .as_mut()
            .and_then(|place| place.frame(ctx, now));
        self.store_layout(WindowKind::Main, due);
    }

    /// Shows a window position error in the Hosts page's banner once the banner is free, so it
    /// never hides an error about the profiles.
    fn show_layout_errors(&mut self) {
        if let Some(banner) = self.places.take_save_error() {
            self.layout_banners.push(banner);
        }
        if self.main.banner.is_none() && !self.layout_banners.is_empty() {
            self.main.banner = Some(self.layout_banners.remove(0));
        }
    }

    /// Puts the app in the state of a design screen.
    ///
    /// @param ctx the egui context.
    /// @param screen the screen number: 1.1 to 2.9.
    /// @return false when there is no such screen.
    #[cfg(feature = "design-preview")]
    pub fn show_screen(&mut self, ctx: &egui::Context, screen: &str) -> bool {
        if self.main.show_screen(screen) {
            return true;
        }
        let mut window = SftpWindow::with_fixtures("web-01");
        // Remote rows can be dragged out to Explorer in the preview too; the fixture downloads
        // only add Queue rows.
        window.allow_drag_out(std::env::temp_dir());
        if !window.show_screen(ctx, screen) {
            return false;
        }
        self.root_sftp = Some(window);
        true
    }

    /// Lists the SFTP windows that still have transfers or files open for editing. Each window
    /// first takes core's newest state: a minimized window has no frames that would.
    ///
    /// @param now the egui time.
    /// @return one entry per busy window.
    fn busy_windows(&self, now: f64) -> Vec<BusyWindow> {
        self.sftp_windows
            .iter()
            .filter_map(|open| {
                open.with_window(|window| {
                    window.sync(now);
                    window.busy_window()
                })
                .flatten()
            })
            .collect()
    }

    /// The titles of the open SFTP windows, for the 1.5b Quit dialog.
    ///
    /// @return one title per open window.
    fn open_window_titles(&self) -> Vec<String> {
        self.sftp_windows
            .iter()
            .filter_map(|open| open.with_window(|window| window.title()))
            .collect()
    }

    /// Asks before quitting when SFTP windows are open: 1.5 when any has work left, else 1.5b.
    ///
    /// @param ctx the egui context of the main window.
    /// @return true when a dialog opened; false when no SFTP window is open, so PenSSH may quit.
    fn ask_before_quitting(&mut self, ctx: &egui::Context) -> bool {
        let busy = self.busy_windows(ctx.input(|input| input.time));
        if !busy.is_empty() {
            self.main.ask_quit(busy);
            return true;
        }
        let titles = self.open_window_titles();
        if titles.is_empty() {
            return false;
        }
        self.main.ask_quit_open(titles);
        true
    }

    /// Quits, or asks first when SFTP windows are open (screens 1.5 and 1.5b).
    ///
    /// @param ctx the egui context of the main window.
    fn quit(&mut self, ctx: &egui::Context) {
        if !self.ask_before_quitting(ctx) {
            self.quit_now(ctx);
        }
    }

    /// Closes the SFTP windows and the main window, which ends the app. Dropping a window ends
    /// its task in core, which stops its transfers and removes their unfinished files; the
    /// engine waits for that (a few seconds at most) before the app exits.
    ///
    /// @param ctx the egui context of the main window.
    fn quit_now(&mut self, ctx: &egui::Context) {
        self.quit_confirmed = true;
        self.store_layouts_on_close();
        self.sftp_windows.clear();
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    /// Takes what the SFTP windows handed back since the main window's last frame: actions,
    /// layouts to save and closes. A closed window is dropped, which ends its connection.
    fn follow_sftp_events(&mut self) {
        let events: Vec<(egui::ViewportId, SftpEvent)> = self.sftp_events.try_iter().collect();
        for (id, event) in events {
            match event {
                SftpEvent::Action(SftpAction::OpenTerminal {
                    target,
                    folder,
                    remote_command,
                }) => {
                    let origin = TerminalOrigin {
                        window: id,
                        side: Side::Remote,
                        folder,
                        remote_command,
                    };
                    self.main.terminal_for(&target, origin);
                }
                SftpEvent::Action(SftpAction::OpenLocalTerminal { folder }) => {
                    let origin = TerminalOrigin {
                        window: id,
                        side: Side::Local,
                        folder,
                        remote_command: None,
                    };
                    self.main.local_terminal(origin);
                }
                SftpEvent::BottomHeight(height) => self.places.store_sftp_bottom_height(height),
                SftpEvent::Layout(saved) => self.store_layout(WindowKind::Sftp, Some(saved)),
                SftpEvent::Closed => self.sftp_windows.retain(|open| open.id() != id),
            }
        }
        self.deliver_terminal_reports();
    }

    /// Hands the SFTP windows how the terminals they asked for ended, for their Log.
    fn deliver_terminal_reports(&mut self) {
        for report in self.main.take_terminal_reports() {
            for open in &self.sftp_windows {
                if open.id() == report.origin.window {
                    open.with_window(|window| window.log_terminal(&report));
                }
            }
        }
    }

    /// Keeps the SFTP windows open, each in its own native window that draws and repaints by
    /// itself. egui closes a window that is left out of a frame of the main window.
    ///
    /// @param ctx the egui context.
    fn show_sftp_windows(&self, ctx: &egui::Context) {
        let terminal = self.main.default_terminal();
        for open in &self.sftp_windows {
            open.with_window(|window| window.set_terminal(terminal));
            open.show(ctx, &self.sftp_sender);
        }
    }
}

impl PensshApp {
    /// Follows `penssh open` and the `--minimized` start, before every frame and while the main
    /// window is minimized. A `penssh open` that comes before the start's minimize wins: the
    /// window stays up.
    ///
    /// @param ctx the egui context.
    fn follow_start_and_front_requests(&mut self, ctx: &egui::Context) {
        self.main.follow_front_request(ctx);
        if self.main.front_requested {
            self.minimize_at_start = false;
        }
        if self.minimize_at_start {
            // eframe shows the window, restored, after its first frame: minimizing before that
            // is undone, so it happens in the second frame.
            if ctx.cumulative_frame_nr() == 0 {
                ctx.request_repaint();
            } else {
                self.minimize_at_start = false;
                ctx.send_viewport_cmd_to(
                    egui::ViewportId::ROOT,
                    egui::ViewportCommand::Minimized(true),
                );
            }
        }
    }
}

impl eframe::App for PensshApp {
    /// Runs before every frame and also while the main window is minimized, when `ui` does not
    /// run: `penssh open` must restore a minimized window. A PenSSH started by `penssh ssh`
    /// minimizes itself here. The SFTP windows egui does not draw (minimized or covered) are
    /// followed here too, so a close from the taskbar works while the main window is minimized.
    ///
    /// @param ctx the egui context.
    /// @param _frame the eframe frame.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.follow_start_and_front_requests(ctx);
        for open in &self.sftp_windows {
            open.follow_undrawn(ctx, &self.sftp_sender);
        }
        self.follow_sftp_events();
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        #[cfg(feature = "design-preview")]
        if let Some(window) = self.root_sftp.as_mut() {
            let _ = window.show(ui);
            return;
        }
        let ctx = ui.ctx().clone();
        crate::ui::clipboard_keys::restore(&ctx, || self.clipboard.text());
        let now = Instant::now();
        self.track_main_window(&ctx, now);
        self.follow_sftp_events();
        // Closing the main window with SFTP windows open asks first, like File > Quit.
        if ctx.input(|input| input.viewport().close_requested()) {
            if self.quit_confirmed || !self.ask_before_quitting(&ctx) {
                // The close goes through: this is the last frame.
                self.store_layouts_on_close();
            } else {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            }
        }
        self.show_layout_errors();
        let action = self.main.show(ui);
        self.store_host_columns();
        match action {
            Some(MainAction::Quit) => self.quit(&ctx),
            Some(MainAction::QuitNow) => self.quit_now(&ctx),
            Some(MainAction::OpenSftp(target)) => self.open_sftp(&target),
            None => {}
        }
        self.show_sftp_windows(&ctx);
        self.deliver_terminal_reports();
    }

    /// Writes the window positions and the settings changes still pending before the app ends.
    ///
    /// @param _gl the OpenGL context, unused.
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.places.finish();
        self.main.finish_settings();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::main_window::MainDialog;
    use penssh_core::window_layout::WindowLayout;

    #[test]
    fn the_fixture_app_saves_no_window_positions() {
        let mut app = PensshApp::with_fixtures();
        assert!(!app.places.saves());
        assert!(app.main_place.is_none());
        // An SFTP window of the fixtures opens where Windows puts it: no monitors are read.
        app.open_sftp(&HostRef::Profile("no-such-profile".to_owned()));
        let opened = app.sftp_windows.first().expect("the window opened");
        assert_eq!(opened.with_place(|place| place.placement().position), None);
        assert_eq!(opened.builder().position, None);
        // Closing everything stores nothing and writes nothing.
        app.store_layouts_on_close();
        assert_eq!(app.places.layout(), WindowLayout::default());
        assert!(app.places.take_save_error().is_none());
    }

    #[test]
    fn a_finished_drag_of_a_column_handle_hands_one_whole_layout_to_save() {
        let mut harness = egui_kittest::Harness::builder()
            .with_size([900.0, 600.0])
            .with_accessibility_check(false)
            .with_context_setup(crate::ui::fonts::install)
            .build_ui_state(
                |ui, app: &mut PensshApp| {
                    app.main.show(ui);
                    app.store_host_columns();
                },
                PensshApp::with_fixtures(),
            );
        harness.run_steps(4);
        // The Name handle of the Profiles card, in the test window.
        let from = egui::pos2(173.0, 148.5);
        let to = egui::pos2(213.0, 148.5);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        harness.event(egui::Event::PointerMoved(from));
        harness.run_steps(1);
        harness.event(button(from, true));
        harness.run_steps(1);
        harness.event(egui::Event::PointerMoved(to));
        harness.run_steps(1);
        assert!(
            harness.state().places.saved_layouts().is_empty(),
            "not while dragging"
        );
        harness.event(button(to, false));
        harness.run_steps(4);
        let places = &harness.state().places;
        assert!(!places.saves(), "the fixture app has no file");
        let saved = places.saved_layouts();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].hosts.name_width, 176.0);
        assert_eq!(saved[0].hosts.login_width, 124.0);
        assert_eq!(saved[0], places.layout());
    }

    /// A fixture app with one SFTP window per id.
    ///
    /// @param ids the viewports of the windows.
    /// @return the app.
    fn app_with_windows(ids: &[egui::ViewportId]) -> PensshApp {
        let mut app = PensshApp::with_fixtures();
        for id in ids {
            let place = PlacedWindow::new(app.places.place_sftp(None));
            app.sftp_windows.push(SftpViewport::new(
                *id,
                SftpWindow::with_fixtures("web-01"),
                egui::ViewportBuilder::default(),
                place,
            ));
        }
        app
    }

    /// The text of the last Log line of an app's SFTP window.
    ///
    /// @param app the app.
    /// @param id the window's viewport.
    /// @return the text, or None without a line.
    fn last_log_line(app: &PensshApp, id: egui::ViewportId) -> Option<String> {
        let open = app.sftp_windows.iter().find(|open| open.id() == id)?;
        open.with_window(|window| {
            window.sync(0.0);
            window.snapshot().log.last().map(|line| line.text.clone())
        })
        .flatten()
    }

    #[test]
    fn a_terminal_report_reaches_only_the_window_that_asked_and_is_dropped_for_a_closed_one() {
        use crate::main_window::folder_terminal::TerminalOrigin;
        use penssh_core::sftp::{Folder, Side};

        let asking = egui::ViewportId::from_hash_of("sftp-asking");
        let other = egui::ViewportId::from_hash_of("sftp-other");
        let closed = egui::ViewportId::from_hash_of("sftp-closed");
        let mut app = app_with_windows(&[asking, other]);
        let before = last_log_line(&app, other);
        let origin = |window| TerminalOrigin {
            window,
            side: Side::Local,
            folder: Folder::local("D:", vec!["Photos".to_owned()]),
            remote_command: None,
        };
        app.main.local_terminal(origin(asking));
        app.deliver_terminal_reports();
        assert_eq!(
            last_log_line(&app, asking).as_deref(),
            Some("Opened a terminal in D:\\Photos")
        );
        assert_eq!(last_log_line(&app, other), before, "the other window");

        // A window that closed meanwhile: its report is dropped, and nothing waits for it.
        app.main.local_terminal(origin(closed));
        app.deliver_terminal_reports();
        assert!(app.main.take_terminal_reports().is_empty());
        assert_eq!(last_log_line(&app, other), before);
    }
    #[test]
    fn quitting_reads_what_a_window_without_frames_still_has_to_do() {
        let mut app = PensshApp::with_fixtures();
        let id = egui::ViewportId::from_hash_of("sftp-quit-test");
        let place = PlacedWindow::new(app.places.place_sftp(None));
        app.sftp_windows.push(SftpViewport::new(
            id,
            SftpWindow::with_fixtures("web-01"),
            egui::ViewportBuilder::default(),
            place,
        ));
        let change_in_core = |app: &PensshApp, running: usize| {
            for open in &app.sftp_windows {
                open.with_window(|window| {
                    window.change_core_snapshot(|snapshot| snapshot.busy.running = running);
                });
            }
        };
        // A transfer started while the window was minimized (no frames of its own).
        change_in_core(&app, 1);
        assert_eq!(app.busy_windows(0.0).len(), 1, "the Quit dialog lists it");
        // It finished while the window was minimized.
        change_in_core(&app, 0);
        assert!(
            app.busy_windows(0.0).is_empty(),
            "nothing is left to ask about"
        );
    }

    /// Runs one frame in which the user chooses File > Quit.
    ///
    /// @param app the app.
    /// @return the viewport commands the frame sent to the main window.
    fn quit_frame(app: &mut PensshApp) -> Vec<egui::ViewportCommand> {
        let ctx = egui::Context::default();
        let mut output = ctx.run_pass(egui::RawInput::default(), |ctx| app.quit(ctx));
        output.textures_delta.clear();
        output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map(|viewport| viewport.commands.clone())
            .unwrap_or_default()
    }

    #[test]
    fn quitting_without_sftp_windows_closes_at_once() {
        let mut app = PensshApp::with_fixtures();
        let commands = quit_frame(&mut app);
        assert!(commands.contains(&egui::ViewportCommand::Close));
        assert_eq!(app.main.dialog, None);
        assert!(app.quit_confirmed);
    }

    #[test]
    fn quitting_with_an_sftp_window_open_asks_first() {
        let id = egui::ViewportId::from_hash_of("sftp-open");
        let mut app = app_with_windows(&[id]);
        let commands = quit_frame(&mut app);
        assert!(!commands.contains(&egui::ViewportCommand::Close));
        assert_eq!(app.main.dialog, Some(MainDialog::QuitOpen));
        assert!(!app.quit_confirmed);
        assert_eq!(app.open_window_titles(), vec!["web-01".to_owned()]);

        // With work left, the 1.5 dialog asks instead.
        let mut app = app_with_windows(&[id]);
        for open in &app.sftp_windows {
            open.with_window(|window| {
                window.change_core_snapshot(|snapshot| snapshot.busy.running = 1);
            });
        }
        let commands = quit_frame(&mut app);
        assert!(!commands.contains(&egui::ViewportCommand::Close));
        assert_eq!(app.main.dialog, Some(MainDialog::QuitBusy));
    }

    /// Runs one frame of the start and front logic.
    ///
    /// @param app the app.
    /// @param ctx the egui context.
    /// @return the viewport commands the frame sent to the main window.
    fn start_frame(app: &mut PensshApp, ctx: &egui::Context) -> Vec<egui::ViewportCommand> {
        let mut output = ctx.run_pass(egui::RawInput::default(), |ctx| {
            app.follow_start_and_front_requests(ctx);
        });
        // No painter here: the font textures are not uploaded.
        output.textures_delta.clear();
        output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map(|viewport| viewport.commands.clone())
            .unwrap_or_default()
    }

    #[test]
    fn a_minimized_start_minimizes_in_the_second_frame_unless_penssh_open_came_first() {
        let minimized = egui::ViewportCommand::Minimized(true);

        let mut app = PensshApp::with_fixtures();
        app.minimize_at_start = true;
        let ctx = egui::Context::default();
        assert!(!start_frame(&mut app, &ctx).contains(&minimized));
        assert!(start_frame(&mut app, &ctx).contains(&minimized));
        // Once only.
        assert!(!start_frame(&mut app, &ctx).contains(&minimized));

        // `penssh open` in the first frame: the window is not minimized after it.
        let mut app = PensshApp::with_fixtures();
        app.minimize_at_start = true;
        let ctx = egui::Context::default();
        assert!(!start_frame(&mut app, &ctx).contains(&minimized));
        app.main.front_requested = true;
        assert!(!start_frame(&mut app, &ctx).contains(&minimized));
        assert!(!app.minimize_at_start);
    }

    #[test]
    fn a_window_position_error_waits_for_a_free_banner() {
        let mut app = PensshApp::with_fixtures();
        let profiles = Banner {
            title: "Your profiles could not be read.".to_owned(),
            detail: "profiles.toml: broken.".to_owned(),
        };
        app.main.banner = Some(profiles.clone());
        app.layout_banners
            .push(crate::window_layout::read_error_banner(
                "windows.toml: broken.",
            ));
        app.show_layout_errors();
        assert_eq!(app.main.banner, Some(profiles));
        app.main.banner = None;
        app.show_layout_errors();
        assert_eq!(
            app.main.banner.map(|banner| banner.title),
            Some("Window positions could not be read.".to_owned())
        );
        assert!(app.layout_banners.is_empty());
    }
}
