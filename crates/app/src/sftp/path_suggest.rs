// Design screens: 2.14 (path suggestions under the address bar).

//! The path suggestions of an address bar (docs/spec.md, "Path suggestions"): which folder
//! names the typed text offers, Tab completion, the keys of the list, and the list itself.
//! Core reads the folders ([`SftpCommand::ListFolders`]); this file keeps the answers while the
//! bar is edited and draws the list (`.menu.suggest`, `.mi`).
//!
//! [`SftpCommand::ListFolders`]: penssh_core::sftp::SftpCommand::ListFolders

use eframe::egui::{
    self, Area, CornerRadius, Frame, Id, Margin, Order, Pos2, Rect, ScrollArea, Sense, Ui, Vec2,
};
use penssh_core::sftp::completion::{self, TypedPath};
use penssh_core::sftp::{Folder, FolderNames};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::sftp::pane::Pane;
use crate::ui::icons::Icon;
use crate::ui::pen;
use crate::ui::theme::theme;

/// Where a typed path is read from: the pane's side, folder and home folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    /// True for the local pane: names ignore case.
    pub local: bool,
    /// The pane's folder, for relative text.
    pub current: Folder,
    /// The home folder for `~`, or None while unknown.
    pub home: Option<Folder>,
}

impl Place {
    /// The place of a pane.
    ///
    /// @param pane the pane.
    /// @return its place.
    pub fn of(pane: &Pane) -> Place {
        Place {
            local: pane.local,
            current: pane.folder(),
            home: pane.home.clone(),
        }
    }

    /// Splits a typed text into its folder and the part being typed.
    ///
    /// @param text the text of the bar.
    /// @return the split, or None when nothing can be offered.
    fn split(&self, text: &str) -> Option<TypedPath> {
        completion::split_typed(text, self.local, &self.current, self.home.as_ref())
    }
}

/// The lines the list offers for a text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    /// The text before the names ("/var/www/").
    pub head: String,
    /// The folder names, in list order.
    pub names: Vec<String>,
}

impl Offer {
    /// The path of a line, as the bar would hold it.
    ///
    /// @param index the line.
    /// @return the text, or None for a line that is not there.
    fn path(&self, index: usize) -> Option<String> {
        self.names
            .get(index)
            .map(|name| format!("{}{name}", self.head))
    }
}

/// The matches a Tab walks through, and the text the last Tab left in the bar.
#[derive(Debug, Clone)]
struct Cycle {
    head: String,
    names: Vec<String>,
    text: String,
}

/// The lines offered for one text and place, kept until the text, the place or the
/// suggestion state changes.
#[derive(Debug, Clone)]
struct OfferMemo {
    text: String,
    place: Place,
    offer: Option<Arc<Offer>>,
}

/// The suggestion state of one address bar.
#[derive(Debug, Clone, Default)]
pub struct Suggestions {
    /// The answers taken while the bar is edited, by folder; their names (None: the folder
    /// could not be read) are shared with core's snapshot, not copied.
    cache: HashMap<Folder, FolderNames>,
    /// Folders asked for while the bar is edited.
    asked: HashSet<Folder>,
    /// The newest answer taken from core.
    seen: u64,
    /// The bar is being edited.
    editing: bool,
    /// The list may show (it shows when there are matches).
    open: bool,
    /// The chosen line.
    selected: Option<usize>,
    /// The matches of the last Tab with several matches.
    cycle: Option<Cycle>,
    /// A Tab pressed before its folder's names arrived, with the text it was pressed on.
    tab_waiting: Option<String>,
    /// Scroll the chosen line into view on the next draw.
    scroll_to_selected: bool,
    /// Where the list was drawn last frame.
    list_rect: Option<Rect>,
    /// How far the list was scrolled last frame.
    list_offset: f32,
    /// The lines of the last text asked for: the list, the keys and Enter ask for them several
    /// times a frame. Forgotten whenever the names or the chosen lines change.
    memo: RefCell<Option<OfferMemo>>,
}

