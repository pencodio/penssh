// Design screens: 2.1, 2.1d (empty), 2.5 (dimmed), 2.3 (connecting cover), 2.6, 2.6b, 2.8, 2.9,
// 2.11 (Permissions and Owner columns), 2.12c (footer while permissions change), 2.13 (Bookmarks
// button), 2.14 (address bar while a path is typed; the list itself is in `path_suggest.rs`),
// 2.15 (the selection and cursor of the pane without the keyboard in grey).

//! Draws one file pane of the SFTP window (`.pane`, `.pane-head`, `.path`, `.cols`, `.row`,
//! `.foot`) and turns clicks and drags into [`PaneEvent`]s. The state lives in [`Pane`]; the
//! window decides what each event does.

use eframe::egui::{
    self, Align2, EventFilter, Key, Modifiers, Pos2, Rect, ScrollArea, Sense, StrokeKind, Ui, Vec2,
};
use penssh_core::entry::SortColumn;
use penssh_core::sftp::{Folder, FolderNames};

use crate::sftp::pane::{FileRow, Pane, RowKind};
use crate::sftp::path_suggest::{Place, Suggestions};
use crate::ui::icons::Icon;
use crate::ui::menu::dropdown_box;
use crate::ui::pen::{self, Button, ButtonKind, ButtonSize, InputStyle};
use crate::ui::theme::theme;

/// The height of the pane head: tools and path box with their padding.
const HEAD_HEIGHT: f32 = 78.0;

/// Something the user did in a pane.
#[derive(Debug, Clone, PartialEq)]
pub enum PaneEvent {
    Back,
    Up,
    ToggleHidden,
    /// The Upload button (local pane) or Download button (remote pane) was clicked.
    Transfer,
    /// The New folder button was clicked.
    NewFolder,
    /// The Delete button was clicked.
    Delete,
    /// The Refresh button was clicked.
    Refresh,
    /// The drive box was clicked; the list opens under this point.
    DriveMenu(Pos2),
    /// The Bookmarks button was clicked; the list opens under this point (screen 2.13).
    BookmarksMenu(Pos2),
    /// A part of the path was clicked: -1 for the root.
    PathPart(i32),
    /// A path was typed and Enter pressed (or a suggestion was opened).
    PathTyped(String),
    /// Editing the address bar or the filter ended with Tab or Escape: the pane's list gets
    /// the keyboard.
    FocusList,
    /// The path suggestions need the folder names of a folder (screen 2.14).
    ListFolders(Folder),
    /// The filter text changed.
    Filter(String),
    /// A column head was clicked: 0 name, 1 size, 2 modified, 3 permissions, 4 owner.
    Sort(i32),
    /// The primary button went down on a row (-1 for the free space below the rows).
    Pressed {
        row: i32,
        control: bool,
        shift: bool,
    },
    /// The primary button came up after a press.
    Released {
        row: i32,
        dragged: bool,
    },
    /// A row was double-clicked.
    Opened(usize),
    /// A right-click on a row (-1 for the free space) at a point of the window.
    ContextMenu {
        row: i32,
        pos: Pos2,
    },
    /// The press on a selected row became a drag.
    DragStarted,
}

/// How the window wants the pane drawn this frame.
#[derive(Debug, Clone, Default)]
pub struct PaneLook {
    /// The connection is down: the head and list are faded (screen 2.5).
    pub dimmed: bool,
    /// No rows, a spinner and this text over the list: "Connecting…" (screen 2.3) or a
    /// listing that takes a while.
    pub cover: Option<&'static str>,
    /// No rows and no footer: the first connection failed (screen 2.1d).
    pub empty: bool,
    /// A small spinner in the footer while a delete or a permissions change runs.
    pub busy: bool,
    /// Replaces the footer text while a permissions change of several items runs (screen
    /// 2.12c): "Changing permissions… 340 of 1 204+ items", with the spinner before it.
    pub progress: Option<String>,
    /// Hidden files are listed (the eye button is on).
    pub show_hidden: bool,
    /// The pane has the keyboard: its selection and cursor are blue, else grey (screen 2.15).
    pub active: bool,
    /// Added to the footer: " · as of 12:41".
    pub footer_suffix: String,
    /// The Bookmarks list of this pane is open: the button shows pressed (screen 2.13).
    pub bookmarks_open: bool,
    /// The Bookmarks button is off, with this tooltip ("Not connected.").
    pub bookmarks_off: Option<&'static str>,
    /// The Upload or Download button is off, with this tooltip ("Not connected.").
    pub transfer_off: Option<&'static str>,
}

