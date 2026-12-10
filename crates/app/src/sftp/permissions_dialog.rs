// Design screens: 2.12 (Permissions of one item), 2.12b (several items, dash boxes, the folder
// part).

//! The Permissions dialog of the remote pane. The state and the rules (the boxes and the octal
//! field follow each other, the dash cycle, what Change sends) live in [`PermissionsDialog`] so
//! they can be tested without drawing; [`show`] draws it. The change itself runs in core
//! (`SftpCommand::ChangePermissions`).

use eframe::egui::{self, Key, Pos2, Rect, Sense, Ui, Vec2};
use penssh_core::entry::{Entry, EntryKind};
use penssh_core::sftp::permissions::{
    BOX_BITS, BitBox, ModeChange, Scope, boxes_of, mode_of_boxes, octal_text, parse_octal,
};
use penssh_core::sftp::{Folder, SftpCommand};

use crate::sftp::pane::group_thousands;
use crate::ui::dialog::{self, Badge, Head};
use crate::ui::icons::Icon;
use crate::ui::pen::{self, BoxState, Button, InputStyle, Segment};
use crate::ui::theme::theme;

/// The width of the dialog for one item or for items without a folder.
const WIDTH: f32 = 440.0;
/// The width when the folder part is shown.
const WIDTH_WITH_FOLDERS: f32 = 460.0;
/// The width of one Read, Write or Execute column of the grid.
const COLUMN_WIDTH: f32 = 64.0;

/// The names of the grid's rows.
const ROW_NAMES: [&str; 3] = ["Owner", "Group", "Others"];
/// The names of the grid's columns.
const COLUMN_NAMES: [&str; 3] = ["Read", "Write", "Execute"];
/// The names of the three boxes under the grid, which are boxes 9, 10 and 11.
const SPECIAL_NAMES: [&str; 3] = ["Set user ID", "Set group ID", "Sticky"];
/// The parts of the segmented control, in the order of [`SCOPES`].
const SCOPE_LABELS: [&str; 3] = ["Files and folders", "Only files", "Only folders"];
/// What each part of the segmented control means.
const SCOPES: [Scope; 3] = [Scope::FilesAndFolders, Scope::OnlyFiles, Scope::OnlyFolders];

/// What the user did in the dialog this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Still open.
    Open,
    /// Cancel or Escape.
    Cancelled,
    /// Change or Enter, with the octal field valid.
    Changed,
}

/// What the line under the Octal field says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OctalHint {
    /// "Same as chmod 0644", with the four digits.
    Same(String),
    /// "Boxes with a dash stay as they are on each item."
    Mixed,
    /// The red "Type 3 or 4 digits from 0 to 7."
    Invalid,
}

/// The Permissions dialog for the selected items of a remote folder.
#[derive(Debug, Clone)]
pub struct PermissionsDialog {
    folder: Folder,
    /// The names of the selected items.
    names: Vec<String>,
    title: String,
    /// "/var/www/shop".
    folder_path: String,
    /// The owner's name when every selected item has the same one.
    owner: Option<String>,
    group: Option<String>,
    /// The twelve boxes in the order of [`BOX_BITS`].
    boxes: [BitBox; 12],
    /// Which boxes showed a dash when the dialog opened (the dash comes back in their cycle).
    started_mixed: [bool; 12],
    /// The text of the Octal field.
    octal: String,
    /// How many selected items are folders (not links to folders).
    folders: usize,
    /// The name of the first selected folder, for the single-folder text.
    first_folder: String,
    /// "Also change everything inside" is ticked.
    inside: bool,
    scope: Scope,
    /// The known bits of the selected items that are not links.
    modes: Vec<u32>,
    /// Some item has unknown bits or is a link, so Change cannot tell that nothing changes.
    uncertain: bool,
    /// The id of the Octal text box, seen while drawing: Enter means Change only when it or
    /// nothing has the keyboard (Enter on a focused box toggles that box).
    octal_id: Option<egui::Id>,
}

