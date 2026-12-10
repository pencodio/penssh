// Design screens: 1.2 (Key set), 1.2b (no key, marked), 1.2e (No key yet, Import key…), 1.2f
// (locked key with a saved passphrase, Forget).

//! The Key field of the profile dialog (Login with Key). Core reads the key file off the UI
//! thread (`penssh_core::agent::key_info`); this file keeps what it found, starts the file
//! picker and the reads on threads of their own, and draws the box under the Login with row.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};

use eframe::egui::{self, Pos2, Rect, Sense, Ui, Vec2};
use penssh_core::agent::key_info::{self, KeyInfo};

use super::{MainWindow, Source};
use crate::ui::icons::Icon;
use crate::ui::pen::{self, Button, ButtonSize, ChipKind};
use crate::ui::theme::theme;

/// How tall the box is without a key (screen 1.2e).
const EMPTY_BOX_HEIGHT: f32 = 36.0;

/// How tall the box is with a key (screens 1.2, 1.2f).
const KEY_BOX_HEIGHT: f32 = 52.0;

/// The title of the file picker.
const PICKER_TITLE: &str = "Choose the key file";

/// What a thread of the Key field found out.
enum KeyEvent {
    /// A key file was read: when the dialog opened (`picked` false), or after Import key… and
    /// Change… (`picked` true).
    Read {
        /// The dialog this belongs to; an answer for an older dialog or key is dropped.
        generation: u64,
        /// The key file as the profile stores it: `~/.ssh/servers_ed25519`.
        key_file: String,
        /// The key's details, or the red line for the box.
        result: Result<KeyInfo, String>,
        picked: bool,
    },
    /// The file picker closed without a file.
    PickCancelled { generation: u64 },
    /// Forget finished: the message when Credential Manager refused.
    Forgot {
        generation: u64,
        result: Result<(), String>,
    },
}

/// What the Key field knows about the profile's key file, and the threads that find it out.
pub struct KeyBox {
    /// Details of the key in `shown_for`, once read.
    pub info: Option<KeyInfo>,
    /// The `key_file` text that `info` belongs to.
    shown_for: String,
    /// The red line under the box: a refused file, or a file that could not be read.
    pub message: Option<String>,
    /// The file picker is open.
    picking: bool,
    /// Counts the dialogs, so answers for an earlier one are dropped.
    generation: u64,
    sender: Sender<KeyEvent>,
    events: Receiver<KeyEvent>,
    /// Ask Credential Manager (false for fixtures, which never touch it).
    real: bool,
    /// How many key file reads are running, so the window redraws until they answer.
    reading: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    /// How often Import key… / Change… was clicked while showing fixtures (for tests).
    pub picks: usize,
    /// The fingerprints Forget was asked for while showing fixtures (for tests).
    pub forgotten: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
}

impl KeyBox {
    /// An empty Key field.
    ///
    /// @param real true when keys, the picker and Credential Manager are really used; false for
    ///   fixtures.
    /// @return the state.
    pub fn new(real: bool) -> KeyBox {
        let (sender, events) = mpsc::channel();
        KeyBox {
            info: None,
            shown_for: String::new(),
            message: None,
            picking: false,
            generation: 0,
            sender,
            events,
            real,
            reading: std::sync::Arc::default(),
            picks: 0,
            forgotten: std::sync::Arc::default(),
        }
    }

    /// Starts again for a dialog that opens: forgets the old key and reads the new one off the
    /// UI thread.
    ///
    /// @param key_file the profile's key file as stored; empty for none.
    /// @param file the same as a full path.
    pub fn open(&mut self, key_file: &str, file: PathBuf) {
        self.generation += 1;
        self.info = None;
        self.shown_for = key_file.to_owned();
        self.message = None;
        self.picking = false;
        if key_file.trim().is_empty() {
            return;
        }
        if !self.real {
            self.info = penssh_core::fixtures::key_info(key_file);
            return;
        }
        self.read(key_file.to_owned(), file, false);
    }

    /// Reads a key file on a thread of its own.
    ///
    /// @param key_file the text to store for it.
    /// @param file the full path.
    /// @param picked true when the user just chose this file.
    fn read(&self, key_file: String, file: PathBuf, picked: bool) {
        let sender = self.sender.clone();
        let generation = self.generation;
        let real = self.real;
        let reading = std::sync::Arc::clone(&self.reading);
        reading.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        std::thread::spawn(move || {
            let result = read_key_info(&file, real);
            // The dialog may be gone: nobody needs the answer then.
            let _ = sender.send(KeyEvent::Read {
                generation,
                key_file,
                result,
                picked,
            });
            reading.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
        });
    }

