// Design screens: 1.7, 1.7c, 1.7d, 1.7e, 1.7f, 1.7g (Settings dialog and its Other programs section, in
// settings_programs.rs); its drop-down lists look like 2.6c.

//! The Settings dialog of the main window: the lock time of unlocked keys, the default
//! terminal and the section Other programs. The values are saved by core's `SettingsWriter` on a
//! thread of its own; this file draws the dialog, hands the change over and waits for the answer
//! without blocking the UI.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use eframe::egui;
use penssh_core::agent::{AgentCommand, LockAfter};
use penssh_core::other_programs::settings_rows::RowsCommand;
#[cfg(any(test, feature = "design-preview"))]
use penssh_core::other_programs::settings_rows::{
    IncludeRow, PathRow, PathUnavailable, RowsView, SettingsRows, source_missing_text,
};
use penssh_core::settings::{SettingsChange, SettingsWriter};
use penssh_core::terminal::TerminalKind;
#[cfg(any(test, feature = "design-preview"))]
use std::path::PathBuf;

use super::settings_programs::{self, Confirm, SectionClicks};
use super::{MainDialog, MainWindow, OpenList, field};
use crate::ui::dialog::{self, Badge, Head};
use crate::ui::icons::Icon;
use crate::ui::menu::{Menu, MenuItem, dropdown_box};
use crate::ui::pen::{self, Button};
use crate::ui::theme::theme;

/// How often the window looks at a save that has not ended yet, in milliseconds.
const SAVE_CHECK_MILLISECONDS: u64 = 50;

/// The values the dialog shows, and how the last Save went.
#[derive(Debug, Clone)]
pub struct SettingsDialog {
    /// The lock time chosen in the list.
    pub lock_after: LockAfter,
    /// The terminal chosen in the list.
    pub terminal: TerminalKind,
    /// Why the last Save could not write the file, in red above the buttons.
    pub error: Option<String>,
    /// A Save was sent and its answer has not come yet.
    pub saving: bool,
    /// The confirmation open over the dialog (screens 1.7d and 1.7e).
    pub confirm: Option<Confirm>,
}

impl SettingsDialog {
    /// The dialog with the values in use now.
    ///
    /// @param lock_after the lock time in use.
    /// @param terminal the default terminal in use.
    /// @return the dialog state.
    pub fn new(lock_after: LockAfter, terminal: TerminalKind) -> SettingsDialog {
        SettingsDialog {
            lock_after,
            terminal,
            error: None,
            saving: false,
            confirm: None,
        }
    }
}

/// How a save ended, as far as the window knows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveProgress {
    /// The writer has not answered yet.
    Waiting,
    /// Every change sent is on disk (or there is nothing to write: fixtures).
    Saved,
    /// The file could not be read or written; the text says why.
    Failed(String),
}

/// Sends changes to the settings writer and tells when they are done.
pub struct SettingsSaver {
    /// None for fixtures, which write nothing.
    writer: Option<SettingsWriter>,
    /// How many changes were sent.
    sent: usize,
    /// How many saves the writer has finished; counted by the writer's notify call.
    done: Arc<AtomicUsize>,
}

impl SettingsSaver {
    /// A saver that writes nothing (fixtures).
    ///
    /// @return the saver; every save is done at once.
    pub fn none() -> SettingsSaver {
        SettingsSaver {
            writer: None,
            sent: 0,
            done: Arc::new(AtomicUsize::new(0)),
        }
    }