impl PermissionsDialog {
    /// Makes the dialog for the selected rows of the remote pane.
    ///
    /// @param folder the remote folder of the items.
    /// @param folder_path the folder as text, for "in /var/www/shop".
    /// @param entries the selected entries.
    /// @return the dialog, or None for an empty selection.
    pub fn new(folder: Folder, folder_path: &str, entries: &[&Entry]) -> Option<PermissionsDialog> {
        let first = entries.first()?;
        let names: Vec<String> = entries.iter().map(|entry| entry.name.clone()).collect();
        let title = if entries.len() == 1 {
            format!("Permissions of {}", first.name)
        } else {
            format!("Permissions of {} items", group_thousands(entries.len()))
        };
        let mut modes = Vec::new();
        let mut uncertain = false;
        for entry in entries {
            match (entry.kind, entry.permissions) {
                (EntryKind::Symlink, _) | (_, None) => uncertain = true,
                (_, Some(mode)) => modes.push(mode),
            }
        }
        // Links are skipped by the change, so their bits do not decide the boxes; a selection
        // of links only shows the links' own bits.
        if modes.is_empty() {
            modes = entries
                .iter()
                .filter_map(|entry| entry.permissions)
                .collect();
        }
        let boxes = if modes.is_empty() {
            [BitBox::Dash; 12]
        } else {
            boxes_of(&modes)
        };
        let folder_entries: Vec<&&Entry> = entries
            .iter()
            .filter(|entry| entry.kind == EntryKind::Folder)
            .collect();
        let mut dialog = PermissionsDialog {
            folder,
            names,
            title,
            folder_path: folder_path.to_owned(),
            owner: same_name(entries, |entry| entry.owner.as_deref()),
            group: same_name(entries, |entry| entry.group.as_deref()),
            boxes,
            started_mixed: boxes.map(|state| state == BitBox::Dash),
            octal: String::new(),
            folders: folder_entries.len(),
            first_folder: folder_entries
                .first()
                .map(|entry| entry.name.clone())
                .unwrap_or_default(),
            inside: false,
            scope: Scope::FilesAndFolders,
            modes,
            uncertain,
            octal_id: None,
        };
        dialog.rewrite_octal();
        Some(dialog)
    }

    /// The title: "Permissions of index.php" or "Permissions of 3 items".
    ///
    /// @return the text.
    #[cfg(test)]
    pub fn title(&self) -> &str {
        &self.title
    }

    /// The twelve boxes (tests).
    ///
    /// @return the states, in the order of [`BOX_BITS`].
    #[cfg(test)]
    pub fn boxes(&self) -> [BitBox; 12] {
        self.boxes
    }

    /// The text of the Octal field.
    ///
    /// @return the text.
    #[cfg(test)]
    pub fn octal(&self) -> &str {
        &self.octal
    }

    /// The owner's name shown after "Owner", when all items have the same one.
    ///
    /// @return the name.
    #[cfg(test)]
    pub fn owner(&self) -> Option<&str> {
        self.owner.as_deref()
    }

    /// The group's name shown after "Group", when all items have the same one.
    ///
    /// @return the name.
    #[cfg(test)]
    pub fn group(&self) -> Option<&str> {
        self.group.as_deref()
    }

    /// Tells whether the folder part (below the line) is shown: a folder is selected.
    ///
    /// @return true when it is.
    pub fn has_folders(&self) -> bool {
        self.folders > 0
    }

    /// Tells whether "Also change everything inside" is ticked.
    ///
    /// @return true when it is.
    #[cfg(test)]
    pub fn inside(&self) -> bool {
        self.inside
    }

    /// Ticks or unticks "Also change everything inside".
    ///
    /// @param inside the new state.
    pub fn set_inside(&mut self, inside: bool) {
        self.inside = inside;
    }

    /// What the segmented control has chosen.
    ///
    /// @return the scope.
    #[cfg(test)]
    pub fn scope(&self) -> Scope {
        self.scope
    }

    /// Chooses a part of the segmented control.
    ///
    /// @param scope the new scope.
    pub fn set_scope(&mut self, scope: Scope) {
        self.scope = scope;
    }

    /// "Also change everything inside uploads" or "… inside the 2 folders".
    ///
    /// @return the text.
    pub fn inside_text(&self) -> String {
        if self.folders == 1 {
            format!("Also change everything inside {}", self.first_folder)
        } else {
            format!(
                "Also change everything inside the {} folders",
                group_thousands(self.folders)
            )
        }
    }

