// Design screens: 2.1, 2.1d, 2.1e, 2.1h, 2.5, 2.5b, 2.7 (status bar at the bottom, banners,
// bottom panel).

//! The status bar with the connection status, the banners (connecting, lost connection, restored work, a failed
//! operation) and the bottom panel with its Queue and Log tabs.

use super::{
    Arc, BannerButton, Button, ButtonSize, Color32, ConnectionState, DiscardAnswer, FontId, Icon,
    Instant, LogLevel, Pos2, Rect, ScrollArea, Segment, Sense, SftpCommand, SftpDialog, SftpWindow,
    Ui, Vec2, bottom_resize, egui, pen, queue_view, restored, theme,
};
use crate::ui::scroll;

/// The tabs of the bottom panel, in their order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BottomTab {
    /// The transfers (shown first).
    #[default]
    Queue,
    /// The connection's log lines.
    Log,
}

impl BottomTab {
    /// The tabs in the order the segmented control shows them.
    const ALL: [BottomTab; 2] = [BottomTab::Queue, BottomTab::Log];

    /// The tab's place in the segmented control.
    ///
    /// @return 0 for Queue, 1 for Log.
    fn index(self) -> usize {
        match self {
            BottomTab::Queue => 0,
            BottomTab::Log => 1,
        }
    }

    /// The tab at a place in the segmented control.
    ///
    /// @param index the place.
    /// @return the tab, or None past the last one.
    fn at(index: usize) -> Option<BottomTab> {
        BottomTab::ALL.get(index).copied()
    }
}

/// A button in the Log tab's header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LogTool {
    /// Empties the log.
    Clear,
    /// Copies the log lines.
    Copy,
}

impl SftpWindow {
    /// Sets the bottom panel's height read from the layout file when the window opens.
    ///
    /// @param height the saved height in points.
    pub fn set_bottom_height(&mut self, height: f32) {
        self.bottom_height.set(height);
    }

    /// Takes the bottom panel's height after the user dragged its handle or reset it.
    ///
    /// @return the height to save, or None when nothing changed.
    pub fn take_bottom_height_to_save(&mut self) -> Option<f32> {
        self.bottom_height.take_to_save()
    }

    /// Whether the Queue tab's list follows the work (tests).
    ///
    /// @return true while it follows.
    #[cfg(test)]
    pub fn queue_following(&self) -> bool {
        self.queue_follow.following()
    }

    // ------------------------------------------------------------------ status bar and banners

    /// Draws the status bar at the bottom of the window: what waits on the clipboard at the
    /// left and the connection status at the right (`.statusbar`, `.status`). Each pane has
    /// its own terminal button.
    ///
    /// @param ui the window.
    /// @param rect the status bar.
    pub(super) fn status_bar(&mut self, ui: &mut Ui, rect: Rect) {
        let theme = theme();
        ui.painter().rect_filled(rect, 0.0, theme.surface);
        pen::hline(ui, rect.left(), rect.right(), rect.top(), theme.line);
        pen::place(
            ui,
            rect.shrink2(Vec2::new(12.0, 5.0)),
            pen::row(),
            "sftp-status-bar",
            |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.with_layout(pen::row_from_right(), |ui| self.status(ui));
            },
        );
        // What waits on the clipboard sits at the left end (screens 2.21, 2.21b); its 28-point
        // clear button needs the whole height of the bar.
        pen::place(
            ui,
            rect.shrink2(Vec2::new(12.0, 0.0)),
            pen::row(),
            "sftp-clipboard-status",
            |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                self.clipboard_status(ui);
            },
        );
    }

    /// Draws the connection status at the right of the status bar.
    ///
    /// @param ui the status bar, laid out from the right.
    pub(super) fn status(&self, ui: &mut Ui) {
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
    pub(super) fn connection_banner(&mut self, ui: &mut Ui, rect: Rect) {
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
            count => format!(
                " {} transfers are paused",
                crate::sftp::pane::group_thousands(count)
            ),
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
    pub(super) fn restored_banner(&mut self, ui: &mut Ui, rect: Rect) {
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
    pub(super) fn discard_restored_dialog(&mut self, ctx: &egui::Context, id: egui::Id) -> bool {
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
    pub(super) fn error_banner(&mut self, ui: &mut Ui, rect: Rect) {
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
    pub(super) fn bottom_panel(&mut self, ui: &mut Ui, rect: Rect) {
        let theme = theme();
        pen::paint_card(ui, rect);
        let tabs = Rect::from_min_size(rect.min, Vec2::new(rect.width(), bottom_resize::TAB_BAR));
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
            crate::sftp::pane::group_thousands(queue.len())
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
                tab_clicked = pen::segmented(ui, &segments, self.bottom_tab.index(), 28.0, None)
                    .and_then(BottomTab::at);
                if self.bottom_tab == BottomTab::Queue
                    && let Some(summary) = &self.snapshot.queue_summary
                {
                    queue_view::summary(ui, summary, &queue);
                }
                ui.with_layout(pen::row_from_right(), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if self.bottom_tab == BottomTab::Queue {
                        queue_tool = queue_view::header_buttons(ui, &queue);
                    } else {
                        if Button::new("Clear")
                            .size(ButtonSize::Small)
                            .show(ui)
                            .clicked()
                        {
                            tool = Some(LogTool::Clear);
                        }
                        if Button::new("Copy")
                            .icon(Icon::Copy)
                            .icon_size(14.0)
                            .size(ButtonSize::Small)
                            .show(ui)
                            .clicked()
                        {
                            tool = Some(LogTool::Copy);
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
            Some(LogTool::Clear) => self.handle.send(SftpCommand::ClearLog),
            Some(LogTool::Copy) => {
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
        if self.bottom_tab == BottomTab::Log {
            self.log_tab(ui, body);
        } else if queue.is_empty() {
            pen::empty_state(
                ui,
                body.shrink(10.0),
                "No transfers. Drag files between the panes, or use Upload and Download.",
            );
        } else if let Some(action) = queue_view::tab(ui, body, &queue, &mut self.queue_follow) {
            self.handle.send(action.command());
        }
    }

    /// Draws the Log tab (`.log`).
    ///
    /// @param ui the window.
    /// @param rect the tab body.
    pub(super) fn log_tab(&self, ui: &mut Ui, rect: Rect) {
        let theme = theme();
        let log = rect.shrink(8.0);
        ui.painter()
            .rect_filled(log, theme.corner(theme.radius_control), theme.log_bg);
        let lines = &self.snapshot.log;
        scroll::place(
            ui,
            log.shrink2(Vec2::new(10.0, 6.0)),
            theme.log_bg,
            "log",
            |ui| {
                let visuals = ui.visuals_mut();
                visuals.extreme_bg_color = theme.log_bg;
                visuals.widgets.inactive.fg_stroke.color = theme.log_text;
                visuals.widgets.hovered.fg_stroke.color = theme.log_text;
                visuals.widgets.active.fg_stroke.color = theme.log_text;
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
}

#[cfg(test)]
mod tests {
    use super::BottomTab;

    #[test]
    fn the_bottom_tabs_keep_their_places_in_the_segmented_control() {
        assert_eq!(BottomTab::default(), BottomTab::Queue);
        for tab in BottomTab::ALL {
            assert_eq!(BottomTab::at(tab.index()), Some(tab));
        }
        assert_eq!(BottomTab::Log.index(), 1);
        assert_eq!(BottomTab::at(2), None);
    }
}