    /// A saver that writes `settings.toml` on a thread of its own.
    ///
    /// @param path the file: `%APPDATA%\penssh\settings.toml`.
    /// @param notify redraws the window after each save.
    /// @return the saver.
    pub fn start(path: std::path::PathBuf, notify: Arc<dyn Fn() + Send + Sync>) -> SettingsSaver {
        let done = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&done);
        let writer = SettingsWriter::start(
            path,
            Arc::new(move || {
                counter.fetch_add(1, Ordering::Release);
                notify();
            }),
        );
        SettingsSaver {
            writer: Some(writer),
            sent: 0,
            done,
        }
    }

    /// Sends a change to be saved.
    ///
    /// @param change what to change.
    pub fn save(&mut self, change: SettingsChange) {
        if let Some(writer) = self.writer.as_ref() {
            self.sent += 1;
            writer.save(change);
        }
    }

    /// Waits for the saves already sent and ends the writer's thread; later changes are not
    /// saved. Call it when the app ends.
    pub fn finish(&mut self) {
        // Dropping the writer waits for its thread.
        self.writer = None;
    }

    /// Counts a save that never finishes, to show the waiting state (tests).
    #[cfg(test)]
    pub fn pretend_pending(&mut self) {
        self.sent += 1;
    }

    /// Looks at the saves sent so far. Call it once a frame while waiting: a failure is
    /// reported once.
    ///
    /// @return the state of the saves.
    pub fn progress(&self) -> SaveProgress {
        let Some(writer) = self.writer.as_ref() else {
            return SaveProgress::Saved;
        };
        if self.done.load(Ordering::Acquire) < self.sent {
            return SaveProgress::Waiting;
        }
        match writer.take_error() {
            Some(message) => SaveProgress::Failed(message),
            None => SaveProgress::Saved,
        }
    }
}

impl MainWindow {
    /// Writes the settings changes still pending before the app ends.
    pub fn finish_settings(&mut self) {
        self.settings.finish();
    }

    /// Opens the Settings dialog (the gear button and File > Settings…) with the values in use.
    pub fn open_settings(&mut self) {
        self.settings_dialog =
            SettingsDialog::new(self.agent_view.lock_after, self.default_terminal);
        // Both rows of Other programs are looked at again each time Settings opens.
        self.programs.send_settings_rows(RowsCommand::Check);
        self.open_dialog(MainDialog::Settings);
    }

    /// Applies the dialog's values at once and sends them to be saved.
    fn save_settings(&mut self) {
        let chosen = self.settings_dialog.clone();
        self.agent
            .send(AgentCommand::SetLockAfter(chosen.lock_after));
        // A terminal found on PATH is only saved when the user chose another one.
        let save_terminal = self.terminal_saved || chosen.terminal != self.default_terminal;
        self.default_terminal = chosen.terminal;
        self.terminal_saved = save_terminal;
        self.settings.save(SettingsChange {
            lock_after: Some(chosen.lock_after),
            default_terminal: save_terminal.then_some(Some(chosen.terminal)),
        });
        self.settings_dialog.error = None;
        self.settings_dialog.saving = true;
    }

    /// Takes the answer of a Save: the dialog closes when the file was written, and stays open
    /// with the reason when it was not.
    ///
    /// @param ctx the egui context, redrawn while the answer is on the way.
    fn follow_settings_save(&mut self, ctx: &egui::Context) {
        if !self.settings_dialog.saving {
            return;
        }
        match self.settings.progress() {
            SaveProgress::Waiting => {
                ctx.request_repaint_after(std::time::Duration::from_millis(
                    SAVE_CHECK_MILLISECONDS,
                ));
            }
            SaveProgress::Saved => {
                self.settings_dialog.saving = false;
                self.dialog = None;
            }
            SaveProgress::Failed(message) => {
                self.settings_dialog.saving = false;
                self.settings_dialog.error = Some(message);
            }
        }
    }

