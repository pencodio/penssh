// Design screens: 1.5, 2.2, 2.2b, 2.7, 2.7b, 2.8, 2.10, 2.12, 2.12b.

//! The dialogs of the SFTP window: Delete, rename and new folder, Permissions, the file-exists
//! and edit-changed questions and the busy-close question. The host key questions and the
//! password prompt are in `connect_dialogs.rs`.

use penssh_core::delete;

use super::{
    Badge, BottomTab, BusyWindow, Button, ButtonKind, CloseAnswer, CloseBusyInfo, DeleteInfo,
    EditChangedInfo, EditChoice, EntryKind, FileExistsAnswer, Head, Icon, InputStyle, Key,
    NameDialog, NameTarget, PermissionsDialog, SftpCommand, SftpDialog, SftpWindow, Side, describe,
    dialog, egui, group_thousands, pane_view, pen, permissions_dialog, theme, transfer_dialogs,
};

impl SftpWindow {
    // ------------------------------------------------------------------ dialogs

    /// Shows the Delete dialog for the selection of a pane (screen 2.7).
    ///
    /// @param side the pane.
    pub(super) fn show_delete(&mut self, side: Side) {
        const SHOWN: usize = 5;
        if !self.pane_ready(side) {
            return;
        }
        let pane = self.pane(side);
        let entries = pane.selected_entries();
        let Some(first) = entries.first() else { return };
        let all_names: Vec<String> = entries.iter().map(|entry| entry.name.clone()).collect();
        let one = entries.len() == 1;
        let title = if one {
            format!("Delete {}?", first.name)
        } else {
            format!("Delete {}?", describe(&entries))
        };
        let mut names: Vec<String> = entries
            .iter()
            .take(SHOWN)
            .map(|entry| entry.name.clone())
            .collect();
        if entries.len() > SHOWN {
            names.push(format!(
                "and {} more",
                group_thousands(entries.len() - SHOWN)
            ));
        }
        let folder = pane.path_text();
        let (intro, note) = if side.is_local() {
            let (intro, back) = if one {
                ("This item goes to the Recycle Bin:", "it")
            } else {
                ("These items go to the Recycle Bin:", "them")
            };
            (
                intro,
                format!(
                    "From {folder}. You can get {back} back from the Recycle Bin. Remote files are deleted for good."
                ),
            )
        } else {
            let intro = if one {
                "This item is deleted from the server:"
            } else {
                "These items are deleted from the server:"
            };
            (
                intro,
                format!("From {folder}. Remote files cannot be restored after deleting."),
            )
        };
        let folders =
            !side.is_local() && entries.iter().any(|entry| entry.kind == EntryKind::Folder);
        let job = !side.is_local() && delete::needs_job(entries.iter().copied());
        let folder_value = pane.folder();
        self.delete = DeleteInfo {
            side,
            folder: folder_value,
            entries: all_names,
            title,
            intro: intro.to_owned(),
            names,
            note,
            folders,
            job,
        };
        self.dialog = Some(SftpDialog::Delete);
    }

    /// Shows the Rename dialog for the entry under the cursor, or the first selected one
    /// (screen 2.8).
    ///
    /// @param side the pane.
    pub(super) fn show_rename(&mut self, side: Side) {
        if !self.pane_ready(side) {
            return;
        }
        let pane = self.pane(side);
        let selected = pane.selected_entries();
        let under_cursor = pane
            .cursor
            .and_then(|row| pane.entry_at_row(row))
            .filter(|entry| selected.iter().any(|chosen| chosen.name == entry.name));
        let Some(entry) = under_cursor.or_else(|| selected.first().copied()) else {
            return;
        };
        let name = entry.name.clone();
        // The part before the extension starts selected; folders and dot files select it all.
        let stem = match name.rfind('.') {
            Some(dot) if dot > 0 && entry.kind == EntryKind::File => {
                name.get(..dot).map_or(0, |part| part.chars().count())
            }
            _ => name.chars().count(),
        };
        let folder_text = format!("in {}", pane.path_text());
        let folder = pane.folder();
        self.name = Some(NameDialog {
            target: NameTarget::Rename {
                side,
                old: name.clone(),
            },
            folder,
            heading: "Rename",
            action: "Rename",
            folder_text,
            text: name,
            error: String::new(),
            stem,
            fresh: true,
        });
        self.dialog = Some(SftpDialog::Name);
    }

    /// Shows the Permissions dialog for the selection of the remote pane (screens 2.12 and
    /// 2.12b). Nothing happens while the connection is down or another permissions change of
    /// this window runs.
    pub(super) fn show_permissions(&mut self) {
        if !self.pane_ready(Side::Remote) || self.snapshot.permissions.is_some() {
            return;
        }
        let pane = &self.remote;
        let entries = pane.selected_entries();
        let path = pane.path_text();
        let Some(dialog) = PermissionsDialog::new(pane.folder(), &path, &entries) else {
            return;
        };
        self.permissions = Some(dialog);
        self.dialog = Some(SftpDialog::Permissions);
    }

