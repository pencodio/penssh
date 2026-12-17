// Design screens: 1.1j (the right-click menu of a profile row), 1.2c (Delete… opens it).

//! The right-click menu of a profile row of the Hosts page: its lines and what each one does.
//! The `~/.ssh/config` card has no such menu. Docs/spec.md, "Right-click menu of a profile row".

use eframe::egui::{self, Pos2};
use penssh_core::other_programs::generated_config;
use penssh_core::profiles::ProfileFields;

use super::super::{Banner, MainAction, MainDialog, MainWindow, OpenList, ProfileDialog};
use crate::ui::icons::Icon;
use crate::ui::menu::{Menu, MenuItem};

/// What a line of the profile row menu does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in super::super) enum ProfileMenuAction {
    /// A separator line.
    Separator,
    Terminal,
    Sftp,
    Edit,
    Duplicate,
    MoveUp,
    MoveDown,
    CopySshCommand,
    CopyAddress,
    Delete,
}

/// The open profile row menu: the profile it is for and what each of its lines does.
#[derive(Debug, Clone)]
pub(in super::super) struct ProfileMenu {
    /// The profile's id (the list may change while the menu is open).
    pub id: String,
    pub actions: Vec<ProfileMenuAction>,
}

/// The tooltip of Move up and Move down while the host search has text.
const MOVE_SEARCH_TOOLTIP: &str = "Clear the search to move profiles: it shows only some of them.";

/// The width of the menu.
const MENU_WIDTH: f32 = 220.0;

impl MainWindow {
    /// Opens the right-click menu of a profile row and selects the row.
    ///
    /// @param frame the number of the frame the click came in (the click does not close the menu).
    /// @param index the profile's place in the list.
    /// @param pos where the click was.
    pub(in super::super) fn open_profile_menu(&mut self, frame: u64, index: usize, pos: Pos2) {
        let Some(profile) = self.store.profiles().get(index) else {
            return;
        };
        let id = profile.id.clone();
        // Copy ssh command is off, with the reason, for a profile the generated config leaves out.
        let ssh_off = generated_config::config_alias(self.store.profiles(), &id).err();
        let ssh_line = MenuItem::new("Copy ssh command", "", None)
            .off_when(ssh_off.is_some(), ssh_off.unwrap_or(""));
        // Moving changes the saved order, so it needs the whole list on screen.
        let index = self
            .store
            .profiles()
            .iter()
            .position(|profile| profile.id == id)
            .unwrap_or(0);
        let searching = !self.search.trim().is_empty();
        let move_off = |blocked: bool| -> (bool, &'static str) {
            if searching {
                (true, MOVE_SEARCH_TOOLTIP)
            } else {
                (blocked, "")
            }
        };
        let (up_off, up_tip) = move_off(index == 0);
        let (down_off, down_tip) = move_off(index + 1 >= self.store.profiles().len());
        let lines = [
            (
                MenuItem::new("Open terminal", "", Some(Icon::Terminal)),
                ProfileMenuAction::Terminal,
            ),
            (
                MenuItem::new("Open SFTP", "", Some(Icon::Folder)),
                ProfileMenuAction::Sftp,
            ),
            (MenuItem::separator(), ProfileMenuAction::Separator),
            (MenuItem::new("Edit…", "", None), ProfileMenuAction::Edit),
            (
                MenuItem::new("Duplicate", "", Some(Icon::Copy)),
                ProfileMenuAction::Duplicate,
            ),
            (MenuItem::separator(), ProfileMenuAction::Separator),
            (
                MenuItem::new("Move up", "", None).off_when(up_off, up_tip),
                ProfileMenuAction::MoveUp,
            ),
            (
                MenuItem::new("Move down", "", None).off_when(down_off, down_tip),
                ProfileMenuAction::MoveDown,
            ),
            (MenuItem::separator(), ProfileMenuAction::Separator),
            (ssh_line, ProfileMenuAction::CopySshCommand),
            (
                MenuItem::new("Copy address", "", None),
                ProfileMenuAction::CopyAddress,
            ),
            (MenuItem::separator(), ProfileMenuAction::Separator),
            (
                MenuItem {
                    danger: true,
                    ..MenuItem::new("Delete…", "", Some(Icon::Trash))
                },
                ProfileMenuAction::Delete,
            ),
        ];
        let (items, actions): (Vec<MenuItem>, Vec<ProfileMenuAction>) = lines.into_iter().unzip();
        self.selected = Some(id.clone());
        self.profile_menu = Some(ProfileMenu { id, actions });
        self.menu = Some((
            OpenList::ProfileRow,
            Menu {
                pos,
                width: MENU_WIDTH,
                items,
                opened_at: frame,
                scrolling_lines: 0,
            },
        ));
    }

