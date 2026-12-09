// Design screens: 2.1, 2.1b, 2.1c, 2.2, 2.3, 2.3b, 2.4, 2.5, 2.5b, 2.6, 2.6b, 2.6c, 2.7, 2.8, 2.9.

//! The SFTP window: the toolbar and connection status, the banner of a lost connection, the
//! local and remote panes, the Queue and Log tabs, the menus and dialogs, dragging rows between
//! the panes and dropping files from Explorer.
//!
//! For now the window shows the fixture listings from `penssh_core::fixtures` and changes only
//! them in memory; transfers are queued but nothing is sent. The real connection comes with the
//! SFTP milestone.

use std::path::{Path, PathBuf};

use eframe::egui::{self, Color32, Event, FontId, Key, Pos2, Rect, ScrollArea, Sense, Ui, Vec2};
use penssh_core::entry::{Entry, EntryKind};
use penssh_core::fixtures;
#[cfg(any(test, feature = "design-preview"))]
use penssh_core::fixtures::TransferState;

use crate::sftp::pane::{KeyOutcome, Opened, Pane, format_size, group_thousands};
use crate::sftp::pane_view::{self, PaneEvent, PaneLook, PaneView};
use crate::ui::dialog::{self, Badge, Head};
use crate::ui::icons::Icon;
use crate::ui::menu::{Menu, MenuItem, MenuOutcome};
use crate::ui::pen::{self, Button, ButtonKind, ButtonSize, InputStyle, Segment};
use crate::ui::theme::theme;

/// The height of the bottom panel with its border (`.bottom`).
const BOTTOM_HEIGHT: f32 = 172.0;

/// The state of the connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Connection {
    Connected,
    Connecting,
    /// Lost, and the attempts to reconnect gave up (screen 2.5).
    Disconnected,
    /// Lost, and trying again by itself (screen 2.5b).
    Reconnecting,
}

/// The dialog open over the window.
#[cfg_attr(
    not(any(test, feature = "design-preview")),
    allow(
        dead_code,
        reason = "only the design preview shows these until the SFTP milestone connects for real"
    )
)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SftpDialog {
    FileExists,
    HostKeyNew,
    HostKeyChanged,
    Password,
    Delete,
    Name,
}

