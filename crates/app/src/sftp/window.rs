// Design screens: 2.1, 2.1b, 2.1c, 2.1d, 2.1e, 2.1f, 2.2, 2.2b, 2.3, 2.3b, 2.4, 2.5, 2.5b, 2.6,
// 2.6b, 2.6c, 2.6d, 2.7, 2.8, 2.9, 2.10, 2.11, 2.12, 2.12b, 2.12c, 2.13, 2.14.

//! The SFTP window: the toolbar and connection status, the banners (connect failed, lost
//! connection, a failed operation), the local and remote panes, the Queue and Log tabs, the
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
use penssh_core::entry::{Entry, EntryKind};
#[cfg(any(test, feature = "design-preview"))]
use penssh_core::fixtures;
use penssh_core::places::{self, Places, same_folder};
use penssh_core::secrets::Secret;
use penssh_core::sftp::{
    ChmodProgress, ConnectionState, Folder, ListKind, OpenPrompt, SftpCommand, SftpHandle,
    SftpSnapshot,
};
use penssh_core::ssh::plan::{HostRef, Plan};
use penssh_core::ssh::{LogLevel, Prompt, PromptAnswer, Settings};
#[cfg(any(test, feature = "design-preview"))]
use penssh_core::transfer::Direction;
use penssh_core::transfer::conflict::ClashAnswer;
#[cfg(any(test, feature = "design-preview"))]
use penssh_core::transfer::queue::{self, QueueRow, QueueSummary};

use crate::main_window::quit::BusyWindow;
use crate::sftp::explorer_drag::{DragOutcome, Shell};
use crate::sftp::explorer_drop;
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

/// The height of the bottom panel with its border (`.bottom`).
const BOTTOM_HEIGHT: f32 = 172.0;
/// A listing that takes longer than this (seconds) gets the spinner cover.
const COVER_AFTER: f64 = 0.2;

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
}

/// What the window asks the app to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SftpAction {
    /// Open a terminal for the same profile or config host (toolbar).
    OpenTerminal(HostRef),
}

/// The texts of the Delete dialog and what it deletes.
#[derive(Debug, Clone, Default)]
struct DeleteInfo {
    local: bool,
    folder: Folder,
    entries: Vec<String>,
    title: String,
    intro: String,
    names: Vec<String>,
    note: String,
}

/// What the Rename / New folder dialog is for.
#[derive(Debug, Clone)]
enum NameTarget {
    /// Renaming an entry of a pane.
    Rename { local: bool, old: String },
    /// Creating a folder in a pane.
    NewFolder { local: bool },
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
    Drive(String),
    /// A bookmark: open its folder.
    OpenBookmark(String),
    /// "Bookmark this folder" or "Remove this bookmark".
    ToggleBookmark,
}

/// An open menu, the pane it belongs to and what its lines do.
struct OpenMenu {
    menu: Menu,
    local: bool,
    actions: Vec<MenuAction>,
    /// The Bookmarks list (its button shows pressed).
    bookmarks: bool,
}

/// Rows being dragged from one pane to the other.
#[derive(Debug, Clone)]
struct Drag {
    from_local: bool,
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
    active_local: bool,
    show_hidden: bool,
    menu: Option<OpenMenu>,
    dialog: Option<SftpDialog>,
    delete: DeleteInfo,
    name: Option<NameDialog>,
    /// The open Permissions dialog.
    permissions: Option<PermissionsDialog>,
    /// 0 Queue, 1 Log.
    pub bottom_tab: usize,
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
        let mut local = Pane::new(true);
        let mut remote = Pane::new(false);
        local.local_times = local_times;
        remote.local_times = local_times;
        let mut window = SftpWindow {
            title: format!("{title} · SFTP · {}", penssh_core::DISPLAY_NAME),
            target,
            handle,
            seen: 0,
            snapshot,
            local,
            remote,
            local_view: PaneView::default(),
            remote_view: PaneView::default(),
            local_waiting: None,
            remote_waiting: None,
            active_local: true,
            show_hidden: true,
            menu: None,
            dialog: None,
            delete: DeleteInfo::default(),
            name: None,
            permissions: None,
            bottom_tab: 0,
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
        window.local.press(3, false, false);
        window.local.press(5, false, true);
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
        window.list(true, start, ListKind::Open);
        window.handle.send(SftpCommand::Drives);
        window
    }

    /// Gives one of the panes.
    ///
    /// @param local true for the local pane.
    /// @return the pane.
    fn pane(&mut self, local: bool) -> &mut Pane {
        if local {
            &mut self.local
        } else {
            &mut self.remote
        }
    }

    /// Gives the view state of one of the panes.
    ///
    /// @param local true for the local pane.
    /// @return the view state.
    fn view(&mut self, local: bool) -> &mut PaneView {
        if local {
            &mut self.local_view
        } else {
            &mut self.remote_view
        }
    }

    /// Tells whether the remote pane can be used.
    ///
    /// @return true when connected.
    fn connected(&self) -> bool {
        self.snapshot.connection.is_connected()
    }

    /// Takes the newest snapshot from core: listings, the prompt, the connection state.
    ///
    /// @param now the egui time, for the spinner cover.
    fn sync(&mut self, now: f64) {
        let Some(snapshot) = self.handle.changed_since(&mut self.seen) else {
            return;
        };
        for local in [true, false] {
            let pane_snapshot = snapshot.pane(local);
            if let Some(listing) = pane_snapshot.listing.as_ref()
                && self.pane(local).apply(listing)
            {
                self.view(local).scroll_to_cursor = true;
            }
            if let Some(folder) = pane_snapshot.opening.as_ref() {
                self.pane(local).show_opening(folder);
            }
            self.pane(local)
                .follow_request(pane_snapshot.loading, pane_snapshot.failed_lists);
            self.pane(local).home.clone_from(&pane_snapshot.home);
            self.view(local)
                .take_folder_names(&pane_snapshot.folder_names);
            let waiting = if local {
                &mut self.local_waiting
            } else {
                &mut self.remote_waiting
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
    /// @param local the pane.
    /// @param folder the folder.
    /// @param kind why.
    fn list(&mut self, local: bool, folder: Folder, kind: ListKind) {
        if !local && !self.connected() {
            return;
        }
        if kind != ListKind::Refresh {
            self.pane(local).request(folder.clone());
        }
        self.handle.send(SftpCommand::List {
            local,
            folder,
            kind,
        });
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

        let toolbar = Rect::from_min_size(whole.min, Vec2::new(whole.width(), 53.0));
        let action = self.toolbar(ui, toolbar);
        let mut top = toolbar.bottom();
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
            Pos2::new(whole.left() + 12.0, whole.bottom() - 12.0 - BOTTOM_HEIGHT),
            Pos2::new(whole.right() - 12.0, whole.bottom() - 12.0),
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
            active: self.active_local,
            show_hidden: self.show_hidden,
            cover: cover(self.local_waiting, now, self.local.loaded),
            busy: self.snapshot.local.busy,
            bookmarks_open: self.bookmarks_open(true),
            bookmarks_off: self.bookmarks_off(true),
            transfer_off: self.transfer_blocker(true),
            ..PaneLook::default()
        };
        let events = pane_view::show(
            ui,
            local_rect,
            &mut self.local,
            &mut self.local_view,
            &local_look,
        );
        self.handle_pane_events(ui.ctx(), true, events);
        let remote_look = self.remote_look(now);
        let events = pane_view::show(
            ui,
            remote_rect,
            &mut self.remote,
            &mut self.remote_view,
            &remote_look,
        );
        self.handle_pane_events(ui.ctx(), false, events);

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
        if self.local_waiting.is_some() || self.remote_waiting.is_some() {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(100));
        }
        action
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
            active: !self.active_local,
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
            bookmarks_open: self.bookmarks_open(false),
            bookmarks_off: self.bookmarks_off(false),
            transfer_off: self.transfer_blocker(false),
        }
    }

    // ------------------------------------------------------------------ toolbar and banners