    /// Carries out a chosen line of the profile row menu.
    ///
    /// @param ctx the egui context, for the clipboard.
    /// @param line the chosen line's place in the menu.
    /// @return an SFTP window to open, if one was asked for.
    pub(in super::super) fn run_profile_menu(
        &mut self,
        ctx: &egui::Context,
        line: usize,
    ) -> Option<MainAction> {
        let menu = self.profile_menu.take()?;
        let action = *menu.actions.get(line)?;
        let index = self
            .store
            .profiles()
            .iter()
            .position(|profile| profile.id == menu.id)?;
        match action {
            ProfileMenuAction::Separator => {}
            ProfileMenuAction::Terminal => self.profile_terminal(index),
            ProfileMenuAction::Sftp => return self.profile_sftp(index),
            ProfileMenuAction::Edit => self.open_edit_profile(index),
            ProfileMenuAction::Duplicate => self.open_duplicate_profile(index),
            ProfileMenuAction::CopySshCommand => {
                if let Ok(alias) = generated_config::config_alias(self.store.profiles(), &menu.id) {
                    ctx.copy_text(format!("ssh {alias}"));
                }
            }
            ProfileMenuAction::CopyAddress => {
                if let Some(profile) = self.store.profiles().get(index) {
                    ctx.copy_text(profile.address());
                }
            }
            ProfileMenuAction::MoveUp => self.move_profile(&menu.id, -1),
            ProfileMenuAction::MoveDown => self.move_profile(&menu.id, 1),
            ProfileMenuAction::Delete => self.open_delete_profile(index),
        }
        None
    }

    /// Moves a profile one place in the saved order; the row stays selected. Does nothing while
    /// the search has text (the list shown is filtered) or at the end of the list.
    ///
    /// @param id the profile's id.
    /// @param offset -1 for up, 1 for down.
    fn move_profile(&mut self, id: &str, offset: isize) {
        if !self.search.trim().is_empty() {
            return;
        }
        match self.store.move_profile(id, offset) {
            Ok(_) => self.selected = Some(id.to_owned()),
            Err(error) => {
                self.banner = Some(Banner {
                    title: "The profile was not moved.".to_owned(),
                    detail: error.to_string(),
                });
            }
        }
    }

    /// Opens the New profile dialog filled with a copy of a profile; nothing is saved until Save.
    ///
    /// @param index the profile's place in the list.
    fn open_duplicate_profile(&mut self, index: usize) {
        let Some(profile) = self.store.profiles().get(index) else {
            return;
        };
        let fields = ProfileFields::duplicate_of(profile, self.store.profiles());
        let key_file = fields.key_file.clone();
        self.profile = ProfileDialog {
            editing: None,
            fields,
            ..ProfileDialog::default()
        };
        self.open_key_box(&key_file);
        self.open_dialog(MainDialog::Profile);
    }

    /// Opens the Delete profile confirmation for a profile, without Edit profile under it.
    ///
    /// @param index the profile's place in the list.
    fn open_delete_profile(&mut self, index: usize) {
        let Some(profile) = self.store.profiles().get(index) else {
            return;
        };
        self.profile = ProfileDialog {
            editing: Some(profile.id.clone()),
            fields: ProfileFields::from_profile(profile),
            delete_only: true,
            ..ProfileDialog::default()
        };
        self.open_dialog(MainDialog::DeleteProfile);
    }
}
