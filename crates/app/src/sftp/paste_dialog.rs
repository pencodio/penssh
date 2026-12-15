// Design screens: 2.20 (Paste into a folder that already has some of the names).

//! The "items already exist" question of a paste in one pane (docs/spec.md, Milestone 13,
//! "What a paste does"): Keep both (the default) pastes the clashing items under free names,
//! Skip leaves them out. The state and its texts live in [`PasteClash`] so they can be tested
//! without drawing; [`show`] draws it. The paste itself runs in core (`SftpCommand::Paste`).

use eframe::egui::{self, Key};
use penssh_core::paste::{ClashChoice, clashing_names, free_names};
use penssh_core::sftp::{Folder, Side};

use crate::sftp::clipboard::ClipContent;
use crate::sftp::pane::group_thousands;
use crate::ui::dialog::{self, Badge, Head};
use crate::ui::icons::Icon;
use crate::ui::pen::{self, Button};
use crate::ui::theme::theme;

/// The most names the dialog lists before "and n more".
const SHOWN: usize = 5;
/// The most pasted-as names the Keep both line spells out.
const SHOWN_AS: usize = 3;

/// A paste that found names in the folder.
#[derive(Debug, Clone)]
pub struct PasteClash {
    /// The pane pasted into.
    pub into: Side,
    /// The folder pasted into.
    pub to: Folder,
    /// What waits on the clipboard.
    pub content: ClipContent,
    /// The names that exist already, in the items' order.
    names: Vec<String>,
    /// What Keep both makes of them: (name, pasted as).
    pasted_as: Vec<(String, String)>,
    /// How many items the paste has.
    total: usize,
    /// The chosen option.
    pub choice: ClashChoice,
}

/// What the user did in the dialog this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Still open.
    Open,
    /// Cancel or Escape.
    Cancelled,
    /// Paste or Enter, with the chosen option.
    Paste(ClashChoice),
}

impl PasteClash {
    /// Checks a paste against the names in the folder.
    ///
    /// @param into the pane pasted into.
    /// @param to the folder it shows.
    /// @param content what waits on the clipboard.
    /// @param existing the names in the folder (its listing).
    /// @return the question, or None when no name clashes.
    pub fn new(
        into: Side,
        to: Folder,
        content: ClipContent,
        existing: &[String],
    ) -> Option<PasteClash> {
        let all = content.items.names();
        let names = clashing_names(into, &all, existing);
        if names.is_empty() {
            return None;
        }
        let pasted_as = free_names(into, &names, existing);
        Some(PasteClash {
            into,
            to,
            total: all.len(),
            content,
            names,
            pasted_as,
            choice: ClashChoice::KeepBoth,
        })
    }

    /// Tells whether every item clashes, so Skip leaves nothing to paste.
    ///
    /// @return true when all of them clash.
    pub fn all_clash(&self) -> bool {
        self.names.len() == self.total
    }

    /// Tells whether Paste with an option does nothing: Skip when all items clash.
    ///
    /// @param choice the option.
    /// @return true when nothing would be pasted.
    pub fn pastes_nothing(&self, choice: ClashChoice) -> bool {
        choice == ClashChoice::Skip && self.all_clash()
    }

    /// The dialog title: "2 items already exist", or "index.php already exists".
    ///
    /// @return the title.
    pub fn title(&self) -> String {
        match self.names.as_slice() {
            [one] => format!("{one} already exists"),
            many => format!("{} items already exist", group_thousands(many.len())),
        }
    }

    /// The sentence above the names.
    ///
    /// @return "These items are already in the folder:" (or the one-item form).
    pub fn intro(&self) -> &'static str {
        if self.names.len() == 1 {
            "This item is already in the folder:"
        } else {
            "These items are already in the folder:"
        }
    }

    /// The clashing names, at most five, then "and n more".
    ///
    /// @return the lines of the names box.
    pub fn shown_names(&self) -> Vec<String> {
        let mut lines: Vec<String> = self.names.iter().take(SHOWN).cloned().collect();
        if self.names.len() > SHOWN {
            lines.push(format!(
                "and {} more",
                group_thousands(self.names.len() - SHOWN)
            ));
        }
        lines
    }

    /// What the Keep both option says in grey: "(paste them as index (1).php, robots (1).txt)".
    ///
    /// @return the text after "Keep both".
    pub fn keep_both_note(&self) -> String {
        let mut shown: Vec<String> = self
            .pasted_as
            .iter()
            .take(SHOWN_AS)
            .map(|(_, pasted)| pasted.clone())
            .collect();
        if self.pasted_as.len() > SHOWN_AS {
            shown.push("…".to_owned());
        }
        let pronoun = if self.names.len() == 1 { "it" } else { "them" };
        format!("(paste {pronoun} as {})", shown.join(", "))
    }

    /// What the Skip option says in grey: "(paste the other item only)", or nothing when all
    /// items clash.
    ///
    /// @return the text after "Skip them", or None.
    pub fn skip_note(&self) -> Option<String> {
        if self.all_clash() {
            return None;
        }
        let others = self.total - self.names.len();
        Some(if others == 1 {
            "(paste the other item only)".to_owned()
        } else {
            format!("(paste the other {} items only)", group_thousands(others))
        })
    }
}