    /// Draws the toolbar and the connection status (`.toolbar`, `.status`).
    ///
    /// @param ui the window.
    /// @param rect the toolbar.
    /// @return Open terminal, when clicked.
    fn toolbar(&mut self, ui: &mut Ui, rect: Rect) -> Option<SftpAction> {
        let theme = theme();
        ui.painter().rect_filled(rect, 0.0, theme.surface);
        pen::hline(
            ui,
            rect.left(),
            rect.right(),
            rect.bottom() - 1.0,
            theme.line,
        );
        let mut open_terminal = false;
        pen::place(
            ui,
            rect.shrink2(Vec2::new(12.0, 10.0)),
            pen::row(),
            "sftp-toolbar",
            |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if Button::new("Open terminal")
                    .icon(Icon::Terminal)
                    .enabled(self.target.is_some())
                    .show(ui)
                    .clicked()
                {
                    open_terminal = true;
                }
                ui.with_layout(pen::row_from_right(), |ui| self.status(ui));
            },
        );
        if open_terminal {
            return self.target.clone().map(SftpAction::OpenTerminal);
        }
        None
    }

    /// Draws the connection status at the right of the toolbar.
    ///
    /// @param ui the toolbar, laid out from the right.
    fn status(&self, ui: &mut Ui) {
        let theme = theme();
        let small = theme.body(12.0);
        let mono = theme.mono(12.0);
        let address = self.snapshot.address.clone();
        let (dot, parts): (Color32, Vec<(String, FontId, Color32)>) =
            match &self.snapshot.connection {
                ConnectionState::Connected => (
                    theme.ok,
                    vec![
                        ("Connected · ".to_owned(), small, theme.muted),
                        (address, mono, theme.muted),
                    ],
                ),
                ConnectionState::Connecting => {
                    let mut parts = vec![
                        ("Connecting to ".to_owned(), small.clone(), theme.muted),
                        (address, mono, theme.muted),
                    ];
                    if let Some(via) = self.snapshot.via.as_deref() {
                        parts.push((format!(" via {via}"), small.clone(), theme.muted));
                    }
                    parts.push(("…".to_owned(), small, theme.muted));
                    (theme.warn, parts)
                }
                ConnectionState::Reconnecting { .. } => (
                    theme.warn,
                    vec![
                        ("Reconnecting".to_owned(), small.clone(), theme.warn_text),
                        (" · ".to_owned(), small, theme.muted),
                        (address, mono, theme.muted),
                    ],
                ),
                ConnectionState::Failed { .. } => (
                    theme.error_dot,
                    vec![
                        ("Not connected".to_owned(), small.clone(), theme.error_text),
                        (" · ".to_owned(), small, theme.muted),
                        (address, mono, theme.muted),
                    ],
                ),
                ConnectionState::Disconnected { .. } => (
                    theme.error_dot,
                    vec![
                        ("Disconnected".to_owned(), small.clone(), theme.error_text),
                        (" · ".to_owned(), small, theme.muted),
                        (address, mono, theme.muted),
                    ],
                ),
            };
        let mut job = egui::text::LayoutJob::default();
        for (text, font, color) in parts {
            job.append(
                &text,
                0.0,
                egui::TextFormat {
                    font_id: font,
                    color,
                    ..Default::default()
                },
            );
        }
        let galley = ui.painter().layout_job(job);
        let (rect, _) = ui.allocate_exact_size(
            Vec2::new(8.0 + 6.0 + galley.size().x, galley.size().y),
            Sense::hover(),
        );
        ui.painter()
            .circle_filled(Pos2::new(rect.left() + 4.0, rect.center().y), 4.0, dot);
        ui.painter().galley(
            Pos2::new(rect.left() + 14.0, rect.top()),
            galley,
            theme.muted,
        );
    }

    /// Draws the banner of a failed first connection (screen 2.1d) or a lost connection
    /// (screens 2.5 and 2.5b).
    ///
    /// @param ui the window.
    /// @param rect the banner.
    fn connection_banner(&mut self, ui: &mut Ui, rect: Rect) {
        let theme = theme();
        let state = self.snapshot.connection.clone();
        let reconnecting = matches!(state, ConnectionState::Reconnecting { .. });
        let failed = matches!(state, ConnectionState::Failed { .. });
        let (fill, border) = if reconnecting {
            (theme.warn_box, theme.warn_border)
        } else {
            (theme.error_box, theme.error_border)
        };
        ui.painter().rect(
            rect,
            8.0,
            fill,
            egui::Stroke::new(1.0, border),
            egui::StrokeKind::Inside,
        );
        let paused = match queue_view::paused_count(&self.snapshot.queue) {
            0 => String::new(),
            1 => " 1 transfer is paused".to_owned(),
            count => format!(" {count} transfers are paused"),
        };
        let (bold, rest) = match &state {
            ConnectionState::Failed { reason } => {
                ("Could not connect.".to_owned(), format!(" {reason}"))
            }
            ConnectionState::Reconnecting {
                lost_at,
                reason,
                attempt,
                attempts,
                next_attempt_at,
            } => {
                let when = match next_attempt_at {
                    Some(at) => {
                        let left = at.saturating_duration_since(Instant::now());
                        format!(
                            " in {} s",
                            left.as_secs() + u64::from(left.subsec_nanos() > 0)
                        )
                    }
                    None => String::new(),
                };
                let paused = if paused.is_empty() {
                    String::new()
                } else {
                    format!("{paused}.")
                };
                (
                    format!(
                        "Connection lost at {lost_at}. Reconnecting, attempt {attempt} of {attempts}{when}…"
                    ),
                    format!(" {reason}{paused}"),
                )
            }
            ConnectionState::Disconnected {
                lost_at, attempts, ..
            } => {
                let paused = if paused.is_empty() {
                    String::new()
                } else {
                    format!("{paused} and continue after reconnecting.")
                };
                (
                    format!("Disconnected since {lost_at}."),
                    format!(" {attempts} attempts to reconnect failed.{paused}"),
                )
            }
            _ => return,
        };
        // The failed banner is a red note (`.note-err`); the lost-connection banners use ink.
        let text_color = if failed { theme.error_text } else { theme.ink };
        let mut clicked = None;
        pen::place(
            ui,
            Rect::from_min_max(
                rect.min + Vec2::new(12.0, 8.0),
                rect.max - Vec2::new(8.0, 8.0),
            ),
            pen::row(),
            "connection-banner",
            |ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                if reconnecting {
                    let (spot, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                    pen::spinner(ui, spot.center(), theme.warn_border, theme.warn);
                } else {
                    pen::icon(ui, Icon::Plug, 16.0, theme.error_dot);
                }
                let buttons = if reconnecting { 230.0 } else { 120.0 };
                let text_width = ui.available_width() - buttons;
                ui.allocate_ui(Vec2::new(text_width, 28.0), |ui| {
                    ui.set_width(text_width);
                    pen::spans(
                        ui,
                        &[
                            (&bold, theme.bold(13.0), text_color),
                            (&rest, theme.body(13.0), text_color),
                        ],
                    );
                });
                ui.with_layout(pen::row_from_right(), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let label = if failed {
                        "Retry"
                    } else if reconnecting {
                        "Reconnect now"
                    } else {
                        "Reconnect"
                    };
                    if Button::primary(label)
                        .icon(Icon::Refresh)
                        .icon_size(14.0)
                        .size(ButtonSize::Small)
                        .show(ui)
                        .clicked()
                    {
                        clicked = Some(SftpCommand::Reconnect);
                    }
                    if reconnecting
                        && Button::new("Stop")
                            .size(ButtonSize::Small)
                            .show(ui)
                            .clicked()
                    {
                        clicked = Some(SftpCommand::StopReconnecting);
                    }
                });
            },
        );
        if let Some(command) = clicked {
            self.handle.send(command);
        }
    }

    /// Draws the banner of transfers left from an earlier run (screen 2.1h). Resume all sends
    /// the command and closes the banner; Discard asks first.
    ///
    /// @param ui the window.
    /// @param rect the banner.
    fn restored_banner(&mut self, ui: &mut Ui, rect: Rect) {
        let count = self.snapshot.restored;
        match restored::banner(ui, rect, count, &self.snapshot.title) {
            Some(BannerButton::ResumeAll) => {
                self.handle.send(SftpCommand::ResumeAll);
                self.restored_banner_closed = true;
            }
            Some(BannerButton::Discard) => {
                self.discard_count = count;
                self.menu = None;
                self.dialog = Some(SftpDialog::DiscardRestored);
            }
            None => {}
        }
    }

    /// Draws the Discard question of the restored transfers (the shape of screen 2.7). Discard
    /// sends the command and closes the banner; Cancel is the default.
    ///
    /// @param ctx the egui context.
    /// @param id the dialog id.
    /// @return true when it closes.
    fn discard_restored_dialog(&mut self, ctx: &egui::Context, id: egui::Id) -> bool {
        match restored::discard_dialog(ctx, id, self.discard_count) {
            Some(DiscardAnswer::Discard) => {
                self.handle.send(SftpCommand::DiscardRestored);
                self.restored_banner_closed = true;
                true
            }
            Some(DiscardAnswer::Cancel) => true,
            None => false,
        }
    }

    /// Draws the banner of a failed operation (screen 2.1e): the title in bold, the reason and
    /// an x that closes it.
    ///
    /// @param ui the window.
    /// @param rect the banner.
    fn error_banner(&mut self, ui: &mut Ui, rect: Rect) {
        let theme = theme();
        let Some(error) = self.snapshot.error.clone() else {
            return;
        };
        ui.painter().rect(
            rect,
            8.0,
            theme.error_box,
            egui::Stroke::new(1.0, theme.error_border),
            egui::StrokeKind::Inside,
        );
        let mut dismiss = false;
        pen::place(
            ui,
            Rect::from_min_max(
                rect.min + Vec2::new(12.0, 8.0),
                rect.max - Vec2::new(8.0, 8.0),
            ),
            pen::row(),
            "error-banner",
            |ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                pen::icon(ui, Icon::Warn, 16.0, theme.error_dot);
                let text_width = ui.available_width() - 40.0;
                let rest = format!(" {}", error.reason);
                ui.allocate_ui(Vec2::new(text_width, 28.0), |ui| {
                    ui.set_width(text_width);
                    pen::spans(
                        ui,
                        &[
                            (&error.title, theme.bold(13.0), theme.error_text),
                            (&rest, theme.body(13.0), theme.error_text),
                        ],
                    );
                });
                ui.with_layout(pen::row_from_right(), |ui| {
                    let (square, response) =
                        ui.allocate_exact_size(Vec2::splat(24.0), Sense::click());
                    Icon::X.paint(
                        ui,
                        Rect::from_center_size(square.center(), Vec2::splat(14.0)),
                        theme.error_text,
                    );
                    response.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::Role::Button, true, "Dismiss")
                    });
                    if response
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        dismiss = true;
                    }
                });
            },
        );
        if dismiss {
            self.handle.send(SftpCommand::DismissError);
        }
    }

    // ------------------------------------------------------------------ bottom panel

    /// Draws the bottom panel with the Queue and Log tabs (`.bottom`).
    ///
    /// @param ui the window.
    /// @param rect the panel.
    fn bottom_panel(&mut self, ui: &mut Ui, rect: Rect) {
        let theme = theme();
        pen::paint_card(ui, rect);
        let tabs = Rect::from_min_size(rect.min, Vec2::new(rect.width(), 45.0));
        pen::hline(
            ui,
            rect.left() + 1.0,
            rect.right() - 1.0,
            tabs.bottom() - 1.0,
            theme.divider,
        );
        let queue = Arc::clone(&self.snapshot.queue);
        let count = if queue.is_empty() {
            String::new()
        } else {
            queue.len().to_string()
        };
        let mut tab_clicked = None;
        let mut tool = None;
        let mut queue_tool = None;
        pen::place(
            ui,
            tabs.shrink2(Vec2::new(10.0, 8.0)),
            pen::row(),
            "bottom-tabs",
            |ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                let segments = [
                    Segment {
                        label: "Queue",
                        count: &count,
                    },
                    Segment {
                        label: "Log",
                        count: "",
                    },
                ];
                tab_clicked = pen::segmented(ui, &segments, self.bottom_tab, 28.0, None);
                if self.bottom_tab == 0
                    && let Some(summary) = &self.snapshot.queue_summary
                {
                    queue_view::summary(ui, summary);
                }
                ui.with_layout(pen::row_from_right(), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if self.bottom_tab == 0 {
                        queue_tool = queue_view::header_buttons(ui, &queue);
                    } else {
                        if Button::new("Clear")
                            .size(ButtonSize::Small)
                            .show(ui)
                            .clicked()
                        {
                            tool = Some("clear-log");
                        }
                        if Button::new("Copy")
                            .icon(Icon::Copy)
                            .icon_size(14.0)
                            .size(ButtonSize::Small)
                            .show(ui)
                            .clicked()
                        {
                            tool = Some("copy-log");
                        }
                    }
                });
            },
        );
        if let Some(tab) = tab_clicked {
            self.bottom_tab = tab;
        }
        if let Some(queue_tool) = queue_tool {
            self.handle.send(queue_tool.command());
        }
        match tool {
            Some("clear-log") => self.handle.send(SftpCommand::ClearLog),
            Some(_) => {
                let text: Vec<String> = self
                    .snapshot
                    .log
                    .iter()
                    .map(|line| format!("{}  {}", line.time, line.text))
                    .collect();
                ui.ctx().copy_text(text.join("\r\n"));
            }
            None => {}
        }

        let body = Rect::from_min_max(
            Pos2::new(rect.left() + 1.0, tabs.bottom()),
            rect.max - Vec2::splat(1.0),
        );
        if self.bottom_tab == 1 {
            self.log_tab(ui, body);
        } else if queue.is_empty() {
            pen::empty_state(
                ui,
                body.shrink(10.0),
                "No transfers. Drag files between the panes, or use Upload and Download.",
            );
        } else if let Some(action) = queue_view::tab(ui, body, &queue) {
            self.handle.send(action.command());
        }
    }

    /// Draws the Log tab (`.log`).
    ///
    /// @param ui the window.
    /// @param rect the tab body.
    fn log_tab(&self, ui: &mut Ui, rect: Rect) {
        let theme = theme();
        let log = rect.shrink(8.0);
        ui.painter()
            .rect_filled(log, theme.corner(theme.radius_control), theme.log_bg);
        let lines = &self.snapshot.log;
        pen::place(
            ui,
            log.shrink2(Vec2::new(10.0, 6.0)),
            egui::Layout::top_down(egui::Align::Min),
            "log",
            |ui| {
                ScrollArea::both()
                    .id_salt("log-lines")
                    .auto_shrink(false)
                    .stick_to_bottom(true)
                    .show_rows(ui, 20.0, lines.len(), |ui, range| {
                        ui.spacing_mut().item_spacing = Vec2::ZERO;
                        for index in range {
                            let Some(line) = lines.get(index) else {
                                continue;
                            };
                            let color = match line.level {
                                LogLevel::Warning => theme.warn,
                                LogLevel::Error => theme.log_error,
                                LogLevel::Info => theme.log_text,
                            };
                            let mut job = egui::text::LayoutJob::default();
                            let mono = theme.mono(12.0);
                            job.append(
                                &line.time,
                                0.0,
                                egui::TextFormat {
                                    font_id: mono.clone(),
                                    color: theme.disabled,
                                    ..Default::default()
                                },
                            );
                            job.append(
                                &format!("  {}", line.text),
                                0.0,
                                egui::TextFormat {
                                    font_id: mono,
                                    color,
                                    ..Default::default()
                                },
                            );
                            let galley = ui.painter().layout_job(job);
                            let (row, _) = ui.allocate_exact_size(
                                Vec2::new(galley.size().x.max(ui.available_width()), 20.0),
                                Sense::hover(),
                            );
                            ui.painter().galley(
                                Pos2::new(row.left(), row.center().y - galley.size().y / 2.0),
                                galley,
                                theme.log_text,
                            );
                        }
                    });
            },
        );
    }

    // ------------------------------------------------------------------ pane events and keys

    /// Carries out what the user did in a pane.
    ///
    /// @param ctx the egui context.
    /// @param local the pane.
    /// @param events what the user did.
    fn handle_pane_events(&mut self, ctx: &egui::Context, local: bool, events: Vec<PaneEvent>) {
        for event in events {
            match event {
                PaneEvent::Back => self.go_back(local),
                PaneEvent::Up => self.go_up(local),
                PaneEvent::ToggleHidden => self.toggle_hidden(),
                PaneEvent::Transfer => self.start_transfer(local, None),
                PaneEvent::NewFolder => {
                    self.active_local = local;
                    self.show_new_folder(local);
                }
                PaneEvent::Delete => {
                    self.active_local = local;
                    self.show_delete(local);
                }
                PaneEvent::Refresh => {
                    self.active_local = local;
                    self.refresh(local);
                }
                PaneEvent::DriveMenu(pos) => self.open_drive_menu(ctx, pos),
                PaneEvent::BookmarksMenu(pos) => self.open_bookmarks_menu(ctx, local, pos),
                PaneEvent::PathPart(index) => {
                    self.active_local = local;
                    let folder = self.pane(local).part_target(index);
                    self.list(local, folder, ListKind::Open);
                }
                PaneEvent::PathTyped(typed) => {
                    self.active_local = local;
                    if let Some(folder) = self.pane(local).typed_target(&typed) {
                        self.list(local, folder, ListKind::Open);
                    }
                }
                PaneEvent::FocusList => {
                    self.active_local = local;
                    self.pane(local).cursor_or_first();
                    let view = self.view(local);
                    view.show_cursor = true;
                    view.scroll_to_cursor = true;
                }
                PaneEvent::ListFolders(folder) => {
                    self.handle.send(SftpCommand::ListFolders { local, folder });
                }
                PaneEvent::Filter(filter) => self.pane(local).set_filter(&filter),
                PaneEvent::Sort(column) => self.pane(local).sort_by(column),
                PaneEvent::Pressed {
                    row,
                    control,
                    shift,
                } => {
                    self.active_local = local;
                    self.view(local).show_cursor = false;
                    ctx.memory_mut(|memory| {
                        if let Some(focused) = memory.focused() {
                            memory.surrender_focus(focused);
                        }
                    });
                    self.pane(local).press(row, control, shift);
                }
                PaneEvent::Released { row, dragged } => self.pane(local).release(row, dragged),
                PaneEvent::Opened(row) => self.open_row(local, row),
                PaneEvent::ContextMenu { row, pos } => self.open_context_menu(ctx, local, row, pos),
                PaneEvent::DragStarted => self.start_drag(local, None),
            }
        }
    }

    /// Handles the list keys of the active pane while no text box, menu or dialog has them.
    ///
    /// @param ctx the egui context.
    fn handle_keys(&mut self, ctx: &egui::Context) {
        if self.dialog.is_some() || self.menu.is_some() {
            return;
        }
        if ctx.input(|input| input.key_pressed(Key::Escape)) && self.drag.is_some() {
            self.drag = None;
            return;
        }
        if ctx.input_mut(|input| input.consume_key(Modifiers::COMMAND, Key::L)) {
            // Ctrl+L: the active pane's address bar, all its text selected.
            let local = self.active_local;
            let text = self.pane(local).bar_folder().text();
            self.view(local).edit_path(text);
            return;
        }
        if ctx.input_mut(|input| input.consume_key(Modifiers::COMMAND, Key::F)) {
            // Ctrl+F: the active pane's filter box, all its text selected.
            let local = self.active_local;
            self.view(local).focus_filter = true;
            return;
        }
        if ctx.memory(|memory| memory.focused().is_some()) {
            return;
        }
        let events = ctx.input(|input| input.events.clone());
        for event in events {
            let Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } = event
            else {
                continue;
            };
            let action = match key {
                Key::ArrowUp => "up",
                Key::ArrowDown => "down",
                Key::Home => "home",
                Key::End => "end",
                Key::Enter => "open",
                Key::Backspace => "parent",
                Key::F2 => "rename",
                Key::Delete => "delete",
                Key::F5 => "refresh",
                Key::A if modifiers.command => "select-all",
                Key::D if modifiers.command => {
                    self.toggle_bookmark(self.active_local);
                    continue;
                }
                Key::Tab => {
                    // The other pane's list keeps its own cursor and selection. egui would
                    // give the keyboard to the first button: keep it in the lists.
                    self.active_local = !self.active_local;
                    ctx.memory_mut(|memory| memory.move_focus(egui::FocusDirection::None));
                    let view = self.view(self.active_local);
                    view.show_cursor = true;
                    view.scroll_to_cursor = true;
                    continue;
                }
                _ => continue,
            };
            let local = self.active_local;
            let outcome = self.pane(local).key(action, modifiers.shift);
            let view = self.view(local);
            view.show_cursor = true;
            view.scroll_to_cursor = true;
            match outcome {
                KeyOutcome::Done => {}
                KeyOutcome::Open(row) => self.open_row(local, row),
                KeyOutcome::Parent => self.go_up(local),
                KeyOutcome::Rename => self.show_rename(local),
                KeyOutcome::Delete => self.show_delete(local),
                KeyOutcome::Refresh => self.refresh(local),
            }
        }
    }

    // ------------------------------------------------------------------ actions

    /// Opens a row: lists a folder; a local file opens in its Windows app, a remote file opens
    /// for editing (its row shows in the Queue tab).
    ///
    /// @param local the pane.
    /// @param row the row.
    fn open_row(&mut self, local: bool, row: usize) {
        self.active_local = local;
        match self.pane(local).open_row(row) {
            Opened::Folder(folder) => self.list(local, folder, ListKind::Open),
            Opened::File(name) => {
                let folder = self.pane(local).folder();
                if local {
                    self.handle.send(SftpCommand::OpenLocal {
                        path: folder.local_path().join(name),
                    });
                } else {
                    self.handle.send(SftpCommand::OpenRemote { folder, name });
                    self.bottom_tab = 0;
                }
            }
            Opened::Nothing => {}
        }
    }

    /// Goes to the parent folder of a pane.
    ///
    /// @param local the pane.
    fn go_up(&mut self, local: bool) {
        self.active_local = local;
        if let Some(folder) = self.pane(local).parent_target() {
            self.list(local, folder, ListKind::Open);
        }
    }

    /// Goes back to the folder shown before.
    ///
    /// @param local the pane.
    fn go_back(&mut self, local: bool) {
        self.active_local = local;
        if !local && !self.connected() {
            return;
        }
        if let Some(folder) = self.pane(local).back_target() {
            self.list(local, folder, ListKind::Back);
        }
    }

    /// Lists a pane's folder again, keeping the selection by name.
    ///
    /// @param local the pane.
    fn refresh(&mut self, local: bool) {
        let pane = self.pane(local);
        if !pane.loaded {
            return;
        }
        pane.notice = None;
        let folder = pane.folder();
        self.list(local, folder, ListKind::Refresh);
        if local {
            self.handle.send(SftpCommand::Drives);
        }
    }

    /// Shows or hides hidden files in both panes.
    fn toggle_hidden(&mut self) {
        self.show_hidden = !self.show_hidden;
        let show = self.show_hidden;
        self.local.set_show_hidden(show);
        self.remote.set_show_hidden(show);
    }

    /// Tells whether an action on a pane can run: the remote pane needs the connection.
    ///
    /// @param local the pane.
    /// @return true when it can.
    fn pane_ready(&self, local: bool) -> bool {
        if local {
            self.local.loaded
        } else {
            self.connected() && self.remote.loaded
        }
    }

    /// Copies the full paths of the selected rows, one per line.
    ///
    /// @param ctx the egui context.
    /// @param local the pane.
    fn copy_paths(&mut self, ctx: &egui::Context, local: bool) {
        let pane = self.pane(local);
        let paths: Vec<String> = pane
            .selected_entries()
            .iter()
            .map(|entry| pane.path_of(&entry.name))
            .collect();
        if !paths.is_empty() {
            ctx.copy_text(paths.join("\r\n"));
        }
    }

    // ------------------------------------------------------------------ menus

    /// Opens the right-click menu of a pane (screens 2.6 and 2.6b).
    ///
    /// @param ctx the egui context.
    /// @param local the pane.
    /// @param row the row, or -1 for the free space.
    /// @param pos where the click was.
    fn open_context_menu(&mut self, ctx: &egui::Context, local: bool, row: i32, pos: Pos2) {
        self.active_local = local;
        let on_rows = self.pane(local).select_for_menu(row);
        // Remote lines are off while the connection is down.
        let off = !self.pane_ready(local);
        let (items, actions, width) = if on_rows {
            let (label, icon) = if local {
                (
                    format!("Upload to {}", self.remote.path_text()),
                    Icon::Upload,
                )
            } else {
                (
                    format!("Download to {}", self.local.path_text()),
                    Icon::Download,
                )
            };
            // The transfer lines are off for the same reasons as the toolbar buttons.
            let blocker = self.transfer_blocker(local);
            let tooltip = blocker.unwrap_or("");
            let mut items = vec![
                MenuItem::new("Open", "Enter", Some(Icon::File)).off_when(off, ""),
                MenuItem::new(label, "", Some(icon)).off_when(blocker.is_some(), tooltip),
            ];
            let mut actions = vec![MenuAction::Open, MenuAction::Transfer];
            if !local {
                items.push(
                    MenuItem::new("Download to…", "", Some(Icon::Download))
                        .off_when(blocker.is_some(), tooltip),
                );
                actions.push(MenuAction::DownloadTo);
            }
            items.extend([
                MenuItem::separator(),
                MenuItem::new("Rename", "F2", None).off_when(off, ""),
            ]);
            actions.extend([MenuAction::None, MenuAction::Rename]);
            if !local {
                // One permissions change runs at a time (screen 2.11).
                let running = self.snapshot.permissions.is_some();
                let tooltip = if running {
                    "A permissions change is running."
                } else {
                    ""
                };
                items.push(
                    MenuItem::new("Permissions…", "", Some(Icon::Lock))
                        .off_when(off || running, tooltip),
                );
                actions.push(MenuAction::Permissions);
            }
            items.extend([
                MenuItem::new("Copy path", "", Some(Icon::Copy)),
                MenuItem::separator(),
                MenuItem {
                    danger: true,
                    ..MenuItem::new("Delete", "Del", Some(Icon::Trash))
                }
                .off_when(off, ""),
            ]);
            actions.extend([MenuAction::CopyPath, MenuAction::None, MenuAction::Delete]);
            (items, actions, 236.0)
        } else {
            (
                vec![
                    MenuItem::new("New folder", "", Some(Icon::NewFolder)).off_when(off, ""),
                    MenuItem::new("Refresh", "F5", Some(Icon::Refresh)).off_when(off, ""),
                    MenuItem::new("Up", "Backspace", Some(Icon::Up)).off_when(off, ""),
                    MenuItem::separator(),
                    MenuItem {
                        checked: self.show_hidden,
                        ..MenuItem::new("Show hidden files", "", None)
                    },
                ],
                vec![
                    MenuAction::NewFolder,
                    MenuAction::Refresh,
                    MenuAction::Up,
                    MenuAction::None,
                    MenuAction::ToggleHidden,
                ],
                220.0,
            )
        };
        self.menu = Some(OpenMenu {
            menu: Menu::new(ctx, pos, width, items),
            local,
            actions,
            bookmarks: false,
        });
    }

    /// Opens the drive list of the local pane (screen 2.6c).
    ///
    /// @param ctx the egui context.
    /// @param pos the top-left corner of the list.
    fn open_drive_menu(&mut self, ctx: &egui::Context, pos: Pos2) {
        let drives = &self.snapshot.drives;
        let items = drives
            .iter()
            .map(|drive| {
                let text = if drive.label.is_empty() {
                    drive.letter.clone()
                } else {
                    format!("{}  {}", drive.letter, drive.label)
                };
                MenuItem {
                    checked: drive.letter == self.local.drive,
                    ..MenuItem::new(text, "", Some(Icon::Server))
                }
            })
            .collect();
        let actions = drives
            .iter()
            .map(|drive| MenuAction::Drive(drive.letter.clone()))
            .collect();
        self.menu = Some(OpenMenu {
            menu: Menu::new(ctx, pos, 180.0, items),
            local: true,
            actions,
            bookmarks: false,
        });
    }

    /// Tells whether the Bookmarks list of a pane is open.
    ///
    /// @param local the pane.
    /// @return true while it is open.
    fn bookmarks_open(&self, local: bool) -> bool {
        self.menu
            .as_ref()
            .is_some_and(|open| open.bookmarks && open.local == local)
    }

    /// Why the Bookmarks button of a pane is off.
    ///
    /// @param local the pane.
    /// @return "Not connected." for the remote pane while the connection is down, else None.
    fn bookmarks_off(&self, local: bool) -> Option<&'static str> {
        if (!local && !self.connected()) || self.handle.bookmarks(local).is_none() {
            return Some("Not connected.");
        }
        None
    }

    /// The bookmarks of a pane and whether its folder is one of them.
    ///
    /// @param local the pane.
    /// @return the bookmarks (none when the pane keeps none) and the bookmark of the pane's
    ///   folder, if any.
    fn pane_bookmarks(&self, local: bool) -> (Vec<String>, Option<String>) {
        let bookmarks = self.handle.bookmarks(local).unwrap_or_default();
        let pane = if local { &self.local } else { &self.remote };
        if !pane.loaded {
            return (bookmarks, None);
        }
        let folder = pane.path_text();
        let current = bookmarks
            .iter()
            .find(|path| same_folder(local, path, &folder))
            .cloned();
        (bookmarks, current)
    }

    /// Opens the Bookmarks list of a pane under its button (screen 2.13).
    ///
    /// @param ctx the egui context.
    /// @param local the pane.
    /// @param pos the top-left corner of the list.
    fn open_bookmarks_menu(&mut self, ctx: &egui::Context, local: bool, pos: Pos2) {
        if self.bookmarks_off(local).is_some() {
            return;
        }
        self.active_local = local;
        let (bookmarks, current) = self.pane_bookmarks(local);
        let mut items = Vec::new();
        let mut actions = Vec::new();
        if bookmarks.is_empty() {
            items.push(MenuItem::note("No bookmarks yet."));
            actions.push(MenuAction::None);
        }
        for path in &bookmarks {
            items.push(MenuItem {
                checked: current.as_deref() == Some(path.as_str()),
                tooltip: Some(path.clone()),
                elide_middle: true,
                ..MenuItem::new(path.clone(), "", Some(Icon::Folder))
            });
            actions.push(MenuAction::OpenBookmark(path.clone()));
        }
        // A long list scrolls; the separator and the last line always show.
        let scrolling = items.len();
        items.push(MenuItem::separator());
        actions.push(MenuAction::None);
        let loaded = if local {
            self.local.loaded
        } else {
            self.remote.loaded
        };
        let last = if current.is_some() {
            MenuItem::new("Remove this bookmark", "Ctrl+D", Some(Icon::X))
        } else if bookmarks.len() >= places::MAX_BOOKMARKS {
            MenuItem::new("Bookmark this folder", "Ctrl+D", Some(Icon::Bookmark))
                .off_when(true, places::FULL_TEXT)
        } else {
            MenuItem::new("Bookmark this folder", "Ctrl+D", Some(Icon::Bookmark))
        };
        items.push(last.off_when(!loaded, ""));
        actions.push(MenuAction::ToggleBookmark);
        self.menu = Some(OpenMenu {
            menu: Menu::new(ctx, pos, 320.0, items).scrolling(scrolling),
            local,
            actions,
            bookmarks: true,
        });
    }

    /// Bookmarks the folder of a pane, or removes its bookmark ("Bookmark this folder",
    /// "Remove this bookmark", Ctrl+D). Core saves it and logs it.
    ///
    /// @param local the pane.
    fn toggle_bookmark(&mut self, local: bool) {
        if self.bookmarks_off(local).is_some() {
            return;
        }
        let pane = if local { &self.local } else { &self.remote };
        if !pane.loaded {
            return;
        }
        let (_, current) = self.pane_bookmarks(local);
        let command = match current {
            Some(path) => SftpCommand::Bookmark {
                local,
                path,
                add: false,
            },
            None => SftpCommand::Bookmark {
                local,
                path: pane.path_text(),
                add: true,
            },
        };
        self.handle.send(command);
    }

    /// Opens the folder of a bookmark like a typed path: Back returns; a folder that does not
    /// open keeps the pane where it is and shows the error banner.
    ///
    /// @param local the pane.
    /// @param path the bookmark.
    fn open_bookmark(&mut self, local: bool, path: &str) {
        self.active_local = local;
        if let Some(folder) = self.pane(local).typed_target(path) {
            self.list(local, folder, ListKind::Open);
        }
    }

    /// Draws the open menu and carries out a chosen line.
    ///
    /// @param ctx the egui context.
    fn show_menu(&mut self, ctx: &egui::Context) {
        let Some(open) = self.menu.as_ref() else {
            return;
        };
        match open
            .menu
            .show(ctx, pen::id(("sftp-menu", self.title.as_str())))
        {
            MenuOutcome::Open => {}
            MenuOutcome::Closed => self.menu = None,
            MenuOutcome::Chosen(index) => {
                let local = open.local;
                let action = open.actions.get(index).cloned().unwrap_or(MenuAction::None);
                self.menu = None;
                self.menu_action(ctx, local, action);
            }
        }
    }

    /// Carries out a menu line.
    ///
    /// @param ctx the egui context.
    /// @param local the pane the menu belongs to.
    /// @param action what to do.
    fn menu_action(&mut self, ctx: &egui::Context, local: bool, action: MenuAction) {
        match action {
            MenuAction::None => {}
            MenuAction::Open => {
                if let Some(row) = self.pane(local).cursor {
                    self.open_row(local, row);
                }
            }
            MenuAction::Transfer => self.start_transfer(local, None),
            MenuAction::DownloadTo => self.pick_download_folder(),
            MenuAction::Rename => self.show_rename(local),
            MenuAction::Permissions => self.show_permissions(),
            MenuAction::CopyPath => self.copy_paths(ctx, local),
            MenuAction::Delete => self.show_delete(local),
            MenuAction::NewFolder => self.show_new_folder(local),
            MenuAction::Refresh => self.refresh(local),
            MenuAction::Up => self.go_up(local),
            MenuAction::ToggleHidden => self.toggle_hidden(),
            MenuAction::Drive(drive) => {
                self.active_local = true;
                self.list(true, Folder::local(&drive, Vec::new()), ListKind::Open);
            }
            MenuAction::OpenBookmark(path) => self.open_bookmark(local, &path),
            MenuAction::ToggleBookmark => self.toggle_bookmark(local),
        }
    }

    // ------------------------------------------------------------------ drag and drop

    /// Starts dragging the selection of a pane.
    ///
    /// @param local the pane the rows come from.
    /// @param pos a fixed pointer position (design preview), or None.
    fn start_drag(&mut self, local: bool, pos: Option<Pos2>) {
        let label = describe(&self.pane(local).selected_entries());
        self.drag = Some(Drag {
            from_local: local,
            label,
            pos,
            may_leave: true,
        });
    }

    /// Draws rows being dragged over the other pane with its drop target (screen 2.9) and
    /// starts the transfer when the button is released over it. There is no drop target while
    /// the transfer cannot start (not connected, nothing selected).
    ///
    /// @param ui the window.
    fn drag_and_drop(&mut self, ui: &mut Ui) {
        if self.dialog.is_some() {
            self.drag = None;
            return;
        }
        let Some(drag) = self.drag.clone() else {
            return;
        };
        let ctx = ui.ctx().clone();
        let pointer = drag
            .pos
            .or_else(|| ctx.input(|input| input.pointer.latest_pos()));
        let left_window = pointer.is_none_or(|pos| !ui.max_rect().contains(pos));
        if !left_window
            && !drag.may_leave
            && let Some(current) = self.drag.as_mut()
        {
            current.may_leave = true;
        }
        if !drag.from_local
            && drag.pos.is_none()
            && drag.may_leave
            && left_window
            && ctx.input(|input| input.pointer.primary_down())
            && self.can_drag_out()
        {
            self.drag = None;
            self.drag_out(&ctx);
            return;
        }
        let target = if drag.from_local {
            self.remote_view.rect
        } else {
            self.local_view.rect
        };
        let over_target = pointer.is_some_and(|pos| target.contains(pos))
            && self.transfer_blocker(drag.from_local).is_none();
        if over_target {
            let what = &drag.label;
            let hint = if drag.from_local {
                format!("Drop to upload {what} to {}", self.remote.path_text())
            } else {
                format!("Drop to download {what} to {}", self.local.path_text())
            };
            let icon = if drag.from_local {
                Icon::Upload
            } else {
                Icon::Download
            };
            drop_target(ui, target, icon, &hint);
        }
        if let Some(pos) = pointer {
            drag_chip(ui, pos, &drag.label);
        }
        if drag.pos.is_none() && ctx.input(|input| !input.pointer.primary_down()) {
            self.drag = None;
            if over_target {
                self.start_transfer(drag.from_local, None);
            }
        }
    }

    /// Handles files dragged in from Explorer: while they hover the remote pane it shows the
    /// drop target with their count (screen 2.9), and dropping them there uploads them to the
    /// remote folder. The local pane shows no target and ignores drops. winit gives no pointer
    /// position while files hover, so the pane under the pointer is found with `GetCursorPos`
    /// against this window's own position and scale (docs/brief.md, "Known egui limits").
    ///
    /// @param ui the window.
    fn explorer_drop(&mut self, ui: &mut Ui) {
        #[cfg(test)]
        {
            self.explorer_hint = None;
        }
        let ctx = ui.ctx().clone();
        let (hovered, dropped, inner, pixels_per_point) = ctx.input(|input| {
            let hovered: Vec<PathBuf> = input
                .raw
                .hovered_files
                .iter()
                .filter_map(|file| file.path.clone())
                .collect();
            let dropped: Vec<PathBuf> = input
                .raw
                .dropped_files
                .iter()
                .map(|file| file.path().to_path_buf())
                .collect();
            (
                hovered,
                dropped,
                input.viewport().inner_rect,
                input.pixels_per_point,
            )
        });
        if hovered.is_empty() && dropped.is_empty() {
            self.explorer = None;
            return;
        }
        let screen = self
            .fixed_screen_pointer
            .or_else(crate::win::cursor_position);
        let remote = self.remote_view.rect;
        let over_remote = explorer_drop::pointer_over(screen, inner, pixels_per_point, remote);
        if !dropped.is_empty() {
            self.explorer = None;
            if over_remote && self.dialog.is_none() {
                self.upload_dropped(dropped);
            }
            return;
        }
        // No pointer events come while files hover, so look at the pointer again soon.
        ctx.request_repaint_after(std::time::Duration::from_millis(50));
        let what = match &self.explorer {
            Some(hover) if hover.paths == hovered => hover.what.clone(),
            _ => {
                let what = describe_paths(&hovered);
                self.explorer = Some(ExplorerHover {
                    paths: hovered,
                    what: what.clone(),
                });
                what
            }
        };
        if over_remote && self.dialog.is_none() && self.explorer_blocker().is_none() {
            let hint = format!("Drop to upload {what} to {}", self.remote.path_text());
            drop_target(ui, remote, Icon::Upload, &hint);
            #[cfg(test)]
            {
                self.explorer_hint = Some(hint);
            }
        }
    }

    /// Tells why files from Explorer cannot be uploaded now.
    ///
    /// @return the reason, or None when they can.
    fn explorer_blocker(&self) -> Option<&'static str> {
        if !self.connected() {
            return Some("Not connected.");
        }
        if !self.remote.loaded {
            return Some("The server folder is still loading.");
        }
        None
    }

    /// Uploads files and folders dropped from Explorer on the remote pane to its folder and
    /// shows the Queue tab, or shows the error banner when that cannot be done now.
    ///
    /// @param paths the dropped files and folders.
    fn upload_dropped(&mut self, paths: Vec<PathBuf>) {
        if let Some(reason) = self.explorer_blocker() {
            let what = describe_paths(&paths);
            self.handle.send(SftpCommand::ReportError {
                title: format!("Could not upload {what}."),
                reason: reason.to_owned(),
            });
            return;
        }
        let to = self.remote.folder();
        self.handle.send(SftpCommand::Upload { paths, to });
        self.bottom_tab = 0;
    }

    // ------------------------------------------------------------------ dragging out to Explorer

    /// Tells whether remote rows dragged out of the window may start a drag to Explorer: only
    /// while a download could start, and with a temp folder for the marker.
    ///
    /// @return true when the drag out may start.
    fn can_drag_out(&self) -> bool {
        self.transfer_blocker(false).is_none() && self.drag_temp.is_some()
    }

    /// Drags the remote selection out to Explorer (docs/spec.md, Milestone 7, "Dragging to
    /// Explorer"; `explorer_drag.rs`): drags a marker file with OLE and, when the user drops,
    /// has core find the folder under the pointer off the UI thread ([`Self::follow_drop_lookup`]
    /// downloads into it), opens the folder picker where there is no folder, or does nothing
    /// after Escape or a drop on another PenSSH window. Coming back over the window with the
    /// button down hands the drag back to the window. The drop itself is always cancelled, so
    /// Explorer copies nothing; the marker goes when the drag ends. Blocks until the user drops,
    /// like a dialog.
    ///
    /// @param ctx the egui context.
    fn drag_out(&mut self, ctx: &egui::Context) {
        let Some(temp) = self.drag_temp.clone() else {
            return;
        };
        let entries = self.remote.selected_entries();
        let what = describe(&entries);
        let names: Vec<String> = entries.iter().map(|entry| entry.name.clone()).collect();
        let from = self.remote.folder();
        let Ok(marker) = Marker::create(&temp) else {
            return;
        };
        let outcome = self.shell.drag(marker.path());
        drop(marker);
        ctx.request_repaint();
        if outcome == DragOutcome::Back {
            // The button is still down: the drag goes on inside the window (screen 2.9).
            self.drag = Some(Drag {
                from_local: false,
                label: what,
                pos: None,
                may_leave: false,
            });
            return;
        }
        // egui saw neither the button come up nor the drag end while Windows ran the drag, so
        // it would keep the row as dragged and never start a new drag of it.
        ctx.stop_dragging();
        match outcome {
            DragOutcome::Find { view_folders, item } => {
                // A newer drop wins: the answer for an older one is no longer wanted.
                self.drop_lookup = Some(DropLookup {
                    answer: drag_out::find_in_background(view_folders, item),
                    from,
                    names,
                    what,
                });
            }
            DragOutcome::Picker => self.pick_folder_for(from, names, &what),
            DragOutcome::Back | DragOutcome::Nothing | DragOutcome::Failed => {}
        }
    }

    /// Takes core's answer for the drop folder once it is there: downloads into the folder, or
    /// asks with the folder picker when there is none. Until then the window keeps working.
    ///
    /// @param ctx the egui context, to look again soon while the answer is not there yet.
    fn follow_drop_lookup(&mut self, ctx: &egui::Context) {
        let Some(lookup) = &self.drop_lookup else {
            return;
        };
        let found = match lookup.answer.try_recv() {
            Ok(found) => found,
            Err(TryRecvError::Disconnected) => None,
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(50));
                return;
            }
        };
        let Some(lookup) = self.drop_lookup.take() else {
            return;
        };
        match found {
            Some(folder) => self.download_to(lookup.from, lookup.names, &lookup.what, &folder),
            None => self.pick_folder_for(lookup.from, lookup.names, &lookup.what),
        }
    }

    /// Downloads remote rows into a local folder and shows the Queue tab, or shows the error
    /// banner when that cannot be done (a folder without a drive letter, not connected). Core
    /// logs the "Download … to …" line.
    ///
    /// @param from the remote folder of the rows.
    /// @param names the rows.
    /// @param what the rows described, for the banner: "3 files".
    /// @param folder the local folder.
    fn download_to(&mut self, from: Folder, names: Vec<String>, what: &str, folder: &Path) {
        let Some(to) = Folder::from_local_path(folder) else {
            self.handle.send(SftpCommand::ReportError {
                title: "Could not download to that folder.".to_owned(),
                reason: "Pick a folder on a drive with a letter.".to_owned(),
            });
            return;
        };
        if !self.connected() {
            self.handle.send(SftpCommand::ReportError {
                title: format!("Could not download {what}."),
                reason: "Not connected.".to_owned(),
            });
            return;
        }
        self.handle.send(SftpCommand::Download { from, names, to });
        self.bottom_tab = 0;
    }

    // ------------------------------------------------------------------ starting transfers

    /// Gives a pane to read.
    ///
    /// @param local true for the local pane.
    /// @return the pane.
    fn pane_of(&self, local: bool) -> &Pane {
        if local { &self.local } else { &self.remote }
    }

    /// Tells why a transfer from a pane cannot start (the tooltip of the off Upload and Download
    /// buttons and menu lines).
    ///
    /// @param from_local true for an upload (the local pane's selection), false for a download.
    /// @return the reason, or None when the transfer can start.
    fn transfer_blocker(&self, from_local: bool) -> Option<&'static str> {
        if !self.connected() {
            return Some("Not connected.");
        }
        if self.pane_of(from_local).selected_entries().is_empty() {
            return Some(if from_local {
                "Select files in the local pane first."
            } else {
                "Select files on the server first."
            });
        }
        if !self.local.loaded || !self.remote.loaded {
            return Some("The folders are still loading.");
        }
        None
    }

    /// Sends the selection of a pane to the current folder of the other pane (or to a picked
    /// folder) and shows the Queue tab. Core logs the "Upload … to …" line.
    ///
    /// @param from_local true to upload the local selection, false to download the remote one.
    /// @param folder the local folder of a download picked with "Download to…", or None for the
    ///   local pane's folder.
    fn start_transfer(&mut self, from_local: bool, folder: Option<Folder>) {
        if self.transfer_blocker(from_local).is_some() {
            return;
        }
        let names: Vec<String> = self
            .pane_of(from_local)
            .selected_entries()
            .iter()
            .map(|entry| entry.name.clone())
            .collect();
        if from_local {
            let paths = names
                .iter()
                .map(|name| PathBuf::from(self.local.path_of(name)))
                .collect();
            let to = self.remote.folder();
            self.handle.send(SftpCommand::Upload { paths, to });
        } else {
            let from = self.remote.folder();
            let to = folder.unwrap_or_else(|| self.local.folder());
            self.handle.send(SftpCommand::Download { from, names, to });
        }
        self.bottom_tab = 0;
    }

    /// Asks for a local folder with the Windows folder picker (starting in the local pane's
    /// folder) and downloads the remote selection into it.
    fn pick_download_folder(&mut self) {
        if self.transfer_blocker(false).is_some() {
            return;
        }
        let entries = self.remote.selected_entries();
        let what = describe(&entries);
        let names = entries.iter().map(|entry| entry.name.clone()).collect();
        let from = self.remote.folder();
        self.pick_folder_for(from, names, &what);
    }

    /// Asks for a local folder with the Windows folder picker (starting in the local pane's
    /// folder) and downloads remote rows into it. Cancelling the picker does nothing.
    ///
    /// @param from the remote folder of the rows.
    /// @param names the rows.
    /// @param what the rows described: "3 files".
    fn pick_folder_for(&mut self, from: Folder, names: Vec<String>, what: &str) {
        #[cfg(test)]
        {
            self.pickers_opened += 1;
            if let Some(path) = self.picked_folder.clone() {
                self.download_to(from, names, what, &path);
            }
        }
        #[cfg(not(test))]
        {
            let mut picker = rfd::FileDialog::new().set_title("Download to");
            let start = PathBuf::from(self.local.path_text());
            if start.is_dir() {
                picker = picker.set_directory(start);
            }
            let Some(path) = picker.pick_folder() else {
                return;
            };
            self.download_to(from, names, what, &path);
        }
    }

    // ------------------------------------------------------------------ dialogs

    /// Shows the Delete dialog for the selection of a pane (screen 2.7).
    ///
    /// @param local the pane.
    fn show_delete(&mut self, local: bool) {
        const SHOWN: usize = 5;
        if !self.pane_ready(local) {
            return;
        }
        let pane = self.pane(local);
        let entries = pane.selected_entries();
        let Some(first) = entries.first() else { return };
        let all_names: Vec<String> = entries.iter().map(|entry| entry.name.clone()).collect();
        let one = entries.len() == 1;
        let title = if one {
            format!("Delete {}?", first.name)
        } else {
            format!("Delete {}?", describe(&entries))
        };
        let mut names: Vec<String> = entries
            .iter()
            .take(SHOWN)
            .map(|entry| entry.name.clone())
            .collect();
        if entries.len() > SHOWN {
            names.push(format!(
                "and {} more",
                group_thousands(entries.len() - SHOWN)
            ));
        }
        let folder = pane.path_text();
        let (intro, note) = if local {
            let (intro, back) = if one {
                ("This item goes to the Recycle Bin:", "it")
            } else {
                ("These items go to the Recycle Bin:", "them")
            };
            (
                intro,
                format!(
                    "From {folder}. You can get {back} back from the Recycle Bin. Remote files are deleted for good."
                ),
            )
        } else {
            let intro = if one {
                "This item is deleted from the server:"
            } else {
                "These items are deleted from the server:"
            };
            (
                intro,
                format!("From {folder}. Remote files cannot be restored after deleting."),
            )
        };
        let folder_value = pane.folder();
        self.delete = DeleteInfo {
            local,
            folder: folder_value,
            entries: all_names,
            title,
            intro: intro.to_owned(),
            names,
            note,
        };
        self.dialog = Some(SftpDialog::Delete);
    }

    /// Shows the Rename dialog for the entry under the cursor, or the first selected one
    /// (screen 2.8).
    ///
    /// @param local the pane.
    fn show_rename(&mut self, local: bool) {
        if !self.pane_ready(local) {
            return;
        }
        let pane = self.pane(local);
        let selected = pane.selected_entries();
        let under_cursor = pane
            .cursor
            .and_then(|row| pane.entry_at_row(row))
            .filter(|entry| selected.iter().any(|chosen| chosen.name == entry.name));
        let Some(entry) = under_cursor.or_else(|| selected.first().copied()) else {
            return;
        };
        let name = entry.name.clone();
        // The part before the extension starts selected; folders and dot files select it all.
        let stem = match name.rfind('.') {
            Some(dot) if dot > 0 && entry.kind == EntryKind::File => {
                name.get(..dot).map_or(0, |part| part.chars().count())
            }
            _ => name.chars().count(),
        };
        let folder_text = format!("in {}", pane.path_text());
        let folder = pane.folder();
        self.name = Some(NameDialog {
            target: NameTarget::Rename {
                local,
                old: name.clone(),
            },
            folder,
            heading: "Rename",
            action: "Rename",
            folder_text,
            text: name,
            error: String::new(),
            stem,
            fresh: true,
        });
        self.dialog = Some(SftpDialog::Name);
    }

    /// Shows the Permissions dialog for the selection of the remote pane (screens 2.12 and
    /// 2.12b). Nothing happens while the connection is down or another permissions change of
    /// this window runs.
    fn show_permissions(&mut self) {
        if !self.pane_ready(false) || self.snapshot.permissions.is_some() {
            return;
        }
        let pane = &self.remote;
        let entries = pane.selected_entries();
        let path = pane.path_text();
        let Some(dialog) = PermissionsDialog::new(pane.folder(), &path, &entries) else {
            return;
        };
        self.permissions = Some(dialog);
        self.dialog = Some(SftpDialog::Permissions);
    }

    /// Shows the New folder dialog.
    ///
    /// @param local the pane.
    fn show_new_folder(&mut self, local: bool) {
        if !self.pane_ready(local) {
            return;
        }
        let folder_text = format!("in {}", self.pane(local).path_text());
        let folder = self.pane(local).folder();
        self.name = Some(NameDialog {
            target: NameTarget::NewFolder { local },
            folder,
            heading: "New folder",
            action: "Create",
            folder_text,
            text: String::new(),
            error: String::new(),
            stem: 0,
            fresh: true,
        });
        self.dialog = Some(SftpDialog::Name);
    }

    /// A dialog covers the open file-exists or changed-on-the-server question: it opens again
    /// after that dialog closes.
    fn forget_covered_question(&mut self) {
        match self.dialog {
            Some(SftpDialog::FileExists) => self.asked_serial = None,
            Some(SftpDialog::EditChanged) => self.asked_edit_serial = None,
            _ => {}
        }
    }

    /// Draws the open dialog.
    ///
    /// @param ctx the egui context.
    fn show_dialog(&mut self, ctx: &egui::Context) {
        self.follow_file_exists();
        self.follow_edit_changed();
        let Some(open) = self.dialog else { return };
        let id = pen::id(("sftp-dialog", self.title.as_str()));
        let close = match open {
            SftpDialog::Delete => self.delete_dialog(ctx, id),
            SftpDialog::Name => self.name_dialog(ctx, id),
            SftpDialog::Permissions => self.permissions_dialog(ctx, id),
            SftpDialog::FileExists => self.file_exists_dialog(ctx, id),
            SftpDialog::EditChanged => self.edit_changed_dialog(ctx, id),
            SftpDialog::CloseBusy => self.close_busy_dialog(ctx, id),
            SftpDialog::DiscardRestored => self.discard_restored_dialog(ctx, id),
            SftpDialog::HostKeyNew => self.host_key_dialog(ctx, id),
            SftpDialog::HostKeyChanged => self.host_key_changed_dialog(ctx, id),
            SftpDialog::Password => self.password_dialog(ctx, id),
        };
        if close {
            self.dialog = None;
            self.name = None;
            self.permissions = None;
            self.wipe_password();
            if open == SftpDialog::CloseBusy {
                // Cancel: a prompt the close dialog covered comes back.
                self.show_prompt_dialog();
            }
        }
    }

    /// Draws the Delete dialog (screen 2.7). Cancel is the default.
    ///
    /// @param ctx the egui context.
    /// @param id the dialog id.
    /// @return true when it closes.
    fn delete_dialog(&mut self, ctx: &egui::Context, id: egui::Id) -> bool {
        let theme = theme();
        let mut confirmed = false;
        let mut cancelled = false;
        let info = self.delete.clone();
        let head = Head {
            badge: Badge::Icon(Icon::Trash, theme.error_dot, theme.error_box),
            title: &info.title,
            subtitle: &[],
        };
        let escape = dialog::show(
            ctx,
            id,
            420.0,
            &head,
            |ui| {
                pen::wrapped(ui, &info.intro, theme.body(13.0), theme.ink);
                pen::code_box(ui, &info.names.join("\n"));
                pen::wrapped(ui, &info.note, theme.body(12.0), theme.muted);
            },
            |ui| {
                if Button::new("Delete")
                    .kind(ButtonKind::DangerSolid)
                    .show(ui)
                    .clicked()
                {
                    confirmed = true;
                }
                dialog::right_side(ui, |ui| {
                    let cancel = Button::primary("Cancel").show(ui);
                    if cancel.clicked() {
                        cancelled = true;
                    }
                });
            },
        );
        if ctx.input(|input| input.key_pressed(Key::Enter)) {
            cancelled = true;
        }
        if confirmed {
            self.handle.send(SftpCommand::Delete {
                local: info.local,
                folder: info.folder,
                names: info.entries,
            });
            return true;
        }
        cancelled || escape
    }

    /// Draws the Permissions dialog (screens 2.12 and 2.12b) and sends the change.
    ///
    /// @param ctx the egui context.
    /// @param id the dialog id.
    /// @return true when it closes.
    fn permissions_dialog(&mut self, ctx: &egui::Context, id: egui::Id) -> bool {
        let Some(dialog) = self.permissions.as_mut() else {
            return true;
        };
        match permissions_dialog::show(ctx, id, dialog) {
            permissions_dialog::Outcome::Open => false,
            permissions_dialog::Outcome::Cancelled => true,
            permissions_dialog::Outcome::Changed => {
                if let Some(command) = dialog.command() {
                    self.handle.send(command);
                }
                true
            }
        }
    }

    /// Draws the Rename / New folder dialog (screen 2.8).
    ///
    /// @param ctx the egui context.
    /// @param id the dialog id.
    /// @return true when it closes.
    fn name_dialog(&mut self, ctx: &egui::Context, id: egui::Id) -> bool {
        let theme = theme();
        let Some(mut name) = self.name.take() else {
            return true;
        };
        let submit = std::cell::Cell::new(false);
        let mut cancelled = false;
        let subtitle = [(name.folder_text.as_str(), theme.body(13.0), theme.muted)];
        let head = Head {
            badge: Badge::None,
            title: name.heading,
            subtitle: &subtitle,
        };
        let fresh = std::mem::take(&mut name.fresh);
        let stem = name.stem;
        let escape = dialog::show(
            ctx,
            id,
            420.0,
            &head,
            |ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 5.0;
                    pen::field_label(ui, "New name");
                    let width = ui.available_width();
                    let response = pen::text_input(
                        ui,
                        "new-name",
                        &mut name.text,
                        "",
                        width,
                        InputStyle::default(),
                    );
                    if fresh {
                        response.request_focus();
                        pane_view::select_text(ui.ctx(), response.id, 0, stem);
                    }
                    if response.changed() {
                        name.error.clear();
                    }
                    if response.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter)) {
                        submit.set(true);
                    }
                    if !name.error.is_empty() {
                        pen::wrapped(ui, &name.error, theme.body(12.0), theme.error_text);
                    }
                });
            },
            |ui| {
                dialog::right_side(ui, |ui| {
                    if Button::primary(name.action).show(ui).clicked() {
                        submit.set(true);
                    }
                    if Button::new("Cancel").show(ui).clicked() {
                        cancelled = true;
                    }
                });
            },
        );
        if cancelled || escape {
            return true;
        }
        if submit.get() {
            let new = name.text.trim().to_owned();
            let (local, except) = match &name.target {
                NameTarget::Rename { local, old } => (*local, Some(old.clone())),
                NameTarget::NewFolder { local } => (*local, None),
            };
            if except.as_deref() == Some(new.as_str()) {
                return true;
            }
            match self.pane(local).check_name(&new, except.as_deref()) {
                Ok(()) => {
                    let folder = name.folder.clone();
                    let command = match except {
                        Some(from) => SftpCommand::Rename {
                            local,
                            folder,
                            from,
                            to: new,
                        },
                        None => SftpCommand::NewFolder {
                            local,
                            folder,
                            name: new,
                        },
                    };
                    self.handle.send(command);
                    return true;
                }
                Err(message) => {
                    name.error = message;
                    name.fresh = false;
                }
            }
        }
        self.name = Some(name);
        false
    }

    /// Opens the file-exists dialog for the question core shows, and closes it when the
    /// question went away (the row was cancelled). An answered question that core still shows
    /// does not open it again.
    fn follow_file_exists(&mut self) {
        let serial = self
            .snapshot
            .file_exists
            .as_ref()
            .map(|question| question.serial);
        if self.dialog == Some(SftpDialog::FileExists)
            && (serial.is_none() || serial != self.asked_serial)
        {
            self.dialog = None;
        }
        if self.dialog.is_some() {
            return;
        }
        let Some(question) = self.snapshot.file_exists.as_ref() else {
            return;
        };
        if Some(question.serial) == self.asked_serial {
            return;
        }
        self.asked_serial = Some(question.serial);
        self.conflict_choice = question.suggested;
        self.conflict_same = question.others > 0;
        self.menu = None;
        self.dialog = Some(SftpDialog::FileExists);
    }

    /// Draws the file-exists dialog (screen 2.2) and sends its answer to core.
    ///
    /// @param ctx the egui context.
    /// @param id the dialog id.
    /// @return true when it closes.
    fn file_exists_dialog(&mut self, ctx: &egui::Context, id: egui::Id) -> bool {
        let Some(question) = self.snapshot.file_exists.clone() else {
            return true;
        };
        let answer = transfer_dialogs::file_exists_dialog(
            ctx,
            id,
            &question,
            self.local.local_times,
            &mut self.conflict_choice,
            &mut self.conflict_same,
        );
        match answer {
            None => false,
            Some(FileExistsAnswer::Continue) => {
                self.handle.send(SftpCommand::AnswerFileExists {
                    serial: question.serial,
                    answer: self.conflict_choice,
                    same_for_others: self.conflict_same && question.others > 0,
                });
                true
            }
            Some(FileExistsAnswer::CancelRow) => {
                self.handle
                    .send(SftpCommand::CancelRow { row: question.row });
                true
            }
        }
    }

    /// Opens the changed-on-the-server dialog for the question core shows, and closes it when
    /// the question went away (the row was stopped). An answered question that core still
    /// shows does not open it again.
    fn follow_edit_changed(&mut self) {
        let serial = self
            .snapshot
            .edit_changed
            .as_ref()
            .map(|question| question.serial);
        if self.dialog == Some(SftpDialog::EditChanged)
            && (serial.is_none() || serial != self.asked_edit_serial)
        {
            self.dialog = None;
        }
        if self.dialog.is_some() {
            return;
        }
        let Some(question) = self.snapshot.edit_changed.as_ref() else {
            return;
        };
        if Some(question.serial) == self.asked_edit_serial {
            return;
        }
        self.asked_edit_serial = Some(question.serial);
        self.edit_changed = EditChangedInfo::from_question(question, self.local.local_times);
        self.edit_choice = EditChoice::default();
        self.menu = None;
        self.dialog = Some(SftpDialog::EditChanged);
    }

    /// Draws the changed-on-the-server dialog (screen 2.2b) and sends its answer to core.
    ///
    /// @param ctx the egui context.
    /// @param id the dialog id.
    /// @return true when it closes.
    fn edit_changed_dialog(&mut self, ctx: &egui::Context, id: egui::Id) -> bool {
        let answer = transfer_dialogs::edit_changed_dialog(
            ctx,
            id,
            &self.edit_changed,
            &mut self.edit_choice,
        );
        let Some(choice) = answer else {
            return false;
        };
        if let Some(serial) = self.asked_edit_serial {
            self.handle.send(SftpCommand::AnswerEditChanged {
                serial,
                answer: choice.answer(),
            });
        }
        true
    }

    /// Draws the dialog for closing with work left (screen 2.10). Close window lets the next
    /// close request through; Cancel keeps the window.
    ///
    /// @param ctx the egui context.
    /// @param id the dialog id.
    /// @return true when it closes.
    fn close_busy_dialog(&mut self, ctx: &egui::Context, id: egui::Id) -> bool {
        match transfer_dialogs::close_busy_dialog(ctx, id, &self.close_busy) {
            Some(CloseAnswer::Close) => {
                self.close_confirmed = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                true
            }
            Some(CloseAnswer::Cancel) => true,
            None => false,
        }
    }

    /// Decides what to do with a request to close the window (the title bar x): closes it, or
    /// cancels the close and asks first when transfers are left or files are open for editing
    /// (screen 2.10).
    ///
    /// @param ctx the egui context of the window.
    /// @return true when the window may close now.
    pub fn allow_close(&mut self, ctx: &egui::Context) -> bool {
        if self.close_confirmed || !self.snapshot.busy.any() {
            return true;
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        // A question comes back after the close dialog.
        self.forget_covered_question();
        let busy = &self.snapshot.busy;
        self.close_busy = CloseBusyInfo {
            title: self.snapshot.title.clone(),
            running: busy.running,
            waiting: busy.waiting,
            editing: busy.editing.clone(),
        };
        self.menu = None;
        self.name = None;
        self.drag = None;
        self.dialog = Some(SftpDialog::CloseBusy);
        ctx.request_repaint();
        false
    }

    /// What this window still has to do, for the Quit dialog (screen 1.5).
    ///
    /// @return the title and counts, or None when nothing is left.
    pub fn busy_window(&self) -> Option<BusyWindow> {
        let busy = &self.snapshot.busy;
        if !busy.any() {
            return None;
        }
        Some(BusyWindow {
            title: self.snapshot.title.clone(),
            transfers: busy.transfers(),
            editing: busy.editing.len(),
        })
    }

    /// Draws the first-connection host key dialog (screen 2.3).
    ///
    /// @param ctx the egui context.
    /// @param id the dialog id.
    /// @return true when it closes.
    fn host_key_dialog(&mut self, ctx: &egui::Context, id: egui::Id) -> bool {
        let theme = theme();
        let mut close = false;
        let mut trusted = false;
        let Some(OpenPrompt {
            prompt:
                Prompt::HostKeyNew {
                    hop,
                    host,
                    key_type,
                    fingerprint,
                },
            ..
        }) = self.prompt.clone()
        else {
            return true;
        };
        let host = if host.starts_with(&hop) {
            host
        } else {
            format!("{host} ({hop})")
        };
        let save = &mut self.save_host_key;
        let head = Head {
            badge: Badge::Icon(Icon::Shield, theme.primary, theme.primary_tint),
            title: "Trust this server?",
            subtitle: &[],
        };
        let escape = dialog::show(
            ctx,
            id,
            460.0,
            &head,
            |ui| host_key_new_body(ui, &host, &key_type, &fingerprint, save),
            |ui| {
                if Button::new("Cancel").show(ui).clicked() {
                    close = true;
                }
                dialog::right_side(ui, |ui| {
                    if Button::primary("Trust and connect").show(ui).clicked() {
                        trusted = true;
                    }
                });
            },
        );
        if trusted {
            let save = self.save_host_key;
            self.answer(PromptAnswer::TrustHostKey { save });
            return true;
        }
        if close || escape {
            self.answer(PromptAnswer::Cancel);
            return true;
        }
        false
    }

    /// Draws the warning about a changed host key (screen 2.3b). Cancel is the default.
    ///
    /// @param ctx the egui context.
    /// @param id the dialog id.
    /// @return true when it closes.
    fn host_key_changed_dialog(&mut self, ctx: &egui::Context, id: egui::Id) -> bool {
        let theme = theme();
        let mut close = false;
        let mut replace = false;
        let Some(OpenPrompt {
            prompt:
                Prompt::HostKeyChanged {
                    hop,
                    host,
                    key_type,
                    saved_fingerprint,
                    fingerprint,
                },
            ..
        }) = self.prompt.clone()
        else {
            return true;
        };
        let host = if host.starts_with(&hop) {
            host
        } else {
            format!("{host} ({hop})")
        };
        let head = Head {
            badge: Badge::Icon(Icon::Warn, theme.error_dot, theme.error_box),
            title: "The server's key has changed",
            subtitle: &[],
        };
        let escape = dialog::show(
            ctx,
            id,
            500.0,
            &head,
            |ui| host_key_changed_body(ui, &host, &key_type, &saved_fingerprint, &fingerprint),
            |ui| {
                if Button::new("Replace the saved key")
                    .kind(ButtonKind::Danger)
                    .show(ui)
                    .clicked()
                {
                    replace = true;
                }
                dialog::right_side(ui, |ui| {
                    if Button::primary("Cancel").show(ui).clicked() {
                        close = true;
                    }
                });
            },
        );
        if replace {
            self.answer(PromptAnswer::ReplaceHostKey);
            return true;
        }
        if close || escape {
            self.answer(PromptAnswer::Cancel);
            return true;
        }
        false
    }

    /// Draws the Password dialog (screen 2.4). The password stays in memory only until the
    /// dialog closes.
    ///
    /// @param ctx the egui context.
    /// @param id the dialog id.
    /// @return true when it closes.
    fn password_dialog(&mut self, ctx: &egui::Context, id: egui::Id) -> bool {
        let theme = theme();
        let mut close = false;
        let connect = std::cell::Cell::new(false);
        let Some(open) = self.prompt.clone() else {
            return true;
        };
        let (title, label, wrong, wrong_text, can_remember, hint, action) = match &open.prompt {
            Prompt::Password {
                target,
                wrong,
                can_remember,
            } => (
                format!("Password for {target}"),
                "Password",
                *wrong,
                "The password was not accepted.",
                *can_remember,
                "Saved only after the login works. Forget it later from the profile.",
                "Connect",
            ),
            Prompt::Passphrase {
                file_name, wrong, ..
            } => (
                format!("Passphrase for {file_name}"),
                "Passphrase",
                *wrong,
                "Wrong passphrase. Try again.",
                true,
                "The key is also unlocked on the Keys page.",
                "Unlock",
            ),
            _ => return true,
        };
        let head = Head {
            badge: Badge::Icon(Icon::Lock, theme.primary, theme.primary_tint),
            title: &title,
            subtitle: &[],
        };
        let focus = std::mem::take(&mut self.focus_password);
        let password = &mut self.password;
        let remember = &mut self.remember_password;
        let escape = dialog::show(
            ctx,
            id,
            420.0,
            &head,
            |ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 5.0;
                    pen::field_label(ui, label);
                    let width = ui.available_width();
                    let response = pen::text_input(
                        ui,
                        "password",
                        password,
                        "",
                        width,
                        InputStyle {
                            password: true,
                            error: wrong,
                            ..InputStyle::default()
                        },
                    );
                    if focus {
                        response.request_focus();
                    }
                    if response.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter)) {
                        connect.set(true);
                    }
                    if wrong {
                        pen::wrapped(ui, wrong_text, theme.body(12.0), theme.error_text);
                    }
                });
                if can_remember {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 6.0;
                        pen::checkbox(
                            ui,
                            remember,
                            &[(
                                "Remember in Windows Credential Manager",
                                theme.body(13.0),
                                theme.ink,
                            )],
                        );
                        ui.horizontal(|ui| {
                            ui.add_space(24.0);
                            pen::wrapped(ui, hint, theme.body(12.0), theme.muted);
                        });
                    });
                }
            },
            |ui| {
                if Button::new("Cancel").show(ui).clicked() {
                    close = true;
                }
                dialog::right_side(ui, |ui| {
                    if Button::primary(action).show(ui).clicked() {
                        connect.set(true);
                    }
                });
            },
        );
        if connect.get() {
            let secret = Secret::take(&mut self.password);
            let remember = can_remember && self.remember_password;
            self.answer(PromptAnswer::Secret { secret, remember });
            return true;
        }
        if close || escape {
            self.answer(PromptAnswer::Cancel);
            return true;
        }
        false
    }

    // ------------------------------------------------------------------ design preview

    /// Fills the Queue tab with fixture rows, the way core would publish them.
    ///
    /// @param rows the rows.
    /// @param summary the summary next to the tabs.
    #[cfg(any(test, feature = "design-preview"))]
    fn show_fixture_queue(&mut self, rows: Vec<QueueRow>, summary: QueueSummary) {
        self.edit_snapshot(move |snapshot| {
            snapshot.busy = queue::busy_counts(&rows);
            snapshot.queue = Arc::new(rows);
            snapshot.queue_summary = Some(summary);
        });
    }

    /// Selects rows of the remote pane (design preview and tests).
    ///
    /// @param rows the row indexes; the first replaces the selection, the others are added.
    #[cfg(any(test, feature = "design-preview"))]
    fn select_remote_rows(&mut self, rows: &[usize]) {
        for (position, row) in rows.iter().enumerate() {
            let row = i32::try_from(*row).unwrap_or(0);
            self.remote.press(row, position > 0, false);
            self.remote.release(row, false);
        }
    }

    /// Changes the fixture snapshot and takes it over at once (design preview and tests).
    ///
    /// @param change what to change.
    #[cfg(any(test, feature = "design-preview"))]
    fn edit_snapshot(&mut self, change: impl FnOnce(&mut SftpSnapshot)) {
        self.handle.edit_fixed(change);
        self.sync(0.0);
    }

    /// Types a path in a pane's address bar with its suggestions read, and chooses a line as
    /// Down does (design screen 2.14).
    ///
    /// @param local the pane.
    /// @param text the typed text.
    /// @param downs how many times Down is pressed.
    #[cfg(any(test, feature = "design-preview"))]
    fn show_typed_path(&mut self, local: bool, text: &str, downs: usize) {
        self.view(local).type_path(text);
        let place = crate::sftp::path_suggest::Place::of(self.pane(local));
        if let Some(split) = penssh_core::sftp::completion::split_typed(
            text,
            local,
            &place.current,
            place.home.as_ref(),
        ) {
            self.handle.send(SftpCommand::ListFolders {
                local,
                folder: split.folder,
            });
        }
        let snapshot = self.handle.snapshot();
        self.view(local)
            .take_folder_names(&snapshot.pane(local).folder_names);
        for _ in 0..downs {
            self.view(local).step_suggestion(&place);
        }
    }

    /// Puts the window in one of the states of the design screens, with fixture data. The menu,
    /// dialog and drag screens go through the same code as a real click.
    ///
    /// @param ctx the egui context.
    /// @param screen the design screen number: 2.1 to 2.10.
    /// @return false when the screen is not an SFTP window screen.
    #[cfg(any(test, feature = "design-preview"))]
    pub fn show_screen(&mut self, ctx: &egui::Context, screen: &str) -> bool {
        let saved = "SHA256:q3VtR0hN6l1yW8cKsB2fJ5eD0aTgUu4oMiPz8X9w";
        let lost_at = "12:41".to_owned();
        let reason = "Connection reset by peer.".to_owned();
        let prompt = |prompt: Prompt| {
            move |snapshot: &mut SftpSnapshot| {
                snapshot.connection = ConnectionState::Connecting;
                snapshot.prompt = Some(OpenPrompt { serial: 1, prompt });
            }
        };
        match screen {
            "2.1" => {}
            "2.1b" => {
                let (rows, summary) = fixtures::queue_2_1b(false);
                self.show_fixture_queue(rows, summary);
            }
            "2.1c" => {
                let (rows, summary) = fixtures::queue_2_1b(false);
                self.show_fixture_queue(rows, summary);
                self.bottom_tab = 1;
            }
            "2.1f" => {
                let (rows, summary) = fixtures::queue_2_1f();
                self.show_fixture_queue(rows, summary);
            }
            "2.1g" => {
                let (rows, summary) = fixtures::queue_2_1g();
                self.show_fixture_queue(rows, summary);
            }
            "2.1h" => {
                let (rows, summary) = fixtures::queue_2_1h();
                let restored = rows.len();
                self.show_fixture_queue(rows, summary);
                self.edit_snapshot(move |snapshot| snapshot.restored = restored);
            }
            "2.1d" => self.edit_snapshot(|snapshot| {
                snapshot.connection = ConnectionState::Failed {
                    reason: "Login failed: the server did not accept the key servers_ed25519 or the password.".to_owned(),
                };
            }),
            "2.1e" => self.edit_snapshot(|snapshot| {
                snapshot.show_error("Could not delete logs.", "Permission denied.");
            }),
            "2.2" => {
                let (rows, summary) = fixtures::queue_2_1b(false);
                self.show_fixture_queue(rows, summary);
                self.edit_snapshot(|snapshot| {
                    snapshot.file_exists =
                        Some(fixtures::file_exists_question(Direction::Upload));
                });
            }
            "2.2b" => {
                let (rows, summary) = fixtures::queue_2_1f();
                self.show_fixture_queue(rows, summary);
                self.edit_snapshot(|snapshot| {
                    snapshot.edit_changed = Some(fixtures::edit_changed_question());
                });
                self.follow_edit_changed();
            }
            "2.3" => self.edit_snapshot(prompt(Prompt::HostKeyNew {
                hop: "web-01".to_owned(),
                host: "web-01.example.com:22".to_owned(),
                key_type: "ED25519".to_owned(),
                fingerprint: saved.to_owned(),
            })),
            "2.3b" => self.edit_snapshot(prompt(Prompt::HostKeyChanged {
                hop: "web-01".to_owned(),
                host: "web-01.example.com:22".to_owned(),
                key_type: "ED25519".to_owned(),
                saved_fingerprint: saved.to_owned(),
                fingerprint: "SHA256:H7nLw2QeR9sTzY0vXc3bK8pMaJ1uGd6fE4iO5lNq".to_owned(),
            })),
            "2.4" => {
                self.edit_snapshot(|snapshot| {
                    "backup@10.0.4.17:22".clone_into(&mut snapshot.address);
                    prompt(Prompt::Password {
                        target: "backup@10.0.4.17".to_owned(),
                        wrong: false,
                        can_remember: true,
                    })(snapshot);
                });
                // Sample text so the dots show; not a real password.
                "sample-pw!".clone_into(&mut self.password);
            }
            "2.5" | "2.5b" => {
                let (rows, summary) = fixtures::queue_2_1b(true);
                self.show_fixture_queue(rows, summary);
                let reconnecting = screen == "2.5b";
                self.edit_snapshot(move |snapshot| {
                    snapshot.connection = if reconnecting {
                        ConnectionState::Reconnecting {
                            lost_at,
                            reason,
                            attempt: 2,
                            attempts: 5,
                            next_attempt_at: Some(
                                Instant::now() + std::time::Duration::from_millis(3_500),
                            ),
                        }
                    } else {
                        ConnectionState::Disconnected {
                            lost_at,
                            reason,
                            attempts: 5,
                        }
                    };
                });
            }
            "2.6" => self.open_context_menu(ctx, true, 4, Pos2::new(236.0, 320.0)),
            "2.6b" => self.open_context_menu(ctx, false, -1, Pos2::new(760.0, 334.0)),
            // Under the drive box, which sits after the Bookmarks button (milestone 9).
            "2.6c" => self.open_drive_menu(ctx, Pos2::new(122.0, 102.0)),
            // The remote Bookmarks list under its button; /var/www/shop is bookmarked.
            "2.13" => self.open_bookmarks_menu(ctx, false, Pos2::new(632.0, 104.0)),
            // A path typed in the remote bar: the folders of /var/www/shop, "html" chosen.
            "2.14" => self.show_typed_path(false, "/var/www/shop/", 2),
            // Tab moved the keyboard to the remote pane: the local selection turns grey.
            "2.15" => {
                self.local.cursor = Some(5);
                self.local_view.show_cursor = true;
                self.select_remote_rows(&[5]);
                self.remote_view.show_cursor = true;
                self.active_local = false;
            }
            "2.6d" => self.open_context_menu(ctx, false, 5, Pos2::new(760.0, 364.0)),
            "2.7" => self.show_delete(true),
            "2.11" => {
                self.select_remote_rows(&[6]);
                self.open_context_menu(ctx, false, 6, Pos2::new(760.0, 344.0));
            }
            "2.12" => {
                self.select_remote_rows(&[6]);
                self.show_permissions();
            }
            "2.12b" => {
                self.select_remote_rows(&[0, 2, 6]);
                self.show_permissions();
                // The mockup shows the folder part after the box was ticked.
                if let Some(dialog) = self.permissions.as_mut() {
                    dialog.set_inside(true);
                }
            }
            "2.12c" => self.edit_snapshot(|snapshot| {
                snapshot.remote.busy = true;
                snapshot.permissions = Some(ChmodProgress {
                    done: 340,
                    total: 1204,
                    more: true,
                });
            }),
            "2.8" => {
                self.local.press(3, false, false);
                self.local.release(3, false);
                self.local.cursor = Some(3);
                self.show_rename(true);
            }
            "2.9" => self.start_drag(true, Some(Pos2::new(760.0, 312.0))),
            "2.10" => {
                let (rows, summary) = fixtures::queue_2_1f();
                self.show_fixture_queue(rows, summary);
                self.allow_close(ctx);
            }
            _ => return false,
        }
        true
    }

    /// Gives the state of the open Permissions dialog (tests).
    ///
    /// @return the dialog, or None.
    #[cfg(test)]
    pub fn permissions_state(&self) -> Option<&PermissionsDialog> {
        self.permissions.as_ref()
    }

    /// Gives the open dialog (tests).
    ///
    /// @return the dialog, or None.
    #[cfg(test)]
    pub fn dialog(&self) -> Option<SftpDialog> {
        self.dialog
    }

    /// Gives the file-exists dialog's choice and the "same for the others" box (tests).
    ///
    /// @return the chosen option and the box.
    #[cfg(test)]
    pub fn conflict_answer(&self) -> (ClashAnswer, bool) {
        (self.conflict_choice, self.conflict_same)
    }

    /// Puts the pointer at a fixed screen point instead of reading it with `GetCursorPos`, as
    /// files dragged in from Explorer would have it (tests).
    ///
    /// @param pointer the point in physical screen pixels, or None for none.
    #[cfg(test)]
    pub fn set_screen_pointer(&mut self, pointer: Option<(i32, i32)>) {
        self.fixed_screen_pointer = pointer;
    }

    /// Gives the drop target text drawn last frame for files from Explorer (tests).
    ///
    /// @return the text, or None when no target was drawn.
    #[cfg(test)]
    pub fn explorer_hint(&self) -> Option<&str> {
        self.explorer_hint.as_deref()
    }

    /// Tells whether rows are being dragged (tests).
    ///
    /// @return true during a drag.
    #[cfg(test)]
    pub fn drag_active(&self) -> bool {
        self.drag.is_some()
    }

    /// Lets remote rows be dragged out to Explorer, with the marker made in a temp folder.
    /// Real windows get this PenSSH's temp folder when they connect; the design preview uses
    /// the user's temp folder.
    ///
    /// @param temp the folder to make the marker in.
    #[cfg(any(test, feature = "design-preview"))]
    pub fn allow_drag_out(&mut self, temp: PathBuf) {
        self.drag_temp = Some(temp);
    }

    /// Puts a stand-in for Explorer in place of the real shell (tests).
    ///
    /// @param shell the stand-in.
    #[cfg(test)]
    pub fn set_shell(&mut self, shell: Box<dyn Shell>) {
        self.shell = shell;
    }

    /// Sets what the folder picker answers (tests).
    ///
    /// @param folder the picked folder, or None for Cancel.
    #[cfg(test)]
    pub fn set_picked_folder(&mut self, folder: Option<PathBuf>) {
        self.picked_folder = folder;
    }

    /// Tells how often the folder picker opened (tests).
    ///
    /// @return the count.
    #[cfg(test)]
    pub fn pickers_opened(&self) -> usize {
        self.pickers_opened
    }
    /// Tells whether core is still looking for the folder of a drop on Explorer (tests).
    ///
    /// @return true while the answer has not been taken.
    #[cfg(test)]
    pub fn drop_lookup_pending(&self) -> bool {
        self.drop_lookup.is_some()
    }

    /// Tells whether the user answered Close window in the 2.10 dialog (tests).
    ///
    /// @return true after that answer.
    #[cfg(test)]
    pub fn close_confirmed(&self) -> bool {
        self.close_confirmed
    }

    /// Gives the tab shown in the bottom panel (tests).
    ///
    /// @return 0 for Queue, 1 for Log.
    #[cfg(test)]
    pub fn bottom_tab(&self) -> usize {
        self.bottom_tab
    }

    /// Changes the fixture snapshot and takes it over at once (tests).
    ///
    /// @param change what to change.
    #[cfg(test)]
    pub fn change_snapshot(&mut self, change: impl FnOnce(&mut SftpSnapshot)) {
        self.edit_snapshot(change);
    }

    /// Gives a pane (tests).
    ///
    /// @param local true for the local pane.
    /// @return the pane.
    #[cfg(test)]
    pub fn pane_state(&self, local: bool) -> &Pane {
        if local { &self.local } else { &self.remote }
    }

    /// Gives the text of a pane's address bar while it is edited (tests).
    ///
    /// @param local true for the local pane.
    /// @return the text, or None when the bar is not edited.
    #[cfg(test)]
    pub fn path_edit(&self, local: bool) -> Option<String> {
        let view = if local {
            &self.local_view
        } else {
            &self.remote_view
        };
        view.editing_path().map(str::to_owned)
    }

    /// Gives the lines of a pane's suggestion list while it shows, and the chosen one (tests).
    ///
    /// @param local true for the local pane.
    /// @return the folder names (empty when the list does not show) and the chosen index.
    #[cfg(test)]
    pub fn suggestion_lines(&self, local: bool) -> (Vec<String>, Option<usize>) {
        let (view, pane) = if local {
            (&self.local_view, &self.local)
        } else {
            (&self.remote_view, &self.remote)
        };
        view.suggestion_lines(pane)
    }

    /// Gives where a pane was drawn last (tests).
    ///
    /// @param local true for the local pane.
    /// @return the pane's rectangle.
    #[cfg(test)]
    pub fn pane_rect(&self, local: bool) -> Rect {
        if local {
            self.local_view.rect
        } else {
            self.remote_view.rect
        }
    }

    /// Gives the snapshot shown (tests).
    ///
    /// @return the snapshot.
    #[cfg(test)]
    pub fn snapshot(&self) -> &SftpSnapshot {
        &self.snapshot
    }

    /// Tells whether the Password box is empty (tests).
    ///
    /// @return true when nothing typed is kept.
    #[cfg(test)]
    pub fn password_is_empty(&self) -> bool {
        self.password.is_empty()
    }

    /// Tells whether a menu is open (tests).
    ///
    /// @return true when one is open.
    #[cfg(test)]
    pub fn menu_open(&self) -> bool {
        self.menu.is_some()
    }

    /// Gives the store of the window's bookmarks (tests fill it).
    ///
    /// @return the store, or None.
    #[cfg(test)]
    pub fn places_store(&self) -> Option<&Places> {
        self.handle.places()
    }
}

