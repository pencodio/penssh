// Design screens: 2.1, 2.1b, 2.1c, 2.1d, 2.1e, 2.1f, 2.2, 2.2b, 2.3, 2.3b, 2.4, 2.5, 2.5b, 2.6,
// 2.6b, 2.6c, 2.6d, 2.7, 2.8, 2.9, 2.10, 2.11, 2.12, 2.12b, 2.12c, 2.13, 2.14, 2.16, 2.17,
// 2.17b, 2.18, 2.19.

//! The SFTP window: the banners (connect failed, lost connection, a failed operation), the status
//! bar with the connection status, the local and remote panes, the Queue and Log tabs, the
//! menus and dialogs, dragging rows between the panes and dropping files from Explorer. The
//! Queue tab is drawn in `queue_view.rs`, the transfer dialogs in `transfer_dialogs.rs`.
//!
//! The work runs in core (`penssh_core::sftp`): the window reads its snapshot each frame (rows
//! of the Queue tab, the open file-exists question, the counts of work left) and sends commands.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::Instant;

use eframe::egui::{
    self, Color32, Event, FontId, Key, Modifiers, Pos2, Rect, ScrollArea, Sense, Ui, Vec2,
};
use penssh_core::agent::{AgentKeys, Notify};
use penssh_core::drag_out::{self, Marker};
use penssh_core::engine::Engine;
use penssh_core::entry::EntryKind;
#[cfg(any(test, feature = "design-preview"))]
use penssh_core::fixtures;
use penssh_core::places::{self, Places, same_folder};
use penssh_core::secrets::Secret;
use penssh_core::sftp::{
    ChmodProgress, ConnectionState, Folder, ListKind, OpenPrompt, SftpCommand, SftpHandle,
    SftpSnapshot, Side,
};
use penssh_core::ssh::plan::{HostRef, Plan};
use penssh_core::ssh::{LogLevel, Prompt, PromptAnswer, Settings};
use penssh_core::terminal::TerminalKind;
#[cfg(any(test, feature = "design-preview"))]
use penssh_core::transfer::Direction;
use penssh_core::transfer::conflict::ClashAnswer;
#[cfg(any(test, feature = "design-preview"))]
use penssh_core::transfer::queue::{self, QueueRow, QueueSummary};

use crate::main_window::quit::BusyWindow;
use crate::sftp::archive_dialogs::ArchiveDialog;
use crate::sftp::explorer_drag::{DragOutcome, Shell};
use crate::sftp::explorer_drop;
use crate::sftp::loading_cover::{cover, cover_due_in};
use crate::sftp::pane::{KeyOutcome, Opened, Pane, group_thousands};
use crate::sftp::pane_view::{self, PaneEvent, PaneLook, PaneView};
use crate::sftp::permissions_dialog::{self, PermissionsDialog};
use crate::sftp::queue_view;
use crate::sftp::restored::{self, BannerButton, DiscardAnswer};
use crate::sftp::transfer_dialogs::{
    self, CloseAnswer, CloseBusyInfo, EditChangedInfo, EditChoice, FileExistsAnswer,
};
use crate::ui::dialog::{self, Badge, Head};
use crate::ui::icons::Icon;
use crate::ui::menu::{Menu, MenuItem, MenuOutcome};
use crate::ui::pen::{self, Button, ButtonKind, ButtonSize, InputStyle, Segment};
use crate::ui::theme::theme;
use crate::win::drag_out::WindowsShell;

mod archive;
mod connect_dialogs;
mod describe;
mod dialogs;
mod drag;
mod menus;
mod pane_actions;
mod panels;
mod terminal;
pub use panels::BottomTab;
#[cfg(any(test, feature = "design-preview"))]
mod preview;

pub(crate) use connect_dialogs::{host_key_changed_body, host_key_new_body};
use describe::{describe, describe_paths};

/// The height of the bottom panel with its border (`.bottom`).
const BOTTOM_HEIGHT: f32 = 172.0;

/// The height of the status bar at the bottom of the window (`.statusbar`).
const STATUS_BAR_HEIGHT: f32 = 28.0;

