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

mod head;
mod list;

pub use head::*;
use list::{draw_columns, draw_list, separator, transfer_button};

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
    /// The terminal button was clicked.
    Terminal,
    /// The drive box was clicked; the list opens under this point.
    DriveMenu(Pos2),
    /// The Bookmarks button was clicked; the list opens under this point (screen 2.13).
    BookmarksMenu(Pos2),
    /// A part of the path was clicked: its index, or None for the root (the drive or `/`).
    PathPart(Option<usize>),
    /// A path was typed and Enter pressed (or a suggestion was opened).
    PathTyped(String),
    /// Editing the address bar or the filter ended with Tab or Escape: the pane's list gets
    /// the keyboard.
    FocusList,
    /// The path suggestions need the folder names of a folder (screen 2.14).
    ListFolders(Folder),
    /// The filter text changed.
    Filter(String),
    /// A column head was clicked.
    Sort(SortColumn),
    /// The primary button went down on a row (None for the free space below the rows).
    Pressed {
        row: Option<usize>,
        control: bool,
        shift: bool,
    },
    /// The primary button came up after a press.
    Released {
        row: Option<usize>,
        dragged: bool,
    },
    /// A row was double-clicked.
    Opened(usize),
    /// A right-click on a row (None for the free space) at a point of the window.
    ContextMenu {
        row: Option<usize>,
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
    /// 2.12c): "Changing permissions… 340 of 1,204+ items", with the spinner before it.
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
    /// The terminal button is off, with this tooltip ("The folder is still loading.").
    pub terminal_off: Option<&'static str>,
    /// The terminal button's tooltip while it is on: "Open Windows Terminal in this folder".
    pub terminal_tip: String,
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
    pressed: Option<(Option<usize>, bool)>,
    /// The list's scroll offset last frame.
    offset: f32,
    /// Where the pane was drawn last frame, in window points.
    pub rect: Rect,
    /// Where the rows of the list were drawn last frame, in window points.
    pub list_rect: Rect,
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
            list_rect: Rect::NOTHING,
        }
    }
}

impl PaneView {
    /// Tells whether a mouse press on the list is still held (a click, a rubber band or a drag
    /// of rows).
    ///
    /// @return true while the button is down.
    pub fn is_pressed(&self) -> bool {
        self.pressed.is_some()
    }

    /// Forgets a held press, for a press whose button-up egui will never see (a drag out to
    /// Explorer, where Windows takes it).
    pub fn clear_press(&mut self) {
        self.pressed = None;
    }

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
            .map(|offer| offer.names.clone())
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

    let id = ui.scope_id().with(("pane", pane.side));
    ui.scope(|ui| {
        if look.dimmed {
            ui.multiply_opacity(0.45);
        }
        draw_head(ui, head, pane, view, look, &mut events);
        draw_columns(ui, columns, pane, &mut events);
        if look.cover.is_some() || look.empty {
            return;
        }
        view.list_rect = list;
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
        let text: std::borrow::Cow<str> = if look.footer_suffix.is_empty() {
            std::borrow::Cow::Borrowed(pane.footer())
        } else {
            std::borrow::Cow::Owned(format!("{}{}", pane.footer(), look.footer_suffix))
        };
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