    /// A click on a box: ticked, empty, and for a box that started as a dash, a dash again.
    /// The Octal field is written again from the boxes.
    ///
    /// @param index the box, in the order of [`BOX_BITS`].
    pub fn click_box(&mut self, index: usize) {
        let (Some(state), Some(started)) = (self.boxes.get(index), self.started_mixed.get(index))
        else {
            return;
        };
        let next = state.clicked(*started);
        if let Some(slot) = self.boxes.get_mut(index) {
            *slot = next;
        }
        self.rewrite_octal();
    }

    /// Sets the text of the Octal field, as typing does: three or four digits from 0 to 7 set
    /// every box and remove every dash; other text leaves the boxes as they are.
    ///
    /// @param text what the field now holds.
    pub fn type_octal(&mut self, text: &str) {
        text.clone_into(&mut self.octal);
        self.follow_octal();
    }

    /// Makes the boxes follow the Octal field after it was edited.
    fn follow_octal(&mut self) {
        if let Some(mode) = parse_octal(&self.octal) {
            self.boxes = boxes_of(&[mode]);
            self.started_mixed = [false; 12];
        }
    }

    /// Writes the Octal field from the boxes: four digits, or empty while a box shows a dash.
    fn rewrite_octal(&mut self) {
        self.octal = mode_of_boxes(&self.boxes)
            .map(octal_text)
            .unwrap_or_default();
    }

    /// Tells whether Change may be used: the field holds 3 or 4 digits from 0 to 7, or it is
    /// empty while a box shows a dash.
    ///
    /// @return true when the field is acceptable.
    pub fn is_valid(&self) -> bool {
        parse_octal(&self.octal).is_some()
            || (self.octal.trim().is_empty() && self.boxes.contains(&BitBox::Dash))
    }

    /// The line under the Octal field.
    ///
    /// @return what it says.
    pub fn hint(&self) -> OctalHint {
        match parse_octal(&self.octal) {
            Some(mode) => OctalHint::Same(octal_text(mode)),
            None if self.is_valid() => OctalHint::Mixed,
            None => OctalHint::Invalid,
        }
    }

    /// The command Change sends. None when nothing would change: every box is a dash, or no
    /// item's bits would differ (and no folder is changed with its content, no link is among
    /// the items and no item's bits are unknown, which core would have to look at).
    ///
    /// @return the command, or None to send nothing.
    pub fn command(&self) -> Option<SftpCommand> {
        if !self.is_valid() {
            return None;
        }
        let change = ModeChange::from_boxes(&self.boxes);
        if change == ModeChange::default() {
            return None;
        }
        let recursive = (self.folders > 0 && self.inside).then_some(self.scope);
        if recursive.is_none() && !self.uncertain && !change.changes_any(&self.modes) {
            return None;
        }
        Some(SftpCommand::ChangePermissions {
            folder: self.folder.clone(),
            names: self.names.clone(),
            change,
            recursive,
        })
    }

    /// The width of the dialog.
    ///
    /// @return the width in points.
    fn width(&self) -> f32 {
        if self.has_folders() {
            WIDTH_WITH_FOLDERS
        } else {
            WIDTH
        }
    }
}

/// The name every entry has, when they all have the same one.
///
/// @param entries the selected entries.
/// @param name picks the owner or the group name of an entry.
/// @return the shared name, or None when a name differs or is unknown.
fn same_name(entries: &[&Entry], name: fn(&Entry) -> Option<&str>) -> Option<String> {
    let first = name(entries.first()?)?;
    entries
        .iter()
        .all(|entry| name(entry) == Some(first))
        .then(|| first.to_owned())
}

/// The look of a box state.
///
/// @param state the state in the dialog.
/// @return the state to draw.
fn box_state(state: BitBox) -> BoxState {
    match state {
        BitBox::Ticked => BoxState::On,
        BitBox::Empty => BoxState::Off,
        BitBox::Dash => BoxState::Mixed,
    }
}