    /// Shows the New folder dialog.
    ///
    /// @param side the pane.
    pub(super) fn show_new_folder(&mut self, side: Side) {
        if !self.pane_ready(side) {
            return;
        }
        let folder_text = format!("in {}", self.pane(side).path_text());
        let folder = self.pane(side).folder();
        self.name = Some(NameDialog {
            target: NameTarget::NewFolder { side },
            folder,
            heading: "New folder",
            action: "Create",
            folder_text,
            text: String::new(),
            error: String::new(),
            stem: 0,
            fresh: true,
        });
        self.dialog = Some(SftpDialog::Name);
    }

    /// A dialog covers the open file-exists or changed-on-the-server question: it opens again
    /// after that dialog closes.
    pub(super) fn forget_covered_question(&mut self) {
        match self.dialog {
            Some(SftpDialog::FileExists) => self.asked_serial = None,
            Some(SftpDialog::EditChanged) => self.asked_edit_serial = None,
            _ => {}
        }
    }

    /// Draws the open dialog.
    ///
    /// @param ctx the egui context.
    pub(super) fn show_dialog(&mut self, ctx: &egui::Context) {
        self.follow_file_exists();
        self.follow_edit_changed();
        let Some(open) = self.dialog else { return };
        let id = pen::id(("sftp-dialog", self.title.as_str()));
        let close = match open {
            SftpDialog::Delete => self.delete_dialog(ctx, id),
            SftpDialog::Name => self.name_dialog(ctx, id),
            SftpDialog::Permissions => self.permissions_dialog(ctx, id),
            SftpDialog::Archive => self.archive_dialog(ctx, id),
            SftpDialog::PasteClash => self.paste_clash_dialog(ctx, id),
            SftpDialog::FileExists => self.file_exists_dialog(ctx, id),
            SftpDialog::EditChanged => self.edit_changed_dialog(ctx, id),
            SftpDialog::CloseBusy => self.close_busy_dialog(ctx, id),
            SftpDialog::DiscardRestored => self.discard_restored_dialog(ctx, id),
            SftpDialog::HostKeyNew => self.host_key_dialog(ctx, id),
            SftpDialog::HostKeyChanged => self.host_key_changed_dialog(ctx, id),
            SftpDialog::Password => self.password_dialog(ctx, id),
        };
        if close {
            self.dialog = None;
            self.name = None;
            self.permissions = None;
            self.archive = None;
            self.paste_clash = None;
            self.wipe_password();
            if open == SftpDialog::CloseBusy {
                // Cancel: a prompt the close dialog covered comes back.
                self.show_prompt_dialog();
            }
        }
    }

    /// Draws the Delete dialog (screen 2.7). Cancel is the default.
    ///
    /// @param ctx the egui context.
    /// @param id the dialog id.
    /// @return true when it closes.
    pub(super) fn delete_dialog(&mut self, ctx: &egui::Context, id: egui::Id) -> bool {
        let theme = theme();
        let mut confirmed = false;
        let mut cancelled = false;
        let info = self.delete.clone();
        let head = Head {
            badge: Badge::Icon(Icon::Trash, theme.error_dot, theme.error_box),
            title: &info.title,
            subtitle: &[],
        };
        let escape = dialog::show(
            ctx,
            id,
            420.0,
            &head,
            |ui| {
                pen::wrapped(ui, &info.intro, theme.body(13.0), theme.ink);
                pen::code_box(ui, &info.names.join("\n"));
                if info.folders {
                    pen::wrapped(ui, delete::FOLDERS_LINE, theme.body(12.0), theme.error_text);
                }
                pen::wrapped(ui, &info.note, theme.body(12.0), theme.muted);
            },
            |ui| {
                if Button::new("Delete")
                    .kind(ButtonKind::DangerSolid)
                    .show(ui)
                    .clicked()
                {
                    confirmed = true;
                }
                dialog::right_side(ui, |ui| {
                    let cancel = Button::primary("Cancel").show(ui);
                    if cancel.clicked() {
                        cancelled = true;
                    }
                });
            },
        );
        if ctx.input(|input| input.key_pressed(Key::Enter)) {
            cancelled = true;
        }
        if confirmed {
            self.handle.send(SftpCommand::Delete {
                side: info.side,
                folder: info.folder,
                names: info.entries,
            });
            if info.job {
                self.bottom_tab = BottomTab::Queue;
            }
            return true;
        }
        cancelled || escape
    }