impl Suggestions {
    /// Starts editing the bar: forgets the names of an earlier edit.
    pub fn begin(&mut self) {
        let seen = self.seen;
        *self = Suggestions {
            seen,
            editing: true,
            ..Suggestions::default()
        };
    }

    /// Ends editing the bar.
    pub fn end(&mut self) {
        let seen = self.seen;
        *self = Suggestions {
            seen,
            ..Suggestions::default()
        };
    }

    /// Takes the answers core added since the last call; they are kept only while editing.
    ///
    /// @param answers the pane snapshot's answers, oldest first.
    pub fn take_answers(&mut self, answers: &[FolderNames]) {
        let mut taken = false;
        for answer in answers.iter().filter(|answer| answer.serial > self.seen) {
            if self.editing {
                self.cache.insert(cache_key(&answer.folder), answer.clone());
                taken = true;
            }
        }
        if taken {
            self.forget_offer();
        }
        if let Some(newest) = answers.last() {
            self.seen = self.seen.max(newest.serial);
        }
    }

    /// The folder core should read for a text, the first time the text needs it.
    ///
    /// @param text the text of the bar.
    /// @param place where it is read from.
    /// @return the folder to ask for, or None.
    pub fn folder_to_ask(&mut self, text: &str, place: &Place) -> Option<Folder> {
        let split = place.split(text)?;
        let key = cache_key(&split.folder);
        if self.cache.contains_key(&key) || self.asked.contains(&key) {
            return None;
        }
        self.asked.insert(key);
        Some(split.folder)
    }

    /// The lines for a text: the matches of the last Tab while its text is in the bar, else the
    /// folder names that start with the part being typed.
    ///
    /// @param text the text of the bar.
    /// @param place where it is read from.
    /// @return the lines, or None while the folder's names have not arrived.
    pub fn offer(&self, text: &str, place: &Place) -> Option<Arc<Offer>> {
        if let Some(memo) = self.memo.borrow().as_ref()
            && memo.text == text
            && memo.place == *place
        {
            return memo.offer.clone();
        }
        let offer = self.offer_now(text, place).map(Arc::new);
        *self.memo.borrow_mut() = Some(OfferMemo {
            text: text.to_owned(),
            place: place.clone(),
            offer: offer.clone(),
        });
        offer
    }

    /// Works out the lines for a text (see [`Self::offer`]).
    ///
    /// @param text the text of the bar.
    /// @param place where it is read from.
    /// @return the lines, or None while the folder's names have not arrived.
    fn offer_now(&self, text: &str, place: &Place) -> Option<Offer> {
        if let Some(cycle) = self.cycle.as_ref().filter(|cycle| cycle.text == text) {
            return Some(Offer {
                head: cycle.head.clone(),
                names: cycle.names.clone(),
            });
        }
        let split = place.split(text)?;
        let answer = self.cache.get(&cache_key(&split.folder))?;
        let names = answer.names.as_deref().map_or_else(Vec::new, |names| {
            completion::matching(names, &split.prefix, place.local)
        });
        Some(Offer {
            head: split.head,
            names,
        })
    }

    /// Tells whether the list shows for a text.
    ///
    /// @param text the text of the bar.
    /// @param place where it is read from.
    /// @return true when it is open and has lines.
    pub fn visible(&self, text: &str, place: &Place) -> bool {
        self.open
            && self
                .offer(text, place)
                .is_some_and(|offer| !offer.names.is_empty())
    }

    /// The chosen line.
    ///
    /// @return its index, or None.
    #[cfg(test)]
    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    /// Forgets the lines worked out last, after the names or the Tab matches changed.
    fn forget_offer(&mut self) {
        *self.memo.get_mut() = None;
    }

