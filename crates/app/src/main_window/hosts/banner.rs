// Design screens: 1.1b (the search box), 1.1c, 1.1d, 1.1e, 1.1f, 1.1g (the banner and the note).

//! The top of the Hosts page: the error banner, the note after an install and the search box.

use super::{
    Banner, BannerButton, BannerEvents, Button, ButtonSize, HostRef, INSTALLED_NOTE_HEIGHT, Icon,
    LayoutJob, MainWindow, Pos2, Rect, Sense, Ui, Vec2, egui, pen, theme,
};

impl MainWindow {
    /// Draws the banners and notes above the host cards, each below the one before.
    ///
    /// @param ui the window.
    /// @param content the page content; what a banner takes is cut off its top.
    /// @return the host whose Open was pressed in the unfinished-transfers note.
    pub(super) fn page_banners(&mut self, ui: &mut Ui, content: &mut Rect) -> Option<HostRef> {
        if let Some(banner) = self.banner.clone() {
            let events = self.banner(ui, *content, &banner, None, "banner");
            if events.closed {
                self.banner = None;
            }
            content.min.y += events.height + 12.0;
        }
        if let Some((banner, button)) = self.ssh.banner() {
            let events = self.banner(ui, *content, &banner, Some(button), "ssh-banner");
            if events.closed {
                self.ssh.dismiss();
            }
            if events.button_clicked {
                self.ssh.start_install(crate::win::active_window());
            }
            content.min.y += events.height + 12.0;
        } else if let Some(text) = self.ssh.installed_note() {
            let height = self.installed_note(ui, *content, text);
            content.min.y += height + 12.0;
        }

        let (height, open_unfinished) = self.unfinished_note(ui, *content);
        if height > 0.0 {
            content.min.y += height + 12.0;
        }
        open_unfinished
    }

    /// Draws an error banner (screens 1.1c to 1.1f): the warning icon (a spinner while an install
    /// runs), the text, an optional button and the x.
    ///
    /// @param ui the window.
    /// @param area the page content; the banner takes its top.
    /// @param banner the error.
    /// @param button the button after the text, or None.
    /// @param id_salt tells two banners apart.
    /// @return the height, and what the user clicked.
    pub(super) fn banner(
        &mut self,
        ui: &mut Ui,
        area: Rect,
        banner: &Banner,
        button: Option<BannerButton>,
        id_salt: &str,
    ) -> BannerEvents {
        let theme = theme();
        let text_left = area.left() + 12.0 + 16.0 + 10.0;
        let close_left = area.right() - 6.0 - 24.0;
        let button_icon = if button.is_some_and(|button| button.label == "Try again") {
            Icon::Refresh
        } else {
            Icon::Download
        };
        let button_widget = button.map(|button| {
            let widget = Button::primary(button.label)
                .size(ButtonSize::Small)
                .enabled(!button.busy);
            if button.busy {
                widget
            } else {
                widget.icon(button_icon).icon_size(14.0)
            }
        });
        let button_width = button_widget
            .as_ref()
            .map_or(0.0, |widget| widget.width(ui) + 10.0);
        let text_width = close_left - 10.0 - button_width - text_left;
        let mut job = LayoutJob::default();
        job.append(
            &banner.title,
            0.0,
            egui::TextFormat::simple(theme.bold(13.0), theme.error_text),
        );
        job.append(
            &banner.detail,
            4.0,
            egui::TextFormat::simple(theme.body(13.0), theme.error_text),
        );
        job.wrap.max_width = text_width;
        let galley = ui.painter().layout_job(job);
        let height = (galley.size().y + 16.0).max(36.0);
        let rect = Rect::from_min_size(area.min, Vec2::new(area.width(), height));
        ui.painter().rect(
            rect,
            8.0,
            theme.error_box,
            egui::Stroke::new(1.0, theme.error_border),
            egui::StrokeKind::Inside,
        );
        let icon_spot = Rect::from_center_size(
            Pos2::new(area.left() + 12.0 + 8.0, rect.center().y),
            Vec2::splat(16.0),
        );
        if button.is_some_and(|button| button.busy) {
            pen::spinner(ui, icon_spot.center(), theme.error_border, theme.error_dot);
        } else {
            Icon::Warn.paint(ui, icon_spot, theme.error_dot);
        }
        let text_top = rect.center().y - galley.size().y / 2.0;
        ui.painter()
            .galley(Pos2::new(text_left, text_top), galley, theme.error_text);

        let mut events = BannerEvents {
            height,
            closed: false,
            button_clicked: false,
        };
        if let Some(widget) = button_widget {
            let slot = Rect::from_min_max(
                Pos2::new(close_left - 10.0 - button_width, rect.top()),
                Pos2::new(close_left - 10.0, rect.bottom()),
            );
            pen::place(ui, slot, pen::row_from_right(), (id_salt, "button"), |ui| {
                events.button_clicked = widget.show(ui).clicked();
            });
        }
        let close = Rect::from_center_size(
            Pos2::new(rect.right() - 6.0 - 12.0, rect.center().y),
            Vec2::splat(24.0),
        );
        let response = ui
            .interact(
                close,
                ui.scope_id().with((id_salt, "close")),
                Sense::click(),
            )
            .on_hover_text("Dismiss");
        if response.hovered() {
            ui.painter().rect_filled(close, 6.0, theme.error_border);
        }
        Icon::X.paint(
            ui,
            Rect::from_center_size(close.center(), Vec2::splat(14.0)),
            theme.error_text,
        );
        events.closed = response.clicked();
        events
    }

