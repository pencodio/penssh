// Design screens: 2.1, 2.1d, 2.5, 2.5b (the terminal button of each pane), 2.6, 2.6b, 2.6d, 2.16
// (the "Open in terminal" menu line).

//! The terminal side of the SFTP window: when a pane's terminal button and the "Open in terminal"
//! menu line are on, which folder they open, the action handed to the app and the Log line the
//! app's answer becomes. The terminal itself is started by the main window (milestone 14).

use penssh_core::sftp::{Folder, Side};
use penssh_core::terminal::{self, TerminalKind};

use super::{Icon, LogLevel, MenuAction, MenuItem, SftpAction, SftpCommand, SftpWindow};
use crate::main_window::folder_terminal::TerminalReport;

/// The tooltip of the remote button and menu line while the pane has no folder yet.
const REMOTE_LOADING: &str = "The server folder is still loading.";

/// The tooltip of the local button and menu line while the pane has no folder yet.
const LOCAL_LOADING: &str = "The folder is still loading.";

/// The tooltip of the remote button and menu line in a window with no server behind it.
const NO_SERVER: &str = "This window has no server to open a terminal for.";

impl SftpWindow {
    /// Sets the terminal the local pane's button opens: the default terminal of Settings.
    ///
    /// @param kind the terminal.
    pub fn set_terminal(&mut self, kind: TerminalKind) {
        self.terminal = kind;
    }

    /// Why the terminal button or menu line of a pane is off. The remote one stays on while the
    /// connection is down, once a folder was shown: the terminal makes its own connection.
    ///
    /// @param side the pane.
    /// @return the tooltip, or None when the button works.
    pub(super) fn terminal_blocker(&self, side: Side) -> Option<&'static str> {
        match side {
            Side::Local => (!self.local.loaded).then_some(LOCAL_LOADING),
            Side::Remote => {
                if self.target.is_none() {
                    Some(NO_SERVER)
                } else if !self.remote.loaded {
                    Some(REMOTE_LOADING)
                } else {
                    None
                }
            }
        }
    }

    /// The tooltip of a pane's terminal button while it is on.
    ///
    /// @param side the pane.
    /// @return "Open Windows Terminal in this folder" or "Open an SSH terminal in this folder".
    pub(super) fn terminal_tip(&self, side: Side) -> String {
        match side {
            Side::Local => format!("Open {} in this folder", self.terminal.label()),
            Side::Remote => "Open an SSH terminal in this folder".to_owned(),
        }
    }

    /// The "Open in terminal" line of the row and empty-space menus.
    ///
    /// @param side the pane the menu belongs to.
    /// @return the line and what it does.
    pub(super) fn terminal_menu_line(&self, side: Side) -> (MenuItem, MenuAction) {
        let blocker = self.terminal_blocker(side);
        let line = MenuItem::new("Open in terminal", "", Some(Icon::Terminal))
            .off_when(blocker.is_some(), blocker.unwrap_or(""));
        (line, MenuAction::OpenInTerminal)
    }

    /// The pane's terminal button was clicked: opens a terminal in the folder the pane shows
    /// (not a path typed in the address bar and not yet opened).
    ///
    /// @param side the pane.
    pub(super) fn open_pane_terminal(&mut self, side: Side) {
        let folder = self.pane_of(side == Side::Local).folder();
        self.open_terminal(side, folder);
    }

    /// The "Open in terminal" line was chosen: opens a terminal in the right-clicked folder row
    /// (or link to a folder), else in the pane's folder (a file row, several rows, empty space).
    ///
    /// @param side the pane the menu belongs to.
    pub(super) fn open_menu_terminal(&mut self, side: Side) {
        let pane = self.pane_of(side == Side::Local);
        let mut folder = pane.folder();
        if let [entry] = pane.selected_entries().as_slice()
            && entry.opens_as_folder()
        {
            folder.parts.push(entry.name.clone());
        }
        self.open_terminal(side, folder);
    }

    /// Asks the app for a terminal in a folder, when the pane's button would be on.
    ///
    /// @param side the pane.
    /// @param folder where the terminal starts.
    fn open_terminal(&mut self, side: Side, folder: Folder) {
        if self.terminal_blocker(side).is_some() {
            return;
        }
        self.active_local = side == Side::Local;
        self.queued_action = match side {
            Side::Local => Some(SftpAction::OpenLocalTerminal { folder }),
            Side::Remote => self.target.clone().map(|target| {
                let remote_command = terminal::remote_command(&folder, self.remote.home.as_ref());
                SftpAction::OpenTerminal {
                    target,
                    folder,
                    remote_command,
                }
            }),
        };
    }

    /// Writes the Log line for a terminal this window asked for: "Opened a terminal in <folder>"
    /// (remote: "Opened an SSH terminal in <folder>") or "Could not open a terminal: <reason>".
    ///
    /// @param report how the app's attempt ended.
    pub fn log_terminal(&mut self, report: &TerminalReport) {
        let (level, text) = match &report.result {
            Ok(()) => {
                let what = match report.origin.side {
                    Side::Local => "a terminal",
                    Side::Remote => "an SSH terminal",
                };
                (
                    LogLevel::Info,
                    format!("Opened {what} in {}", report.origin.folder.text()),
                )
            }
            Err(reason) => (
                LogLevel::Error,
                format!("Could not open a terminal: {reason}"),
            ),
        };
        self.handle.send(SftpCommand::AddLog { level, text });
    }

    /// Makes the window forget what it connects to (tests of a window without a target).
    #[cfg(test)]
    pub fn forget_target(&mut self) {
        self.target = None;
    }
}