/// Draws the dialog.
///
/// @param ctx the egui context of the window.
/// @param id a name for the dialog.
/// @param dialog the state; changed by clicks and typing.
/// @return what the user did.
pub fn show(ctx: &egui::Context, id: egui::Id, dialog: &mut PermissionsDialog) -> Outcome {
    let theme = theme();
    let folder_path = dialog.folder_path.clone();
    let subtitle = [
        ("in ", theme.body(13.0), theme.muted),
        (folder_path.as_str(), theme.mono(12.0), theme.muted),
    ];
    let title = dialog.title.clone();
    let head = Head {
        badge: Badge::Icon(Icon::Lock, theme.primary, theme.primary_tint),
        title: &title,
        subtitle: &subtitle,
    };
    let width = dialog.width();
    let mut changed = false;
    let mut cancelled = false;
    let valid = dialog.is_valid();
    let escape = dialog::show(
        ctx,
        id,
        width,
        &head,
        |ui| {
            draw_grid(ui, dialog);
            draw_special(ui, dialog);
            draw_octal(ui, dialog);
            if dialog.has_folders() {
                draw_folders(ui, dialog);
            }
        },
        |ui| {
            dialog::right_side(ui, |ui| {
                if Button::primary("Change").enabled(valid).show(ui).clicked() {
                    changed = true;
                }
                if Button::new("Cancel").show(ui).clicked() {
                    cancelled = true;
                }
            });
        },
    );
    let focused = ctx.memory(|memory| memory.focused());
    let enter_means_change = focused.is_none() || focused == dialog.octal_id;
    if ctx.input(|input| input.key_pressed(Key::Enter)) && valid && enter_means_change {
        changed = true;
    }
    if cancelled || escape {
        Outcome::Cancelled
    } else if changed {
        Outcome::Changed
    } else {
        Outcome::Open
    }
}

/// Draws the Read, Write and Execute grid with the Owner, Group and Others rows (`.pgrid`).
///
/// @param ui the dialog body.
/// @param dialog the state.
fn draw_grid(ui: &mut Ui, dialog: &mut PermissionsDialog) {
    let theme = theme();
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        let (head, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 18.0), Sense::hover());
        for (column, label) in COLUMN_NAMES.iter().enumerate() {
            let center = column_center(head, column);
            ui.painter().text(
                center,
                egui::Align2::CENTER_CENTER,
                label,
                theme.body(12.0),
                theme.muted,
            );
        }
        for (row, name) in ROW_NAMES.iter().enumerate() {
            let (line, _) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 18.0), Sense::hover());
            let shared = match row {
                0 => dialog.owner.clone(),
                1 => dialog.group.clone(),
                _ => None,
            };
            let label = pen::paint_text(
                ui,
                Pos2::new(line.left(), line.center().y),
                name,
                theme.body(13.0),
                theme.ink,
            );
            if let Some(shared) = shared {
                pen::paint_text(
                    ui,
                    Pos2::new(label.right() + 4.0, line.center().y),
                    &shared,
                    theme.body(13.0),
                    theme.muted,
                );
            }
            for column in 0..3 {
                let index = row * 3 + column;
                let center = column_center(line, column);
                let rect = Rect::from_center_size(center, Vec2::splat(16.0));
                let state = dialog.boxes.get(index).copied().unwrap_or(BitBox::Empty);
                let label = format!(
                    "{name} {}",
                    COLUMN_NAMES.get(column).copied().unwrap_or_default()
                );
                if pen::tristate_box(ui, rect, rect.expand(4.0), box_state(state), &label).clicked()
                {
                    dialog.click_box(index);
                }
            }
        }
    });
}

/// The centre of a grid column in a row.
///
/// @param row the row's rect.
/// @param column 0 Read, 1 Write, 2 Execute.
/// @return the point.
fn column_center(row: Rect, column: usize) -> Pos2 {
    let from_right = 3 - column;
    Pos2::new(
        row.right() - COLUMN_WIDTH * pen::count_f32(from_right) + COLUMN_WIDTH / 2.0,
        row.center().y,
    )
}

/// Draws the Set user ID, Set group ID and Sticky boxes, 18 points apart. A click on a label
/// counts as a click on its box.
///
/// @param ui the dialog body.
/// @param dialog the state.
fn draw_special(ui: &mut Ui, dialog: &mut PermissionsDialog) {
    let theme = theme();
    let (line, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 18.0), Sense::hover());
    let mut x = line.left();
    for (offset, name) in SPECIAL_NAMES.iter().enumerate() {
        let index = BOX_BITS.len() - SPECIAL_NAMES.len() + offset;
        let state = dialog.boxes.get(index).copied().unwrap_or(BitBox::Empty);
        let box_rect = Rect::from_min_size(Pos2::new(x, line.center().y - 8.0), Vec2::splat(16.0));
        let label = pen::paint_text(
            ui,
            Pos2::new(box_rect.right() + 8.0, line.center().y),
            name,
            theme.body(13.0),
            theme.ink,
        );
        // One tab stop and one click area for the box and its label.
        let click_area = box_rect.union(label).expand2(Vec2::new(0.0, 4.0));
        let box_click = pen::tristate_box(ui, box_rect, click_area, box_state(state), name);
        if box_click.clicked() {
            dialog.click_box(index);
        }
        x = label.right() + 18.0;
    }
}

