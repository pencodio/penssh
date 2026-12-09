//! The app: the main window and the SFTP windows opened from it. Each SFTP window is a native
//! window of its own (an egui viewport).

use std::sync::Arc;

use eframe::egui;
use penssh_core::agent::{AgentSnapshot, AgentStatus, KeyAgent};
use penssh_core::engine::Engine;

use crate::main_window::{MainAction, MainWindow};
use crate::sftp::window::SftpWindow;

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
    /// The design preview of an SFTP screen draws that window in the main window's place.
    #[cfg(feature = "design-preview")]
    pub root_sftp: Option<SftpWindow>,
    /// The engine thread (the agent's pipe). Declared last, so it stops after the windows are
    /// gone; stopping it wipes the unlocked keys.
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
            #[cfg(feature = "design-preview")]
            root_sftp: None,
            _engine: None,
        }
    }

    /// The app with the user's profiles, `~/.ssh/config` and the built-in agent.
    ///
    /// @param ctx the egui context, redrawn when the agent changes.
    /// @return the app.
    pub fn load(ctx: &egui::Context) -> PensshApp {
        let (engine, agent) = match Engine::start() {
            Ok(engine) => {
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
            #[cfg(feature = "design-preview")]
            root_sftp: None,
            _engine: engine,
        }
    }

    /// Opens an SFTP window for a host.
    ///
    /// @param host the profile or host name.
    pub fn open_sftp(&mut self, host: &str) {
        self.opened += 1;
        let id = egui::ViewportId::from_hash_of(("sftp", self.opened));
        self.sftp_windows.push(OpenSftp {
            id,
            window: SftpWindow::with_fixtures(host),
        });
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
        if !window.show_screen(ctx, screen) {
            return false;
        }
        self.root_sftp = Some(window);
        true
    }

    /// Draws the SFTP windows, each in its own native window, and forgets the closed ones.
    ///
    /// @param ctx the egui context.
    fn show_sftp_windows(&mut self, ctx: &egui::Context) {
        self.sftp_windows.retain_mut(|open| {
            let builder = crate::main_viewport(crate::SFTP_WINDOW_SIZE, &open.window.title);
            ctx.show_viewport_immediate(open.id, builder, |ui, _class| {
                open.window.show(ui);
                !ui.input(|input| input.viewport().close_requested())
            })
        });
    }
}

impl eframe::App for PensshApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        #[cfg(feature = "design-preview")]
        if let Some(window) = self.root_sftp.as_mut() {
            window.show(ui);
            return;
        }
        match self.main.show(ui) {
            Some(MainAction::Quit) => ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close),
            Some(MainAction::OpenSftp(host)) => self.open_sftp(&host),
            None => {}
        }
        let ctx = ui.ctx().clone();
        self.show_sftp_windows(&ctx);
    }
}
