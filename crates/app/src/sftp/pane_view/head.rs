// Design screens: 2.1, 2.1d, 2.5, 2.12c, 2.13, 2.14 (the pane head: buttons, drive box, address bar).

//! The head of a file pane: its buttons, the drive box, the address bar and the typed path.

use penssh_core::sftp::Side;

use super::{
    Button, ButtonKind, ButtonSize, EventFilter, Icon, InputStyle, Key, Modifiers, Pane, PaneEvent,
    PaneLook, PaneView, Place, Pos2, Rect, Sense, StrokeKind, Ui, Vec2, dropdown_box, egui, pen,
    separator, theme, transfer_button,
};

/// Draws the pane head: Back, Up, Bookmarks, the drive box or eye button, the filter and the path
/// box.
///
/// @param ui the window.
/// @param head the head area.
/// @param pane the pane state.
/// @param view what the pane remembers.
/// @param look how to draw it.
/// @param events where to put what the user did.
pub(super) fn draw_head(
    ui: &mut Ui,
    head: Rect,
    pane: &mut Pane,
    view: &mut PaneView,
    look: &PaneLook,
    events: &mut Vec<PaneEvent>,
) {
    let tools = Rect::from_min_size(
        head.min + Vec2::new(8.0, 8.0),
        Vec2::new(head.width() - 16.0, 28.0),
    );
    pen::place(ui, tools, pen::row(), ("pane-tools", pane.side), |ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        draw_tool_buttons(ui, pane, look, events);
        ui.with_layout(pen::row_from_right(), |ui| {
            let mut filter = pane.filter.clone();
            let style = InputStyle {
                height: 28.0,
                icon: Some(Icon::Search),
                small: true,
                ..InputStyle::default()
            };
            let filter_id = ui.scope_id().with("filter");
            let focused = ui.memory(|memory| memory.has_focus(filter_id));
            if focused && ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Tab)) {
                // Tab: the list gets the keyboard and the filter stays applied. egui would
                // move the keyboard to the next widget instead.
                ui.memory_mut(|memory| {
                    memory.surrender_focus(filter_id);
                    memory.move_focus(egui::FocusDirection::None);
                });
                events.push(PaneEvent::FocusList);
            }
            // The local pane's buttons leave a little less than 180 points: the box shrinks, as the
            // mockup's flex row does, instead of covering the last button.
            let width = ui.available_width().min(180.0);
            let response = pen::text_input(ui, "filter", &mut filter, "Filter", width, style)
                .on_hover_text("Filter by name (Ctrl+F)");
            if std::mem::take(&mut view.focus_filter) {
                response.request_focus();
                select_all_text(ui.ctx(), filter_id, &filter);
            }
            if response.changed() {
                events.push(PaneEvent::Filter(filter));
            }
            if (response.has_focus() || response.lost_focus())
                && ui.input(|input| input.key_pressed(Key::Escape))
            {
                // Escape: the filter is cleared and the list gets the keyboard back.
                events.push(PaneEvent::Filter(String::new()));
                response.surrender_focus();
                events.push(PaneEvent::FocusList);
            }
        });
    });

    let path = Rect::from_min_size(
        Pos2::new(tools.left(), tools.bottom() + 6.0),
        Vec2::new(tools.width(), 28.0),
    );
    draw_path(ui, path, pane, view, events);
}