    /// The user changed the text: the list opens again for it, nothing is chosen.
    pub fn typed(&mut self) {
        self.forget_offer();
        self.open = true;
        self.selected = None;
        self.cycle = None;
        self.tab_waiting = None;
    }

    /// Tab (or Shift+Tab, `backwards`): completes the part being typed, or walks the matches of
    /// the last Tab. A Tab before the names arrived waits for them ([`Self::after_answers`]).
    ///
    /// @param text the text of the bar; changed.
    /// @param place where it is read from.
    /// @param backwards true for Shift+Tab, which only walks back through the matches.
    /// @return true when the text changed.
    pub fn tab(&mut self, text: &mut String, place: &Place, backwards: bool) -> bool {
        self.forget_offer();
        if let Some(cycle) = self.cycle.as_mut().filter(|cycle| cycle.text == *text)
            && !cycle.names.is_empty()
        {
            let count = cycle.names.len();
            let next = match (self.selected, backwards) {
                (None, false) => 0,
                (None, true) => count - 1,
                (Some(index), false) => (index + 1) % count,
                (Some(index), true) => (index + count - 1) % count,
            };
            let name = cycle.names.get(next).cloned().unwrap_or_default();
            cycle.text = format!("{}{name}", cycle.head);
            text.clone_from(&cycle.text);
            self.selected = Some(next);
            self.open = true;
            self.scroll_to_selected = true;
            return true;
        }
        if backwards {
            return false;
        }
        let Some(split) = place.split(text) else {
            return false;
        };
        let Some(answer) = self.cache.get(&cache_key(&split.folder)) else {
            self.tab_waiting = Some(text.clone());
            return false;
        };
        let Some(names) = answer.names.as_deref() else {
            return false;
        };
        let matches = completion::matching(names, &split.prefix, place.local);
        match matches.as_slice() {
            [] => false,
            [only] => {
                *text = format!("{}{only}{}", split.head, split.separator);
                self.open = true;
                self.selected = None;
                self.cycle = None;
                true
            }
            _ => {
                let common = completion::common_prefix(&matches, place.local);
                let before = text.clone();
                if common.chars().count() > split.prefix.chars().count() {
                    *text = format!("{}{common}", split.head);
                }
                self.open = true;
                self.selected = None;
                self.cycle = Some(Cycle {
                    head: split.head,
                    names: matches,
                    text: text.clone(),
                });
                *text != before
            }
        }
    }

    /// Does a Tab that waited for its folder's names once they are there.
    ///
    /// @param text the text of the bar; changed.
    /// @param place where it is read from.
    /// @return true when the text changed.
    pub fn after_answers(&mut self, text: &mut String, place: &Place) -> bool {
        let Some(waiting) = self.tab_waiting.take() else {
            return false;
        };
        if waiting != *text {
            return false;
        }
        let loaded = place
            .split(text)
            .is_some_and(|split| self.cache.contains_key(&cache_key(&split.folder)));
        if !loaded {
            self.tab_waiting = Some(waiting);
            return false;
        }
        self.tab(text, place, false)
    }

    /// Up or Down: chooses the line before or after and puts its folder in the bar (no
    /// separator); Down on a closed list opens it. The list keeps its lines while the arrows
    /// move, and Tab goes on from the same chosen line.
    ///
    /// @param text the text of the bar; changed to the chosen folder.
    /// @param place where it is read from.
    /// @param down true for Down.
    /// @return true when the key was used.
    pub fn step(&mut self, text: &mut String, place: &Place, down: bool) -> bool {
        let Some(offer) = self.offer(text, place) else {
            return false;
        };
        let count = offer.names.len();
        if count == 0 {
            return false;
        }
        let next = match (self.open, self.selected, down) {
            (true, Some(index), true) => (index + 1) % count,
            (true, Some(index), false) => (index + count - 1) % count,
            (_, _, true) => 0,
            (_, _, false) => count - 1,
        };
        let chosen = offer.path(next).unwrap_or_default();
        text.clone_from(&chosen);
        self.cycle = Some(Cycle {
            head: offer.head.clone(),
            names: offer.names.clone(),
            text: chosen,
        });
        self.forget_offer();
        self.open = true;
        self.selected = Some(next);
        self.scroll_to_selected = true;
        true
    }

