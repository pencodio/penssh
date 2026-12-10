//! The app: the main window and the SFTP windows opened from it. Each SFTP window is a native
//! window of its own (an egui viewport).

use std::sync::Arc;

use eframe::egui;
use penssh_core::agent::{AgentSnapshot, AgentStatus, KeyAgent, Notify};
use penssh_core::engine::Engine;
use penssh_core::ssh::plan::HostRef;

use crate::main_window::quit::BusyWindow;
use crate::main_window::{MainAction, MainWindow};
use crate::sftp::window::{SftpAction, SftpWindow};

/// One open SFTP window.
struct OpenSftp {
    id: egui::ViewportId,
    window: SftpWindow,
}

/// Everything the app shows.
pub struct PensshApp {
    pub main: MainWindow,
    sftp_windows: Vec<OpenSftp>,
    /// Counts the SFTP windows opened, for their ids.
    opened: u64,
    /// The user answered Quit in the 1.5 dialog (or nothing was left to stop): the next close
    /// request of the main window goes through.
    quit_confirmed: bool,
    /// The design preview of an SFTP screen draws that window in the main window's place.
    #[cfg(feature = "design-preview")]
    pub root_sftp: Option<SftpWindow>,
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
    /// @return the app.
    #[cfg(feature = "design-preview")]
    pub fn with_fixtures() -> PensshApp {
        PensshApp {
            main: MainWindow::with_fixtures(),
            sftp_windows: Vec::new(),
            opened: 0,
            quit_confirmed: false,
            #[cfg(feature = "design-preview")]
            root_sftp: None,
            repaint: None,
            _engine: None,
        }
    }

    /// The app with the user's profiles, `~/.ssh/config` and the built-in agent.
    ///
    /// @param ctx the egui context, redrawn when the agent changes.
    /// @return the app.
    pub fn load(ctx: &egui::Context) -> PensshApp {
        let (engine, agent) = match Engine::start() {
            Ok(mut engine) => {
                // Without its folder, opening a remote file says why.
                if let Some(temp) = penssh_core::paths::edit_temp_dir() {
                    let _ = engine.open_edit_temp(temp);
                }
                let repaint = ctx.clone();
                let notify = Arc::new(move || repaint.request_repaint());
                let agent = KeyAgent::start(&engine, penssh_core::paths::keys_file(), notify);
                (Some(engine), agent)
            }
            Err(error) => {
                let mut snapshot = AgentSnapshot::starting(&penssh_core::agent::pipe::pipe_name());
                snapshot.status =
                    AgentStatus::NotRunning(format!("The engine thread did not start: {error}."));
                (None, KeyAgent::fixed(snapshot))
            }
        };
        PensshApp {
            main: MainWindow::load(agent),
            sftp_windows: Vec::new(),
            opened: 0,
            quit_confirmed: false,
            #[cfg(feature = "design-preview")]
            root_sftp: None,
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
        let window = match (plan, self._engine.as_ref(), self.repaint.as_ref()) {
            (Ok(plan), Some(engine), Some(repaint)) => {
                let repaint = repaint.clone();
                let notify: Notify = Arc::new(move || repaint.request_repaint());
                SftpWindow::connect(engine, plan, self.main.agent.keys(), notify)
            }
            (Err(reason), _, _) => SftpWindow::failed(&title, Some(target.clone()), &reason),
            (Ok(_), _, _) => SftpWindow::failed(
                &title,
                Some(target.clone()),
                "The engine thread did not start.",
            ),
        };
        self.sftp_windows.push(OpenSftp { id, window });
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

    /// Lists the SFTP windows that still have transfers or files open for editing.
    ///
    /// @return one entry per busy window.
    fn busy_windows(&self) -> Vec<BusyWindow> {
        self.sftp_windows
            .iter()
            .filter_map(|open| open.window.busy_window())
            .collect()
    }

    /// Quits, or asks first when SFTP windows still have work (screen 1.5).
    ///
    /// @param ctx the egui context of the main window.
    fn quit(&mut self, ctx: &egui::Context) {
        let busy = self.busy_windows();
        if busy.is_empty() {
            self.quit_now(ctx);
        } else {
            self.main.ask_quit(busy);
        }
    }

    /// Closes the SFTP windows and the main window, which ends the app. Dropping a window ends
    /// its task in core, which stops its transfers and removes their unfinished files; the
    /// engine waits for that (a few seconds at most) before the app exits.
    ///
    /// @param ctx the egui context of the main window.
    fn quit_now(&mut self, ctx: &egui::Context) {
        self.quit_confirmed = true;
        self.sftp_windows.clear();
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    /// Draws the SFTP windows, each in its own native window, and forgets the closed ones.
    ///
    /// @param ctx the egui context.
    fn show_sftp_windows(&mut self, ctx: &egui::Context) {
        let mut actions = Vec::new();
        self.sftp_windows.retain_mut(|open| {
            let builder = crate::main_viewport(crate::SFTP_WINDOW_SIZE, &open.window.title);
            ctx.show_viewport_immediate(open.id, builder, |ui, _class| {
                if let Some(action) = open.window.show(ui) {
                    actions.push(action);
                }
                // With work left, the close request is cancelled and the window asks first
                // (screen 2.10). Dropping the window drops its handle, which ends the
                // connection.
                let close_requested = ui.input(|input| input.viewport().close_requested());
                !(close_requested && open.window.allow_close(ui.ctx()))
            })
        });
        for action in actions {
            match action {
                SftpAction::OpenTerminal(target) => self.main.terminal_for(&target),
            }
        }
    }
}

impl eframe::App for PensshApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        #[cfg(feature = "design-preview")]
        if let Some(window) = self.root_sftp.as_mut() {
            let _ = window.show(ui);
            return;
        }
        let ctx = ui.ctx().clone();
        // Closing the main window with SFTP work left asks first, like File > Quit.
        if !self.quit_confirmed && ctx.input(|input| input.viewport().close_requested()) {
            let busy = self.busy_windows();
            if !busy.is_empty() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.main.ask_quit(busy);
            }
        }
        match self.main.show(ui) {
            Some(MainAction::Quit) => self.quit(&ctx),
            Some(MainAction::QuitNow) => self.quit_now(&ctx),
            Some(MainAction::OpenSftp(target)) => self.open_sftp(&target),
            None => {}
        }
        self.show_sftp_windows(&ctx);
    }
}