    /// Draws the Settings dialog (screen 1.7).
    ///
    /// @param ctx the egui context.
    pub(super) fn settings_dialog(&mut self, ctx: &egui::Context) {
        let theme = theme();
        self.follow_settings_save(ctx);
        if self.dialog != Some(MainDialog::Settings) {
            return;
        }
        let rows = self.programs.settings_rows();
        self.close_done_confirm(&rows);
        let mut save = false;
        let mut close = false;
        let mut lock_box = None;
        let mut terminal_box = None;
        let state = &self.settings_dialog;
        let pipe_name = self.agent_view.pipe_name.clone();
        let covered = state.confirm.is_some();
        let mut section_clicks = SectionClicks::default();
        let head = Head {
            badge: Badge::Icon(Icon::Settings, theme.primary, theme.primary_tint),
            title: "Settings",
            subtitle: &[],
        };
        let escape = dialog::show(
            ctx,
            pen::id("settings-dialog"),
            560.0,
            &head,
            |ui| {
                let full = ui.available_width();
                field(ui, "Lock unlocked keys after", |ui| {
                    let response = dropdown_box(ui, full, 32.0, state.lock_after.label(), false);
                    if response.clicked() {
                        lock_box = Some(response.rect);
                    }
                    pen::wrapped(
                        ui,
                        "PenSSH asks for a key's passphrase the first time a terminal, SFTP window or \
                         other program uses it, then keeps the key in memory for this long. Closing \
                         PenSSH always locks every key.",
                        theme.body(12.0),
                        theme.muted,
                    );
                });
                field(ui, "Default terminal", |ui| {
                    let response = dropdown_box(ui, full, 32.0, state.terminal.label(), false);
                    if response.clicked() {
                        terminal_box = Some(response.rect);
                    }
                    pen::wrapped(
                        ui,
                        "For ~/.ssh/config hosts and profiles that do not choose a terminal.",
                        theme.body(12.0),
                        theme.muted,
                    );
                });
                field(ui, "Other programs", |ui| {
                    section_clicks = settings_programs::section(ui, &rows, covered);
                });
                pen::note(
                    ui,
                    Some((Icon::Info, theme.muted)),
                    theme.subtle,
                    None,
                    |ui| {
                        pen::spans(
                            ui,
                            &[
                                (
                                    "Unlocked keys stay in PenSSH's memory only. Terminals PenSSH opens use a pipe of their own; other programs use ",
                                    theme.body(12.0),
                                    theme.ink2,
                                ),
                                (&pipe_name, theme.mono(12.0), theme.ink2),
                                (
                                    ", open to your Windows account only, and ask first.",
                                    theme.body(12.0),
                                    theme.ink2,
                                ),
                            ],
                        );
                    },
                );
                if let Some(error) = state.error.as_deref() {
                    pen::wrapped(ui, error, theme.body(12.0), theme.error_text);
                }
            },
            |ui| {
                dialog::right_side(ui, |ui| {
                    if Button::primary("Save")
                        .enabled(!state.saving)
                        .show(ui)
                        .clicked()
                    {
                        save = true;
                    }
                    if Button::new("Cancel")
                        .enabled(!state.saving)
                        .show(ui)
                        .clicked()
                    {
                        close = true;
                    }
                });
            },
        );
        if let Some(rect) = lock_box {
            let chosen = self.settings_dialog.lock_after;
            let items = LockAfter::ALL
                .iter()
                .map(|choice| MenuItem {
                    checked: *choice == chosen,
                    ..MenuItem::new(choice.label(), "", None)
                })
                .collect();
            self.open_list(ctx, OpenList::LockAfter, rect, items);
        }
        if let Some(rect) = terminal_box {
            let chosen = self.settings_dialog.terminal;
            let items = TerminalKind::ALL
                .iter()
                .map(|kind| MenuItem {
                    checked: *kind == chosen,
                    ..MenuItem::new(kind.label(), "", None)
                })
                .collect();
            self.open_list(ctx, OpenList::SettingsTerminal, rect, items);
        }
        if save {
            self.save_settings();
        }
        self.act_on_section(section_clicks);
        self.show_confirm(ctx, &rows);
        // Escape closes a confirmation first; it closes Settings only when none is open.
        if close || (escape && !covered && self.menu.is_none() && !self.settings_dialog.saving) {
            self.dialog = None;
        }
    }

    /// Opens a drop-down list under a box.
    ///
    /// @param ctx the egui context.
    /// @param list which list it is.
    /// @param rect the box the list opens under.
    /// @param items the lines.
    pub(super) fn open_list(
        &mut self,
        ctx: &egui::Context,
        list: OpenList,
        rect: egui::Rect,
        items: Vec<MenuItem>,
    ) {
        self.menu = Some((
            list,
            Menu::new(
                ctx,
                egui::Pos2::new(rect.left(), rect.bottom() + 4.0),
                rect.width(),
                items,
            ),
        ));
    }
}