/// Draws the dialog. Paste is the default: Enter gives it; Escape cancels.
///
/// @param ctx the egui context.
/// @param id the dialog id.
/// @param state the question; the chosen option is kept in it.
/// @return what the user did.
pub fn show(ctx: &egui::Context, id: egui::Id, state: &mut PasteClash) -> Outcome {
    let theme = theme();
    let mut outcome = Outcome::Open;
    let title = state.title();
    let folder = state.to.text();
    let subtitle = [
        ("in ", theme.body(13.0), theme.muted),
        (folder.as_str(), theme.mono(12.0), theme.muted),
    ];
    let head = Head {
        badge: Badge::Icon(Icon::Paste, theme.primary, theme.primary_tint),
        title: &title,
        subtitle: &subtitle,
    };
    let intro = state.intro();
    let names = state.shown_names().join("\n");
    let keep_note = state.keep_both_note();
    let skip_note = state.skip_note();
    let choice = std::cell::Cell::new(state.choice);
    let escape = dialog::show(
        ctx,
        id,
        460.0,
        &head,
        |ui| {
            pen::wrapped(ui, intro, theme.body(13.0), theme.ink);
            pen::code_box(ui, &names);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                let keep = [
                    ("Keep both ", theme.body(13.0), theme.ink),
                    (keep_note.as_str(), theme.body(13.0), theme.muted),
                ];
                if pen::radio(ui, choice.get() == ClashChoice::KeepBoth, &keep).clicked() {
                    choice.set(ClashChoice::KeepBoth);
                }
                let skip = [
                    ("Skip them", theme.body(13.0), theme.ink),
                    (
                        if skip_note.is_some() { " " } else { "" },
                        theme.body(13.0),
                        theme.ink,
                    ),
                    (
                        skip_note.as_deref().unwrap_or(""),
                        theme.body(13.0),
                        theme.muted,
                    ),
                ];
                if pen::radio(ui, choice.get() == ClashChoice::Skip, &skip).clicked() {
                    choice.set(ClashChoice::Skip);
                }
            });
            pen::wrapped(
                ui,
                "Paste never replaces a file or folder. To replace them, delete them first.",
                theme.body(12.0),
                theme.muted,
            );
        },
        |ui| {
            dialog::right_side(ui, |ui| {
                if Button::primary("Paste").show(ui).clicked() {
                    outcome = Outcome::Paste(choice.get());
                }
                if Button::new("Cancel").show(ui).clicked() {
                    outcome = Outcome::Cancelled;
                }
            });
        },
    );
    let choice = choice.get();
    state.choice = choice;
    if ctx.input(|input| input.key_pressed(Key::Enter)) {
        outcome = Outcome::Paste(choice);
    }
    if escape {
        outcome = Outcome::Cancelled;
    }
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sftp::clipboard::Origin;
    use penssh_core::paste::PasteItems;

    fn clash(names: &[&str], existing: &[&str]) -> Option<PasteClash> {
        let content = ClipContent {
            items: PasteItems::Remote {
                folder: Folder::remote(vec!["shop".to_owned()]),
                names: names.iter().map(|name| (*name).to_owned()).collect(),
            },
            cut: false,
            origin: Origin {
                window: Some(1),
                server: "a@b:22".to_owned(),
                host: "b".to_owned(),
            },
        };
        let existing: Vec<String> = existing.iter().map(|name| (*name).to_owned()).collect();
        PasteClash::new(
            Side::Remote,
            Folder::remote(vec!["backup".to_owned()]),
            content,
            &existing,
        )
    }

    #[test]
    fn no_question_without_a_clashing_name() {
        assert!(clash(&["a.php"], &["b.php"]).is_none());
    }

    #[test]
    fn the_texts_follow_the_number_of_clashing_names() {
        let two = clash(
            &["index.php", "robots.txt", "a.css"],
            &["index.php", "robots.txt"],
        )
        .expect("two clash");
        assert_eq!(two.title(), "2 items already exist");
        assert_eq!(
            two.keep_both_note(),
            "(paste them as index (1).php, robots (1).txt)"
        );
        assert_eq!(
            two.skip_note().as_deref(),
            Some("(paste the other item only)")
        );
        assert!(!two.pastes_nothing(ClashChoice::Skip));
        let one = clash(&["index.php"], &["index.php"]).expect("one clashes");
        assert_eq!(one.title(), "index.php already exists");
        assert_eq!(one.intro(), "This item is already in the folder:");
        assert!(one.all_clash());
        assert_eq!(one.skip_note(), None, "all clash: Skip says no more");
        assert!(one.pastes_nothing(ClashChoice::Skip));
        assert!(!one.pastes_nothing(ClashChoice::KeepBoth));
    }

    #[test]
    fn at_most_five_names_are_listed() {
        let names: Vec<String> = (0..8).map(|index| format!("f{index}")).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let many = clash(&refs, &refs).expect("all clash");
        let shown = many.shown_names();
        assert_eq!(shown.len(), 6);
        assert_eq!(shown[5], "and 3 more");
    }
}