/// Draws the buttons of the pane head, left of the filter: Back, Up, Bookmarks, the drive box or
/// eye button, the transfer button, New folder, Delete, Refresh and the terminal button.
///
/// @param ui the pane tools row.
/// @param pane the pane state.
/// @param look how to draw it.
/// @param events where to put what the user did.
fn draw_tool_buttons(ui: &mut Ui, pane: &Pane, look: &PaneLook, events: &mut Vec<PaneEvent>) {
    if Button::new("")
        .icon(Icon::Back)
        .size(ButtonSize::Small)
        .show(ui)
        .on_hover_text("Back")
        .clicked()
    {
        events.push(PaneEvent::Back);
    }
    if Button::new("")
        .icon(Icon::Up)
        .size(ButtonSize::Small)
        .show(ui)
        .on_hover_text("Up")
        .clicked()
    {
        events.push(PaneEvent::Up);
    }
    let kind = if look.bookmarks_open {
        ButtonKind::On
    } else {
        ButtonKind::Secondary
    };
    let response = Button::new("")
        .icon(Icon::Bookmark)
        .name("Bookmarks")
        .kind(kind)
        .size(ButtonSize::Small)
        .enabled(look.bookmarks_off.is_none())
        .show(ui)
        .on_hover_text(look.bookmarks_off.unwrap_or("Bookmarks"));
    if response.clicked() {
        events.push(PaneEvent::BookmarksMenu(Pos2::new(
            response.rect.left(),
            response.rect.bottom() + 4.0,
        )));
    }
    if pane.side.is_local() {
        let drive = pane.drive.clone();
        let response = dropdown_box(ui, drive_box_width(ui, &drive), 28.0, &drive, true);
        if response.clicked() {
            events.push(PaneEvent::DriveMenu(Pos2::new(
                response.rect.left(),
                response.rect.bottom() + 4.0,
            )));
        }
    } else {
        let (kind, tip) = if look.show_hidden {
            (ButtonKind::On, "Hidden files shown")
        } else {
            (ButtonKind::Secondary, "Hidden files not shown")
        };
        if Button::new("")
            .icon(Icon::Eye)
            .kind(kind)
            .size(ButtonSize::Small)
            .show(ui)
            .on_hover_text(tip)
            .clicked()
        {
            events.push(PaneEvent::ToggleHidden);
        }
    }
    separator(ui);
    transfer_button(ui, pane.side, look.transfer_off, events);
    let actions = [
        (Icon::NewFolder, "New folder", PaneEvent::NewFolder),
        (Icon::Trash, "Delete", PaneEvent::Delete),
        (Icon::Refresh, "Refresh", PaneEvent::Refresh),
    ];
    for (icon, name, event) in actions {
        if Button::new("")
            .icon(icon)
            .name(name)
            .size(ButtonSize::Small)
            .show(ui)
            .on_hover_text(name)
            .clicked()
        {
            events.push(event);
        }
    }
    let terminal_tip = look.terminal_off.unwrap_or(look.terminal_tip.as_str());
    if Button::new("")
        .icon(Icon::Terminal)
        .name("Open terminal here")
        .size(ButtonSize::Small)
        .enabled(look.terminal_off.is_none())
        .show(ui)
        .on_hover_text(terminal_tip)
        .clicked()
    {
        events.push(PaneEvent::Terminal);
    }
}

/// The width of the drive box for a drive name.
///
/// @param ui for measuring.
/// @param drive "D:".
/// @return the width.
pub(super) fn drive_box_width(ui: &Ui, drive: &str) -> f32 {
    let width = ui
        .painter()
        .layout_no_wrap(drive.to_owned(), theme().body(13.0), theme().ink)
        .size()
        .x;
    8.0 + width + 4.0 + 14.0 + 6.0 + 3.0
}