    /// Escape: closes the list when it shows.
    ///
    /// @param text the text of the bar.
    /// @param place where it is read from.
    /// @return true when the list was closed; false when it did not show (editing ends).
    pub fn escape(&mut self, text: &str, place: &Place) -> bool {
        if !self.visible(text, place) {
            return false;
        }
        self.open = false;
        self.selected = None;
        self.cycle = None;
        self.forget_offer();
        true
    }

    /// The path Enter opens: the chosen line's, else None (the typed text).
    ///
    /// @param text the text of the bar.
    /// @param place where it is read from.
    /// @return the path of the chosen line, or None.
    pub fn chosen_path(&self, text: &str, place: &Place) -> Option<String> {
        if !self.visible(text, place) {
            return None;
        }
        self.offer(text, place)?.path(self.selected?)
    }

    /// Tells whether the pointer is on the list, so a click there (its scroll track or its
    /// margin) keeps the bar edited.
    ///
    /// @param ui the window.
    /// @return true when the pointer is inside the list drawn last.
    pub fn pointer_on_list(&self, ui: &Ui) -> bool {
        let Some(list) = self.list_rect else {
            return false;
        };
        ui.input(|input| {
            input
                .pointer
                .latest_pos()
                .is_some_and(|pos| list.contains(pos))
        })
    }

    /// Forgets which folders were asked for and not answered, so they are asked again (the
    /// window connected: remote folders are not read before that).
    pub fn ask_again(&mut self) {
        self.asked.clear();
    }

    /// Draws the list under the bar (2.14) when it shows.
    ///
    /// @param ui the window.
    /// @param bar the address bar.
    /// @param text the text of the bar.
    /// @param place where it is read from.
    /// @param id a name for the list.
    /// @return the path of a line the pointer was pressed on.
    pub fn show_list(
        &mut self,
        ui: &Ui,
        bar: Rect,
        text: &str,
        place: &Place,
        id: Id,
    ) -> Option<String> {
        self.list_rect = None;
        if !self.open {
            return None;
        }
        let offer = self.offer(text, place)?;
        if offer.names.is_empty() {
            return None;
        }
        let theme = theme();
        let row_height = theme.menu_item_height;
        let shown = offer.names.len().min(theme.suggestion_rows.max(1));
        let lines_height = row_height * shown as f32;
        let rect = Rect::from_min_size(
            Pos2::new(bar.left(), bar.bottom() + 4.0),
            Vec2::new(bar.width(), lines_height + 12.0),
        );
        self.list_rect = Some(rect);
        let scroll_offset = if std::mem::take(&mut self.scroll_to_selected) {
            self.selected
                .map(|index| offset_showing(index, row_height, lines_height, self.list_offset))
        } else {
            None
        };
        let selected = self.selected;
        let mut picked = None;
        let mut offset = self.list_offset;
        Area::new(id)
            .order(Order::Foreground)
            .fixed_pos(rect.min)
            .show(ui.ctx(), |ui| {
                Frame::new()
                    .fill(theme.surface)
                    .stroke(theme.line_stroke())
                    .corner_radius(theme.corner(theme.radius_menu))
                    .inner_margin(Margin::same(6))
                    .shadow(theme.menu_shadow())
                    .show(ui, |ui| {
                        let width = rect.width() - 12.0;
                        ui.set_width(width);
                        let mut scroll = ScrollArea::vertical()
                            .id_salt("suggestion-lines")
                            .max_height(lines_height)
                            .auto_shrink([false, true]);
                        if let Some(wanted) = scroll_offset {
                            scroll = scroll.vertical_scroll_offset(wanted);
                        }
                        // show_rows counts the item spacing into every row: zero it here too.
                        ui.spacing_mut().item_spacing.y = 0.0;
                        let output =
                            scroll.show_rows(ui, row_height, offer.names.len(), |ui, range| {
                                ui.spacing_mut().item_spacing.y = 0.0;
                                for index in range {
                                    let Some(name) = offer.names.get(index) else {
                                        continue;
                                    };
                                    let chosen = selected == Some(index);
                                    if draw_line(ui, width, name, chosen) {
                                        picked = Some(index);
                                    }
                                }
                            });
                        offset = output.state.clamped_offset().y;
                    });
            });
        self.list_offset = offset;
        picked.and_then(|index| offer.path(index))
    }
}