/// The dialog open over the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SftpDialog {
    /// Screen 2.2: the file-exists question of the snapshot.
    FileExists,
    /// Screen 2.2b: the "changed on the server" question of the snapshot.
    EditChanged,
    /// Screen 2.10: closing the window with work left.
    CloseBusy,
    /// The Discard question of the restored transfers (banner 2.1h).
    DiscardRestored,
    HostKeyNew,
    HostKeyChanged,
    Password,
    Delete,
    Name,
    /// Screens 2.12 and 2.12b: the Permissions dialog.
    Permissions,
    /// Screens 2.17, 2.17b and 2.18: the Compress and Extract to… dialogs.
    Archive,
}

/// What the window asks the app to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SftpAction {
    /// Open an SSH terminal for the same profile or config host, in a folder of the remote pane
    /// (its terminal button or the "Open in terminal" line).
    OpenTerminal {
        target: HostRef,
        /// The folder the terminal starts in.
        folder: Folder,
        /// What the server runs to start there (`terminal::remote_command`); None for the
        /// login folder.
        remote_command: Option<String>,
    },
    /// Open the default Windows terminal in a folder of the local pane.
    OpenLocalTerminal { folder: Folder },
}

/// The texts of the Delete dialog and what it deletes.
#[derive(Debug, Clone)]
struct DeleteInfo {
    side: Side,
    folder: Folder,
    entries: Vec<String>,
    title: String,
    intro: String,
    names: Vec<String>,
    note: String,
}

impl Default for DeleteInfo {
    /// An empty Delete dialog text, shown for no pane yet.
    ///
    /// @return the empty texts, for the local pane.
    fn default() -> Self {
        Self {
            side: Side::Local,
            folder: Folder::default(),
            entries: Vec::new(),
            title: String::new(),
            intro: String::new(),
            names: Vec::new(),
            note: String::new(),
        }
    }
}

/// What the Rename / New folder dialog is for.
#[derive(Debug, Clone)]
enum NameTarget {
    /// Renaming an entry of a pane.
    Rename { side: Side, old: String },
    /// Creating a folder in a pane.
    NewFolder { side: Side },
}

/// The Rename / New folder dialog.
#[derive(Debug, Clone)]
struct NameDialog {
    target: NameTarget,
    folder: Folder,
    heading: &'static str,
    action: &'static str,
    folder_text: String,
    text: String,
    error: String,
    /// Characters selected when the dialog opens: the name without its extension.
    stem: usize,
    /// The dialog just opened: select the stem and give the box the keyboard.
    fresh: bool,
}

/// What a menu line does.
#[derive(Debug, Clone, PartialEq, Eq)]
enum MenuAction {
    None,
    Open,
    /// Upload to, or Download to, the other pane's folder.
    Transfer,
    /// Download to… a folder picked in the Windows folder picker.
    DownloadTo,
    Rename,
    /// Permissions… on remote rows.
    Permissions,
    CopyPath,
    Delete,
    NewFolder,
    Refresh,
    Up,
    ToggleHidden,
    /// Open in terminal (screens 2.6, 2.6b, 2.6d and 2.16).
    OpenInTerminal,
    /// Compress… (screens 2.6, 2.6d and 2.16).
    Compress,
    /// Extract here (screen 2.16).
    ExtractHere,
    /// Extract to… (screen 2.16).
    ExtractTo,
    Drive(String),
    /// A bookmark: open its folder.
    OpenBookmark(String),
    /// "Bookmark this folder" or "Remove this bookmark".
    ToggleBookmark,
}

/// An open menu, the pane it belongs to and what its lines do.
struct OpenMenu {
    menu: Menu,
    side: Side,
    actions: Vec<MenuAction>,
    /// The Bookmarks list (its button shows pressed).
    bookmarks: bool,
}

/// Rows being dragged from one pane to the other.
#[derive(Debug, Clone)]
struct Drag {
    from_side: Side,
    /// "3 files".
    label: String,
    /// A fixed pointer position for the design preview; None follows the pointer.
    pos: Option<Pos2>,
    /// False after a drag out to Explorer came back, until the pointer is seen inside the
    /// window again; only then may leaving start a new drag out.
    may_leave: bool,
}

/// Files dragged in from Explorer that hover the window.
#[derive(Debug, Clone)]
struct ExplorerHover {
    paths: Vec<PathBuf>,
    /// "3 files", "1 folder" or "4 items".
    what: String,
}