/// Whether a pane gets the spinner cover: its listing has been on the way for a while, or it
/// has never had one.
///
/// @param waiting when it started waiting, or None.
/// @param now the egui time.
/// @param loaded the pane has shown a listing.
/// @return the cover text, or None.
fn cover(waiting: Option<f64>, now: f64, loaded: bool) -> Option<&'static str> {
    let since = waiting?;
    if !loaded || now - since > COVER_AFTER {
        Some("Loading…")
    } else {
        None
    }
}

/// Draws the drop target over a pane and its label (screen 2.9).
///
/// @param ui the window.
/// @param pane the pane.
/// @param icon the arrow of the label.
/// @param text the label.
fn drop_target(ui: &Ui, pane: Rect, icon: Icon, text: &str) {
    let theme = theme();
    let painter = ui.ctx().layer_painter(egui::LayerId::new(
        egui::Order::Foreground,
        pen::id("drop-target"),
    ));
    painter.rect(
        pane,
        theme.corner(theme.radius_card),
        theme.drop_tint,
        egui::Stroke::new(2.0, theme.primary),
        egui::StrokeKind::Inside,
    );
    let galley = painter.layout_no_wrap(text.to_owned(), theme.bold(13.0), theme.primary_dark);
    let label = Rect::from_center_size(pane.center(), galley.size() + Vec2::new(28.0 + 24.0, 16.0));
    painter.add(
        egui::Shadow {
            offset: [0, 6],
            blur: 18,
            spread: 0,
            color: theme.menu_shadow,
        }
        .as_shape(label, 8.0),
    );
    painter.rect_filled(label, 8.0, theme.surface);
    let icon_rect = Rect::from_center_size(
        Pos2::new(label.left() + 14.0 + 8.0, label.center().y),
        Vec2::splat(16.0),
    );
    icon.paint_with(&painter, icon_rect, theme.primary);
    painter.galley(
        Pos2::new(
            icon_rect.right() + 8.0,
            label.center().y - galley.size().y / 2.0,
        ),
        galley,
        theme.primary_dark,
    );
}