/// Draws the path box: clickable parts, or a text box while editing.
///
/// @param ui the window.
/// @param rect the box.
/// @param pane the pane state.
/// @param view what the pane remembers.
/// @param events where to put what the user did.
pub(super) fn draw_path(
    ui: &mut Ui,
    rect: Rect,
    pane: &Pane,
    view: &mut PaneView,
    events: &mut Vec<PaneEvent>,
) {
    let theme = theme();
    let edit_id = ui.scope_id().with(("path-edit", pane.side));
    if view.editing_path.is_some() {
        draw_path_edit(ui, rect, pane, view, edit_id, events);
        return;
    }

    let background = ui.interact(
        rect,
        ui.scope_id().with(("path", pane.side)),
        Sense::click(),
    );
    ui.painter().rect(
        rect,
        theme.corner(theme.radius_input),
        theme.surface,
        egui::Stroke::new(1.0, theme.control),
        StrokeKind::Inside,
    );
    let separator = if pane.side.is_local() { "\\" } else { "/" };
    // While a folder loads, the bar already shows it.
    let shown = pane.bar_folder();
    let mut parts: Vec<(String, Option<usize>)> = Vec::new();
    if pane.side.is_local() {
        parts.push((shown.drive.clone(), None));
    } else {
        parts.push(("/".to_owned(), None));
    }
    for (index, part) in shown.parts.iter().enumerate() {
        parts.push((part.clone(), Some(index)));
    }
    let font = theme.mono(12.0);
    let clip = ui.painter().with_clip_rect(rect.shrink(1.0));
    let mut x = rect.left() + 8.0;
    let mut clicked_part = false;
    for (position, (label, index)) in parts.iter().enumerate() {
        // Remote paths have no slash right after the root "/".
        if position > 0 && !(position == 1 && pane.side == Side::Remote) {
            let galley =
                ui.painter()
                    .layout_no_wrap(separator.to_owned(), font.clone(), theme.disabled);
            let width = galley.size().x;
            clip.galley(
                Pos2::new(x + 2.0, rect.center().y - galley.size().y / 2.0),
                galley,
                theme.disabled,
            );
            x += width + 4.0;
        } else if position > 0 {
            x += 2.0;
        }
        let galley = ui
            .painter()
            .layout_no_wrap(label.clone(), font.clone(), theme.ink);
        let part = Rect::from_min_size(
            Pos2::new(x, rect.center().y - 9.0),
            Vec2::new(galley.size().x + 6.0, 18.0),
        );
        let response = ui.interact(
            part.intersect(rect),
            ui.scope_id().with(("path-part", pane.side, *index)),
            Sense::click(),
        );
        if response.hovered() {
            clip.rect_filled(part, egui::CornerRadius::same(4), theme.chip);
        }
        clip.galley(
            Pos2::new(part.left() + 3.0, rect.center().y - galley.size().y / 2.0),
            galley,
            theme.ink,
        );
        if response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            events.push(PaneEvent::PathPart(*index));
            clicked_part = true;
        }
        x = part.right();
    }
    if background.on_hover_cursor(egui::CursorIcon::Text).clicked() && !clicked_part {
        view.edit_path(shown.text());
    }
}