/// Remote rows dropped on an Explorer folder view, waiting for core to find the folder.
struct DropLookup {
    /// Where core sends the folder, or None when there is no folder there.
    answer: Receiver<Option<PathBuf>>,
    /// The remote folder of the rows.
    from: Folder,
    names: Vec<String>,
    /// "3 files".
    what: String,
}

/// Everything one SFTP window shows.
pub struct SftpWindow {
    pub title: String,
    /// What the window connects to; None for the fixture window.
    target: Option<HostRef>,
    handle: SftpHandle,
    /// The snapshot version seen last.
    seen: u64,
    snapshot: SftpSnapshot,
    local: Pane,
    remote: Pane,
    local_view: PaneView,
    remote_view: PaneView,
    /// When each pane started waiting for a listing (egui time), for the spinner cover.
    local_waiting: Option<f64>,
    remote_waiting: Option<f64>,
    /// The pane toolbar actions and keys work on: the one clicked last.
    active_side: Side,
    show_hidden: bool,
    menu: Option<OpenMenu>,
    dialog: Option<SftpDialog>,
    delete: DeleteInfo,
    name: Option<NameDialog>,
    /// The open Permissions dialog.
    permissions: Option<PermissionsDialog>,
    /// The open Compress or Extract to… dialog.
    archive: Option<ArchiveDialog>,
    /// The tab shown in the bottom panel.
    pub bottom_tab: BottomTab,
    drag: Option<Drag>,
    /// Files from Explorer hovering the window, looked at once when they come in.
    explorer: Option<ExplorerHover>,
    /// The drop target text drawn for files from Explorer this frame (tests).
    #[cfg(test)]
    explorer_hint: Option<String>,
    /// A pointer position in physical screen pixels used instead of `GetCursorPos` (tests).
    fixed_screen_pointer: Option<(i32, i32)>,
    /// Dragging remote rows out to Explorer: the OLE drag and finding the drop folder.
    shell: Box<dyn Shell>,
    /// The folder the drag's marker file is made in (this PenSSH's temp folder); None means
    /// no drag out of the window.
    drag_temp: Option<PathBuf>,
    /// The drop folder core is still looking for after a drag out, and the rows to download.
    drop_lookup: Option<DropLookup>,
    /// How often the folder picker of "Download to…" opened (tests, which cannot show it).
    #[cfg(test)]
    pickers_opened: usize,
    /// The default terminal of Settings, which the local pane's terminal button opens; the app
    /// keeps it current.
    terminal: TerminalKind,
    /// What the window asks the app to do, handed over at the end of the frame.
    queued_action: Option<SftpAction>,
    /// The folder the picker answers in tests, or None for Cancel.
    #[cfg(test)]
    picked_folder: Option<PathBuf>,
    /// The prompt the open host key or password dialog answers.
    prompt: Option<OpenPrompt>,
    save_host_key: bool,
    /// The serial of the file-exists question the dialog was opened (or answered) for, so an
    /// answered question that core still shows does not open it again.
    asked_serial: Option<u64>,
    conflict_choice: ClashAnswer,
    conflict_same: bool,
    /// The serial of the "changed on the server" question the dialog was opened (or answered)
    /// for, like `asked_serial`.
    asked_edit_serial: Option<u64>,
    edit_changed: EditChangedInfo,
    edit_choice: EditChoice,
    close_busy: CloseBusyInfo,
    /// The banner of restored transfers (2.1h) was answered with Resume all or Discard.
    restored_banner_closed: bool,
    /// How many rows the open Discard question removes.
    discard_count: usize,
    /// The user answered Close window in the 2.10 dialog: the next close request goes through.
    close_confirmed: bool,
    /// Typed in the Password dialog; wiped when it closes and never logged.
    password: String,
    remember_password: bool,
    /// Give the Password box the keyboard on the next frame.
    focus_password: bool,
}