/// Draws the chip that follows the pointer while rows are dragged: "3 files".
///
/// @param ui the window.
/// @param pos the pointer.
/// @param label the text.
fn drag_chip(ui: &Ui, pos: Pos2, label: &str) {
    let theme = theme();
    let painter = ui.ctx().layer_painter(egui::LayerId::new(
        egui::Order::Tooltip,
        pen::id("drag-chip"),
    ));
    let galley = painter.layout_no_wrap(label.to_owned(), theme.body(12.0), theme.on_primary);
    let chip = Rect::from_min_size(
        pos,
        Vec2::new(
            9.0 + 14.0 + 6.0 + galley.size().x + 9.0,
            galley.size().y.max(14.0) + 8.0,
        ),
    );
    painter.add(
        egui::Shadow {
            offset: [0, 6],
            blur: 16,
            spread: 0,
            color: theme.menu_shadow,
        }
        .as_shape(chip, 6.0),
    );
    painter.rect_filled(chip, 6.0, theme.primary);
    let icon_rect = Rect::from_center_size(
        Pos2::new(chip.left() + 9.0 + 7.0, chip.center().y),
        Vec2::splat(14.0),
    );
    Icon::File.paint_with(&painter, icon_rect, theme.on_primary);
    painter.galley(
        Pos2::new(
            icon_rect.right() + 6.0,
            chip.center().y - galley.size().y / 2.0,
        ),
        galley,
        theme.on_primary,
    );
}