    /// Import key… and Change…: opens the file picker on a thread of its own, then checks the
    /// file there. Fixtures only count the click.
    ///
    /// @param folder where the picker starts (`~/.ssh`); used when it exists.
    pub fn pick(&mut self, folder: Option<PathBuf>) {
        if !self.real {
            self.picks += 1;
            return;
        }
        if self.picking {
            return;
        }
        self.picking = true;
        let sender = self.sender.clone();
        let generation = self.generation;
        std::thread::spawn(move || {
            let mut picker = rfd::FileDialog::new().set_title(PICKER_TITLE);
            // Whether the folder exists is asked here, not on the UI thread.
            if let Some(folder) = folder.filter(|dir| dir.is_dir()) {
                picker = picker.set_directory(folder);
            }
            let Some(file) = picker.pick_file() else {
                let _ = sender.send(KeyEvent::PickCancelled { generation });
                return;
            };
            let home = penssh_core::paths::home_dir();
            let key_file = penssh_core::paths::contract_tilde(&file, home.as_deref());
            let result = read_key_info(&file, true);
            let _ = sender.send(KeyEvent::Read {
                generation,
                key_file,
                result,
                picked: true,
            });
        });
    }

    /// A file chosen in the picker is checked like one from the real picker (tests use it in
    /// place of the picker).
    ///
    /// @param file the chosen file.
    #[cfg(test)]
    pub fn choose(&self, file: &Path) {
        let home = penssh_core::paths::home_dir();
        let key_file = penssh_core::paths::contract_tilde(file, home.as_deref());
        self.read(key_file, file.to_path_buf(), true);
    }

    /// Forget: deletes the key's saved passphrase from Credential Manager on a thread of its
    /// own. The box shows it gone at once; a refusal puts it back.
    pub fn forget(&mut self) {
        let Some(info) = self.info.as_mut() else {
            return;
        };
        info.passphrase_saved = false;
        let Some(fingerprint) = info.fingerprint.clone() else {
            return;
        };
        let sender = self.sender.clone();
        let generation = self.generation;
        let real = self.real;
        let forgotten = std::sync::Arc::clone(&self.forgotten);
        std::thread::spawn(move || {
            let result = if real {
                key_info::forget_passphrase(&fingerprint)
            } else {
                // Fixtures never touch Credential Manager; they only note the call.
                if let Ok(mut calls) = forgotten.lock() {
                    calls.push(fingerprint);
                }
                Ok(())
            };
            let _ = sender.send(KeyEvent::Forgot { generation, result });
        });
    }

    /// Takes the answers of the threads. A good pick or read sets the details; a refused pick
    /// keeps the old key and sets the red line.
    ///
    /// @return what the dialog has to change, and whether a thread is still working.
    pub fn poll(&mut self) -> KeyPoll {
        let mut poll = KeyPoll::default();
        while let Ok(event) = self.events.try_recv() {
            match event {
                KeyEvent::Read {
                    generation,
                    key_file,
                    result,
                    picked,
                } if generation == self.generation => {
                    self.picking = false;
                    self.finish_read(key_file, result, picked, &mut poll);
                }
                KeyEvent::PickCancelled { generation } if generation == self.generation => {
                    self.picking = false;
                }
                KeyEvent::Forgot {
                    generation,
                    result: Err(message),
                } if generation == self.generation => {
                    if let Some(info) = self.info.as_mut() {
                        info.passphrase_saved = true;
                    }
                    poll.forget_failure = Some(message);
                }
                _ => {}
            }
        }
        poll.working = self.picking || self.reading.load(std::sync::atomic::Ordering::Acquire) > 0;
        poll
    }

    /// Takes one read key file.
    ///
    /// @param key_file the text stored for it.
    /// @param result its details, or the red line.
    /// @param picked true when the user chose it.
    /// @param poll where to say what the dialog must change.
    fn finish_read(
        &mut self,
        key_file: String,
        result: Result<KeyInfo, String>,
        picked: bool,
        poll: &mut KeyPoll,
    ) {
        match result {
            Ok(info) => {
                self.message = None;
                if picked {
                    poll.chosen = Some(key_file.clone());
                    self.shown_for = key_file;
                } else if key_file != self.shown_for {
                    // The text changed while the file was read.
                    return;
                }
                self.info = Some(info);
            }
            Err(message) => {
                // A refused pick keeps the old key; a file that could not be read at open shows
                // its reason under the box.
                if picked || key_file == self.shown_for {
                    self.message = Some(message);
                }
            }
        }
    }
}

/// What `KeyBox::poll` found.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct KeyPoll {
    /// The user chose a good file: the new `key_file` text.
    pub chosen: Option<String>,
    /// Credential Manager refused to forget the passphrase: the message.
    pub forget_failure: Option<String>,
    /// A thread is still working.
    pub working: bool,
}