/// Draws the Octal field and the line under it.
///
/// @param ui the dialog body.
/// @param dialog the state.
fn draw_octal(ui: &mut Ui, dialog: &mut PermissionsDialog) {
    let theme = theme();
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 5.0;
        pen::field_label(ui, "Octal");
        let mut text = dialog.octal.clone();
        let style = InputStyle {
            mono: true,
            error: dialog.hint() == OctalHint::Invalid,
            ..InputStyle::default()
        };
        let response = pen::text_input(ui, "octal", &mut text, "mixed", 120.0, style);
        dialog.octal_id = Some(response.id);
        if response.changed() {
            dialog.type_octal(&text);
        }
        match dialog.hint() {
            OctalHint::Same(octal) => {
                let command = format!("chmod {octal}");
                pen::spans(
                    ui,
                    &[
                        ("Same as ", theme.body(12.0), theme.muted),
                        (command.as_str(), theme.mono(12.0), theme.muted),
                    ],
                );
            }
            OctalHint::Mixed => {
                pen::text(
                    ui,
                    "Boxes with a dash stay as they are on each item.",
                    theme.body(12.0),
                    theme.muted,
                );
            }
            OctalHint::Invalid => {
                pen::text(
                    ui,
                    "Type 3 or 4 digits from 0 to 7.",
                    theme.body(12.0),
                    theme.error_text,
                );
            }
        }
    });
}