/// Draws the label / value table of the host key dialogs: labels 90 points wide.
///
/// @param ui the dialog body.
/// @param rows label, value, mono font, value colour.
fn key_table(ui: &mut Ui, rows: &[(&str, &str, bool, Color32)]) {
    let theme = theme();
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 6.0;
        for (label, value, mono, color) in rows {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                ui.allocate_ui_with_layout(
                    Vec2::new(90.0, 18.0),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.set_width(90.0);
                        pen::text(ui, label, theme.body(13.0), theme.muted);
                    },
                );
                let font = if *mono {
                    theme.mono(12.0)
                } else {
                    theme.body(13.0)
                };
                ui.allocate_ui_with_layout(
                    Vec2::new(ui.available_width(), 18.0),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        pen::wrapped(ui, value, font, *color);
                    },
                );
            });
        }
    });
}

/// Draws the body of the first-connection host key dialog (screen 2.3): the text, the key table
/// and the "Save it in ~/.ssh/known_hosts" box. The main window draws the same body for the host
/// keys that other programs meet (screen 1.11).
///
/// @param ui the dialog body.
/// @param host the host as the table shows it: `web-01.example.com:22`.
/// @param key_type the key type: "ED25519".
/// @param fingerprint the key's `SHA256:…` fingerprint.
/// @param save the state of the box.
pub(crate) fn host_key_new_body(
    ui: &mut Ui,
    host: &str,
    key_type: &str,
    fingerprint: &str,
    save: &mut bool,
) {
    let theme = theme();
    pen::wrapped(
        ui,
        "PenSSH has not connected to this server before. Check that the fingerprint matches the one your server admin gave you.",
        theme.body(13.0),
        theme.ink,
    );
    key_table(
        ui,
        &[
            ("Host", host, true, theme.ink),
            ("Key type", key_type, false, theme.ink),
            ("Fingerprint", fingerprint, true, theme.ink),
        ],
    );
    pen::checkbox(
        ui,
        save,
        &[
            ("Save it in ", theme.body(13.0), theme.ink),
            ("~/.ssh/known_hosts", theme.mono(12.0), theme.ink),
            (" (also used by ssh.exe)", theme.body(13.0), theme.ink),
        ],
    );
}