impl SftpWindow {
    /// Makes a window around a handle.
    ///
    /// @param title the profile or host name.
    /// @param target what it connects to, or None.
    /// @param handle the work in core.
    /// @param local_times true to show times in the local time zone.
    /// @return the window.
    fn around(
        title: &str,
        target: Option<HostRef>,
        handle: SftpHandle,
        local_times: bool,
    ) -> SftpWindow {
        let snapshot = handle.snapshot();
        let mut local = Pane::new(Side::Local);
        let mut remote = Pane::new(Side::Remote);
        local.local_times = local_times;
        remote.local_times = local_times;
        let mut window = SftpWindow {
            title: format!("{title} · SFTP · {}", penssh_core::DISPLAY_NAME),
            target,
            handle,
            terminal: TerminalKind::WindowsTerminal,
            queued_action: None,
            seen: 0,
            snapshot,
            local,
            remote,
            local_view: PaneView::default(),
            remote_view: PaneView::default(),
            local_waiting: None,
            remote_waiting: None,
            active_side: Side::Local,
            show_hidden: true,
            menu: None,
            dialog: None,
            delete: DeleteInfo::default(),
            name: None,
            permissions: None,
            archive: None,
            bottom_tab: BottomTab::Queue,
            drag: None,
            explorer: None,
            #[cfg(test)]
            explorer_hint: None,
            fixed_screen_pointer: None,
            shell: Box::new(WindowsShell),
            drag_temp: None,
            drop_lookup: None,
            #[cfg(test)]
            pickers_opened: 0,
            #[cfg(test)]
            picked_folder: None,
            prompt: None,
            save_host_key: true,
            asked_serial: None,
            conflict_choice: ClashAnswer::OverwriteIfNewer,
            conflict_same: true,
            asked_edit_serial: None,
            edit_changed: EditChangedInfo::default(),
            edit_choice: EditChoice::default(),
            close_busy: CloseBusyInfo::default(),
            restored_banner_closed: false,
            discard_count: 0,
            close_confirmed: false,
            password: String::new(),
            remember_password: true,
            focus_password: false,
        };
        window.sync(0.0);
        window
    }

    /// An SFTP window on the fixture data whose snapshot is changed before the window first
    /// reads it (tests: a pane that has not listed yet).
    ///
    /// @param title the profile name, for the window title.
    /// @param change what to change in the first snapshot.
    /// @return the window state.
    #[cfg(test)]
    pub fn with_fixtures_changed(
        title: &str,
        change: impl FnOnce(&mut SftpSnapshot),
    ) -> SftpWindow {
        let target = Some(HostRef::Profile(title.to_owned()));
        let mut handle = SftpHandle::fixtures(title);
        handle.edit_fixed(change);
        SftpWindow::around(title, target, handle, false)
    }

    /// An SFTP window filled with fixture data, as on screen 2.1.
    ///
    /// @param title the profile name, for the window title.
    /// @return the window state.
    #[cfg(any(test, feature = "design-preview"))]
    pub fn with_fixtures(title: &str) -> SftpWindow {
        // Open terminal acts on a profile of the same name; the preview does nothing with it.
        let target = Some(HostRef::Profile(title.to_owned()));
        let mut window = SftpWindow::around(title, target, SftpHandle::fixtures(title), false);
        // Screen 2.1 shows three photos selected in the local pane.
        window.local.press(Some(3), false, false);
        window.local.press(Some(5), false, true);
        window.local.cursor = None;
        window
    }

    /// An SFTP window that connects for real.
    ///
    /// @param engine the engine thread.
    /// @param plan what to connect to.
    /// @param agent the unlocked keys.
    /// @param places the app's store of last folders and bookmarks.
    /// @param notify wakes the UI after a change.
    /// @return the window.
    pub fn connect(
        engine: &Engine,
        plan: Plan,
        agent: AgentKeys,
        places: Places,
        notify: Notify,
    ) -> SftpWindow {
        let title = plan.title.clone();
        let target = plan.target.clone();
        let settings = Settings::for_user(engine, places);
        let handle = SftpHandle::start(engine, plan, agent, settings, notify);
        let mut window = SftpWindow::around(&title, Some(target), handle, true);
        window.drag_temp = engine.edit_temp();
        window
    }

