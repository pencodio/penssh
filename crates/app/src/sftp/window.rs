// Design screens: 2.1, 2.1b, 2.1c, 2.1d, 2.1e, 2.2, 2.3, 2.3b, 2.4, 2.5, 2.5b, 2.6, 2.6b, 2.6c,
// 2.7, 2.8, 2.9.

//! The SFTP window: the toolbar and connection status, the banners (connect failed, lost
//! connection, a failed operation), the local and remote panes, the Queue and Log tabs, the
//! menus and dialogs, dragging rows between the panes and dropping files from Explorer.
//!
//! The work runs in core (`penssh_core::sftp`): the window reads its snapshot each frame and
//! sends commands. Transfers come with the next milestone: their buttons and menu lines are off
//! and the Queue tab only shows the fixture transfers of the design screens.

use std::time::Instant;

use eframe::egui::{self, Color32, Event, FontId, Key, Pos2, Rect, ScrollArea, Sense, Ui, Vec2};
use penssh_core::agent::{AgentKeys, Notify};
use penssh_core::engine::Engine;
use penssh_core::entry::{Entry, EntryKind};
#[cfg(any(test, feature = "design-preview"))]
use penssh_core::fixtures;
#[cfg(any(test, feature = "design-preview"))]
use penssh_core::fixtures::TransferState;
use penssh_core::secrets::Secret;
use penssh_core::sftp::{
    ConnectionState, Folder, ListKind, OpenPrompt, SftpCommand, SftpHandle, SftpSnapshot,
};
use penssh_core::ssh::plan::{HostRef, Plan};
use penssh_core::ssh::{LogLevel, Prompt, PromptAnswer, Settings};

#[cfg(any(test, feature = "design-preview"))]
use crate::sftp::pane::format_size;
use crate::sftp::pane::{KeyOutcome, Opened, Pane, group_thousands};
use crate::sftp::pane_view::{self, PaneEvent, PaneLook, PaneView};
use crate::ui::dialog::{self, Badge, Head};
use crate::ui::icons::Icon;
use crate::ui::menu::{Menu, MenuItem, MenuOutcome};
use crate::ui::pen::{self, Button, ButtonKind, ButtonSize, InputStyle, Segment};
use crate::ui::theme::theme;

/// The height of the bottom panel with its border (`.bottom`).
const BOTTOM_HEIGHT: f32 = 172.0;
/// The tooltip of the transfer buttons and menu lines while transfers are off.
pub const TRANSFERS_LATER: &str = "Transfers come in the next version";
/// A listing that takes longer than this (seconds) gets the spinner cover.
const COVER_AFTER: f64 = 0.2;

/// The dialog open over the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SftpDialog {
    /// Screen 2.2; only the design preview shows it until transfers come.
    #[cfg_attr(
        not(any(test, feature = "design-preview")),
        expect(dead_code, reason = "the file-exists dialog comes with transfers")
    )]
    FileExists,
    HostKeyNew,
    HostKeyChanged,
    Password,
    Delete,
    Name,
}

/// What the window asks the app to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SftpAction {
    /// Open a terminal for the same profile or config host (toolbar).
    OpenTerminal(HostRef),
}

/// The state of a transfer in the Queue tab.
#[cfg_attr(
    not(any(test, feature = "design-preview")),
    allow(
        dead_code,
        reason = "only the design preview shows transfers until the transfer milestone"
    )
)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueState {
    Waiting,
    Running,
    Done,
    Failed,
    Paused,
}

/// One line of the Queue tab.
#[derive(Debug, Clone)]
pub struct QueueItem {
    pub name: String,
    /// Why it failed, or "".
    pub note: String,
    pub upload: bool,
    /// From 0 to 1.
    pub progress: f32,
    pub size: String,
    pub speed: String,
    pub status: String,
    pub state: QueueState,
}