/// Draws the body of the changed host key dialog (screen 2.3b): the warning, the table of the
/// saved and the new key and the hint. The main window draws the same body for the host keys
/// that other programs meet (screen 1.11b).
///
/// @param ui the dialog body.
/// @param host the host as the table shows it.
/// @param key_type the key type: "ED25519".
/// @param saved_fingerprint the saved key's `SHA256:…` fingerprint.
/// @param fingerprint the new key's `SHA256:…` fingerprint.
pub(crate) fn host_key_changed_body(
    ui: &mut Ui,
    host: &str,
    key_type: &str,
    saved_fingerprint: &str,
    fingerprint: &str,
) {
    let theme = theme();
    let saved = format!("{key_type} {saved_fingerprint}");
    let new = format!("{key_type} {fingerprint}");
    pen::note(
        ui,
        Some((Icon::Warn, theme.error_dot)),
        theme.error_box,
        None,
        |ui| {
            pen::spans(
                ui,
                &[
                    (
                        "The server's key is not the one saved in ",
                        theme.body(13.0),
                        theme.ink,
                    ),
                    ("~/.ssh/known_hosts", theme.mono(12.0), theme.ink),
                    (
                        ". Someone may be intercepting the connection, or the server was reinstalled.",
                        theme.body(13.0),
                        theme.ink,
                    ),
                ],
            );
        },
    );
    key_table(
        ui,
        &[
            ("Host", host, true, theme.ink),
            ("Saved key", saved.as_str(), true, theme.ink),
            ("New key", new.as_str(), true, theme.error_text),
        ],
    );
    pen::wrapped(
        ui,
        "Ask the server admin whether the key changed before you replace it.",
        theme.body(12.0),
        theme.muted,
    );
}