    /// An SFTP window that could not start connecting: banner 2.1d with the reason.
    ///
    /// @param title the profile or host name.
    /// @param target what it was for.
    /// @param reason why.
    /// @param places the app's store; the window keeps only local bookmarks in it.
    /// @param notify wakes the UI after a bookmark was saved, or None.
    /// @return the window.
    pub fn failed(
        title: &str,
        target: Option<HostRef>,
        reason: &str,
        places: Places,
        notify: Option<Notify>,
    ) -> SftpWindow {
        let handle = SftpHandle::failed(title, reason, Some(places), notify);
        let mut window = SftpWindow::around(title, target, handle, true);
        let start = penssh_core::paths::home_dir()
            .and_then(|home| Folder::from_local_path(&home))
            .unwrap_or_else(|| Folder::local("C:", Vec::new()));
        window.list(Side::Local, start, ListKind::Open);
        window.handle.send(SftpCommand::Drives);
        window
    }

    /// Gives one of the panes.
    ///
    /// @param side the pane.
    /// @return the pane.
    fn pane(&mut self, side: Side) -> &mut Pane {
        match side {
            Side::Local => &mut self.local,
            Side::Remote => &mut self.remote,
        }
    }

    /// Gives the view state of one of the panes.
    ///
    /// @param side the pane.
    /// @return the view state.
    fn view(&mut self, side: Side) -> &mut PaneView {
        match side {
            Side::Local => &mut self.local_view,
            Side::Remote => &mut self.remote_view,
        }
    }

    /// Tells whether the remote pane can be used.
    ///
    /// @return true when connected.
    fn connected(&self) -> bool {
        self.snapshot.connection.is_connected()
    }

    /// Takes the newest snapshot from core: listings, the prompt, the connection state. `show`
    /// does it every frame; the app does it too for a window egui does not draw (minimized or
    /// covered), before it reads what the window still has to do.
    ///
    /// @param now the egui time, for the spinner cover.
    pub fn sync(&mut self, now: f64) {
        let Some(snapshot) = self.handle.changed_since(&mut self.seen) else {
            return;
        };
        for side in [Side::Local, Side::Remote] {
            let pane_snapshot = snapshot.pane(side);
            if let Some(listing) = pane_snapshot.listing.as_ref()
                && self.pane(side).apply(listing)
            {
                self.view(side).scroll_to_cursor = true;
            }
            if let Some(folder) = pane_snapshot.opening.as_ref() {
                self.pane(side).show_opening(folder);
            }
            self.pane(side)
                .follow_request(pane_snapshot.loading, pane_snapshot.failed_lists);
            self.pane(side).home.clone_from(&pane_snapshot.home);
            self.view(side)
                .take_folder_names(&pane_snapshot.folder_names);
            let waiting = match side {
                Side::Local => &mut self.local_waiting,
                Side::Remote => &mut self.remote_waiting,
            };
            if !pane_snapshot.loading {
                *waiting = None;
            } else if waiting.is_none() {
                *waiting = Some(now);
            }
        }
        if snapshot.connection.is_connected() && !self.snapshot.connection.is_connected() {
            // Remote folders asked for while connecting had no answer: ask again.
            self.remote_view.ask_folder_names_again();
        }
        let new_prompt = snapshot.prompt.clone();
        if new_prompt.as_ref().map(|open| open.serial)
            != self.prompt.as_ref().map(|open| open.serial)
        {
            self.open_prompt(new_prompt);
        }
        self.snapshot = snapshot;
    }

    /// Shows the dialog of a new prompt, or closes the one of a prompt that went away.
    ///
    /// @param prompt the prompt, or None.
    fn open_prompt(&mut self, prompt: Option<OpenPrompt>) {
        if self.prompt.is_some()
            && matches!(
                self.dialog,
                Some(SftpDialog::HostKeyNew | SftpDialog::HostKeyChanged | SftpDialog::Password)
            )
        {
            self.dialog = None;
            self.wipe_password();
        }
        self.forget_covered_question();
        self.prompt = prompt;
        self.show_prompt_dialog();
    }

    /// Opens the dialog of the open prompt, if there is one.
    fn show_prompt_dialog(&mut self) {
        let Some(open) = self.prompt.as_ref() else {
            return;
        };
        self.menu = None;
        self.name = None;
        self.dialog = Some(match &open.prompt {
            Prompt::HostKeyNew { .. } => {
                self.save_host_key = true;
                SftpDialog::HostKeyNew
            }
            Prompt::HostKeyChanged { .. } => SftpDialog::HostKeyChanged,
            Prompt::Password { can_remember, .. } => {
                self.remember_password = *can_remember;
                self.focus_password = true;
                SftpDialog::Password
            }
            Prompt::Passphrase { .. } => {
                self.remember_password = false;
                self.focus_password = true;
                SftpDialog::Password
            }
        });
    }