/// Reads what the box shows about a key file.
///
/// @param file the key file.
/// @param real true to ask Credential Manager whether the passphrase is saved.
/// @return the details or the red line.
fn read_key_info(file: &Path, real: bool) -> Result<KeyInfo, String> {
    if real {
        key_info::key_info(file)
    } else {
        key_info::key_info_with(file, &|_| false)
    }
}

/// What the Key field shows.
pub struct KeyFieldView<'a> {
    /// The profile's key file as stored; empty for none.
    pub key_file: &'a str,
    /// The details, once read.
    pub info: Option<&'a KeyInfo>,
    /// The key is unlocked in the agent.
    pub unlocked: bool,
    /// The red line under the box, if any.
    pub message: Option<&'a str>,
    /// What Save found wrong with the key: it marks the box red and replaces the hint.
    pub error: Option<&'a str>,
}

/// What the user did in the Key field.
#[derive(Debug, Default, Clone, Copy)]
pub struct KeyFieldEvents {
    /// Import key… or Change… was clicked.
    pub pick: bool,
    /// Forget was clicked.
    pub forget: bool,
}

/// Draws the Key box, the lines under it and the hint.
///
/// @param ui the field: the label is already drawn.
/// @param view what to show.
/// @return what the user clicked.
pub fn show(ui: &mut Ui, view: &KeyFieldView<'_>) -> KeyFieldEvents {
    let theme = theme();
    let mut events = KeyFieldEvents::default();
    let has_key = !view.key_file.trim().is_empty();
    let height = if has_key {
        KEY_BOX_HEIGHT
    } else {
        EMPTY_BOX_HEIGHT
    };
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::hover());
    ui.painter()
        .rect_filled(rect, theme.corner(theme.radius_input), theme.surface);
    if view.error.is_some() {
        ui.painter().rect_stroke(
            rect,
            theme.corner(theme.radius_input),
            egui::Stroke::new(theme.stroke_control, theme.error_dot),
            egui::StrokeKind::Inside,
        );
    } else if has_key {
        ui.painter().rect_stroke(
            rect,
            theme.corner(theme.radius_input),
            egui::Stroke::new(theme.stroke_line, theme.control),
            egui::StrokeKind::Inside,
        );
    } else {
        pen::paint_dashed_frame(ui, rect, 7.0, theme.control);
    }
    let icon_left = rect.left() + 12.0;
    Icon::Key.paint(
        ui,
        Rect::from_center_size(
            Pos2::new(icon_left + 8.0, rect.center().y),
            Vec2::splat(16.0),
        ),
        theme.muted,
    );
    let text_left = icon_left + 16.0 + 10.0;
    if has_key {
        events.pick = key_box_contents(ui, rect, text_left, view);
    } else {
        pen::paint_text(
            ui,
            Pos2::new(text_left, rect.center().y),
            "No key yet",
            theme.body(13.0),
            theme.muted,
        );
        let slot = Rect::from_min_max(
            Pos2::new(rect.left(), rect.top() + 3.0),
            Pos2::new(rect.right() - 4.0, rect.bottom() - 3.0),
        );
        pen::place(ui, slot, pen::row_from_right(), "key-import", |ui| {
            let button = Button::primary("Import key…")
                .icon(Icon::Import)
                .icon_size(14.0)
                .size(ButtonSize::Small);
            events.pick = button.show(ui).clicked();
        });
    }
    // Placing the chips and buttons moved the cursor up inside the box; put it under the box.
    ui.advance_cursor_after_rect(rect);
    events.forget = lines_under_box(ui, view, has_key);
    events
}

/// Draws the inside of the box of a key: name, chips, path and Change….
///
/// @param ui the field.
/// @param rect the box.
/// @param text_left where the name starts.
/// @param view what to show.
/// @return true when Change… was clicked.
fn key_box_contents(ui: &mut Ui, rect: Rect, text_left: f32, view: &KeyFieldView<'_>) -> bool {
    let theme = theme();
    let mut change = false;
    let slot = Rect::from_min_max(
        Pos2::new(rect.left(), rect.top()),
        Pos2::new(rect.right() - 8.0, rect.bottom()),
    );
    let button = Button::new("Change…").size(ButtonSize::Small);
    let button_left = rect.right() - 8.0 - button.width(ui);
    pen::place(ui, slot, pen::row_from_right(), "key-change", |ui| {
        change = button.show(ui).clicked();
    });
    let name = view
        .info
        .map_or_else(|| file_name(view.key_file), |info| info.name.clone());
    let first_line = rect.top() + 17.0;
    let name_rect = pen::paint_text(
        ui,
        Pos2::new(text_left, first_line),
        &name,
        theme.bold(13.0),
        theme.ink,
    );
    if let Some(info) = view.info {
        let chips = Rect::from_min_max(
            Pos2::new(name_rect.right() + 8.0, first_line - 11.0),
            Pos2::new(button_left - 10.0, first_line + 11.0),
        );
        pen::place(ui, chips, pen::row(), "key-chips", |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if let Some(type_label) = info.type_label.as_deref() {
                pen::chip(ui, None, type_label, ChipKind::Grey, 200.0);
            }
            if view.unlocked {
                pen::chip(ui, Some(Icon::Unlock), "Unlocked", ChipKind::Ok, 120.0);
            } else {
                pen::chip(ui, Some(Icon::Lock), "Locked", ChipKind::Grey, 120.0);
            }
        });
    }
    let path = pen::elided(
        ui,
        view.key_file,
        theme.mono(12.0),
        button_left - 10.0 - text_left,
    );
    ui.painter().galley(
        Pos2::new(text_left, rect.top() + 36.0 - path.size().y / 2.0),
        path,
        theme.muted,
    );
    change
}