/// The file the file-exists dialog asks about.
#[derive(Debug, Clone, Default)]
pub struct ConflictInfo {
    pub name: String,
    pub folder: String,
    pub existing_size: String,
    pub existing_modified: String,
    pub incoming_size: String,
    pub incoming_modified: String,
    pub incoming_is_newer: bool,
    pub renamed: String,
    /// How many other files of the same transfer already exist.
    pub others: usize,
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
    Transfer,
    Rename,
    CopyPath,
    Delete,
    NewFolder,
    Refresh,
    Up,
    ToggleHidden,
    Drive(String),
}

/// An open menu, the pane it belongs to and what its lines do.
struct OpenMenu {
    menu: Menu,
    local: bool,
    actions: Vec<MenuAction>,
}

/// Rows being dragged from one pane to the other.
#[derive(Debug, Clone)]
struct Drag {
    from_local: bool,
    /// "3 files".
    label: String,
    /// A fixed pointer position for the design preview; None follows the pointer.
    pos: Option<Pos2>,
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
    pub queue: Vec<QueueItem>,
    /// The progress line of the Queue tab while transfers run: "38 % · 14.6 MB/s · …".
    queue_rate: String,
    queue_progress: f32,
    /// How many transfers the lost-connection banners say are paused.
    paused_transfers: usize,
    /// 0 Queue, 1 Log.
    pub bottom_tab: usize,
    drag: Option<Drag>,
    /// The prompt the open host key or password dialog answers.
    prompt: Option<OpenPrompt>,
    save_host_key: bool,
    conflict: ConflictInfo,
    conflict_choice: usize,
    conflict_same: bool,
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
            queue: Vec::new(),
            queue_rate: String::new(),
            queue_progress: 0.0,
            paused_transfers: 0,
            bottom_tab: 0,
            drag: None,
            prompt: None,
            save_host_key: true,
            conflict: ConflictInfo::default(),
            conflict_choice: 1,
            conflict_same: true,
            password: String::new(),
            remember_password: true,
            focus_password: false,
        };
        window.sync(0.0);
        window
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
    /// @param notify wakes the UI after a change.
    /// @return the window.
    pub fn connect(engine: &Engine, plan: Plan, agent: AgentKeys, notify: Notify) -> SftpWindow {
        let title = plan.title.clone();
        let target = plan.target.clone();
        let handle = SftpHandle::start(engine, plan, agent, Settings::for_user(), notify);
        SftpWindow::around(&title, Some(target), handle, true)
    }

    /// An SFTP window that could not start connecting: banner 2.1d with the reason.
    ///
    /// @param title the profile or host name.
    /// @param target what it was for.
    /// @param reason why.
    /// @return the window.
    pub fn failed(title: &str, target: Option<HostRef>, reason: &str) -> SftpWindow {
        let mut window = SftpWindow::around(title, target, SftpHandle::failed(title, reason), true);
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
        self.prompt = prompt;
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
            show_hidden: self.show_hidden,
            cover: cover(self.local_waiting, now, self.local.loaded),
            busy: self.snapshot.local.busy,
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
        self.drag_and_drop(ui);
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
            dimmed,
            cover: cover_text,
            empty,
            busy: self.snapshot.remote.busy,
            show_hidden: self.show_hidden,
            footer_suffix: suffix,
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
        let mut action = None;
        pen::place(
            ui,
            rect.shrink2(Vec2::new(12.0, 10.0)),
            pen::row(),
            "sftp-toolbar",
            |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                Button::primary("Upload")
                    .icon(Icon::Upload)
                    .enabled(false)
                    .show(ui)
                    .on_hover_text(TRANSFERS_LATER);
                Button::new("Download")
                    .icon(Icon::Download)
                    .enabled(false)
                    .show(ui)
                    .on_hover_text(TRANSFERS_LATER);
                toolbar_separator(ui);
                if Button::new("New folder")
                    .icon(Icon::NewFolder)
                    .show(ui)
                    .clicked()
                {
                    action = Some("new-folder");
                }
                if Button::new("Delete").icon(Icon::Trash).show(ui).clicked() {
                    action = Some("delete");
                }
                if Button::new("Refresh")
                    .icon(Icon::Refresh)
                    .show(ui)
                    .clicked()
                {
                    action = Some("refresh");
                }
                toolbar_separator(ui);
                if Button::new("Open terminal")
                    .icon(Icon::Terminal)
                    .enabled(self.target.is_some())
                    .show(ui)
                    .clicked()
                {
                    action = Some("terminal");
                }
                ui.with_layout(pen::row_from_right(), |ui| self.status(ui));
            },
        );
        let local = self.active_local;
        match action {
            Some("new-folder") => self.show_new_folder(local),
            Some("delete") => self.show_delete(local),
            Some("refresh") => self.refresh(local),
            Some("terminal") => return self.target.clone().map(SftpAction::OpenTerminal),
            _ => {}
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
        let paused = match self.paused_transfers {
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
        let count = if self.queue.is_empty() {
            String::new()
        } else {
            self.queue.len().to_string()
        };
        let mut tab_clicked = None;
        let mut tool = None;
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
                if self.bottom_tab == 0 && !self.queue.is_empty() {
                    self.queue_summary(ui);
                }
                ui.with_layout(pen::row_from_right(), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if self.bottom_tab == 0 {
                        let finished = self.queue.iter().any(|item| item.state == QueueState::Done);
                        let failed = self
                            .queue
                            .iter()
                            .any(|item| item.state == QueueState::Failed);
                        if Button::new("Clear finished")
                            .size(ButtonSize::Small)
                            .enabled(finished)
                            .show(ui)
                            .clicked()
                        {
                            tool = Some("clear-finished");
                        }
                        if !self.queue.is_empty()
                            && Button::new("Retry failed")
                                .size(ButtonSize::Small)
                                .enabled(failed)
                                .show(ui)
                                .clicked()
                        {
                            tool = Some("retry-failed");
                        }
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
        match tool {
            Some("clear-finished") => self.queue.retain(|item| item.state != QueueState::Done),
            Some("retry-failed") => {
                for item in self
                    .queue
                    .iter_mut()
                    .filter(|item| item.state == QueueState::Failed)
                {
                    item.state = QueueState::Waiting;
                    "Waiting".clone_into(&mut item.status);
                    item.note.clear();
                }
            }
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
        } else if self.queue.is_empty() {
            pen::empty_state(
                ui,
                body.shrink(10.0),
                "No transfers. Drag files between the panes, or use Upload and Download.",
            );
        } else {
            self.queue_tab(ui, body);
        }
    }

    /// Draws the summary of the queue next to the tabs: counts, a bar and the speed.
    ///
    /// @param ui the tab row.
    fn queue_summary(&self, ui: &mut Ui) {
        let theme = theme();
        let done = self
            .queue
            .iter()
            .filter(|item| item.state == QueueState::Done)
            .count();
        let failed = self
            .queue
            .iter()
            .filter(|item| item.state == QueueState::Failed)
            .count();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let summary = format!("{done} of {} done · {failed} failed ·", self.queue.len());
            pen::text(ui, &summary, theme.body(12.0), theme.muted);
            let (bar, _) = ui.allocate_exact_size(Vec2::new(90.0, 6.0), Sense::hover());
            progress_bar(ui, bar, self.queue_progress, theme.primary);
            let rate = if self.queue_rate.is_empty() {
                "waiting"
            } else {
                self.queue_rate.as_str()
            };
            pen::text(ui, rate, theme.body(12.0), theme.muted);
        });
    }

    /// Draws the transfers of the Queue tab (`.job`).
    ///
    /// @param ui the window.
    /// @param rect the tab body.
    fn queue_tab(&mut self, ui: &mut Ui, rect: Rect) {
        let theme = theme();
        let height = theme.queue_row_height;
        let mut cancel = None;
        let mut retry = None;
        let items = &self.queue;
        pen::place(
            ui,
            rect,
            egui::Layout::top_down(egui::Align::Min),
            "queue",
            |ui| {
                ScrollArea::vertical()
                    .id_salt("queue-rows")
                    .auto_shrink(false)
                    .show_rows(ui, height, items.len(), |ui, range| {
                        ui.spacing_mut().item_spacing = Vec2::ZERO;
                        for index in range {
                            let Some(item) = items.get(index) else {
                                continue;
                            };
                            let (line, _) = ui.allocate_exact_size(
                                Vec2::new(ui.available_width(), height),
                                Sense::hover(),
                            );
                            if let Some(action) = queue_row(ui, line, item, index) {
                                if action {
                                    retry = Some(index);
                                } else {
                                    cancel = Some(index);
                                }
                            }
                        }
                    });
            },
        );
        if let Some(index) = cancel
            && index < self.queue.len()
        {
            self.queue.remove(index);
        }
        if let Some(item) = retry.and_then(|index| self.queue.get_mut(index)) {
            item.state = QueueState::Waiting;
            "Waiting".clone_into(&mut item.status);
            item.note.clear();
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
                PaneEvent::DriveMenu(pos) => self.open_drive_menu(ctx, pos),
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
                // Dragging rows between the panes transfers them: that comes with transfers.
                PaneEvent::DragStarted => {}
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
                Key::Tab => {
                    self.active_local = !self.active_local;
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

    /// Opens a row: lists a folder; a file does nothing until transfers come.
    ///
    /// @param local the pane.
    /// @param row the row.
    fn open_row(&mut self, local: bool, row: usize) {
        self.active_local = local;
        if let Opened::Folder(folder) = self.pane(local).open_row(row) {
            self.list(local, folder, ListKind::Open);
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
            (
                vec![
                    MenuItem::new("Open", "Enter", Some(Icon::File)).off_when(off, ""),
                    MenuItem::new(label, "", Some(icon)).off_when(true, TRANSFERS_LATER),
                    MenuItem::separator(),
                    MenuItem::new("Rename", "F2", None).off_when(off, ""),
                    MenuItem::new("Copy path", "", Some(Icon::Copy)),
                    MenuItem::separator(),
                    MenuItem {
                        danger: true,
                        ..MenuItem::new("Delete", "Del", Some(Icon::Trash))
                    }
                    .off_when(off, ""),
                ],
                vec![
                    MenuAction::Open,
                    MenuAction::Transfer,
                    MenuAction::None,
                    MenuAction::Rename,
                    MenuAction::CopyPath,
                    MenuAction::None,
                    MenuAction::Delete,
                ],
                236.0,
            )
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
        });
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
            // Off until transfers come.
            MenuAction::Transfer => {}
            MenuAction::Rename => self.show_rename(local),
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
        }
    }

    // ------------------------------------------------------------------ drag and drop

    /// Starts dragging the selection of a pane.
    ///
    /// @param local the pane the rows come from.
    /// @param pos a fixed pointer position (design preview), or None.
    #[cfg(any(test, feature = "design-preview"))]
    fn start_drag(&mut self, local: bool, pos: Option<Pos2>) {
        let label = describe(&self.pane(local).selected_entries());
        self.drag = Some(Drag {
            from_local: local,
            label,
            pos,
        });
    }

    /// Draws rows being dragged over the other pane with its drop target (screen 2.9). Only the
    /// design preview starts a drag until transfers come.
    ///
    /// @param ui the window.
    fn drag_and_drop(&mut self, ui: &mut Ui) {
        let Some(drag) = self.drag.clone() else {
            return;
        };
        let ctx = ui.ctx().clone();
        let pointer = drag
            .pos
            .or_else(|| ctx.input(|input| input.pointer.latest_pos()));
        let target = if drag.from_local {
            self.remote_view.rect
        } else {
            self.local_view.rect
        };
        if pointer.is_some_and(|pos| target.contains(pos)) {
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

    /// Draws the open dialog.
    ///
    /// @param ctx the egui context.
    fn show_dialog(&mut self, ctx: &egui::Context) {
        let Some(open) = self.dialog else { return };
        let id = pen::id(("sftp-dialog", self.title.as_str()));
        let close = match open {
            SftpDialog::Delete => self.delete_dialog(ctx, id),
            SftpDialog::Name => self.name_dialog(ctx, id),
            SftpDialog::FileExists => self.file_exists_dialog(ctx, id),
            SftpDialog::HostKeyNew => self.host_key_dialog(ctx, id),
            SftpDialog::HostKeyChanged => self.host_key_changed_dialog(ctx, id),
            SftpDialog::Password => self.password_dialog(ctx, id),
        };
        if close {
            self.dialog = None;
            self.name = None;
            self.wipe_password();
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
                code_box(ui, &info.names.join("\n"));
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

    /// Draws the file-exists dialog (screen 2.2).
    ///
    /// @param ctx the egui context.
    /// @param id the dialog id.
    /// @return true when it closes.
    fn file_exists_dialog(&mut self, ctx: &egui::Context, id: egui::Id) -> bool {
        let theme = theme();
        let mut close = false;
        let info = self.conflict.clone();
        let title = format!("{} already exists", info.name);
        let subtitle = [
            ("in ", theme.body(13.0), theme.muted),
            (info.folder.as_str(), theme.mono(12.0), theme.muted),
        ];
        let head = Head {
            badge: Badge::Icon(Icon::File, theme.primary, theme.primary_tint),
            title: &title,
            subtitle: &subtitle,
        };
        let choice = &mut self.conflict_choice;
        let same = &mut self.conflict_same;
        let escape = dialog::show(
            ctx,
            id,
            460.0,
            &head,
            |ui| {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    let width = (ui.available_width() - 10.0) / 2.0;
                    file_card(
                        ui,
                        width,
                        "On the server",
                        &info.existing_size,
                        &info.existing_modified,
                        false,
                    );
                    let label = if info.incoming_is_newer {
                        "Uploading (newer)"
                    } else {
                        "Uploading"
                    };
                    file_card(
                        ui,
                        width,
                        label,
                        &info.incoming_size,
                        &info.incoming_modified,
                        info.incoming_is_newer,
                    );
                });
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    let keep_both = format!("(upload as {})", info.renamed);
                    let options: [&[(&str, FontId, Color32)]; 4] = [
                        &[("Overwrite", theme.body(13.0), theme.ink)],
                        &[("Overwrite if newer", theme.body(13.0), theme.ink)],
                        &[("Skip", theme.body(13.0), theme.ink)],
                        &[
                            ("Keep both ", theme.body(13.0), theme.ink),
                            (keep_both.as_str(), theme.body(13.0), theme.muted),
                        ],
                    ];
                    for (index, label) in options.iter().enumerate() {
                        if pen::radio(ui, *choice == index, label).clicked() {
                            *choice = index;
                        }
                    }
                });
                let others = format!(
                    "Do the same for the other {} files that already exist",
                    info.others
                );
                pen::checkbox(ui, same, &[(others.as_str(), theme.body(13.0), theme.ink)]);
            },
            |ui| {
                if Button::new("Cancel upload").show(ui).clicked() {
                    close = true;
                }
                dialog::right_side(ui, |ui| {
                    if Button::primary("Continue").show(ui).clicked() {
                        close = true;
                    }
                });
            },
        );
        close || escape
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
            |ui| {
                pen::wrapped(
                    ui,
                    "PenSSH has not connected to this server before. Check that the fingerprint matches the one your server admin gave you.",
                    theme.body(13.0),
                    theme.ink,
                );
                key_table(
                    ui,
                    &[
                        ("Host", host.as_str(), true, theme.ink),
                        ("Key type", key_type.as_str(), false, theme.ink),
                        ("Fingerprint", fingerprint.as_str(), true, theme.ink),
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
            },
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
        let saved = format!("{key_type} {saved_fingerprint}");
        let new = format!("{key_type} {fingerprint}");
        let escape = dialog::show(
            ctx,
            id,
            500.0,
            &head,
            |ui| {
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
                        ("Host", host.as_str(), true, theme.ink),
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
            },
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

    /// Fills the Queue tab with the fixture transfers (screen 2.1b).
    ///
    /// @param paused true to show running transfers as paused (screens 2.5 and 2.5b).
    #[cfg(any(test, feature = "design-preview"))]
    pub fn show_fixture_queue(&mut self, paused: bool) {
        let mut size_sum: u64 = 0;
        let mut done_sum: u64 = 0;
        let mut speed_sum: u64 = 0;
        self.queue.clear();
        for transfer in fixtures::transfers() {
            size_sum += transfer.size;
            done_sum += transfer.done;
            let mut state = match transfer.state {
                TransferState::Waiting => QueueState::Waiting,
                TransferState::Running => QueueState::Running,
                TransferState::Done => QueueState::Done,
                TransferState::Failed => QueueState::Failed,
                TransferState::Paused => QueueState::Paused,
            };
            if paused && state == QueueState::Running {
                state = QueueState::Paused;
            }
            let (speed, status) = match state {
                QueueState::Running => {
                    speed_sum += transfer.speed;
                    (
                        format!("{}/s", format_size(transfer.speed)),
                        format!("{} s", transfer.seconds_left),
                    )
                }
                QueueState::Done => (String::new(), "Done".to_owned()),
                QueueState::Failed => (String::new(), "Failed".to_owned()),
                QueueState::Paused => (String::new(), "Paused".to_owned()),
                QueueState::Waiting => (String::new(), "Waiting".to_owned()),
            };
            self.queue.push(QueueItem {
                name: transfer.name.to_owned(),
                note: transfer.note.to_owned(),
                upload: true,
                progress: fraction(transfer.done, transfer.size),
                size: format_size(transfer.size),
                speed,
                status,
                state,
            });
        }
        let percent = (done_sum * 100 + size_sum / 2) / size_sum.max(1);
        self.queue_progress = fraction(done_sum, size_sum);
        self.queue_rate = if paused {
            format!("{percent} % · paused")
        } else {
            format!(
                "{percent} % · {}/s · about 1 min left",
                format_size(speed_sum)
            )
        };
    }

    /// Changes the fixture snapshot and takes it over at once (design preview and tests).
    ///
    /// @param change what to change.
    #[cfg(any(test, feature = "design-preview"))]
    fn edit_snapshot(&mut self, change: impl FnOnce(&mut SftpSnapshot)) {
        self.handle.edit_fixed(change);
        self.sync(0.0);
    }

    /// Puts the window in one of the states of the design screens, with fixture data. The menu,
    /// dialog and drag screens go through the same code as a real click.
    ///
    /// @param ctx the egui context.
    /// @param screen the design screen number: 2.1 to 2.9.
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
            "2.1b" => self.show_fixture_queue(false),
            "2.1c" => {
                self.show_fixture_queue(false);
                self.bottom_tab = 1;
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
                self.show_fixture_queue(false);
                self.conflict = ConflictInfo {
                    name: "IMG_20261124_181744.jpg".to_owned(),
                    folder: "/var/www/shop/uploads".to_owned(),
                    existing_size: "5.0 MB".to_owned(),
                    existing_modified: "2026-11-20 09:02".to_owned(),
                    incoming_size: "5.3 MB".to_owned(),
                    incoming_modified: "2026-11-24 18:17".to_owned(),
                    incoming_is_newer: true,
                    renamed: "IMG_20261124_181744 (1).jpg".to_owned(),
                    others: 6,
                };
                self.dialog = Some(SftpDialog::FileExists);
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
                self.show_fixture_queue(true);
                self.paused_transfers = 2;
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
            "2.6c" => self.open_drive_menu(ctx, Pos2::new(88.0, 102.0)),
            "2.7" => self.show_delete(true),
            "2.8" => {
                self.local.press(3, false, false);
                self.local.release(3, false);
                self.local.cursor = Some(3);
                self.show_rename(true);
            }
            "2.9" => self.start_drag(true, Some(Pos2::new(760.0, 312.0))),
            _ => return false,
        }
        true
    }

    /// Gives the open dialog (tests).
    ///
    /// @return the dialog, or None.
    #[cfg(test)]
    pub fn dialog(&self) -> Option<SftpDialog> {
        self.dialog
    }

    /// Gives a pane (tests).
    ///
    /// @param local true for the local pane.
    /// @return the pane.
    #[cfg(test)]
    pub fn pane_state(&self, local: bool) -> &Pane {
        if local { &self.local } else { &self.remote }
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

/// Draws a toolbar separator: a 1 × 20 line (`.sep`).
///
/// @param ui the toolbar.
fn toolbar_separator(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(9.0, 20.0), Sense::hover());
    let rect = Rect::from_center_size(rect.center(), Vec2::new(1.0, 20.0));
    ui.painter().rect_filled(rect, 0.0, theme().line);
}

/// Draws a progress bar (`.bar`): 6 points high, round ends.
///
/// @param ui where to draw.
/// @param rect the bar.
/// @param progress from 0 to 1.
/// @param color the colour of the done part.
fn progress_bar(ui: &Ui, rect: Rect, progress: f32, color: Color32) {
    let theme = theme();
    ui.painter().rect_filled(rect, 3.0, theme.divider);
    if progress > 0.0 {
        let done = Rect::from_min_size(
            rect.min,
            Vec2::new(rect.width() * progress.clamp(0.0, 1.0), rect.height()),
        );
        ui.painter()
            .with_clip_rect(done)
            .rect_filled(rect, 3.0, color);
    }
}

/// Draws one transfer of the Queue tab (`.job`).
///
/// @param ui the list.
/// @param line the row.
/// @param item the transfer.
/// @param index its index, for button ids.
/// @return Some(true) when Retry was clicked, Some(false) for Cancel.
fn queue_row(ui: &mut Ui, line: Rect, item: &QueueItem, index: usize) -> Option<bool> {
    let theme = theme();
    if item.state == QueueState::Failed {
        ui.painter().rect_filled(line, 0.0, theme.error_row);
    }
    if index > 0 {
        pen::hline(ui, line.left(), line.right(), line.top(), theme.divider);
    }
    // grid-template-columns: 18px 1fr 150px 64px 74px 60px 64px, gap 10, padding 0 12.
    let action_x = line.right() - 12.0 - 64.0;
    let status_x = action_x - 10.0 - 60.0;
    let speed_x = status_x - 10.0 - 74.0;
    let size_x = speed_x - 10.0 - 64.0;
    let bar_x = size_x - 10.0 - 150.0;
    let name_x = line.left() + 12.0 + 18.0 + 10.0;
    let y = line.center().y;
    let direction = if item.upload {
        Icon::Upload
    } else {
        Icon::Download
    };
    direction.paint(
        ui,
        Rect::from_center_size(Pos2::new(line.left() + 12.0 + 8.0, y), Vec2::splat(16.0)),
        theme.muted,
    );
    let mut job = egui::text::LayoutJob::default();
    job.append(
        &item.name,
        0.0,
        egui::TextFormat {
            font_id: theme.body(13.0),
            color: theme.ink,
            ..Default::default()
        },
    );
    if !item.note.is_empty() {
        job.append(
            &format!(" · {}", item.note),
            0.0,
            egui::TextFormat {
                font_id: theme.body(12.0),
                color: theme.error_text,
                ..Default::default()
            },
        );
    }
    job.wrap.max_width = bar_x - 10.0 - name_x;
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(
        Pos2::new(name_x, y - galley.size().y / 2.0),
        galley,
        theme.ink,
    );
    let bar_color = match item.state {
        QueueState::Done => theme.ok,
        QueueState::Failed => theme.error_dot,
        _ => theme.primary,
    };
    progress_bar(
        ui,
        Rect::from_min_size(Pos2::new(bar_x, y - 3.0), Vec2::new(150.0, 6.0)),
        item.progress,
        bar_color,
    );
    pen::paint_text(
        ui,
        Pos2::new(size_x, y),
        &item.size,
        theme.body(12.0),
        theme.muted,
    );
    pen::paint_text(
        ui,
        Pos2::new(speed_x, y),
        &item.speed,
        theme.body(12.0),
        theme.muted,
    );
    let status_color = match item.state {
        QueueState::Done => theme.ok,
        QueueState::Failed => theme.error_text,
        QueueState::Paused => theme.warn_text,
        _ => theme.muted,
    };
    pen::paint_text(
        ui,
        Pos2::new(status_x, y),
        &item.status,
        theme.body(12.0),
        status_color,
    );
    let label = match item.state {
        QueueState::Failed => "Retry",
        QueueState::Running | QueueState::Waiting => "Cancel",
        QueueState::Done | QueueState::Paused => return None,
    };
    let place = Rect::from_min_max(
        Pos2::new(action_x, line.top()),
        Pos2::new(line.right() - 12.0, line.bottom()),
    );
    let clicked = pen::place(
        ui,
        place,
        pen::row_from_right(),
        ("queue-action", index),
        |ui| Button::new(label).size(ButtonSize::Tiny).show(ui).clicked(),
    );
    clicked.then_some(item.state == QueueState::Failed)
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

/// Draws a grey code box with lines of names (`.code`).
///
/// @param ui the dialog body.
/// @param text the lines.
fn code_box(ui: &mut Ui, text: &str) {
    let theme = theme();
    egui::Frame::new()
        .fill(theme.subtle)
        .corner_radius(theme.corner(theme.radius_input))
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 2.0;
            for line in text.lines() {
                pen::text(ui, line, theme.mono(12.0), theme.ink);
            }
        });
}

/// Draws a card of one side of the file-exists dialog.
///
/// @param ui the row.
/// @param width the card width.
/// @param label "On the server".
/// @param size "5.0 MB".
/// @param modified "2026-11-20 09:02".
/// @param newer true for the newer file: a blue border.
fn file_card(ui: &mut Ui, width: f32, label: &str, size: &str, modified: &str, newer: bool) {
    let theme = theme();
    let (fill, stroke) = if newer {
        (theme.newer_card, egui::Stroke::new(1.5, theme.primary))
    } else {
        (theme.surface, egui::Stroke::new(1.0, theme.line))
    };
    ui.allocate_ui_with_layout(
        Vec2::new(width, 0.0),
        egui::Layout::top_down(egui::Align::Min),
        |ui| {
            egui::Frame::new()
                .fill(fill)
                .stroke(stroke)
                .corner_radius(egui::CornerRadius::same(8))
                .inner_margin(egui::Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    ui.set_width(width - 24.0);
                    ui.spacing_mut().item_spacing.y = 2.0;
                    pen::text(ui, label, theme.body(12.0), theme.muted);
                    pen::text(ui, size, theme.bold(13.0), theme.ink);
                    pen::text(ui, modified, theme.body(12.0), theme.muted);
                });
        },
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

///
/// @param done bytes done.
/// @param total bytes in all.
/// @return done / total from 0 to 1, or 0 when total is 0.
#[cfg(any(test, feature = "design-preview"))]
fn fraction(done: u64, total: u64) -> f32 {
    if total == 0 {
        return 0.0;
    }
    // Per-mille in integers keeps the value small enough for an exact f32.
    let per_mille = u16::try_from(done.min(total) * 1000 / total).unwrap_or(1000);
    f32::from(per_mille) / 1000.0
}

#[cfg(test)]
mod tests {
    use super::{describe_counts, fraction};

    #[test]
    fn describes_selections() {
        assert_eq!(describe_counts(1, 0), "1 file");
        assert_eq!(describe_counts(3, 0), "3 files");
        assert_eq!(describe_counts(1, 1), "1 folder");
        assert_eq!(describe_counts(2, 2), "2 folders");
        assert_eq!(describe_counts(4, 1), "4 items");
    }

    #[test]
    fn fractions_stay_between_zero_and_one() {
        assert!((fraction(1, 2) - 0.5).abs() < f32::EPSILON);
        assert!(fraction(0, 0).abs() < f32::EPSILON);
        assert!((fraction(5, 2) - 1.0).abs() < f32::EPSILON);
    }
}