    /// Draws the green note after a successful install (screen 1.1g).
    ///
    /// @param ui the window.
    /// @param area the page content; the note takes its top.
    /// @param text the message.
    /// @return the note's height.
    pub(super) fn installed_note(&self, ui: &mut Ui, area: Rect, text: &str) -> f32 {
        let theme = theme();
        let height = INSTALLED_NOTE_HEIGHT;
        let rect = Rect::from_min_size(area.min, Vec2::new(area.width(), height));
        ui.painter().rect_filled(rect, 8.0, theme.ok_tint);
        Icon::Check.paint(
            ui,
            Rect::from_center_size(
                Pos2::new(rect.left() + 12.0 + 8.0, rect.center().y),
                Vec2::splat(16.0),
            ),
            theme.ok,
        );
        pen::paint_text(
            ui,
            Pos2::new(rect.left() + 12.0 + 16.0 + 10.0, rect.center().y),
            text,
            theme.body(13.0),
            theme.ok,
        );
        height
    }

    /// Draws the search box of the Hosts page.
    ///
    /// @param ui the toolbar, laid out from the right.
    pub(super) fn search_box(&mut self, ui: &mut Ui) {
        let theme = theme();
        let (rect, _) = ui.allocate_exact_size(Vec2::new(240.0, 32.0), Sense::hover());
        let id = ui.scope_id().with("host-search");
        if self.focus_search {
            ui.memory_mut(|memory| memory.request_focus(id));
            self.focus_search = false;
        }
        let focused = ui.memory(|memory| memory.has_focus(id));
        pen::paint_input_frame(ui, rect, focused);
        Icon::Search.paint(
            ui,
            Rect::from_center_size(
                Pos2::new(rect.left() + 17.0, rect.center().y),
                Vec2::splat(14.0),
            ),
            theme.muted,
        );
        let right = if self.search.is_empty() {
            if !focused {
                ui.painter().text(
                    Pos2::new(rect.right() - 10.0, rect.center().y),
                    egui::Align2::RIGHT_CENTER,
                    "Ctrl+F",
                    theme.body(12.0),
                    theme.disabled,
                );
            }
            rect.right() - 50.0
        } else {
            let clear = Rect::from_center_size(
                Pos2::new(rect.right() - 17.0, rect.center().y),
                Vec2::splat(20.0),
            );
            let response = ui.interact(clear, id.with("clear"), Sense::click());
            Icon::X.paint(
                ui,
                Rect::from_center_size(clear.center(), Vec2::splat(14.0)),
                theme.muted,
            );
            if response.clicked() {
                self.search.clear();
            }
            rect.right() - 30.0
        };
        let edit = Rect::from_min_max(
            Pos2::new(rect.left() + 30.0, rect.center().y - 9.0),
            Pos2::new(right, rect.center().y + 9.0),
        );
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(edit).layout(pen::row()));
        child.add(
            egui::TextEdit::singleline(&mut self.search)
                .id(id)
                .frame(egui::Frame::NONE)
                .margin(egui::Margin::ZERO)
                .font(theme.body(13.0))
                .text_color(theme.ink)
                .hint_text(egui::RichText::new("Search hosts").color(theme.disabled))
                .desired_width(edit.width()),
        );
    }
}