/// Draws the lines under the box: warnings, the saved passphrase with Forget, then the red line
/// or the hint.
///
/// @param ui the field.
/// @param view what to show.
/// @param has_key true when the box shows a key.
/// @return true when Forget was clicked.
fn lines_under_box(ui: &mut Ui, view: &KeyFieldView<'_>, has_key: bool) -> bool {
    let theme = theme();
    let mut forget = false;
    ui.add_space(2.0);
    ui.spacing_mut().item_spacing.y = 4.0;
    if let Some(info) = view.info {
        for warning in &info.warnings {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                pen::icon(ui, Icon::Warn, 12.0, theme.warn);
                pen::text(ui, warning, theme.body(12.0), theme.warn_text);
            });
        }
        if info.passphrase_saved {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                pen::icon(ui, Icon::Lock, 12.0, theme.ok);
                pen::text(
                    ui,
                    "Passphrase saved in Windows Credential Manager",
                    theme.body(12.0),
                    theme.ink,
                );
                ui.add_space(4.0);
                if Button::new("Forget")
                    .size(ButtonSize::Tiny)
                    .show(ui)
                    .clicked()
                {
                    forget = true;
                }
            });
        }
    }
    if let Some(message) = view.message.or(view.error) {
        pen::wrapped(ui, message, theme.body(12.0), theme.error_text);
    } else if !has_key {
        pen::wrapped(
            ui,
            "The private key file this server accepts. PenSSH keeps only its path.",
            theme.body(12.0),
            theme.muted,
        );
    }
    forget
}

/// The last part of a path written with `/` or `\`.
///
/// @param path the path.
/// @return the file name.
pub fn file_name(path: &str) -> String {
    path.rsplit(['/', '\\']).next().unwrap_or(path).to_owned()
}

impl MainWindow {
    /// Starts the Key field for a dialog that opens.
    ///
    /// @param key_file the profile's key file as stored; empty for none.
    pub(super) fn open_key_box(&mut self, key_file: &str) {
        let home = penssh_core::paths::home_dir();
        let file = penssh_core::paths::expand_tilde(key_file, home.as_deref());
        self.key_box.open(key_file, file);
    }

    /// Import key… and Change…: the picker opens in `~/.ssh`.
    pub(super) fn pick_key_file(&mut self) {
        let folder = match &self.source {
            Source::Fixtures => None,
            Source::Files { .. } => penssh_core::paths::ssh_dir(),
        };
        self.key_box.pick(folder);
    }

    /// Takes the answers of the Key field's threads: a good pick becomes the profile's key,
    /// a refused Forget shows in the banner.
    ///
    /// @param ctx the egui context, redrawn while a thread works.
    pub(super) fn follow_key_box(&mut self, ctx: &egui::Context) {
        let poll = self.key_box.poll();
        if let Some(key_file) = poll.chosen {
            self.profile.fields.key_file = key_file;
            self.profile.errors.key_file = None;
        }
        if let Some(message) = poll.forget_failure {
            self.banner = Some(super::Banner {
                title: message,
                detail: String::new(),
            });
        }
        if poll.working {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }

    /// Tells whether the profile dialog's key is unlocked in the agent.
    ///
    /// @return true when a key with its fingerprint (or its file) is unlocked.
    pub fn dialog_key_unlocked(&self) -> bool {
        let key_file = self.profile.fields.key_file.trim();
        if key_file.is_empty() {
            return false;
        }
        let home = penssh_core::paths::home_dir();
        let file = penssh_core::paths::expand_tilde(key_file, home.as_deref());
        let fingerprint = self
            .key_box
            .info
            .as_ref()
            .and_then(|info| info.fingerprint.as_deref());
        self.agent_view.is_unlocked(fingerprint, &file)
    }
}