/// Draws the path box while a path is typed, with its suggestion list (screen 2.14). Tab
/// completes, Up and Down choose a line, Enter opens the chosen line or the typed path, a
/// pressed line opens it, Escape closes the list and then ends editing; Tab never moves the
/// focus out of the box.
///
/// @param ui the window.
/// @param rect the box.
/// @param pane the pane state.
/// @param view what the pane remembers.
/// @param edit_id the text box.
/// @param events where to put what the user did.
pub(super) fn draw_path_edit(
    ui: &mut Ui,
    rect: Rect,
    pane: &Pane,
    view: &mut PaneView,
    edit_id: egui::Id,
    events: &mut Vec<PaneEvent>,
) {
    let theme = theme();
    let place = Place::of(pane);
    let Some(mut text) = view.editing_path.take() else {
        return;
    };
    if view.suggestions.after_answers(&mut text, &place) {
        view.cursor_to_end = true;
    }
    if ui.memory(|memory| memory.has_focus(edit_id)) {
        // Shift+Tab first: a plain Tab pattern also takes Shift+Tab.
        let (back_tab, tab, up, down) = ui.input_mut(|input| {
            (
                input.consume_key(Modifiers::SHIFT, Key::Tab),
                input.consume_key(Modifiers::NONE, Key::Tab),
                input.consume_key(Modifiers::NONE, Key::ArrowUp),
                input.consume_key(Modifiers::NONE, Key::ArrowDown),
            )
        });
        if (tab || back_tab) && !view.path_edited {
            // Nothing typed or chosen yet: Tab leaves the bar for the pane's list.
            view.suggestions.end();
            ui.memory_mut(|memory| memory.surrender_focus(edit_id));
            events.push(PaneEvent::FocusList);
            return;
        }
        if (tab || back_tab) && view.suggestions.tab(&mut text, &place, back_tab) {
            view.cursor_to_end = true;
        }
        if (up || down) && view.suggestions.step(&mut text, &place, down) {
            view.cursor_to_end = true;
            view.path_edited = true;
        }
    }
    if let Some(folder) = view.suggestions.folder_to_ask(&text, &place) {
        events.push(PaneEvent::ListFolders(folder));
    }

    let pointer_on_list = view.suggestions.pointer_on_list(ui);
    let list_id = ui.scope_id().with(("path-suggest", pane.side));
    if let Some(path) = view.suggestions.show_list(ui, rect, &text, &place, list_id) {
        view.suggestions.end();
        ui.memory_mut(|memory| memory.surrender_focus(edit_id));
        events.push(PaneEvent::PathTyped(path));
        return;
    }

    pen::paint_input_frame(ui, rect, true);
    let edit_rect = Rect::from_min_max(
        Pos2::new(rect.left() + 11.0, rect.center().y - 9.0),
        Pos2::new(rect.right() - 8.0, rect.center().y + 9.0),
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(edit_rect)
            .layout(pen::row()),
    );
    let cursor_to_end = std::mem::take(&mut view.cursor_to_end);
    if cursor_to_end {
        let end = text.chars().count();
        select_text(ui.ctx(), edit_id, end, end);
    }
    let response = child.add(
        egui::TextEdit::singleline(&mut text)
            .id(edit_id)
            .frame(egui::Frame::NONE)
            .margin(egui::Margin::ZERO)
            .font(theme.mono(12.0))
            .text_color(theme.ink)
            .desired_width(edit_rect.width())
            .event_filter(EventFilter {
                tab: true,
                horizontal_arrows: true,
                vertical_arrows: true,
                escape: true,
            }),
    );
    if std::mem::take(&mut view.focus_path) {
        response.request_focus();
        if !cursor_to_end {
            select_all_text(ui.ctx(), edit_id, &text);
        }
    }
    if response.changed() {
        view.suggestions.typed();
        view.path_edited = true;
    }
    let (enter, escape) = ui.input(|input| {
        (
            input.key_pressed(Key::Enter),
            input.key_pressed(Key::Escape),
        )
    });
    if escape {
        if view.suggestions.escape(&text, &place) {
            view.editing_path = Some(text);
        } else {
            view.suggestions.end();
            response.surrender_focus();
            events.push(PaneEvent::FocusList);
        }
        return;
    }
    if response.lost_focus() {
        if pointer_on_list && !enter {
            // A click on the list's scroll track or margin: keep editing.
            response.request_focus();
            view.editing_path = Some(text);
            return;
        }
        let chosen = view.suggestions.chosen_path(&text, &place);
        view.suggestions.end();
        if enter {
            events.push(PaneEvent::PathTyped(chosen.unwrap_or(text)));
        }
        return;
    }
    view.editing_path = Some(text);
}

/// Selects all the text of a text box.
///
/// @param ctx the egui context.
/// @param id the text box.
/// @param text its text.
pub fn select_all_text(ctx: &egui::Context, id: egui::Id, text: &str) {
    select_text(ctx, id, 0, text.chars().count());
}

/// Selects a range of characters in a text box.
///
/// @param ctx the egui context.
/// @param id the text box.
/// @param start the first character.
/// @param end the character after the last.
pub fn select_text(ctx: &egui::Context, id: egui::Id, start: usize, end: usize) {
    let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
    let range = egui::text::CCursorRange::two(
        egui::text::CCursor::new(start),
        egui::text::CCursor::new(end),
    );
    state.cursor.set_char_range(Some(range));
    state.store(ctx, id);
}