/// The state of a transfer in the Queue tab.
#[cfg_attr(
    not(any(test, feature = "design-preview")),
    allow(
        dead_code,
        reason = "only the design preview shows these until the SFTP milestone connects for real"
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

/// One line of the Log tab.
#[derive(Debug, Clone)]
pub struct LogLine {
    pub time: String,
    pub text: String,
    /// 0 info, 1 warning, 2 error.
    pub level: u8,
}

/// A server key shown in the host key dialogs.
#[derive(Debug, Clone, Default)]
pub struct HostKeyInfo {
    pub host: String,
    pub key_type: String,
    pub fingerprint: String,
    pub saved_fingerprint: String,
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

/// The texts of the Delete dialog.
#[derive(Debug, Clone, Default)]
struct DeleteInfo {
    local: bool,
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
    heading: &'static str,
    action: &'static str,
    folder: String,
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
    pub address: String,
    pub state: Connection,
    local: Pane,
    remote: Pane,
    local_view: PaneView,
    remote_view: PaneView,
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
    pub log: Vec<LogLine>,
    /// 0 Queue, 1 Log.
    pub bottom_tab: usize,
    drag: Option<Drag>,
    // Lost connection (screens 2.5 and 2.5b).
    lost_at: String,
    lost_reason: String,
    paused_transfers: usize,
    attempt: u32,
    attempts: u32,
    next_attempt_in: u32,
    // Dialog fields.
    host_key: HostKeyInfo,
    save_host_key: bool,
    conflict: ConflictInfo,
    conflict_choice: usize,
    conflict_same: bool,
    password_target: String,
    /// Typed in the Password dialog; cleared when it closes and never logged.
    password: String,
    remember_password: bool,
    /// Give the Password box the keyboard on the next frame.
    focus_password: bool,
}

impl SftpWindow {
    /// An SFTP window filled with fixture data, as on screen 2.1.
    ///
    /// @param title the profile name, for the window title.
    /// @return the window state.
    pub fn with_fixtures(title: &str) -> SftpWindow {
        let mut local = Pane::new(true);
        local.load(
            "D:",
            fixtures::LOCAL_PATH
                .iter()
                .map(|part| (*part).to_owned())
                .collect(),
        );
        let mut remote = Pane::new(false);
        remote.load(
            "",
            fixtures::REMOTE_PATH
                .iter()
                .map(|part| (*part).to_owned())
                .collect(),
        );
        // Screen 2.1 shows three photos selected in the local pane.
        local.press(3, false, false);
        local.press(5, false, true);
        local.cursor = None;

        let log = fixtures::log_lines()
            .into_iter()
            .map(|line| LogLine {
                time: line.time.to_owned(),
                text: line.text.to_owned(),
                level: line.level,
            })
            .collect();
        SftpWindow {
            title: format!("{title} · SFTP · {}", penssh_core::DISPLAY_NAME),
            address: fixtures::REMOTE_ADDRESS.to_owned(),
            state: Connection::Connected,
            local,
            remote,
            local_view: PaneView::default(),
            remote_view: PaneView::default(),
            active_local: true,
            show_hidden: true,
            menu: None,
            dialog: None,
            delete: DeleteInfo::default(),
            name: None,
            queue: Vec::new(),
            queue_rate: String::new(),
            queue_progress: 0.0,
            log,
            bottom_tab: 0,
            drag: None,
            lost_at: String::new(),
            lost_reason: String::new(),
            paused_transfers: 0,
            attempt: 0,
            attempts: 0,
            next_attempt_in: 0,
            host_key: HostKeyInfo::default(),
            save_host_key: true,
            conflict: ConflictInfo::default(),
            conflict_choice: 1,
            conflict_same: true,
            password_target: String::new(),
            password: String::new(),
            remember_password: true,
            focus_password: false,
        }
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

    /// Draws the window and handles its input.
    ///
    /// @param ui the whole window.
    pub fn show(&mut self, ui: &mut Ui) {
        let theme = theme();
        let whole = ui.max_rect();
        ui.painter().rect_filled(whole, 0.0, theme.paper);
        self.handle_keys(ui.ctx());

        let toolbar = Rect::from_min_size(whole.min, Vec2::new(whole.width(), 53.0));
        self.toolbar(ui, toolbar);
        let mut top = toolbar.bottom();
        if matches!(
            self.state,
            Connection::Disconnected | Connection::Reconnecting
        ) {
            let banner = Rect::from_min_size(
                Pos2::new(whole.left() + 12.0, top + 12.0),
                Vec2::new(whole.width() - 24.0, 44.0),
            );
            self.banner(ui, banner);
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
        let remote_look = PaneLook {
            dimmed: matches!(
                self.state,
                Connection::Disconnected | Connection::Reconnecting
            ),
            connecting: self.state == Connection::Connecting,
            show_hidden: self.show_hidden,
            footer_suffix: if self.lost_at.is_empty() || self.state == Connection::Connected {
                String::new()
            } else {
                format!(" · as of {}", self.lost_at)
            },
        };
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
    }

    // ------------------------------------------------------------------ toolbar and banner

    /// Draws the toolbar and the connection status (`.toolbar`, `.status`).
    ///
    /// @param ui the window.
    /// @param rect the toolbar.
    fn toolbar(&mut self, ui: &mut Ui, rect: Rect) {
        let theme = theme();
        ui.painter().rect_filled(rect, 0.0, theme.surface);
        pen::hline(
            ui,
            rect.left(),
            rect.right(),
            rect.bottom() - 1.0,
            theme.line,
        );
        let connected = self.state == Connection::Connected;
        let mut action = None;
        pen::place(
            ui,
            rect.shrink2(Vec2::new(12.0, 10.0)),
            pen::row(),
            "sftp-toolbar",
            |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if Button::primary("Upload")
                    .icon(Icon::Upload)
                    .enabled(connected)
                    .show(ui)
                    .clicked()
                {
                    action = Some("upload");
                }
                if Button::new("Download")
                    .icon(Icon::Download)
                    .enabled(connected)
                    .show(ui)
                    .clicked()
                {
                    action = Some("download");
                }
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
            Some("upload") => self.transfer(true),
            Some("download") => self.transfer(false),
            Some("new-folder") => self.show_new_folder(local),
            Some("delete") => self.show_delete(local),
            Some("refresh") => self.refresh(local),
            Some(_) => self.add_log(0, "Open terminal comes with the terminal milestone."),
            None => {}
        }
    }

    /// Draws the connection status at the right of the toolbar.
    ///
    /// @param ui the toolbar, laid out from the right.
    fn status(&self, ui: &mut Ui) {
        let theme = theme();
        let small = theme.body(12.0);
        let mono = theme.mono(12.0);
        let (dot, parts): (Color32, Vec<(String, FontId, Color32)>) = match self.state {
            Connection::Connected => (
                theme.ok,
                vec![
                    ("Connected · ".to_owned(), small, theme.muted),
                    (self.address.clone(), mono, theme.muted),
                ],
            ),
            Connection::Connecting => (
                theme.warn,
                vec![
                    ("Connecting to ".to_owned(), small.clone(), theme.muted),
                    (self.address.clone(), mono, theme.muted),
                    ("…".to_owned(), small, theme.muted),
                ],
            ),
            Connection::Reconnecting => (
                theme.warn,
                vec![
                    ("Reconnecting".to_owned(), small.clone(), theme.warn_text),
                    (" · ".to_owned(), small, theme.muted),
                    (self.address.clone(), mono, theme.muted),
                ],
            ),
            Connection::Disconnected => (
                theme.error_dot,
                vec![
                    ("Disconnected".to_owned(), small.clone(), theme.error_text),
                    (" · ".to_owned(), small, theme.muted),
                    (self.address.clone(), mono, theme.muted),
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

    /// Draws the banner of a lost connection (screens 2.5 and 2.5b).
    ///
    /// @param ui the window.
    /// @param rect the banner.
    fn banner(&mut self, ui: &mut Ui, rect: Rect) {
        let theme = theme();
        let reconnecting = self.state == Connection::Reconnecting;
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
            1 => "1 transfer is paused".to_owned(),
            count => format!("{count} transfers are paused"),
        };
        let mut clicked = None;
        pen::place(
            ui,
            Rect::from_min_max(
                rect.min + Vec2::new(12.0, 8.0),
                rect.max - Vec2::new(8.0, 8.0),
            ),
            pen::row(),
            "banner",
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
                if reconnecting {
                    let bold = format!(
                        "Connection lost at {}. Reconnecting, attempt {} of {} in {} s…",
                        self.lost_at, self.attempt, self.attempts, self.next_attempt_in
                    );
                    let rest = format!(" {} {paused}.", self.lost_reason);
                    pen::spans(ui, &[(&bold, theme.bold(13.0), theme.ink), (&rest, theme.body(13.0), theme.ink)]);
                } else {
                    let bold = format!("Disconnected since {}.", self.lost_at);
                    let rest = format!(" {} attempts to reconnect failed. {paused} and continue after reconnecting.", self.attempts);
                    pen::spans(ui, &[(&bold, theme.bold(13.0), theme.ink), (&rest, theme.body(13.0), theme.ink)]);
                }
            });
                ui.with_layout(pen::row_from_right(), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let label = if reconnecting {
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
                        clicked = Some(true);
                    }
                    if reconnecting
                        && Button::new("Stop")
                            .size(ButtonSize::Small)
                            .show(ui)
                            .clicked()
                    {
                        clicked = Some(false);
                    }
                });
            },
        );
        match clicked {
            Some(true) => {
                self.state = Connection::Connected;
                self.add_log(0, "Reconnecting comes with the SFTP milestone; the prototype shows the window connected.");
            }
            Some(false) => self.state = Connection::Disconnected,
            None => {}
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
            Some("clear-log") => self.log.clear(),
            Some(_) => {
                let text: Vec<String> = self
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
            let item = self.queue.remove(index);
            self.add_log(0, &format!("Cancelled {}.", item.name));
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
        let lines = &self.log;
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
                                1 => theme.warn,
                                2 => theme.log_error,
                                _ => theme.log_text,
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
                PaneEvent::Back => self.navigate(local, Pane::back),
                PaneEvent::Up => self.navigate(local, Pane::parent),
                PaneEvent::ToggleHidden => self.toggle_hidden(),
                PaneEvent::DriveMenu(pos) => self.open_drive_menu(ctx, pos),
                PaneEvent::PathPart(index) => self.navigate(local, |pane| pane.go_to_part(index)),
                PaneEvent::PathTyped(typed) => {
                    self.active_local = local;
                    let pane = self.pane(local);
                    if let Err(message) = pane.go_to_typed(&typed) {
                        pane.notice = Some(message);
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
                KeyOutcome::Parent => self.navigate(local, Pane::parent),
                KeyOutcome::Rename => self.show_rename(local),
                KeyOutcome::Delete => self.show_delete(local),
                KeyOutcome::Refresh => self.refresh(local),
            }
        }
    }

    // ------------------------------------------------------------------ actions

    /// Opens a row: enters a folder, or says what opening a file will do.
    ///
    /// @param local the pane.
    /// @param row the row.
    fn open_row(&mut self, local: bool, row: usize) {
        self.active_local = local;
        match self.pane(local).open_row(row) {
            Opened::Folder => self.view(local).scroll_to_cursor = true,
            Opened::File(name) => self.add_log(
                0,
                &format!("Opening {name} with its app comes with the SFTP milestone."),
            ),
            Opened::Nothing => {}
        }
    }

    /// Moves a pane to another folder.
    ///
    /// @param local the pane.
    /// @param go the move: back, parent, a path part.
    fn navigate(&mut self, local: bool, go: impl FnOnce(&mut Pane) -> bool) {
        self.active_local = local;
        if go(self.pane(local)) {
            self.view(local).scroll_to_cursor = true;
        }
    }

    /// Reloads a pane's listing (the prototype keeps its own changes).
    ///
    /// @param local the pane.
    fn refresh(&mut self, local: bool) {
        let pane = self.pane(local);
        pane.notice = None;
        pane.rebuild();
    }

    /// Shows or hides hidden files in both panes.
    fn toggle_hidden(&mut self) {
        self.show_hidden = !self.show_hidden;
        let show = self.show_hidden;
        self.local.set_show_hidden(show);
        self.remote.set_show_hidden(show);
    }

    /// Queues the selection of one pane for the other: uploads from the local pane, downloads
    /// from the remote pane.
    ///
    /// @param from_local true to upload the local selection.
    fn transfer(&mut self, from_local: bool) {
        let entries: Vec<Entry> = self
            .pane(from_local)
            .selected_entries()
            .into_iter()
            .cloned()
            .collect();
        if entries.is_empty() {
            return;
        }
        if self.state != Connection::Connected {
            self.add_log(1, "Not connected: the transfer was not queued.");
            return;
        }
        let target = self.pane(!from_local).path_text();
        let items: Vec<(String, String)> = entries
            .iter()
            .map(|entry| match entry.kind {
                EntryKind::File => (entry.name.clone(), format_size(entry.size)),
                _ => (format!("{}/", entry.name), String::new()),
            })
            .collect();
        self.queue_items(from_local, items);
        let direction = if from_local { "upload" } else { "download" };
        let refs: Vec<&Entry> = entries.iter().collect();
        self.add_log(
            0,
            &format!(
                "Queued {} to {direction} to {target} (prototype: nothing is sent).",
                describe(&refs)
            ),
        );
    }

    /// Queues files dropped from Explorer onto the remote pane.
    ///
    /// @param paths the dropped files and folders.
    pub fn queue_dropped(&mut self, paths: &[PathBuf]) {
        if self.state != Connection::Connected {
            self.add_log(1, "Not connected: the dropped files were not queued.");
            return;
        }
        let items: Vec<(String, String)> = paths
            .iter()
            .map(|path| {
                let name = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                match std::fs::metadata(path) {
                    Ok(meta) if meta.is_file() => (name, format_size(meta.len())),
                    _ => (format!("{name}/"), String::new()),
                }
            })
            .collect();
        let count = items.len();
        self.queue_items(true, items);
        let target = self.remote.path_text();
        self.add_log(
            0,
            &format!(
                "Queued {} from Explorer to upload to {target} (prototype: nothing is sent).",
                items_word(count)
            ),
        );
    }

    /// Adds waiting transfers to the queue and shows the Queue tab.
    ///
    /// @param upload true for uploads.
    /// @param items name and size text of each transfer.
    fn queue_items(&mut self, upload: bool, items: Vec<(String, String)>) {
        for (name, size) in items {
            self.queue.push(QueueItem {
                name,
                note: String::new(),
                upload,
                progress: 0.0,
                size,
                speed: String::new(),
                status: "Waiting".to_owned(),
                state: QueueState::Waiting,
            });
        }
        self.bottom_tab = 0;
    }

    /// Adds a line to the Log tab.
    ///
    /// @param level 0 info, 1 warning, 2 error.
    /// @param text the line.
    fn add_log(&mut self, level: u8, text: &str) {
        self.log.push(LogLine {
            time: crate::win::local_time_of_day(),
            text: text.to_owned(),
            level,
        });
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
                    MenuItem::new("Open", "Enter", Some(Icon::File)),
                    MenuItem::new(label, "", Some(icon)),
                    MenuItem::separator(),
                    MenuItem::new("Rename", "F2", None),
                    MenuItem::new("Copy path", "", Some(Icon::Copy)),
                    MenuItem::separator(),
                    MenuItem {
                        danger: true,
                        ..MenuItem::new("Delete", "Del", Some(Icon::Trash))
                    },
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
                    MenuItem::new("New folder", "", Some(Icon::NewFolder)),
                    MenuItem::new("Refresh", "F5", Some(Icon::Refresh)),
                    MenuItem::new("Up", "Backspace", Some(Icon::Up)),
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
        let items = fixtures::DRIVES
            .iter()
            .map(|(letter, label)| MenuItem {
                checked: *letter == self.local.drive,
                ..MenuItem::new(format!("{letter}  {label}"), "", Some(Icon::Server))
            })
            .collect();
        let actions = fixtures::DRIVES
            .iter()
            .map(|(letter, _)| MenuAction::Drive((*letter).to_owned()))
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
            MenuAction::Transfer => self.transfer(local),
            MenuAction::Rename => self.show_rename(local),
            MenuAction::CopyPath => {
                let pane = self.pane(local);
                let paths: Vec<String> = pane
                    .selected_entries()
                    .iter()
                    .map(|entry| pane.path_of(&entry.name))
                    .collect();
                ctx.copy_text(paths.join("\r\n"));
            }
            MenuAction::Delete => self.show_delete(local),
            MenuAction::NewFolder => self.show_new_folder(local),
            MenuAction::Refresh => self.refresh(local),
            MenuAction::Up => self.navigate(local, Pane::parent),
            MenuAction::ToggleHidden => self.toggle_hidden(),
            MenuAction::Drive(drive) => self.navigate(true, |pane| pane.go_to(&drive, Vec::new())),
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
        });
    }

    /// Draws the drop target while rows or Explorer files are dragged over a pane, and carries out
    /// the drop.
    ///
    /// @param ui the window.
    fn drag_and_drop(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        // Rows dragged from one pane to the other.
        if let Some(drag) = self.drag.clone() {
            let pointer = drag
                .pos
                .or_else(|| ctx.input(|input| input.pointer.latest_pos()));
            let target_local = !drag.from_local;
            let target = if target_local {
                self.local_view.rect
            } else {
                self.remote_view.rect
            };
            let over = pointer.is_some_and(|pos| target.contains(pos));
            if over {
                let what = &drag.label;
                let hint = if drag.from_local {
                    format!("Drop to upload {what} to {}", self.remote.path_text())
                } else {
                    format!("Drop to download {what} to {}", self.local.path_text())
                };
                drop_target(
                    ui,
                    target,
                    if drag.from_local {
                        Icon::Upload
                    } else {
                        Icon::Download
                    },
                    &hint,
                );
            }
            if let Some(pos) = pointer {
                drag_chip(ui, pos, &drag.label);
            }
            ctx.set_cursor_icon(if over {
                egui::CursorIcon::Copy
            } else {
                egui::CursorIcon::NoDrop
            });
            if drag.pos.is_none() && ctx.input(|input| !input.pointer.primary_down()) {
                self.drag = None;
                if over {
                    self.transfer(drag.from_local);
                }
            }
            return;
        }

        // Files dragged in from Explorer: winit gives no pointer position while they hover, so
        // Windows is asked where the pointer is.
        let (hovered, dropped) = ctx.input(|input| {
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
            (hovered, dropped)
        });
        if hovered.is_empty() && dropped.is_empty() {
            return;
        }
        let pointer = os_pointer(&ctx);
        let over_local = pointer.is_some_and(|pos| self.local_view.rect.contains(pos));
        if !dropped.is_empty() {
            if over_local {
                self.add_log(1, "Drop files on the remote pane to upload them.");
            } else {
                self.queue_dropped(&dropped);
            }
            return;
        }
        if !over_local && self.state == Connection::Connected {
            let hint = format!(
                "Drop to upload {} to {}",
                describe_paths(&hovered),
                self.remote.path_text()
            );
            drop_target(ui, self.remote_view.rect, Icon::Upload, &hint);
        }
        ctx.request_repaint();
    }

    // ------------------------------------------------------------------ dialogs

    /// Shows the Delete dialog for the selection of a pane (screen 2.7).
    ///
    /// @param local the pane.
    fn show_delete(&mut self, local: bool) {
        const SHOWN: usize = 5;
        let pane = self.pane(local);
        let entries = pane.selected_entries();
        let Some(first) = entries.first() else { return };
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
        self.delete = DeleteInfo {
            local,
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
        let folder = format!("in {}", pane.path_text());
        self.name = Some(NameDialog {
            target: NameTarget::Rename {
                local,
                old: name.clone(),
            },
            heading: "Rename",
            action: "Rename",
            folder,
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
        let folder = format!("in {}", self.pane(local).path_text());
        self.name = Some(NameDialog {
            target: NameTarget::NewFolder { local },
            heading: "New folder",
            action: "Create",
            folder,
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
            self.password.clear();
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
            let local = info.local;
            let folder = self.pane(local).path_text();
            let count = self.pane(local).delete_selected();
            self.add_log(
                0,
                &format!(
                    "Deleted {} from {folder} (prototype: only the list changed).",
                    entries_word(count)
                ),
            );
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
        let subtitle = [(name.folder.as_str(), theme.body(13.0), theme.muted)];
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
            let result = match &name.target {
                NameTarget::Rename { local, old } => {
                    let (local, old) = (*local, old.clone());
                    self.pane(local).rename(&old, &name.text)
                }
                NameTarget::NewFolder { local } => {
                    let local = *local;
                    self.pane(local).create_folder(&name.text)
                }
            };
            match result {
                Ok(()) => return true,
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
        let key = self.host_key.clone();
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
                        ("Host", key.host.as_str(), true, theme.ink),
                        ("Key type", key.key_type.as_str(), false, theme.ink),
                        ("Fingerprint", key.fingerprint.as_str(), true, theme.ink),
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
            self.state = Connection::Connected;
            return true;
        }
        close || escape
    }

    /// Draws the warning about a changed host key (screen 2.3b). Cancel is the default.
    ///
    /// @param ctx the egui context.
    /// @param id the dialog id.
    /// @return true when it closes.
    fn host_key_changed_dialog(&mut self, ctx: &egui::Context, id: egui::Id) -> bool {
        let theme = theme();
        let mut close = false;
        let key = self.host_key.clone();
        let head = Head {
            badge: Badge::Icon(Icon::Warn, theme.error_dot, theme.error_box),
            title: "The server's key has changed",
            subtitle: &[],
        };
        let saved = format!("{} {}", key.key_type, key.saved_fingerprint);
        let new = format!("{} {}", key.key_type, key.fingerprint);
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
                        ("Host", key.host.as_str(), true, theme.ink),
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
                    close = true;
                }
                dialog::right_side(ui, |ui| {
                    if Button::primary("Cancel").show(ui).clicked() {
                        close = true;
                    }
                });
            },
        );
        close || escape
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
        let title = format!("Password for {}", self.password_target);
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
                    pen::field_label(ui, "Password");
                    let width = ui.available_width();
                    let response = pen::text_input(
                        ui,
                        "password",
                        password,
                        "",
                        width,
                        InputStyle {
                            password: true,
                            ..InputStyle::default()
                        },
                    );
                    if focus {
                        response.request_focus();
                    }
                    if response.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter)) {
                        connect.set(true);
                    }
                });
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
                        pen::wrapped(
                            ui,
                            "Saved only after the login works. Forget it later from the profile.",
                            theme.body(12.0),
                            theme.muted,
                        );
                    });
                });
            },
            |ui| {
                if Button::new("Cancel").show(ui).clicked() {
                    close = true;
                }
                dialog::right_side(ui, |ui| {
                    if Button::primary("Connect").show(ui).clicked() {
                        connect.set(true);
                    }
                });
            },
        );
        if connect.get() {
            self.state = Connection::Connected;
            self.add_log(0, "Logging in comes with the SFTP milestone; the prototype shows the window connected.");
            return true;
        }
        close || escape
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

    /// Puts the window in one of the states of the design screens, with fixture data. The menu,
    /// dialog and drag screens go through the same code as a real click.
    ///
    /// @param ctx the egui context.
    /// @param screen the design screen number: 2.1 to 2.9.
    /// @return false when the screen is not an SFTP window screen.
    #[cfg(any(test, feature = "design-preview"))]
    pub fn show_screen(&mut self, ctx: &egui::Context, screen: &str) -> bool {
        "12:41".clone_into(&mut self.lost_at);
        "Connection reset by peer.".clone_into(&mut self.lost_reason);
        self.paused_transfers = 2;
        let saved = "SHA256:q3VtR0hN6l1yW8cKsB2fJ5eD0aTgUu4oMiPz8X9w";
        self.host_key = HostKeyInfo {
            host: "web-01.example.com:22".to_owned(),
            key_type: "ED25519".to_owned(),
            fingerprint: saved.to_owned(),
            saved_fingerprint: saved.to_owned(),
        };
        match screen {
            "2.1" => {}
            "2.1b" => self.show_fixture_queue(false),
            "2.1c" => {
                self.show_fixture_queue(false);
                self.bottom_tab = 1;
            }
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
            "2.3" => {
                self.state = Connection::Connecting;
                self.dialog = Some(SftpDialog::HostKeyNew);
            }
            "2.3b" => {
                self.state = Connection::Connecting;
                "SHA256:H7nLw2QeR9sTzY0vXc3bK8pMaJ1uGd6fE4iO5lNq"
                    .clone_into(&mut self.host_key.fingerprint);
                self.dialog = Some(SftpDialog::HostKeyChanged);
            }
            "2.4" => {
                self.state = Connection::Connecting;
                "backup@10.0.4.17:22".clone_into(&mut self.address);
                "backup@10.0.4.17".clone_into(&mut self.password_target);
                // Sample text so the dots show; not a real password.
                "sample-pw!".clone_into(&mut self.password);
                self.focus_password = true;
                self.dialog = Some(SftpDialog::Password);
            }
            "2.5" | "2.5b" => {
                self.show_fixture_queue(true);
                self.attempts = 5;
                if screen == "2.5" {
                    self.state = Connection::Disconnected;
                } else {
                    self.state = Connection::Reconnecting;
                    self.attempt = 2;
                    self.next_attempt_in = 4;
                }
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

    /// Tells whether a menu is open (tests).
    ///
    /// @return true when one is open.
    #[cfg(test)]
    pub fn menu_open(&self) -> bool {
        self.menu.is_some()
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

/// Where the pointer is, in window points, asked from Windows (winit gives no position while
/// Explorer files hover over the window).
///
/// @param ctx the egui context.
/// @return the position, or None when it is not known.
fn os_pointer(ctx: &egui::Context) -> Option<Pos2> {
    let (x, y) = crate::win::cursor_position()?;
    let inner = ctx.input(|input| input.viewport().inner_rect)?;
    let scale = ctx.pixels_per_point();
    let to_points = |value: i32| f32::from(i16::try_from(value).unwrap_or(i16::MAX)) / scale;
    Some(Pos2::new(to_points(x), to_points(y)) - inner.min.to_vec2())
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

/// Describes dropped paths the same way as [`describe`].
///
/// @param paths the files and folders.
/// @return the text.
fn describe_paths(paths: &[PathBuf]) -> String {
    let folders = paths.iter().filter(|path| !Path::is_file(path)).count();
    describe_counts(paths.len(), folders)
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

/// Writes "1 entry" or "3 entries" for the Log tab.
///
/// @param count the count.
/// @return the text.
fn entries_word(count: usize) -> String {
    if count == 1 {
        "1 entry".to_owned()
    } else {
        format!("{} entries", group_thousands(count))
    }
}

/// Divides two byte counts for a progress bar.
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
