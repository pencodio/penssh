// Design screens: 2.1, 2.1d (the terminal button of each pane) and 1.1c (the error banner of a
// terminal that did not start).

//! Terminals opened from an SFTP window's panes (docs/spec.md, Milestone 14). The window asks
//! with a [`TerminalOrigin`]; the main window starts the terminal as it does for the Hosts page
//! and reports back how it went, so the window can write its Log line.

use eframe::egui::ViewportId;
use penssh_core::sftp::{Folder, Side};
use penssh_core::ssh::plan::HostRef;
use penssh_core::terminal::{self, TerminalKind};

use super::{Banner, MainWindow};

/// Where a terminal comes from: the pane of an SFTP window and the folder it starts in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalOrigin {
    /// The SFTP window's viewport, which gets the Log line.
    pub window: ViewportId,
    /// The pane: `Remote` opens an SSH terminal, `Local` the default Windows terminal.
    pub side: Side,
    /// The folder the terminal starts in.
    pub folder: Folder,
    /// What the server runs to start in the folder ([`terminal::remote_command`]); None for a
    /// local terminal and for the server's login folder.
    pub remote_command: Option<String>,
}

/// How a terminal asked for by an SFTP window ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalReport {
    /// What was asked for.
    pub origin: TerminalOrigin,
    /// Ok when the command was handed to Windows; else the reason it was not.
    pub result: Result<(), String>,
}

impl MainWindow {
    /// Opens an SSH terminal for what an SFTP window shows, in the folder of its remote pane.
    /// The flow is the Hosts page's: a profile whose key is locked asks for its passphrase first.
    ///
    /// @param target the profile or config host.
    /// @param origin the window, the folder and the server command that goes there.
    pub fn terminal_for(&mut self, target: &HostRef, origin: TerminalOrigin) {
        match target {
            HostRef::Profile(id) => {
                if let Some(index) = self
                    .store
                    .profiles()
                    .iter()
                    .position(|profile| profile.id == *id)
                {
                    self.profile_terminal_from(index, Some(origin));
                }
            }
            HostRef::ConfigHost(name) => {
                if let Some(index) = self.config.hosts.iter().position(|host| host.name == *name) {
                    self.config_terminal_from(index, Some(origin));
                }
            }
        }
    }

    /// Opens the default terminal of Settings in a local folder.
    ///
    /// @param origin the window and the folder.
    pub fn local_terminal(&mut self, origin: TerminalOrigin) {
        let title = terminal::local_title(&origin.folder);
        let command = terminal::local_command(self.default_terminal, &title, &origin.folder);
        self.run_terminal(&title, Ok(command), Some(origin));
    }

    /// The default terminal of Settings: the one a local pane's button opens.
    ///
    /// @return the kind.
    pub fn default_terminal(&self) -> TerminalKind {
        self.default_terminal
    }

    /// Takes how the terminals asked for by SFTP windows ended, oldest first.
    ///
    /// @return the reports.
    pub fn take_terminal_reports(&mut self) -> Vec<TerminalReport> {
        std::mem::take(&mut self.terminal_reports)
    }

    /// Records how a terminal asked for by an SFTP window ended.
    ///
    /// @param origin what was asked for, or None for a terminal of the Hosts page.
    /// @param result Ok, or the reason the terminal did not open.
    pub(super) fn report_terminal(
        &mut self,
        origin: Option<TerminalOrigin>,
        result: Result<(), String>,
    ) {
        if let Some(origin) = origin {
            self.terminal_reports
                .push(TerminalReport { origin, result });
        }
    }

    /// Shows the error banner for a terminal that could not open.
    ///
    /// @param name the profile or host name.
    /// @param origin where the terminal was asked for, or None for the Hosts page.
    /// @param detail why.
    pub(super) fn show_terminal_banner(
        &mut self,
        name: &str,
        origin: Option<&TerminalOrigin>,
        detail: String,
    ) {
        let title = match origin {
            Some(origin) if origin.side == Side::Local => {
                format!("Could not open a terminal in {}.", origin.folder.text())
            }
            _ => format!("Could not open a terminal for {name}."),
        };
        self.banner = Some(Banner { title, detail });
    }
}

/// A terminal waiting for its key in the agent (the passphrase question, screen 1.6).
#[derive(Debug)]
pub(super) struct TerminalWait {
    /// The request id the agent answers with.
    pub id: u64,
    /// The profile or config host the terminal is for.
    pub target: HostRef,
    /// The SFTP window's pane and folder when the terminal comes from one: it starts in that
    /// folder once the key is ready.
    pub origin: Option<TerminalOrigin>,
}