    /// Draws the Permissions dialog (screens 2.12 and 2.12b) and sends the change.
    ///
    /// @param ctx the egui context.
    /// @param id the dialog id.
    /// @return true when it closes.
    pub(super) fn permissions_dialog(&mut self, ctx: &egui::Context, id: egui::Id) -> bool {
        let Some(dialog) = self.permissions.as_mut() else {
            return true;
        };
        match permissions_dialog::show(ctx, id, dialog) {
            permissions_dialog::Outcome::Open => false,
            permissions_dialog::Outcome::Cancelled => true,
            permissions_dialog::Outcome::Changed => {
                if let Some(command) = dialog.command() {
                    self.handle.send(command);
                }
                true
            }
        }
    }

    /// Draws the Rename / New folder dialog (screen 2.8).
    ///
    /// @param ctx the egui context.
    /// @param id the dialog id.
    /// @return true when it closes.
    pub(super) fn name_dialog(&mut self, ctx: &egui::Context, id: egui::Id) -> bool {
        let theme = theme();
        let Some(mut name) = self.name.take() else {
            return true;
        };
        let submit = std::cell::Cell::new(false);
        let mut cancelled = false;
        let subtitle = [(name.folder_text.as_str(), theme.body(13.0), theme.muted)];
        let head = Head {
            badge: Badge::None,
            title: name.heading,
            subtitle: &subtitle,
        };
        let fresh = std::mem::take(&mut name.fresh);
        let stem = name.stem;
        let escape = dialog::show(
            ctx,
            id,
            420.0,
            &head,
            |ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 5.0;
                    pen::field_label(ui, "New name");
                    let width = ui.available_width();
                    let response = pen::text_input(
                        ui,
                        "new-name",
                        &mut name.text,
                        "",
                        width,
                        InputStyle::default(),
                    );
                    if fresh {
                        response.request_focus();
                        pane_view::select_text(ui.ctx(), response.id, 0, stem);
                    }
                    if response.changed() {
                        name.error.clear();
                    }
                    if response.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter)) {
                        submit.set(true);
                    }
                    if !name.error.is_empty() {
                        pen::wrapped(ui, &name.error, theme.body(12.0), theme.error_text);
                    }
                });
            },
            |ui| {
                dialog::right_side(ui, |ui| {
                    if Button::primary(name.action).show(ui).clicked() {
                        submit.set(true);
                    }
                    if Button::new("Cancel").show(ui).clicked() {
                        cancelled = true;
                    }
                });
            },
        );
        if cancelled || escape {
            return true;
        }
        if submit.get() {
            let new = name.text.trim().to_owned();
            let (side, except) = match &name.target {
                NameTarget::Rename { side, old } => (*side, Some(old.clone())),
                NameTarget::NewFolder { side } => (*side, None),
            };
            if except.as_deref() == Some(new.as_str()) {
                return true;
            }
            match self.pane(side).check_name(&new, except.as_deref()) {
                Ok(()) => {
                    let folder = name.folder.clone();
                    let command = match except {
                        Some(from) => SftpCommand::Rename {
                            side,
                            folder,
                            from,
                            to: new,
                        },
                        None => SftpCommand::NewFolder {
                            side,
                            folder,
                            name: new,
                        },
                    };
                    self.handle.send(command);
                    return true;
                }
                Err(message) => {
                    name.error = message;
                    name.fresh = false;
                }
            }
        }
        self.name = Some(name);
        false
    }

    /// Opens the file-exists dialog for the question core shows, and closes it when the
    /// question went away (the row was cancelled). An answered question that core still shows
    /// does not open it again.
    pub(super) fn follow_file_exists(&mut self) {
        let serial = self
            .snapshot
            .file_exists
            .as_ref()
            .map(|question| question.serial);
        if self.dialog == Some(SftpDialog::FileExists)
            && (serial.is_none() || serial != self.asked_serial)
        {
            self.dialog = None;
        }
        if self.dialog.is_some() {
            return;
        }
        let Some(question) = self.snapshot.file_exists.as_ref() else {
            return;
        };
        if Some(question.serial) == self.asked_serial {
            return;
        }
        self.asked_serial = Some(question.serial);
        self.conflict_choice = question.suggested;
        self.conflict_same = question.others > 0;
        self.menu = None;
        self.dialog = Some(SftpDialog::FileExists);
    }

    /// Draws the file-exists dialog (screen 2.2) and sends its answer to core.
    ///
    /// @param ctx the egui context.
    /// @param id the dialog id.
    /// @return true when it closes.
    pub(super) fn file_exists_dialog(&mut self, ctx: &egui::Context, id: egui::Id) -> bool {
        let Some(question) = self.snapshot.file_exists.clone() else {
            return true;
        };
        let answer = transfer_dialogs::file_exists_dialog(
            ctx,
            id,
            &question,
            self.local.local_times,
            &mut self.conflict_choice,
            &mut self.conflict_same,
        );
        match answer {
            None => false,
            Some(FileExistsAnswer::Continue) => {
                self.handle.send(SftpCommand::AnswerFileExists {
                    serial: question.serial,
                    answer: self.conflict_choice,
                    same_for_others: self.conflict_same && question.others > 0,
                });
                true
            }
            Some(FileExistsAnswer::CancelRow) => {
                self.handle
                    .send(SftpCommand::CancelRow { row: question.row });
                true
            }
        }
    }

    /// Opens the changed-on-the-server dialog for the question core shows, and closes it when
    /// the question went away (the row was stopped). An answered question that core still
    /// shows does not open it again.
    pub(super) fn follow_edit_changed(&mut self) {
        let serial = self
            .snapshot
            .edit_changed
            .as_ref()
            .map(|question| question.serial);
        if self.dialog == Some(SftpDialog::EditChanged)
            && (serial.is_none() || serial != self.asked_edit_serial)
        {
            self.dialog = None;
        }
        if self.dialog.is_some() {
            return;
        }
        let Some(question) = self.snapshot.edit_changed.as_ref() else {
            return;
        };
        if Some(question.serial) == self.asked_edit_serial {
            return;
        }
        self.asked_edit_serial = Some(question.serial);
        self.edit_changed = EditChangedInfo::from_question(question, self.local.local_times);
        self.edit_choice = EditChoice::default();
        self.menu = None;
        self.dialog = Some(SftpDialog::EditChanged);
    }

    /// Draws the changed-on-the-server dialog (screen 2.2b) and sends its answer to core.
    ///
    /// @param ctx the egui context.
    /// @param id the dialog id.
    /// @return true when it closes.
    pub(super) fn edit_changed_dialog(&mut self, ctx: &egui::Context, id: egui::Id) -> bool {
        let answer = transfer_dialogs::edit_changed_dialog(
            ctx,
            id,
            &self.edit_changed,
            &mut self.edit_choice,
        );
        let Some(choice) = answer else {
            return false;
        };
        if let Some(serial) = self.asked_edit_serial {
            self.handle.send(SftpCommand::AnswerEditChanged {
                serial,
                answer: choice.answer(),
            });
        }
        true
    }

    /// Draws the dialog for closing with work left (screen 2.10). Close window lets the next
    /// close request through; Cancel keeps the window.
    ///
    /// @param ctx the egui context.
    /// @param id the dialog id.
    /// @return true when it closes.
    pub(super) fn close_busy_dialog(&mut self, ctx: &egui::Context, id: egui::Id) -> bool {
        match transfer_dialogs::close_busy_dialog(ctx, id, &self.close_busy) {
            Some(CloseAnswer::Close) => {
                self.close_confirmed = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                true
            }
            Some(CloseAnswer::Cancel) => true,
            None => false,
        }
    }

    /// Decides what to do with a request to close the window (the title bar x): closes it, or
    /// cancels the close and asks first when transfers are left or files are open for editing
    /// (screen 2.10).
    ///
    /// @param ctx the egui context of the window.
    /// @return true when the window may close now.
    pub fn allow_close(&mut self, ctx: &egui::Context) -> bool {
        if self.may_close_now() {
            return true;
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        // A question comes back after the close dialog.
        self.forget_covered_question();
        let busy = &self.snapshot.busy;
        self.close_busy = CloseBusyInfo {
            title: self.snapshot.title.clone(),
            running: busy.running,
            waiting: busy.waiting,
            archives: busy.archives,
            editing: busy.editing.clone(),
        };
        self.menu = None;
        self.name = None;
        self.drag = None;
        self.dialog = Some(SftpDialog::CloseBusy);
        ctx.request_repaint();
        false
    }

    /// Whether a close request may go through without asking: nothing is left to do, or the user
    /// already answered Close window in the 2.10 dialog.
    ///
    /// @return true when the window may close.
    pub fn may_close_now(&self) -> bool {
        self.close_confirmed || !self.snapshot.busy.any()
    }

    /// The window's title (the profile or host name), for the Quit dialog (screen 1.5b).
    ///
    /// @return the title: "web-01".
    pub fn title(&self) -> String {
        self.snapshot.title.clone()
    }

    /// What this window still has to do, for the Quit dialog (screen 1.5).
    ///
    /// @return the title and counts, or None when nothing is left.
    pub fn busy_window(&self) -> Option<BusyWindow> {
        let busy = &self.snapshot.busy;
        if !busy.any() {
            return None;
        }
        Some(BusyWindow {
            title: self.snapshot.title.clone(),
            transfers: busy.transfers(),
            archives: busy.archives,
            editing: busy.editing.len(),
        })
    }
}