/// What a pane remembers between frames besides its [`Pane`] state.
#[derive(Debug, Clone)]
pub struct PaneView {
    /// The text of the path box while it is being edited.
    editing_path: Option<String>,
    /// The path box was just opened for editing: give it the keyboard.
    focus_path: bool,
    /// Give the filter box the keyboard, all its text selected, on the next frame (Ctrl+F).
    pub focus_filter: bool,
    /// The path suggestions of the path box (screen 2.14).
    suggestions: Suggestions,
    /// Put the cursor at the end of the path box's text on the next frame (after a Tab).
    cursor_to_end: bool,
    /// Something was typed or chosen since editing started (Tab then completes instead of
    /// leaving the bar).
    path_edited: bool,
    /// Scroll so the cursor row is visible on the next frame.
    pub scroll_to_cursor: bool,
    /// Outline the cursor row: the keyboard moved it last.
    pub show_cursor: bool,
    /// The row of the press that is still held, and whether it became a drag.
    pressed: Option<(i32, bool)>,
    /// The list's scroll offset last frame.
    offset: f32,
    /// Where the pane was drawn last frame, in window points.
    pub rect: Rect,
}

impl Default for PaneView {
    fn default() -> Self {
        PaneView {
            editing_path: None,
            focus_path: false,
            focus_filter: false,
            suggestions: Suggestions::default(),
            cursor_to_end: false,
            path_edited: false,
            scroll_to_cursor: false,
            show_cursor: false,
            pressed: None,
            offset: 0.0,
            rect: Rect::NOTHING,
        }
    }
}

impl PaneView {
    /// Starts editing the address bar with a text, all of it selected (a click on the bar,
    /// Ctrl+L). While the bar is edited already, its text is selected again.
    ///
    /// @param text the folder the bar shows.
    pub fn edit_path(&mut self, text: String) {
        self.focus_path = true;
        if self.editing_path.is_some() {
            return;
        }
        self.editing_path = Some(text);
        self.path_edited = false;
        self.suggestions.begin();
    }

    /// Hands the folder names core read for the path suggestions to the path box.
    ///
    /// @param answers the pane snapshot's answers, oldest first.
    pub fn take_folder_names(&mut self, answers: &[FolderNames]) {
        self.suggestions.take_answers(answers);
    }

    /// Opens the path box for editing with a text, the cursor at its end and the suggestion
    /// list open as after typing (design preview 2.14 and tests).
    ///
    /// @param text the text.
    #[cfg(any(test, feature = "design-preview"))]
    pub fn type_path(&mut self, text: &str) {
        self.editing_path = Some(text.to_owned());
        self.focus_path = true;
        self.suggestions.begin();
        self.suggestions.typed();
        self.cursor_to_end = true;
        self.path_edited = true;
    }

    /// Chooses a line of the open suggestion list, as Down does (design preview 2.14).
    ///
    /// @param place where the typed text is read from.
    #[cfg(any(test, feature = "design-preview"))]
    pub fn step_suggestion(&mut self, place: &Place) {
        if let Some(text) = self.editing_path.as_mut() {
            self.suggestions.step(text, place, true);
        }
    }

    /// The lines of the suggestion list while it shows, and the chosen one (tests).
    ///
    /// @param pane the pane the box belongs to.
    /// @return the folder names (empty when the list does not show) and the chosen index.
    #[cfg(test)]
    pub fn suggestion_lines(&self, pane: &Pane) -> (Vec<String>, Option<usize>) {
        let place = Place::of(pane);
        let Some(text) = self.editing_path.as_deref() else {
            return (Vec::new(), None);
        };
        if !self.suggestions.visible(text, &place) {
            return (Vec::new(), None);
        }
        let names = self
            .suggestions
            .offer(text, &place)
            .map(|offer| offer.names)
            .unwrap_or_default();
        (names, self.suggestions.selected())
    }