/// The scroll offset that shows a line of the list, moving as little as possible.
///
/// @param index the line.
/// @param row_height the height of a line.
/// @param visible the height of the list's inside.
/// @param offset the scroll offset now.
/// @return the new offset.
fn offset_showing(index: usize, row_height: f32, visible: f32, offset: f32) -> f32 {
    let top = pen::count_f32(index) * row_height;
    if top < offset {
        top
    } else if top + row_height > offset + visible {
        top + row_height - visible
    } else {
        offset
    }
}

/// The key a folder's names are kept under: local folders ignore letter case (Windows), so
/// `c:\users` and `C:\Users` are read once.
///
/// @param folder the folder.
/// @return the key.
fn cache_key(folder: &Folder) -> Folder {
    if !folder.is_local() {
        return folder.clone();
    }
    Folder {
        drive: folder.drive.to_uppercase(),
        parts: folder
            .parts
            .iter()
            .map(|part| part.to_lowercase())
            .collect(),
    }
}

/// Draws one line of the list: folder icon and name.
///
/// @param ui the list's inside.
/// @param width the line width.
/// @param name the folder name.
/// @param chosen true for the chosen line.
/// @return true when the pointer was pressed on it.
fn draw_line(ui: &mut Ui, width: f32, name: &str, chosen: bool) -> bool {
    let theme = theme();
    let (line, response) =
        ui.allocate_exact_size(Vec2::new(width, theme.menu_item_height), Sense::click());
    if chosen || response.hovered() {
        ui.painter()
            .rect_filled(line, CornerRadius::same(theme.radius_menu_item), theme.chip);
    }
    let mark = Rect::from_center_size(
        Pos2::new(line.left() + 17.0, line.center().y),
        Vec2::splat(14.0),
    );
    Icon::Folder.paint(ui, mark, theme.muted);
    let label_left = line.left() + 34.0;
    let galley = pen::elided(ui, name, theme.mono(12.0), line.right() - 10.0 - label_left);
    let size = galley.size();
    ui.painter().galley(
        Pos2::new(label_left, line.center().y - size.y / 2.0),
        galley,
        theme.ink,
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
    response.is_pointer_button_down_on() || response.clicked()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    /// The remote place /var/www with home /home/deploy.
    fn remote() -> Place {
        Place {
            local: false,
            current: Folder::from_remote_path("/var/www"),
            home: Some(Folder::from_remote_path("/home/deploy")),
        }
    }

    /// An answer for a folder.
    fn answer(serial: u64, path: &str, names: &[&str]) -> FolderNames {
        FolderNames {
            serial,
            folder: Folder::from_remote_path(path),
            names: Some(Arc::new(
                names.iter().map(|name| (*name).to_owned()).collect(),
            )),
        }
    }

    /// Suggestions being edited with the names of /var/www.
    fn editing() -> Suggestions {
        let mut suggestions = Suggestions::default();
        suggestions.begin();
        suggestions.take_answers(&[answer(
            1,
            "/var/www",
            &["shop", "shop-old", "shopping", "static"],
        )]);
        suggestions
    }

    #[test]
    fn each_folder_is_asked_for_once_while_editing() {
        let mut suggestions = Suggestions::default();
        suggestions.begin();
        let place = remote();
        assert_eq!(
            suggestions.folder_to_ask("/var/log/n", &place),
            Some(Folder::from_remote_path("/var/log"))
        );
        assert_eq!(suggestions.folder_to_ask("/var/log/ng", &place), None);
        suggestions.take_answers(&[answer(3, "/var/log", &["nginx"])]);
        assert_eq!(suggestions.folder_to_ask("/var/log/x", &place), None);
        // Editing again forgets the names; answers already taken stay taken.
        suggestions.end();
        suggestions.begin();
        assert!(suggestions.folder_to_ask("/var/log/", &place).is_some());
        suggestions.take_answers(&[answer(3, "/var/log", &["nginx"])]);
        assert_eq!(suggestions.offer("/var/log/", &place), None);
    }

    #[test]
    fn answers_for_another_folder_are_kept_but_not_shown() {
        let mut suggestions = editing();
        let place = remote();
        suggestions.take_answers(&[answer(2, "/etc", &["nginx"])]);
        suggestions.typed();
        let offer = suggestions.offer("/var/www/st", &place).unwrap();
        assert_eq!(offer.names, ["static"]);
        assert_eq!(
            suggestions.offer("/etc/n", &place).unwrap().names,
            ["nginx"]
        );
    }

    #[test]
    fn tab_completes_one_match_with_the_separator() {
        let mut suggestions = editing();
        let place = remote();
        let mut text = "/var/www/sta".to_owned();
        assert!(suggestions.tab(&mut text, &place, false));
        assert_eq!(text, "/var/www/static/");
    }

    #[test]
    fn tab_completes_the_common_start_then_walks_the_matches() {
        let mut suggestions = editing();
        let place = remote();
        let mut text = "/var/www/s".to_owned();
        assert!(!suggestions.tab(&mut text, &place, false));
        assert_eq!(text, "/var/www/s");
        // "s" has no longer common start; the list opens with the four matches.
        assert!(suggestions.visible(&text, &place));
        text = "/var/www/sh".to_owned();
        suggestions.typed();
        assert!(suggestions.tab(&mut text, &place, false));
        assert_eq!(text, "/var/www/shop");
        assert_eq!(suggestions.selected(), None);
        assert!(suggestions.tab(&mut text, &place, false));
        assert_eq!(text, "/var/www/shop");
        assert_eq!(suggestions.selected(), Some(0));
        assert!(suggestions.tab(&mut text, &place, false));
        assert_eq!(text, "/var/www/shop-old");
        assert!(suggestions.tab(&mut text, &place, false));
        assert_eq!(text, "/var/www/shopping");
        assert!(suggestions.tab(&mut text, &place, false));
        assert_eq!(text, "/var/www/shop");
        assert!(suggestions.tab(&mut text, &place, true));
        assert_eq!(text, "/var/www/shopping");
        // The list keeps all three matches while walking.
        assert_eq!(suggestions.offer(&text, &place).unwrap().names.len(), 3);
    }

    #[test]
    fn a_tab_before_the_names_arrive_is_done_when_they_arrive() {
        let mut suggestions = Suggestions::default();
        suggestions.begin();
        let place = remote();
        let mut text = "/var/log/ng".to_owned();
        assert!(!suggestions.tab(&mut text, &place, false));
        assert!(!suggestions.after_answers(&mut text, &place));
        suggestions.take_answers(&[answer(1, "/var/log", &["nginx", "mysql"])]);
        assert!(suggestions.after_answers(&mut text, &place));
        assert_eq!(text, "/var/log/nginx/");
    }

    #[test]
    fn local_tab_ignores_case_and_keeps_the_typed_slash() {
        let mut suggestions = Suggestions::default();
        suggestions.begin();
        let place = Place {
            local: true,
            current: Folder::local("D:", Vec::new()),
            home: None,
        };
        // The answer is for the folder as asked, in the letter case typed.
        let asked = suggestions.folder_to_ask("c:/users/pu", &place).unwrap();
        assert_eq!(asked, Folder::local("C:", vec!["users".to_owned()]));
        suggestions.take_answers(&[FolderNames {
            serial: 1,
            folder: asked,
            names: Some(Arc::new(vec!["Admin".to_owned(), "Public".to_owned()])),
        }]);
        let mut text = "c:/users/pu".to_owned();
        assert!(suggestions.tab(&mut text, &place, false));
        assert_eq!(text, "c:/users/Public/");
        // The same folder in another letter case is not read again and offers the same names.
        assert_eq!(suggestions.folder_to_ask("C:\\Users\\", &place), None);
        suggestions.typed();
        assert_eq!(
            suggestions.offer("C:\\USERS\\a", &place).unwrap().names,
            ["Admin"]
        );
    }

    #[test]
    fn remote_folders_keep_their_letter_case() {
        let mut suggestions = editing();
        let place = remote();
        assert_eq!(
            suggestions.folder_to_ask("/VAR/WWW/", &place),
            Some(Folder::from_remote_path("/VAR/WWW"))
        );
    }

    #[test]
    fn a_folder_not_answered_is_asked_again_after_connecting() {
        let mut suggestions = Suggestions::default();
        suggestions.begin();
        let place = remote();
        assert!(suggestions.folder_to_ask("/var/log/", &place).is_some());
        // While connecting core gives no answer; the bar does not ask twice by itself.
        assert_eq!(suggestions.folder_to_ask("/var/log/", &place), None);
        suggestions.ask_again();
        assert_eq!(
            suggestions.folder_to_ask("/var/log/", &place),
            Some(Folder::from_remote_path("/var/log"))
        );
        // A folder already answered is not asked again.
        suggestions.take_answers(&[answer(1, "/var/log", &["nginx"])]);
        suggestions.ask_again();
        assert_eq!(suggestions.folder_to_ask("/var/log/", &place), None);
    }

    #[test]
    fn arrows_fill_the_bar_and_keep_the_lines() {
        let mut suggestions = editing();
        let place = remote();
        let mut text = "/var/www/sh".to_owned();
        suggestions.typed();
        assert_eq!(suggestions.chosen_path(&text, &place), None);
        assert!(suggestions.step(&mut text, &place, true));
        assert_eq!(text, "/var/www/shop");
        assert_eq!(suggestions.selected(), Some(0));
        // The lines stay those of "sh", not of the filled "shop".
        let lines = ["shop", "shop-old", "shopping"];
        assert_eq!(suggestions.offer(&text, &place).unwrap().names, lines);
        assert!(suggestions.step(&mut text, &place, true));
        assert_eq!(text, "/var/www/shop-old");
        assert_eq!(suggestions.offer(&text, &place).unwrap().names, lines);
        assert!(suggestions.step(&mut text, &place, false));
        assert!(suggestions.step(&mut text, &place, false));
        assert_eq!(text, "/var/www/shopping");
        assert_eq!(
            suggestions.chosen_path(&text, &place).as_deref(),
            Some("/var/www/shopping")
        );
        // Tab goes on from the line the arrows chose.
        assert!(suggestions.tab(&mut text, &place, false));
        assert_eq!(text, "/var/www/shop");
        assert_eq!(suggestions.selected(), Some(0));
        // No matches: the keys are not used and the text stays.
        let mut other = "/var/www/x".to_owned();
        suggestions.typed();
        assert!(!suggestions.step(&mut other, &place, true));
        assert_eq!(other, "/var/www/x");
    }

    #[test]
    fn typing_after_an_arrow_works_on_the_filled_text() {
        let mut suggestions = editing();
        let place = remote();
        let mut text = "/var/www/st".to_owned();
        suggestions.typed();
        assert!(suggestions.step(&mut text, &place, true));
        assert_eq!(text, "/var/www/static");
        // A separator makes the filled folder the one whose folders are offered.
        text.push('/');
        suggestions.typed();
        assert_eq!(
            suggestions.folder_to_ask(&text, &place),
            Some(Folder::from_remote_path("/var/www/static"))
        );
        // Escape after an arrow keeps the filled text.
        let mut text = "/var/www/sh".to_owned();
        suggestions.typed();
        assert!(suggestions.step(&mut text, &place, true));
        assert!(suggestions.escape(&text, &place));
        assert_eq!(text, "/var/www/shop");
        assert!(!suggestions.visible(&text, &place));
    }

    #[test]
    fn escape_closes_the_list_first() {
        let mut suggestions = editing();
        let place = remote();
        suggestions.typed();
        assert!(suggestions.visible("/var/www/", &place));
        assert!(suggestions.escape("/var/www/", &place));
        assert!(!suggestions.visible("/var/www/", &place));
        assert!(!suggestions.escape("/var/www/", &place));
        // Typing opens it again.
        suggestions.typed();
        assert!(suggestions.visible("/var/www/s", &place));
    }

    #[test]
    fn an_unreadable_folder_offers_nothing() {
        let mut suggestions = Suggestions::default();
        suggestions.begin();
        let place = remote();
        suggestions.take_answers(&[FolderNames {
            serial: 1,
            folder: Folder::from_remote_path("/root"),
            names: None,
        }]);
        suggestions.typed();
        let mut text = "/root/".to_owned();
        assert!(!suggestions.visible(&text, &place));
        assert!(!suggestions.tab(&mut text, &place, false));
        assert_eq!(text, "/root/");
    }

    #[test]
    fn the_lines_of_a_text_are_worked_out_once_until_something_changes() {
        let mut suggestions = editing();
        suggestions.typed();
        let place = remote();
        let first = suggestions.offer("/var/www/sh", &place).unwrap();
        let again = suggestions.offer("/var/www/sh", &place).unwrap();
        assert!(
            Arc::ptr_eq(&first, &again),
            "the same text reuses its lines"
        );
        assert!(suggestions.visible("/var/www/sh", &place));
        assert!(Arc::ptr_eq(
            &first,
            &suggestions.offer("/var/www/sh", &place).unwrap()
        ));
        // Another text, another place or new names work the lines out again.
        let other = suggestions.offer("/var/www/st", &place).unwrap();
        assert_eq!(other.names, ["static"]);
        let elsewhere = Place {
            current: Folder::from_remote_path("/var"),
            ..remote()
        };
        assert_eq!(
            suggestions.offer("www/sh", &elsewhere).unwrap().names,
            ["shop", "shop-old", "shopping"]
        );
        let before = suggestions.offer("/var/www/sh", &place).unwrap();
        suggestions.take_answers(&[answer(2, "/var/www", &["shell"])]);
        assert_eq!(
            suggestions.offer("/var/www/sh", &place).unwrap().names,
            ["shell"]
        );
        assert_eq!(before.names, ["shop", "shop-old", "shopping"]);
        // Down puts a line in the text: the walk's lines are offered for it.
        let mut text = "/var/www/sh".to_owned();
        assert!(suggestions.step(&mut text, &place, true));
        assert_eq!(text, "/var/www/shell");
        assert_eq!(suggestions.offer(&text, &place).unwrap().names, ["shell"]);
    }

    #[test]
    fn the_answers_share_the_names_core_read() {
        let mut suggestions = Suggestions::default();
        suggestions.begin();
        let names = Arc::new(vec!["shop".to_owned()]);
        suggestions.take_answers(&[FolderNames {
            serial: 1,
            folder: Folder::from_remote_path("/var/www"),
            names: Some(Arc::clone(&names)),
        }]);
        assert_eq!(Arc::strong_count(&names), 2);
    }
}