/// Draws the part below the line: "Also change everything inside …", the segmented control
/// and the hint about links.
///
/// @param ui the dialog body.
/// @param dialog the state.
fn draw_folders(ui: &mut Ui, dialog: &mut PermissionsDialog) {
    let theme = theme();
    let (line, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    pen::hline(ui, line.left(), line.right(), line.top(), theme.divider);
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        let text = dialog.inside_text();
        let mut inside = dialog.inside;
        let label = [(text.as_str(), theme.body(13.0), theme.ink)];
        if pen::checkbox(ui, &mut inside, &label).clicked() {
            dialog.set_inside(inside);
        }
        if dialog.inside {
            ui.horizontal(|ui| {
                ui.add_space(24.0);
                let segments = SCOPE_LABELS.map(|label| Segment { label, count: "" });
                let selected = SCOPES
                    .iter()
                    .position(|scope| *scope == dialog.scope)
                    .unwrap_or(0);
                if let Some(index) = pen::segmented(ui, &segments, selected, 28.0, None)
                    && let Some(scope) = SCOPES.get(index)
                {
                    dialog.set_scope(*scope);
                }
            });
            ui.scope(|ui| {
                // The hint line is as high as its text, not as high as a control.
                ui.spacing_mut().interact_size.y = 0.0;
                ui.horizontal(|ui| {
                    ui.add_space(24.0);
                    pen::text(
                        ui,
                        "Links are not changed or followed.",
                        theme.body(12.0),
                        theme.muted,
                    );
                });
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Makes a remote entry with its bits and owner.
    fn entry(name: &str, kind: EntryKind, mode: Option<u32>, owner: &str, group: &str) -> Entry {
        let mut entry = Entry::new(name, kind, 0, None);
        entry.permissions = mode;
        entry.owner = Some(owner.to_owned());
        entry.group = Some(group.to_owned());
        entry
    }

    /// A file with bits and the owner deploy:www-data.
    fn file(name: &str, mode: u32) -> Entry {
        entry(name, EntryKind::File, Some(mode), "deploy", "www-data")
    }

    /// A folder with 0755 and the owner deploy:deploy.
    fn folder(name: &str) -> Entry {
        entry(name, EntryKind::Folder, Some(0o755), "deploy", "deploy")
    }

    /// Makes the dialog for entries of /var/www/shop.
    fn dialog_for(entries: &[Entry]) -> PermissionsDialog {
        let refs: Vec<&Entry> = entries.iter().collect();
        let folder = Folder::from_remote_path("/var/www/shop");
        let Some(dialog) = PermissionsDialog::new(folder, "/var/www/shop", &refs) else {
            panic!("a selection gives a dialog");
        };
        dialog
    }

    /// The masks and scope of the command Change would send.
    fn sent(dialog: &PermissionsDialog) -> Option<(Vec<String>, ModeChange, Option<Scope>)> {
        match dialog.command() {
            Some(SftpCommand::ChangePermissions {
                names,
                change,
                recursive,
                ..
            }) => Some((names, change, recursive)),
            Some(_) => panic!("Change sends ChangePermissions only"),
            None => None,
        }
    }

    #[test]
    fn one_item_starts_with_its_bits_and_names() {
        let dialog = dialog_for(&[file("index.php", 0o644)]);
        assert_eq!(dialog.title(), "Permissions of index.php");
        assert_eq!(dialog.octal(), "0644");
        assert_eq!(dialog.owner(), Some("deploy"));
        assert_eq!(dialog.group(), Some("www-data"));
        assert!(dialog.is_valid());
        assert_eq!(dialog.hint(), OctalHint::Same("0644".to_owned()));
        assert!(!dialog.has_folders());
        assert_eq!(dialog.boxes()[0], BitBox::Ticked);
        assert_eq!(dialog.boxes()[2], BitBox::Empty);
    }

    #[test]
    fn items_that_differ_show_dashes_an_empty_field_and_no_shared_name() {
        let dialog = dialog_for(&[folder("html"), file("index.php", 0o644)]);
        assert_eq!(dialog.title(), "Permissions of 2 items");
        assert_eq!(dialog.octal(), "");
        assert_eq!(dialog.owner(), Some("deploy"));
        assert_eq!(dialog.group(), None);
        // Owner read is shared; owner execute is on the folder only.
        assert_eq!(dialog.boxes()[0], BitBox::Ticked);
        assert_eq!(dialog.boxes()[2], BitBox::Dash);
        assert!(
            dialog.is_valid(),
            "an empty field is fine while a dash shows"
        );
        assert_eq!(dialog.hint(), OctalHint::Mixed);
    }

    #[test]
    fn a_dash_box_cycles_ticked_empty_dash_and_the_field_follows() {
        let mut dialog = dialog_for(&[file("a", 0o755), file("b", 0o644)]);
        assert_eq!(dialog.boxes()[2], BitBox::Dash);
        dialog.click_box(2);
        assert_eq!(dialog.boxes()[2], BitBox::Ticked);
        dialog.click_box(2);
        assert_eq!(dialog.boxes()[2], BitBox::Empty);
        dialog.click_box(2);
        assert_eq!(dialog.boxes()[2], BitBox::Dash);
        assert_eq!(dialog.octal(), "");
        // A box that did not start as a dash only toggles.
        dialog.click_box(0);
        assert_eq!(dialog.boxes()[0], BitBox::Empty);
        dialog.click_box(0);
        assert_eq!(dialog.boxes()[0], BitBox::Ticked);
    }

    #[test]
    fn a_full_octal_removes_every_dash_for_good() {
        let mut dialog = dialog_for(&[file("a", 0o755), file("b", 0o644)]);
        dialog.type_octal("600");
        assert!(!dialog.boxes().contains(&BitBox::Dash));
        assert_eq!(mode_of_boxes(&dialog.boxes()), Some(0o600));
        // A box that was a dash no longer returns to the dash.
        dialog.click_box(2);
        assert_eq!(dialog.boxes()[2], BitBox::Ticked);
        dialog.click_box(2);
        assert_eq!(dialog.boxes()[2], BitBox::Empty);
        dialog.click_box(2);
        assert_eq!(dialog.boxes()[2], BitBox::Ticked);
        assert_eq!(dialog.octal(), "0700");
    }

    #[test]
    fn clicking_a_box_rewrites_the_octal_field() {
        let mut dialog = dialog_for(&[file("index.php", 0o644)]);
        dialog.click_box(2);
        assert_eq!(dialog.octal(), "0744");
        // Set user ID is the tenth box.
        dialog.click_box(9);
        assert_eq!(dialog.octal(), "4744");
        dialog.type_octal("2750");
        assert_eq!(mode_of_boxes(&dialog.boxes()), Some(0o2750));
    }

    #[test]
    fn bad_octal_text_is_invalid_and_leaves_the_boxes() {
        let mut dialog = dialog_for(&[file("index.php", 0o644)]);
        let before = dialog.boxes();
        for text in ["", "64", "12345", "648", "rw-"] {
            dialog.type_octal(text);
            assert!(!dialog.is_valid(), "{text:?}");
            assert_eq!(dialog.hint(), OctalHint::Invalid, "{text:?}");
            assert_eq!(dialog.boxes(), before, "{text:?}");
            assert!(dialog.command().is_none(), "{text:?}");
        }
        dialog.type_octal("755");
        assert!(dialog.is_valid());
        assert_eq!(dialog.hint(), OctalHint::Same("0755".to_owned()));
    }

    #[test]
    fn change_sends_the_masks_and_nothing_when_nothing_changes() {
        let mut dialog = dialog_for(&[file("index.php", 0o644)]);
        assert!(dialog.command().is_none(), "nothing to change");
        dialog.type_octal("640");
        let Some((names, change, recursive)) = sent(&dialog) else {
            panic!("Change should send");
        };
        assert_eq!(names, ["index.php"]);
        assert_eq!(
            change,
            ModeChange {
                set: 0o640,
                clear: 0o7137,
            }
        );
        assert_eq!(recursive, None);
    }

    #[test]
    fn dash_boxes_are_in_neither_mask() {
        let mut dialog = dialog_for(&[file("a", 0o755), file("b", 0o644)]);
        // Everything is shared or a dash, so there is nothing to change yet.
        assert!(dialog.command().is_none());
        dialog.click_box(2);
        let Some((_, change, _)) = sent(&dialog) else {
            panic!("Change should send the owner execute bit");
        };
        assert_eq!(change.set & 0o100, 0o100);
        // The group and others execute bits are dashes: in neither mask.
        assert_eq!((change.set | change.clear) & 0o011, 0);
    }

    #[test]
    fn the_folder_part_counts_real_folders_only() {
        let mut link = Entry::new("current", EntryKind::Symlink, 0, None);
        link.permissions = Some(0o777);
        link.link_to_folder = true;
        assert!(!dialog_for(&[file("a", 0o644), link]).has_folders());

        let mut one = dialog_for(&[folder("uploads"), file("a", 0o644)]);
        assert!(one.has_folders());
        assert_eq!(one.inside_text(), "Also change everything inside uploads");
        let two = dialog_for(&[folder("uploads"), folder("logs")]);
        assert_eq!(
            two.inside_text(),
            "Also change everything inside the 2 folders"
        );
        assert!((two.width() - WIDTH_WITH_FOLDERS).abs() < f32::EPSILON);
        assert!((dialog_for(&[file("a", 0o644)]).width() - WIDTH).abs() < f32::EPSILON);

        // Unticked by default. Ticked, the scope goes with the command, and a recursive change
        // is sent even when the selected items themselves would not change.
        assert!(!one.inside());
        assert_eq!(one.scope(), Scope::FilesAndFolders);
        one.type_octal("755");
        one.set_inside(true);
        one.set_scope(Scope::OnlyFiles);
        let Some((_, _, recursive)) = sent(&one) else {
            panic!("a recursive change is sent");
        };
        assert_eq!(recursive, Some(Scope::OnlyFiles));
        one.set_inside(false);
        let Some((_, _, recursive)) = sent(&one) else {
            panic!("the file still changes");
        };
        assert_eq!(recursive, None);
    }

    #[test]
    fn selected_links_do_not_decide_the_boxes_but_are_still_sent() {
        let mut link = Entry::new("current", EntryKind::Symlink, 0, None);
        link.permissions = Some(0o777);
        let mut dialog = dialog_for(&[file("a", 0o644), link]);
        // The link's rwxrwxrwx does not turn the boxes into dashes.
        assert_eq!(dialog.octal(), "0644");
        // Core logs the skipped link, so the change is sent although the file keeps its bits.
        dialog.type_octal("644");
        assert!(dialog.command().is_some());
    }
}