    /// Asks again for the folder names that were asked for and not answered (the window
    /// connected).
    pub fn ask_folder_names_again(&mut self) {
        self.suggestions.ask_again();
    }

    /// The text of the path box while it is edited.
    ///
    /// @return the text, or None when it is not edited.
    #[cfg(test)]
    pub fn editing_path(&self) -> Option<&str> {
        self.editing_path.as_deref()
    }
}

/// Draws a pane.
///
/// @param ui the window.
/// @param rect the pane.
/// @param pane the pane state.
/// @param view what the pane remembers between frames.
/// @param look how to draw it this frame.
/// @return what the user did.
pub fn show(
    ui: &mut Ui,
    rect: Rect,
    pane: &mut Pane,
    view: &mut PaneView,
    look: &PaneLook,
) -> Vec<PaneEvent> {
    let theme = theme();
    view.rect = rect;
    let mut events = Vec::new();
    pen::paint_card(ui, rect);
    let inner = rect.shrink(1.0);
    let head = Rect::from_min_size(inner.min, Vec2::new(inner.width(), HEAD_HEIGHT));
    let columns = Rect::from_min_size(
        Pos2::new(inner.left(), head.bottom()),
        Vec2::new(inner.width(), theme.list_header_height),
    );
    let footer = Rect::from_min_max(
        Pos2::new(inner.left(), inner.bottom() - theme.pane_footer),
        inner.max,
    );
    let list = Rect::from_min_max(
        Pos2::new(inner.left(), columns.bottom()),
        Pos2::new(inner.right(), footer.top()),
    );

    let id = ui.scope_id().with(("pane", pane.local));
    ui.scope(|ui| {
        if look.dimmed {
            ui.multiply_opacity(0.45);
        }
        draw_head(ui, head, pane, view, look, &mut events);
        draw_columns(ui, columns, pane, &mut events);
        if look.cover.is_some() || look.empty {
            return;
        }
        draw_list(ui, list, id, pane, view, look.active, &mut events);
    });

    if let Some(cover_text) = look.cover {
        let cover = Rect::from_min_max(
            Pos2::new(rect.left(), rect.top() + 46.0),
            Pos2::new(rect.right(), footer.top()),
        );
        let center = cover.center();
        pen::spinner(
            ui,
            Pos2::new(center.x, center.y - 13.0),
            theme.primary_tint,
            theme.primary,
        );
        ui.painter().text(
            Pos2::new(center.x, center.y + 13.0),
            Align2::CENTER_CENTER,
            cover_text,
            theme.body(13.0),
            theme.muted,
        );
    }

    // Footer: on the paper colour, with the card's lower corners.
    let radius = theme.radius_card.saturating_sub(1);
    ui.painter().rect_filled(
        footer,
        egui::CornerRadius {
            nw: 0,
            ne: 0,
            sw: radius,
            se: radius,
        },
        theme.paper,
    );
    pen::hline(
        ui,
        footer.left(),
        footer.right(),
        footer.top() - 1.0,
        theme.line,
    );
    if look.cover.is_none()
        && !look.empty
        && pane.loaded
        && let Some(progress) = look.progress.as_deref()
    {
        // The spinner comes first, then the count (mockup 2.12c).
        let text_left = footer.left() + 12.0 + 12.0 + 6.0;
        pen::spinner(
            ui,
            Pos2::new(footer.left() + 12.0 + 6.0, footer.center().y),
            theme.primary_tint,
            theme.primary,
        );
        let galley = pen::elided(ui, progress, theme.body(12.0), footer.width() - 60.0);
        let size = galley.size();
        ui.painter().galley(
            Pos2::new(text_left, footer.center().y - size.y / 2.0),
            galley,
            theme.muted,
        );
    } else if look.cover.is_none() && !look.empty && pane.loaded {
        let text = format!("{}{}", pane.footer(), look.footer_suffix);
        let galley = pen::elided(ui, &text, theme.body(12.0), footer.width() - 48.0);
        let size = galley.size();
        let text_left = footer.left() + 12.0;
        let text_right = text_left + size.x;
        ui.painter().galley(
            Pos2::new(text_left, footer.center().y - size.y / 2.0),
            galley,
            theme.muted,
        );
        if look.busy {
            pen::spinner(
                ui,
                Pos2::new(text_right + 16.0, footer.center().y),
                theme.primary_tint,
                theme.primary,
            );
        }
    }
    events
}