/// Describes a selection: "3 files", "1 folder", "4 items".
///
/// @param entries the entries.
/// @return the text.
fn describe(entries: &[&Entry]) -> String {
    let folders = entries
        .iter()
        .filter(|entry| entry.kind != EntryKind::File)
        .count();
    describe_counts(entries.len(), folders)
}

/// Describes local paths, such as files dragged in from Explorer: "3 files", "1 folder",
/// "4 items". It looks at the disk once (core's `count_folders`).
///
/// @param paths the paths.
/// @return the text.
fn describe_paths(paths: &[PathBuf]) -> String {
    describe_counts(paths.len(), penssh_core::local::count_folders(paths))
}

/// Writes "3 files", "1 folder" or "4 items".
///
/// @param count how many entries.
/// @param folders how many of them are folders.
/// @return the text.
fn describe_counts(count: usize, folders: usize) -> String {
    match (folders, count) {
        (0, 1) => "1 file".to_owned(),
        (0, _) => format!("{} files", group_thousands(count)),
        (1, 1) => "1 folder".to_owned(),
        _ if folders == count => format!("{} folders", group_thousands(count)),
        _ => items_word(count),
    }
}

/// Writes "1 item" or "12 items".
///
/// @param count the count.
/// @return the text.
fn items_word(count: usize) -> String {
    if count == 1 {
        "1 item".to_owned()
    } else {
        format!("{} items", group_thousands(count))
    }
}

#[cfg(test)]
mod tests {
    use super::{ChmodProgress, SftpWindow, describe_counts};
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

    #[test]
    fn describes_selections() {
        assert_eq!(describe_counts(1, 0), "1 file");
        assert_eq!(describe_counts(3, 0), "3 files");
        assert_eq!(describe_counts(1, 1), "1 folder");
        assert_eq!(describe_counts(2, 2), "2 folders");
        assert_eq!(describe_counts(4, 1), "4 items");
    }
}