    /// Sends the answer to the open prompt and closes its dialog.
    ///
    /// @param answer the answer.
    fn answer(&mut self, answer: PromptAnswer) {
        if let Some(open) = self.prompt.take() {
            self.handle.send(SftpCommand::Answer {
                serial: open.serial,
                answer,
            });
        }
        self.wipe_password();
    }

    /// Empties the password box and the text egui keeps for it.
    fn wipe_password(&mut self) {
        // Secret::take wipes the text it takes; the secret is then dropped and wiped too.
        drop(Secret::take(&mut self.password));
    }

    /// Asks core for a listing.
    ///
    /// @param side the pane.
    /// @param folder the folder.
    /// @param kind why.
    fn list(&mut self, side: Side, folder: Folder, kind: ListKind) {
        if side == Side::Remote && !self.connected() {
            return;
        }
        if kind != ListKind::Refresh {
            self.pane(side).request(folder.clone());
        }
        self.handle.send(SftpCommand::List { side, folder, kind });
    }

    /// Draws the window and handles its input.
    ///
    /// @param ui the whole window.
    /// @return what the app should do, if anything.
    pub fn show(&mut self, ui: &mut Ui) -> Option<SftpAction> {
        let theme = theme();
        let now = ui.input(|input| input.time);
        self.sync(now);
        let whole = ui.max_rect();
        ui.painter().rect_filled(whole, 0.0, theme.paper);
        self.handle_keys(ui.ctx());

        let status_bar = Rect::from_min_max(
            Pos2::new(whole.left(), whole.bottom() - STATUS_BAR_HEIGHT),
            whole.max,
        );
        self.status_bar(ui, status_bar);
        let mut top = whole.top();
        if !matches!(
            self.snapshot.connection,
            ConnectionState::Connected | ConnectionState::Connecting
        ) {
            let banner = Rect::from_min_size(
                Pos2::new(whole.left() + 12.0, top + 12.0),
                Vec2::new(whole.width() - 24.0, 44.0),
            );
            self.connection_banner(ui, banner);
            top = banner.bottom();
        }
        if self.snapshot.error.is_some() {
            let banner = Rect::from_min_size(
                Pos2::new(whole.left() + 12.0, top + 12.0),
                Vec2::new(whole.width() - 24.0, 44.0),
            );
            self.error_banner(ui, banner);
            top = banner.bottom();
        }
        if self.snapshot.restored > 0 && !self.restored_banner_closed {
            let banner = restored::banner_rect(whole, top);
            self.restored_banner(ui, banner);
            top = banner.bottom();
        }
        let bottom = Rect::from_min_max(
            Pos2::new(whole.left() + 12.0, status_bar.top() - 12.0 - BOTTOM_HEIGHT),
            Pos2::new(whole.right() - 12.0, status_bar.top() - 12.0),
        );
        let panes = Rect::from_min_max(
            Pos2::new(whole.left() + 12.0, top + 12.0),
            Pos2::new(whole.right() - 12.0, bottom.top() - 12.0),
        );
        let half = (panes.width() - 12.0) / 2.0;
        let local_rect = Rect::from_min_size(panes.min, Vec2::new(half, panes.height()));
        let remote_rect =
            Rect::from_min_max(Pos2::new(local_rect.right() + 12.0, panes.top()), panes.max);

        let local_look = PaneLook {
            active: self.active_side.is_local(),
            show_hidden: self.show_hidden,
            cover: cover(self.local_waiting, now, self.local.loaded),
            busy: self.snapshot.local.busy,
            bookmarks_open: self.bookmarks_open(Side::Local),
            bookmarks_off: self.bookmarks_off(Side::Local),
            transfer_off: self.transfer_blocker(Side::Local),
            terminal_off: self.terminal_blocker(Side::Local),
            terminal_tip: self.terminal_tip(Side::Local),
            ..PaneLook::default()
        };
        let events = pane_view::show(
            ui,
            local_rect,
            &mut self.local,
            &mut self.local_view,
            &local_look,
        );
        self.handle_pane_events(ui.ctx(), Side::Local, events);
        let remote_look = self.remote_look(now);
        let events = pane_view::show(
            ui,
            remote_rect,
            &mut self.remote,
            &mut self.remote_view,
            &remote_look,
        );
        self.handle_pane_events(ui.ctx(), Side::Remote, events);

        self.bottom_panel(ui, bottom);
        // A dialog that opens now (a file-exists question) ends a drag before it can drop.
        self.follow_file_exists();
        self.drag_and_drop(ui);
        self.follow_drop_lookup(ui.ctx());
        self.explorer_drop(ui);
        self.show_dialog(ui.ctx());
        self.show_menu(ui.ctx());
        if let ConnectionState::Reconnecting {
            next_attempt_at: Some(_),
            ..
        } = self.snapshot.connection
        {
            // The countdown changes every second.
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(250));
        }
        // A pane that waits for a listing repaints once its Loading cover is due; the listing
        // itself wakes the window when it comes.
        let due = [
            cover_due_in(self.local_waiting, now, self.local.loaded),
            cover_due_in(self.remote_waiting, now, self.remote.loaded),
        ];
        if let Some(seconds) = due.into_iter().flatten().reduce(f64::min) {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs_f64(seconds));
        }
        self.queued_action.take()
    }

    /// How the remote pane is drawn: empty after a failed first connection, dimmed while the
    /// connection is down, covered while connecting or listing.
    ///
    /// @param now the egui time.
    /// @return the look.
    fn remote_look(&self, now: f64) -> PaneLook {
        let state = &self.snapshot.connection;
        let (dimmed, empty, cover_text, suffix) = match state {
            ConnectionState::Connecting => (false, false, Some("Connecting…"), String::new()),
            ConnectionState::Connected => (
                false,
                false,
                cover(self.remote_waiting, now, self.remote.loaded),
                String::new(),
            ),
            ConnectionState::Failed { .. } => (true, true, None, String::new()),
            ConnectionState::Reconnecting { lost_at, .. }
            | ConnectionState::Disconnected { lost_at, .. } => (
                true,
                !self.remote.loaded,
                None,
                format!(" · as of {lost_at}"),
            ),
        };
        PaneLook {
            active: self.active_side == Side::Remote,
            dimmed,
            cover: cover_text,
            empty,
            busy: self.snapshot.remote.busy,
            progress: self
                .snapshot
                .permissions
                .as_ref()
                .and_then(ChmodProgress::footer_text),
            show_hidden: self.show_hidden,
            footer_suffix: suffix,
            bookmarks_open: self.bookmarks_open(Side::Remote),
            bookmarks_off: self.bookmarks_off(Side::Remote),
            transfer_off: self.transfer_blocker(Side::Remote),
            terminal_off: self.terminal_blocker(Side::Remote),
            terminal_tip: self.terminal_tip(Side::Remote),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ChmodProgress, SftpWindow};
    use eframe::egui;

    #[test]
    fn the_remote_footer_counts_items_while_several_are_changed() {
        let ctx = egui::Context::default();
        let mut window = SftpWindow::with_fixtures("web-01");
        assert_eq!(window.remote_look(0.0).progress, None);
        assert!(window.show_screen(&ctx, "2.12c"));
        let look = window.remote_look(0.0);
        assert!(look.busy, "the footer spinner runs");
        assert_eq!(
            look.progress.as_deref(),
            Some("Changing permissions… 340 of 1 204+ items")
        );
        // One item: no count, only the spinner after the normal footer.
        window.edit_snapshot(|snapshot| {
            snapshot.permissions = Some(ChmodProgress {
                done: 0,
                total: 1,
                more: false,
            });
        });
        let look = window.remote_look(0.0);
        assert!(look.busy);
        assert_eq!(look.progress, None);
        // Finished: the normal footer again.
        window.edit_snapshot(|snapshot| {
            snapshot.permissions = None;
            snapshot.remote.busy = false;
        });
        let look = window.remote_look(0.0);
        assert!(!look.busy);
        assert_eq!(look.progress, None);
    }
}