#[cfg(any(test, feature = "design-preview"))]
impl MainWindow {
    /// Puts the window in the state of a Settings screen, with fixed rows.
    ///
    /// @param screen the screen number: 1.7, 1.7c, 1.7d, 1.7e, 1.7f or 1.7g.
    pub fn show_settings_screen(&mut self, screen: &str) {
        let mut view = RowsView {
            include: IncludeRow::NotSetUp { file_exists: true },
            path: PathRow::NotOnPath,
            busy: None,
            error: None,
            ssh_config_file: Some(PathBuf::from(r"C:\Users\dev\.ssh\config")),
            include_lines: Some([
                "# PenSSH profiles. Run \"penssh --help\" to learn more.".to_owned(),
                "Include \"~/AppData/Local/penssh/ssh_config\"".to_owned(),
            ]),
            copy_folder: Some(PathBuf::from(r"C:\Users\dev\AppData\Local\penssh\cli")),
            command_problem: None,
            old_copy_left: false,
            old_path_folders: Vec::new(),
        };
        match screen {
            "1.7c" => {
                view.include = IncludeRow::SetUp;
                view.path = PathRow::OnPath;
            }
            "1.7e" => {
                view.old_path_folders = vec![PathBuf::from(r"C:\Users\dev\Apps\PenSSH\cli")];
            }
            "1.7g" => {
                view.include = IncludeRow::SetUp;
                view.path = PathRow::OnPath;
                view.command_problem = Some(source_missing_text("penssh-cli.exe"));
            }
            "1.7f" => {
                view.path = PathRow::NotAvailable(PathUnavailable::DebugBuild);
                view.copy_folder = None;
            }
            _ => {}
        }
        self.open_settings();
        self.programs.set_settings_rows(SettingsRows::fixed(view));
        match screen {
            "1.7d" => self.settings_dialog.confirm = Some(Confirm::AddInclude),
            "1.7e" => self.settings_dialog.confirm = Some(Confirm::AddToPath),
            _ => {}
        }
    }

    /// Hands over fixed rows (tests).
    ///
    /// @param rows the rows.
    #[cfg(test)]
    pub fn set_settings_rows(&mut self, rows: SettingsRows) {
        self.programs.set_settings_rows(rows);
    }

    /// What the fixed rows show now (tests).
    ///
    /// @return the view.
    #[cfg(test)]
    pub fn settings_view(&self) -> RowsView {
        self.programs.settings_rows()
    }

    /// The commands the fixed rows got (tests).
    ///
    /// @return the commands in order.
    #[cfg(test)]
    pub fn settings_rows_sent(&self) -> &[RowsCommand] {
        self.programs.settings_rows_sent()
    }

    /// The confirmation open over Settings (tests).
    ///
    /// @return the confirmation, if any.
    #[cfg(test)]
    pub fn settings_confirm(&self) -> Option<Confirm> {
        self.settings_dialog.confirm
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use penssh_core::agent::LockAfter;
    use penssh_core::settings::{SettingsChange, read};

    use super::SettingsSaver;

    #[test]
    fn finishing_the_saver_writes_the_changes_already_sent() {
        let folder = std::env::temp_dir().join(format!(
            "penssh-app-settings-test-{}",
            penssh_core::profiles::new_id(&[])
        ));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("settings.toml");
        // Each save takes a while, as on a slow disk.
        let notify = Arc::new(|| std::thread::sleep(std::time::Duration::from_millis(200)));
        let mut saver = SettingsSaver::start(path.clone(), notify);
        for lock_after in [LockAfter::Minutes15, LockAfter::Hours4] {
            saver.save(SettingsChange {
                lock_after: Some(lock_after),
                default_terminal: None,
            });
        }
        // The app ends right away.
        saver.finish();
        assert_eq!(read(Some(&path)).lock_after, Some(LockAfter::Hours4));
        let _ = std::fs::remove_dir_all(&folder);
    }
}