/// Draws the pane head: Back, Up, Bookmarks, the drive box or eye button, the filter and the path
/// box.
///
/// @param ui the window.
/// @param head the head area.
/// @param pane the pane state.
/// @param view what the pane remembers.
/// @param look how to draw it.
/// @param events where to put what the user did.
fn draw_head(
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
    pen::place(ui, tools, pen::row(), ("pane-tools", pane.local), |ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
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
        if pane.local {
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
        transfer_button(ui, pane.local, look.transfer_off, events);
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
            let response = pen::text_input(ui, "filter", &mut filter, "Filter", 180.0, style)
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

/// The width of the drive box for a drive name.
///
/// @param ui for measuring.
/// @param drive "D:".
/// @return the width.
fn drive_box_width(ui: &Ui, drive: &str) -> f32 {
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
fn draw_path(
    ui: &mut Ui,
    rect: Rect,
    pane: &Pane,
    view: &mut PaneView,
    events: &mut Vec<PaneEvent>,
) {
    let theme = theme();
    let edit_id = ui.scope_id().with(("path-edit", pane.local));
    if view.editing_path.is_some() {
        draw_path_edit(ui, rect, pane, view, edit_id, events);
        return;
    }

    let background = ui.interact(
        rect,
        ui.scope_id().with(("path", pane.local)),
        Sense::click(),
    );
    ui.painter().rect(
        rect,
        theme.corner(theme.radius_input),
        theme.surface,
        egui::Stroke::new(1.0, theme.control),
        StrokeKind::Inside,
    );
    let separator = if pane.local { "\\" } else { "/" };
    // While a folder loads, the bar already shows it.
    let shown = pane.bar_folder();
    let mut parts: Vec<(String, i32)> = Vec::new();
    if pane.local {
        parts.push((shown.drive.clone(), -1));
    } else {
        parts.push(("/".to_owned(), -1));
    }
    for (index, part) in shown.parts.iter().enumerate() {
        parts.push((part.clone(), i32::try_from(index).unwrap_or(i32::MAX)));
    }
    let font = theme.mono(12.0);
    let clip = ui.painter().with_clip_rect(rect.shrink(1.0));
    let mut x = rect.left() + 8.0;
    let mut clicked_part = false;
    for (position, (label, index)) in parts.iter().enumerate() {
        // Remote paths have no slash right after the root "/".
        if position > 0 && !(position == 1 && !pane.local) {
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
            ui.scope_id().with(("path-part", pane.local, *index)),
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
fn draw_path_edit(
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
    let list_id = ui.scope_id().with(("path-suggest", pane.local));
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

/// Draws the column heads (`.cols`).
///
/// @param ui the window.
/// @param rect the row of heads.
/// @param pane the pane state.
/// @param events where to put a sort click.
fn draw_columns(ui: &mut Ui, rect: Rect, pane: &Pane, events: &mut Vec<PaneEvent>) {
    let theme = theme();
    ui.painter().rect_filled(rect, 0.0, theme.subtle);
    let edges = column_edges(rect, !pane.local);
    let mut heads = vec![
        (
            "Name",
            SortColumn::Name,
            rect.left() + 12.0,
            edges.size - 10.0,
        ),
        ("Size", SortColumn::Size, edges.size, edges.modified - 10.0),
    ];
    match edges.rights {
        Some((permissions_x, owner_x)) => {
            heads.push((
                "Modified",
                SortColumn::Modified,
                edges.modified,
                permissions_x - 10.0,
            ));
            heads.push((
                "Permissions",
                SortColumn::Permissions,
                permissions_x,
                owner_x - 10.0,
            ));
            heads.push(("Owner", SortColumn::Owner, owner_x, rect.right() - 12.0));
        }
        None => heads.push((
            "Modified",
            SortColumn::Modified,
            edges.modified,
            rect.right() - 12.0,
        )),
    }
    for (label, column, left, right) in heads {
        let area = Rect::from_min_max(
            Pos2::new(left - 4.0, rect.top()),
            Pos2::new(right, rect.bottom()),
        );
        let index = match column {
            SortColumn::Name => 0,
            SortColumn::Size => 1,
            SortColumn::Modified => 2,
            SortColumn::Permissions => 3,
            SortColumn::Owner => 4,
        };
        let response = ui.interact(
            area,
            ui.scope_id().with(("sort", pane.local, index)),
            Sense::click(),
        );
        let sorted = pane.sort == column;
        let color = if sorted || response.hovered() {
            theme.ink
        } else {
            theme.muted
        };
        let text = pen::paint_text(
            ui,
            Pos2::new(left, rect.center().y),
            label,
            theme.body(12.0),
            color,
        );
        if sorted {
            let arrow = if pane.descending { "↓" } else { "↑" };
            pen::paint_text(
                ui,
                Pos2::new(text.right() + 4.0, rect.center().y),
                arrow,
                theme.body(13.0),
                theme.primary,
            );
        }
        if response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            events.push(PaneEvent::Sort(index));
        }
    }
}

/// The left edges of the columns after Name.
#[derive(Debug, Clone, Copy)]
struct ColumnEdges {
    size: f32,
    modified: f32,
    /// The left edges of Permissions and Owner (remote pane only).
    rights: Option<(f32, f32)>,
}

/// The left edges of the columns: `1fr 84px 124px` in the local pane, `1fr 72px 116px 72px
/// 64px` in the remote pane (mockup 2.11), 10 points apart and 12 points from the right edge.
///
/// @param rect the pane's inner width.
/// @param remote true for the remote pane, which has the Permissions and Owner columns.
/// @return the edges.
fn column_edges(rect: Rect, remote: bool) -> ColumnEdges {
    if remote {
        let owner = rect.right() - 12.0 - 64.0;
        let permissions = owner - 10.0 - 72.0;
        let modified = permissions - 10.0 - 116.0;
        let size = modified - 10.0 - 72.0;
        ColumnEdges {
            size,
            modified,
            rights: Some((permissions, owner)),
        }
    } else {
        let modified = rect.right() - 12.0 - 124.0;
        let size = modified - 10.0 - 84.0;
        ColumnEdges {
            size,
            modified,
            rights: None,
        }
    }
}

/// Draws a separator between the pane's tool groups: a 1 × 20 line (`.sep`).
///
/// @param ui the pane tools row.
fn separator(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(9.0, 20.0), Sense::hover());
    let rect = Rect::from_center_size(rect.center(), Vec2::new(1.0, 20.0));
    ui.painter().rect_filled(rect, 0.0, theme().line);
}

/// Draws the Upload button of the local pane (blue) or the Download button of the remote
/// pane: an icon, with its name or the reason it is off as the tooltip.
///
/// @param ui the pane tools row.
/// @param local true for the local pane (Upload).
/// @param off the reason the button is off, if it is.
/// @param events where to put the click.
fn transfer_button(
    ui: &mut Ui,
    local: bool,
    off: Option<&'static str>,
    events: &mut Vec<PaneEvent>,
) {
    // Upload keeps the blue of the main action.
    let (icon, name, kind) = if local {
        (Icon::Upload, "Upload", ButtonKind::Primary)
    } else {
        (Icon::Download, "Download", ButtonKind::Secondary)
    };
    let response = Button::new("")
        .icon(icon)
        .name(name)
        .kind(kind)
        .size(ButtonSize::Small)
        .enabled(off.is_none())
        .show(ui)
        .on_hover_text(off.unwrap_or(name));
    if response.clicked() {
        events.push(PaneEvent::Transfer);
    }
}

/// Draws the rows, or the empty state, and handles clicks on them.
///
/// @param ui the window.
/// @param rect the list area.
/// @param id the pane's id.
/// @param pane the pane state.
/// @param view what the pane remembers.
/// @param active true when the pane has the keyboard.
/// @param events where to put what the user did.
fn draw_list(
    ui: &mut Ui,
    rect: Rect,
    id: egui::Id,
    pane: &mut Pane,
    view: &mut PaneView,
    active: bool,
    events: &mut Vec<PaneEvent>,
) {
    let theme = theme();
    let (control, shift, pressed, released, pointer) = ui.input(|input| {
        (
            input.modifiers.command,
            input.modifiers.shift,
            input.pointer.primary_pressed(),
            input.pointer.primary_released(),
            input.pointer.interact_pos(),
        )
    });

    // The free space below the rows: behind the rows, so the rows get the clicks they cover.
    let background = ui.interact(rect, id.with("free-space"), Sense::click());
    if background.hovered() && pressed {
        events.push(PaneEvent::Pressed {
            row: -1,
            control,
            shift,
        });
    }
    if background.secondary_clicked() {
        events.push(PaneEvent::ContextMenu {
            row: -1,
            pos: pointer.unwrap_or(rect.center()),
        });
    }

    if pane.rows.is_empty() {
        let empty = rect.shrink(10.0);
        pen::empty_state(
            ui,
            Rect::from_min_size(
                empty.min,
                Vec2::new(empty.width(), empty.height().min(120.0)),
            ),
            &pane.empty_message(),
        );
        return;
    }

    // Each row has a 1-point line on top of its 32 points.
    let row_height = theme.row_height + 1.0;
    let mut scroll = ScrollArea::vertical()
        .id_salt(id.with("rows"))
        .auto_shrink(false);
    if std::mem::take(&mut view.scroll_to_cursor)
        && let Some(cursor) = pane.cursor
    {
        let top = pen::count_f32(cursor) * row_height;
        let visible = rect.height();
        let offset = if top < view.offset {
            top
        } else if top + row_height > view.offset + visible {
            top + row_height - visible
        } else {
            view.offset
        };
        scroll = scroll.vertical_scroll_offset(offset);
    }
    let edges = column_edges(rect, !pane.local);
    let rows = &pane.rows;
    let cursor = if view.show_cursor { pane.cursor } else { None };
    let output = pen::place(
        ui,
        rect,
        egui::Layout::top_down(egui::Align::Min),
        ("list", pane.local),
        |ui| {
            // show_rows counts the item spacing of this ui into every row, so it must be zero
            // here too; otherwise it draws too few rows and leaves a gap at the bottom.
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            scroll.show_rows(ui, row_height, rows.len(), |ui, range| {
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                for index in range {
                    let Some(row) = rows.get(index) else { continue };
                    let (line, response) = ui.allocate_exact_size(
                        Vec2::new(ui.available_width(), row_height),
                        Sense::click_and_drag(),
                    );
                    draw_row(ui, line, row, edges, cursor == Some(index), active);
                    if let Some((permissions_x, _)) = edges.rights
                        && response
                            .hover_pos()
                            .is_some_and(|point| point.x >= permissions_x - 4.0)
                        && (!row.permissions.is_empty() || !row.owner.is_empty())
                        && let Some(entry) = pane.entry_at_row(index)
                    {
                        let tip = entry.rights_tooltip();
                        if !tip.is_empty() {
                            response.clone().on_hover_text(tip);
                        }
                    }
                    let row_index = i32::try_from(index).unwrap_or(i32::MAX);
                    if response.hovered() && pressed {
                        events.push(PaneEvent::Pressed {
                            row: row_index,
                            control,
                            shift,
                        });
                    }
                    if response.double_clicked() {
                        events.push(PaneEvent::Opened(index));
                    }
                    if response.secondary_clicked() {
                        events.push(PaneEvent::ContextMenu {
                            row: row_index,
                            pos: pointer.unwrap_or(line.center()),
                        });
                    }
                    if response.drag_started_by(egui::PointerButton::Primary) && row.selected {
                        events.push(PaneEvent::DragStarted);
                    }
                }
            })
        },
    );
    view.offset = output.state.clamped_offset().y;

    // A press is remembered until the button comes up, so the pane can tell a click from a drag.
    for event in events.iter() {
        match event {
            PaneEvent::Pressed { row, .. } => view.pressed = Some((*row, false)),
            PaneEvent::DragStarted => {
                if let Some((_, dragged)) = view.pressed.as_mut() {
                    *dragged = true;
                }
            }
            _ => {}
        }
    }
    if released && let Some((row, dragged)) = view.pressed.take() {
        events.push(PaneEvent::Released { row, dragged });
    }
}

/// Draws one row (`.row`).
///
/// @param ui the list.
/// @param line the row.
/// @param row what it shows.
/// @param edges the left edges of the columns.
/// @param cursor true for the keyboard cursor row.
/// @param active true when the pane has the keyboard: blue selection and cursor, else grey.
fn draw_row(ui: &Ui, line: Rect, row: &FileRow, edges: ColumnEdges, cursor: bool, active: bool) {
    let (size_x, modified_x) = (edges.size, edges.modified);
    let theme = theme();
    let (fill, ink, outline) = if active {
        (theme.primary_tint, theme.primary_dark, theme.primary)
    } else {
        (
            theme.selection_inactive,
            theme.selection_inactive_ink,
            theme.cursor_inactive,
        )
    };
    if row.selected {
        ui.painter().rect_filled(line, 0.0, fill);
    }
    pen::hline(ui, line.left(), line.right(), line.top(), theme.divider);
    if cursor {
        ui.painter().rect_stroke(
            line.shrink(1.0),
            2.0,
            egui::Stroke::new(1.0, outline),
            StrokeKind::Inside,
        );
    }
    let (icon, icon_color) = match row.kind {
        RowKind::Folder => (Icon::Folder, theme.primary),
        RowKind::Symlink => (Icon::Link, theme.muted),
        RowKind::File => (Icon::File, theme.muted),
    };
    let left = line.left() + 12.0;
    icon.paint(
        ui,
        Rect::from_center_size(Pos2::new(left + 8.0, line.center().y), Vec2::splat(16.0)),
        icon_color,
    );
    let name_color = if row.selected {
        ink
    } else if row.hidden {
        theme.muted
    } else {
        theme.ink
    };
    let name_left = left + 24.0;
    let name_width = size_x - 10.0 - name_left;
    let galley = pen::elided(ui, &row.name, theme.body(13.0), name_width);
    let name_size = galley.size();
    ui.painter().galley(
        Pos2::new(name_left, line.center().y - name_size.y / 2.0),
        galley,
        name_color,
    );
    if !row.link_target.is_empty() && name_size.x + 20.0 < name_width {
        let target = format!("→ {}", row.link_target);
        let galley = pen::elided(
            ui,
            &target,
            theme.body(13.0),
            name_width - name_size.x - 4.0,
        );
        let size = galley.size();
        ui.painter().galley(
            Pos2::new(
                name_left + name_size.x + 4.0,
                line.center().y - size.y / 2.0,
            ),
            galley,
            theme.muted,
        );
    }
    pen::paint_text(
        ui,
        Pos2::new(size_x, line.center().y),
        &row.size,
        theme.body(12.0),
        theme.muted,
    );
    pen::paint_text(
        ui,
        Pos2::new(modified_x, line.center().y),
        &row.modified,
        theme.body(12.0),
        theme.muted,
    );
    if let Some((permissions_x, owner_x)) = edges.rights {
        pen::paint_text(
            ui,
            Pos2::new(permissions_x, line.center().y),
            &row.permissions,
            theme.mono(12.0),
            theme.muted,
        );
        let galley = pen::elided(ui, &row.owner, theme.body(12.0), 64.0);
        let size = galley.size();
        ui.painter().galley(
            Pos2::new(owner_x, line.center().y - size.y / 2.0),
            galley,
            theme.muted,
        );
    }
}
