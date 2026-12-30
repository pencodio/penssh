//! Tests that drive the windows the way a user does, with egui_kittest: clicks, keys and drags.

use eframe::egui::{
    DroppedFile, DroppedFileHandle, Event, HoveredFile, Key, Modifiers, PointerButton, Pos2, Rect,
    Vec2, ViewportCommand, ViewportId,
};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use penssh_core::agent::{AgentCommand, TerminalOutcome, TerminalRequest};
use penssh_core::fixtures;
use penssh_core::openssh::{LaunchResult, OpenSshTools};
use penssh_core::other_programs::OtherPrograms;
use penssh_core::other_programs::access::{AccessCommand, AccessView, AllowScope};
use penssh_core::places::BookmarkList;
use penssh_core::sftp::permissions::BitBox;
use penssh_core::sftp::{ConnectionState, Folder, ListKind, Listing, Side};
use penssh_core::terminal::SshFound;
use penssh_core::transfer::Direction;
use penssh_core::transfer::conflict::{ClashAnswer, FileExistsQuestion};
use penssh_core::transfer::queue::{RowButton, RowState};

use crate::main_window::about::{self, OpenTarget};
use crate::main_window::quit::{self, BusyWindow, QuitAnswer};
use crate::main_window::{MainAction, MainDialog, MainWindow, StatusBar};
use crate::sftp::explorer_drag::{DragOutcome, Shell};
use crate::sftp::permissions_dialog::PermissionsDialog;
use crate::sftp::queue_view;
use crate::sftp::transfer_dialogs::{
    self, CloseAnswer, CloseBusyInfo, EditChangedInfo, EditChoice, FileExistsAnswer, FileFacts,
};
use crate::sftp::window::{BottomTab, SftpDialog, SftpWindow};

mod archives;
mod bookmarks;
mod bottom_panel;
mod clipboard;
mod delete;
mod dialogs;
mod drag_out;
mod explorer_drop;
mod host_columns;
mod main_window;
mod opened_files;
mod other_programs;
mod permissions;
mod profile_menu;
mod quiet_listings;
mod scroll_lists;
mod sftp_panes;
mod sftp_viewport;
mod terminal;
mod transfers;
mod updates;

/// Frames to run after an input; the spinner and menus keep asking for more, so the harness
/// never settles by itself.
const STEPS: usize = 4;

/// An SFTP window with the fixtures, as on screen 2.1.
///
/// @return the harness.
fn sftp_window() -> Harness<'static, SftpWindow> {
    Harness::builder()
        .with_size([1100.0, 640.0])
        .with_accessibility_check(false)
        .with_context_setup(crate::ui::fonts::install)
        .build_ui_state(
            |ui, window: &mut SftpWindow| {
                window.show(ui);
            },
            SftpWindow::with_fixtures("web-01"),
        )
}

/// The main window with the fixtures, as on screen 1.1.
///
/// @return the harness.
fn main_window() -> Harness<'static, MainWindow> {
    Harness::builder()
        .with_size([900.0, 600.0])
        .with_accessibility_check(false)
        .with_context_setup(crate::ui::fonts::install)
        .build_ui_state(
            |ui, window: &mut MainWindow| {
                window.show(ui);
            },
            MainWindow::with_fixtures(),
        )
}

/// Clicks a mouse button at a point.
///
/// @param harness the window.
/// @param pos the point.
/// @param button the button.
fn click_at<State>(harness: &mut Harness<'_, State>, pos: Pos2, button: PointerButton) {
    harness.event(Event::PointerMoved(pos));
    harness.run_steps(1);
    for pressed in [true, false] {
        harness.event(Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers: Modifiers::NONE,
        });
        harness.run_steps(1);
    }
    harness.run_steps(STEPS);
}

/// The names of the selected rows of a pane.
///
/// @param window the SFTP window.
/// @param side the pane.
/// @return the names.
fn selected(window: &SftpWindow, side: Side) -> Vec<String> {
    window
        .pane_state(side)
        .selected_entries()
        .iter()
        .map(|entry| entry.name.clone())
        .collect()
}

/// Clicks the Delete button of the local pane (the first of the two pane buttons).
///
/// @param harness the SFTP window.
fn click_local_delete(harness: &mut Harness<'_, SftpWindow>) {
    if let Some(button) = harness.get_all_by_label("Delete").next() {
        button.click();
    }
}
