// Design screens: 2.6, 2.6d, 2.10, 2.16, 2.17, 2.17b, 2.18, 2.19 (compress and extract).

//! UI tests of milestone 12: the Compress and Extract menu lines, the Compress and Extract to…
//! dialogs and the archive rows of the Queue tab.

use super::main_window::sftp_screen;
use super::permissions::{remote_names, row_y};
use super::sftp_panes::{LOCAL_SELECTED_ROW, REMOTE_FILE_ROW, is_off, queue_names};
use super::*;

use eframe::egui::Shape;
use penssh_core::archive::{ArchiveKind, ArchiveTools, ToolSet};
use penssh_core::entry::{Entry, EntryKind};
use penssh_core::transfer::queue::{self, RowIcon};

use crate::sftp::archive_dialogs::ArchiveDialog;

/// The archive of screens 2.16 and 2.18, which sits in row 5 of the remote pane.
const SERVER_ARCHIVE: &str = "backup-2026-12-08.tar.gz";

/// The hint under the Into folder field.
const EXTRACT_HINT: &str = "The folder is made when it does not exist. Files that already exist there are kept, never replaced.";

/// Adds files to the listing of a pane, as a refresh of that folder would show them. Names that
/// sort before the other files land in the first rows, where a click can reach them.
///
/// @param harness the window.
/// @param side the pane.
/// @param names the names of the new files.
fn add_files(harness: &mut Harness<'_, SftpWindow>, side: Side, names: &[&str]) {
    let names: Vec<String> = names.iter().map(|name| (*name).to_owned()).collect();
    harness.state_mut().change_snapshot(move |snapshot| {
        let pane = if side.is_local() {
            &mut snapshot.local
        } else {
            &mut snapshot.remote
        };
        let Some(listing) = pane.listing.as_mut() else {
            return;
        };
        let mut entries = listing.entries.as_ref().clone();
        for name in &names {
            entries.push(Entry::new(
                name,
                EntryKind::File,
                1_000,
                Some(1_700_000_000),
            ));
        }
        penssh_core::entry::sort_by_name(&mut entries);
        listing.entries = std::sync::Arc::new(entries);
        listing.serial += 1;
    });
    harness.run_steps(STEPS);
}

/// The centre of a pane row by name.
///
/// @param harness the window.
/// @param side the pane.
/// @param name the row's name.
/// @return the point to click.
fn row_pos(harness: &Harness<'_, SftpWindow>, side: Side, name: &str) -> Pos2 {
    let index = harness
        .state()
        .pane_state(side)
        .rows()
        .position(|row| row.name == name)
        .unwrap();
    let x = if side.is_local() { 150.0 } else { 700.0 };
    Pos2::new(x, row_y(u16::try_from(index).unwrap()))
}

/// Clicks a row with Ctrl held, which adds it to the selection.
///
/// @param harness the window.
/// @param pos the row.
fn ctrl_click(harness: &mut Harness<'_, SftpWindow>, pos: Pos2) {
    harness.event(Event::ModifiersChanged(Modifiers::COMMAND));
    click_at(harness, pos, PointerButton::Primary);
    harness.event(Event::ModifiersChanged(Modifiers::NONE));
}

/// Selects a row and opens its menu.
///
/// @param harness the window.
/// @param side the pane.
/// @param name the row's name.
fn menu_on(harness: &mut Harness<'_, SftpWindow>, side: Side, name: &str) {
    let pos = row_pos(harness, side, name);
    click_at(harness, pos, PointerButton::Primary);
    click_at(harness, pos, PointerButton::Secondary);
}

/// The window with the server's archive listed and its row menu open, with the server's tools
/// set first.
///
/// @param tools what the server has.
/// @return the harness.
fn archive_menu(tools: ArchiveTools) -> Harness<'static, SftpWindow> {
    let mut harness = super::sftp_window();
    harness.run_steps(STEPS);
    harness
        .state_mut()
        .change_snapshot(move |snapshot| snapshot.archive_tools = tools);
    let ctx = harness.ctx.clone();
    assert!(harness.state_mut().show_screen(&ctx, "2.16"));
    harness.run_steps(STEPS);
    harness
}

/// Types text in the focused box after selecting all of it.
///
/// @param harness the window.
/// @param text what to type; empty clears the box.
fn type_text(harness: &mut Harness<'_, SftpWindow>, text: &str) {
    harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
    harness.run_steps(STEPS);
    if text.is_empty() {
        harness.key_press(Key::Delete);
    } else {
        harness.event(Event::Text(text.to_owned()));
    }
    harness.run_steps(STEPS);
}

/// The texts the last frame painted (labels drawn with the painter are not accessibility
/// nodes).
///
/// @param harness the window.
/// @return the texts, one per painted label.
fn painted_texts(harness: &Harness<'_, SftpWindow>) -> Vec<String> {
    /// Collects the texts of one shape and the shapes inside it.
    ///
    /// @param shape the shape.
    /// @param found where the texts go.
    fn collect(shape: &Shape, found: &mut Vec<String>) {
        match shape {
            Shape::Text(text) => found.push(text.galley.text().to_owned()),
            Shape::Vec(shapes) => {
                for inner in shapes {
                    collect(inner, found);
                }
            }
            _ => {}
        }
    }
    let mut found = Vec::new();
    for clipped in &harness.output().shapes {
        collect(&clipped.shape, &mut found);
    }
    found
}

/// Tells whether a text was painted as a whole label.
///
/// @param harness the window.
/// @param text the text.
/// @return true when a label has exactly this text.
pub(super) fn painted(harness: &Harness<'_, SftpWindow>, text: &str) -> bool {
    painted_texts(harness).iter().any(|painted| painted == text)
}

/// Tells whether some painted label contains a text.
///
/// @param harness the window.
/// @param text the text.
/// @return true when one does.
pub(super) fn painted_contains(harness: &Harness<'_, SftpWindow>, text: &str) -> bool {
    painted_texts(harness)
        .iter()
        .any(|painted| painted.contains(text))
}

/// The open Compress dialog's name and its problem, as the dialog's checks give them.
///
/// @param harness the window.
/// @param side the pane.
/// @return the archive name, its format and the red hint.
fn compress_state(
    harness: &Harness<'_, SftpWindow>,
    side: Side,
) -> (String, ArchiveKind, Option<String>) {
    match harness.state().archive_state() {
        Some(ArchiveDialog::Compress(dialog)) => (
            dialog.archive_name().to_owned(),
            dialog.format(),
            dialog.name_problem(harness.state().pane_state(side)),
        ),
        _ => panic!("no Compress dialog is open"),
    }
}

/// The text of the open Extract to… dialog.
///
/// @param harness the window.
/// @return the Into folder field.
fn extract_text(harness: &Harness<'_, SftpWindow>) -> String {
    match harness.state().archive_state() {
        Some(ArchiveDialog::Extract(dialog)) => dialog.text().to_owned(),
        _ => panic!("no Extract dialog is open"),
    }
}

/// Hovers a menu line and tells whether a tooltip with this text shows.
///
/// @param harness the window.
/// @param line the menu line.
/// @param tooltip the text.
/// @return true when the tooltip is showing.
fn tooltip_of(harness: &mut Harness<'_, SftpWindow>, line: &str, tooltip: &str) -> bool {
    harness.get_by_label(line).hover();
    harness.run_steps(STEPS * 4);
    harness.query_by_label(tooltip).is_some()
}

// ---------------------------------------------------------------- menu lines (2.6, 2.6d, 2.16)

#[test]
fn compress_is_in_both_row_menus_and_extract_lines_only_on_archives() {
    // Three photos in the local pane (screen 2.6): Compress… only.
    let mut harness = super::sftp_window();
    harness.run_steps(STEPS);
    click_at(&mut harness, LOCAL_SELECTED_ROW, PointerButton::Secondary);
    assert!(!is_off(&harness, "Compress…"));
    assert!(harness.query_by_label("Extract here").is_none());
    assert!(harness.query_by_label("Extract to…").is_none());
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);

    // A server file (screen 2.6d): Compress… only.
    click_at(&mut harness, REMOTE_FILE_ROW, PointerButton::Secondary);
    assert!(!is_off(&harness, "Compress…"));
    assert!(harness.query_by_label("Extract here").is_none());
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);

    // A server archive (screen 2.16): all three lines.
    let harness = sftp_screen("2.16");
    assert!(harness.state().menu_open());
    assert!(!is_off(&harness, "Compress…"));
    assert!(!is_off(&harness, "Extract here"));
    assert!(!is_off(&harness, "Extract to…"));
}

#[test]
fn the_extract_lines_need_every_selected_entry_to_be_an_archive() {
    let mut harness = sftp_screen("2.16");
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
    // Every row selected: folders and files that are not archives come along.
    harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
    harness.run_steps(STEPS);
    let pos = row_pos(&harness, Side::Remote, SERVER_ARCHIVE);
    click_at(&mut harness, pos, PointerButton::Secondary);
    assert!(harness.query_by_label("Compress…").is_some());
    assert!(harness.query_by_label("Extract here").is_none());
    assert!(harness.query_by_label("Extract to…").is_none());
}

#[test]
fn the_local_pane_has_the_extract_lines_on_a_zip() {
    let mut harness = super::sftp_window();
    harness.run_steps(STEPS);
    add_files(&mut harness, Side::Local, &["a-site.zip", "b-notes.txt"]);
    menu_on(&mut harness, Side::Local, "a-site.zip");
    assert!(!is_off(&harness, "Extract here"));
    assert!(!is_off(&harness, "Extract to…"));
    // A zip with a file that is not an archive: no Extract lines.
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
    let other = row_pos(&harness, Side::Local, "b-notes.txt");
    ctrl_click(&mut harness, other);
    let zip = row_pos(&harness, Side::Local, "a-site.zip");
    click_at(&mut harness, zip, PointerButton::Secondary);
    assert!(harness.query_by_label("Compress…").is_some());
    assert!(harness.query_by_label("Extract here").is_none());
}

#[test]
fn a_folder_named_like_an_archive_is_not_extracted() {
    let mut harness = super::sftp_window();
    harness.run_steps(STEPS);
    harness.state_mut().change_snapshot(|snapshot| {
        let Some(listing) = snapshot.local.listing.as_mut() else {
            return;
        };
        let mut entries = listing.entries.as_ref().clone();
        entries.push(Entry::new(
            "a-old.zip",
            EntryKind::Folder,
            0,
            Some(1_700_000_000),
        ));
        penssh_core::entry::sort_by_name(&mut entries);
        listing.entries = std::sync::Arc::new(entries);
        listing.serial += 1;
    });
    harness.run_steps(STEPS);
    menu_on(&mut harness, Side::Local, "a-old.zip");
    assert!(harness.query_by_label("Compress…").is_some());
    assert!(harness.query_by_label("Extract here").is_none());
}

#[test]
fn remote_lines_are_off_with_a_tooltip_for_each_reason() {
    // The probe has not answered.
    let mut harness = archive_menu(ArchiveTools::Unknown);
    assert!(is_off(&harness, "Compress…"));
    assert!(is_off(&harness, "Extract here"));
    assert!(tooltip_of(
        &mut harness,
        "Compress…",
        "Checking the server's tools…"
    ));
    harness.get_by_label("Compress…").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None, "an off line does nothing");

    // The server refuses commands.
    let mut harness = archive_menu(ArchiveTools::NoCommands);
    assert!(tooltip_of(
        &mut harness,
        "Extract to…",
        "The server does not run commands (SFTP only)."
    ));

    // Neither tar and gzip nor zip.
    let mut harness = archive_menu(ArchiveTools::Found(ToolSet::default()));
    assert!(is_off(&harness, "Compress…"));
    assert!(tooltip_of(
        &mut harness,
        "Compress…",
        "tar and zip were not found on the server."
    ));

    // A .tar.gz without tar.
    let no_tar = ArchiveTools::Found(ToolSet {
        tar: false,
        ..ToolSet::all()
    });
    let mut harness = archive_menu(no_tar);
    assert!(!is_off(&harness, "Compress…"), "zip is still there");
    assert!(is_off(&harness, "Extract here"));
    assert!(tooltip_of(
        &mut harness,
        "Extract here",
        "tar and gzip are needed on the server."
    ));
}

#[test]
fn a_zip_without_unzip_gives_its_own_tooltip() {
    let no_unzip = ArchiveTools::Found(ToolSet {
        unzip: false,
        ..ToolSet::all()
    });
    let mut harness = super::sftp_window();
    harness.run_steps(STEPS);
    harness
        .state_mut()
        .change_snapshot(move |snapshot| snapshot.archive_tools = no_unzip);
    add_files(&mut harness, Side::Remote, &["site.zip"]);
    menu_on(&mut harness, Side::Remote, "site.zip");
    assert!(tooltip_of(
        &mut harness,
        "Extract to…",
        "unzip was not found on the server."
    ));
}

#[test]
fn the_local_lines_do_not_depend_on_the_server_tools() {
    let mut harness = super::sftp_window();
    harness.run_steps(STEPS);
    harness
        .state_mut()
        .change_snapshot(|snapshot| snapshot.archive_tools = ArchiveTools::Unknown);
    harness.run_steps(STEPS);
    click_at(&mut harness, LOCAL_SELECTED_ROW, PointerButton::Secondary);
    assert!(!is_off(&harness, "Compress…"));
}

#[test]
fn the_lines_are_off_while_the_server_is_disconnected() {
    let mut harness = sftp_screen("2.5");
    click_at(&mut harness, REMOTE_FILE_ROW, PointerButton::Secondary);
    assert!(is_off(&harness, "Compress…"));
    harness.get_by_label("Compress…").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    // The local pane still works.
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
    click_at(&mut harness, LOCAL_SELECTED_ROW, PointerButton::Secondary);
    assert!(!is_off(&harness, "Compress…"));
}

#[test]
fn extract_here_sends_a_job_for_the_archive_and_shows_the_queue() {
    let mut harness = sftp_screen("2.16");
    harness.state_mut().bottom_tab = BottomTab::Log;
    harness.get_by_label("Extract here").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None, "Extract here has no dialog");
    assert_eq!(harness.state().bottom_tab(), BottomTab::Queue);
    let queue = &harness.state().snapshot().queue;
    let row = queue.last().unwrap();
    assert_eq!(row.name, format!("Extract {SERVER_ARCHIVE}"));
    assert_eq!(row.icon, RowIcon::Archive);
    assert_eq!(row.note, "on the server");
    assert_eq!(harness.state().snapshot().busy.archives, 1);
}

// ---------------------------------------------------------------- Compress dialog (2.17, 2.17b)

#[test]
fn the_local_dialog_starts_with_the_folder_name_and_zip() {
    let harness = sftp_screen("2.17");
    assert_eq!(harness.state().dialog(), Some(SftpDialog::Archive));
    assert!(painted(&harness, "Compress 3 files"));
    assert!(painted(&harness, "Windows opens .zip files by itself."));
    let (name, format, problem) = compress_state(&harness, Side::Local);
    assert_eq!(name, "2026.zip");
    assert_eq!(format, ArchiveKind::Zip);
    assert_eq!(problem, None);
}

#[test]
fn the_server_dialog_starts_with_tar_gz_and_a_folder_name() {
    let mut harness = super::sftp_window();
    harness.run_steps(STEPS);
    click_at(
        &mut harness,
        Pos2::new(700.0, row_y(0)),
        PointerButton::Primary,
    );
    click_at(
        &mut harness,
        Pos2::new(700.0, row_y(0)),
        PointerButton::Secondary,
    );
    harness.get_by_label("Compress…").click();
    harness.run_steps(STEPS);
    assert!(painted(&harness, "Compress html"));
    let (name, format, _) = compress_state(&harness, Side::Remote);
    assert_eq!(name, "html.tar.gz");
    assert_eq!(format, ArchiveKind::TarGz);
    assert!(painted(&harness, ".tar.gz keeps permissions and links."));
}

#[test]
fn a_taken_default_name_gets_a_number() {
    let mut harness = super::sftp_window();
    harness.run_steps(STEPS);
    add_files(&mut harness, Side::Local, &["2026.zip"]);
    let ctx = harness.ctx.clone();
    assert!(harness.state_mut().show_screen(&ctx, "2.17"));
    harness.run_steps(STEPS);
    assert_eq!(compress_state(&harness, Side::Local).0, "2026 (1).zip");
}

#[test]
fn choosing_a_format_changes_the_ending_of_the_name() {
    let mut harness = sftp_screen("2.17");
    harness.get_by_label(".tar.gz").click();
    harness.run_steps(STEPS);
    let (name, format, _) = compress_state(&harness, Side::Local);
    assert_eq!((name.as_str(), format), ("2026.tar.gz", ArchiveKind::TarGz));
    assert!(painted(
        &harness,
        "Windows 11 opens .tar.gz files in Explorer."
    ));
    harness.get_by_label(".zip").click();
    harness.run_steps(STEPS);
    assert_eq!(compress_state(&harness, Side::Local).0, "2026.zip");

    // A name that ends in neither keeps its text.
    type_text(&mut harness, "photos");
    harness.get_by_label(".tar.gz").click();
    harness.run_steps(STEPS);
    assert_eq!(compress_state(&harness, Side::Local).0, "photos");
}

#[test]
fn each_name_problem_turns_compress_off_with_its_hint() {
    let mut harness = super::sftp_window();
    harness.run_steps(STEPS);
    add_files(&mut harness, Side::Local, &["photos.zip"]);
    let ctx = harness.ctx.clone();
    assert!(harness.state_mut().show_screen(&ctx, "2.17"));
    harness.run_steps(STEPS);
    assert!(!is_off(&harness, "Compress"));

    let cases = [
        ("", "Type a name."),
        ("..", "This name is reserved."),
        ("a:b.zip", "A name cannot contain \\ / : * ? \" < > |"),
        ("photos", "The name must end in .zip."),
        ("photos.tar.gz", "The name must end in .zip."),
        (".zip", "Type a name before .zip."),
        // The listing has photos.zip: any letter case counts.
        ("PHOTOS.ZIP", "PHOTOS.ZIP already exists in this folder."),
    ];
    for (typed, hint) in cases {
        type_text(&mut harness, typed);
        assert_eq!(
            compress_state(&harness, Side::Local).2.as_deref(),
            Some(hint),
            "{typed:?}"
        );
        assert!(painted(&harness, hint), "{typed:?} shows {hint:?}");
        assert!(is_off(&harness, "Compress"), "{typed:?} turns Compress off");
    }
    // A free name brings it back.
    type_text(&mut harness, "pictures.zip");
    assert!(!is_off(&harness, "Compress"));
    assert_eq!(compress_state(&harness, Side::Local).2, None);
}

#[test]
fn enter_with_a_bad_name_keeps_the_dialog_open_and_sends_nothing() {
    let mut harness = sftp_screen("2.17");
    type_text(&mut harness, "photos");
    harness.key_press(Key::Enter);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), Some(SftpDialog::Archive));
    assert!(harness.state().snapshot().queue.is_empty());
}

#[test]
fn enter_compresses_and_shows_the_queue_tab() {
    let mut harness = sftp_screen("2.17");
    harness.state_mut().bottom_tab = BottomTab::Log;
    harness.key_press(Key::Enter);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    assert_eq!(harness.state().bottom_tab(), BottomTab::Queue);
    let names = queue_names(harness.state());
    assert_eq!(
        names.last().map(String::as_str),
        Some("Compress to 2026.zip")
    );
}

#[test]
fn the_compress_button_sends_the_typed_name() {
    let mut harness = sftp_screen("2.17");
    type_text(&mut harness, "holiday.zip");
    harness.get_by_label("Compress").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    let names = queue_names(harness.state());
    assert_eq!(
        names.last().map(String::as_str),
        Some("Compress to holiday.zip")
    );
}

#[test]
fn escape_and_cancel_close_the_compress_dialog_without_a_job() {
    let mut harness = sftp_screen("2.17");
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    assert!(harness.state().snapshot().queue.is_empty());

    let mut harness = sftp_screen("2.17");
    harness.get_by_label("Cancel").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    assert!(harness.state().snapshot().queue.is_empty());
}

#[test]
fn a_format_without_its_tools_is_off_and_cannot_be_chosen() {
    let mut harness = sftp_screen("2.17b");
    assert!(painted(&harness, "Compress html"));
    assert!(is_off(&harness, ".zip"));
    assert!(!is_off(&harness, ".tar.gz"));
    assert!(painted(
        &harness,
        ".zip needs zip on the server, which was not found. .tar.gz keeps permissions and links."
    ));
    // The typed name exists in the folder: Compress is off until it is free.
    let (name, format, problem) = compress_state(&harness, Side::Remote);
    assert_eq!(
        (name.as_str(), format),
        (SERVER_ARCHIVE, ArchiveKind::TarGz)
    );
    assert_eq!(
        problem.as_deref(),
        Some("backup-2026-12-08.tar.gz already exists in this folder.")
    );
    assert!(painted(
        &harness,
        "backup-2026-12-08.tar.gz already exists in this folder."
    ));
    assert!(is_off(&harness, "Compress"));
    type_text(&mut harness, "html.tar.gz");
    assert!(!is_off(&harness, "Compress"));
    // A click on the off .zip changes nothing.
    harness.get_by_label(".zip").click();
    harness.run_steps(STEPS);
    let (name, format, _) = compress_state(&harness, Side::Remote);
    assert_eq!((name.as_str(), format), ("html.tar.gz", ArchiveKind::TarGz));
}

#[test]
fn the_default_format_is_the_one_the_server_can_make() {
    let mut harness = super::sftp_window();
    harness.run_steps(STEPS);
    let only_zip = ArchiveTools::Found(ToolSet {
        tar: false,
        ..ToolSet::all()
    });
    harness
        .state_mut()
        .change_snapshot(move |snapshot| snapshot.archive_tools = only_zip);
    menu_on(&mut harness, Side::Remote, "html");
    harness.get_by_label("Compress…").click();
    harness.run_steps(STEPS);
    let (name, format, _) = compress_state(&harness, Side::Remote);
    assert_eq!((name.as_str(), format), ("html.zip", ArchiveKind::Zip));
    assert!(is_off(&harness, ".tar.gz"));
}

#[test]
fn a_server_name_with_a_line_break_cannot_be_compressed() {
    let mut harness = super::sftp_window();
    harness.run_steps(STEPS);
    add_files(&mut harness, Side::Remote, &["two\nlines.txt"]);
    menu_on(&mut harness, Side::Remote, "two\nlines.txt");
    harness.get_by_label("Compress…").click();
    harness.run_steps(STEPS);
    assert!(painted(
        &harness,
        "two\nlines.txt has a line break in its name, which the server's tools cannot take."
    ));
    assert!(is_off(&harness, "Compress"));
    harness.key_press(Key::Enter);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), Some(SftpDialog::Archive));
}

// ---------------------------------------------------------------- Extract to… (2.18)

#[test]
fn extract_to_starts_with_the_archive_stem_in_the_pane_folder() {
    let harness = sftp_screen("2.18");
    assert_eq!(harness.state().dialog(), Some(SftpDialog::Archive));
    assert!(painted(&harness, "Extract backup-2026-12-08.tar.gz"));
    assert_eq!(extract_text(&harness), "/var/www/shop/backup-2026-12-08");
    assert!(painted(&harness, EXTRACT_HINT));
}

#[test]
fn extract_to_in_the_local_pane_uses_a_windows_path() {
    let mut harness = super::sftp_window();
    harness.run_steps(STEPS);
    add_files(&mut harness, Side::Local, &["a-site.zip"]);
    menu_on(&mut harness, Side::Local, "a-site.zip");
    harness.get_by_label("Extract to…").click();
    harness.run_steps(STEPS);
    assert_eq!(extract_text(&harness), "D:\\Photos\\2026\\a-site");
}

#[test]
fn extract_to_enter_sends_the_job_and_the_folder_is_made() {
    let mut harness = sftp_screen("2.18");
    harness.state_mut().bottom_tab = BottomTab::Log;
    harness.key_press(Key::Enter);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    assert_eq!(harness.state().bottom_tab(), BottomTab::Queue);
    let names = queue_names(harness.state());
    assert_eq!(
        names.last().map(String::as_str),
        Some(format!("Extract {SERVER_ARCHIVE}").as_str())
    );
    // The fixture server ends the job at the next command and makes the folder the typed text
    // names.
    harness.key_press(Key::F5);
    harness.run_steps(STEPS);
    let folders = remote_names(harness.state());
    assert!(
        folders.contains(&"backup-2026-12-08".to_owned()),
        "{folders:?}"
    );
}

#[test]
fn a_typed_name_without_a_separator_is_a_folder_of_the_pane_folder() {
    let mut harness = sftp_screen("2.18");
    type_text(&mut harness, "unpacked");
    harness.key_press(Key::Enter);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    harness.key_press(Key::F5);
    harness.run_steps(STEPS);
    let folders = remote_names(harness.state());
    assert!(folders.contains(&"unpacked".to_owned()), "{folders:?}");
}

#[test]
fn extract_to_checks_the_folder_text() {
    let mut harness = sftp_screen("2.18");
    type_text(&mut harness, "");
    assert!(painted(&harness, "Type a folder."));
    assert!(is_off(&harness, "Extract"));

    // index.php is a file of the pane's folder.
    type_text(&mut harness, "index.php");
    assert!(painted(&harness, "index.php is a file."));
    assert!(is_off(&harness, "Extract"));
    type_text(&mut harness, "/var/www/shop/index.php");
    assert!(painted(&harness, "index.php is a file."));

    // An existing folder is fine.
    type_text(&mut harness, "logs");
    assert!(!painted(&harness, "index.php is a file."));
    assert!(painted(&harness, EXTRACT_HINT));
    assert!(!is_off(&harness, "Extract"));
}

#[test]
fn enter_with_a_bad_folder_keeps_extract_to_open_and_sends_nothing() {
    let mut harness = sftp_screen("2.18");
    type_text(&mut harness, "index.php");
    harness.key_press(Key::Enter);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), Some(SftpDialog::Archive));
    assert!(harness.state().snapshot().queue.is_empty());
}

#[test]
fn several_archives_go_into_folders_named_after_them() {
    let mut harness = super::sftp_window();
    harness.run_steps(STEPS);
    add_files(&mut harness, Side::Remote, &["site.zip", SERVER_ARCHIVE]);
    let first = row_pos(&harness, Side::Remote, "site.zip");
    let second = row_pos(&harness, Side::Remote, SERVER_ARCHIVE);
    click_at(&mut harness, first, PointerButton::Primary);
    ctrl_click(&mut harness, second);
    click_at(&mut harness, second, PointerButton::Secondary);
    harness.get_by_label("Extract to…").click();
    harness.run_steps(STEPS);
    assert!(painted(&harness, "Extract 2 archives"));
    assert_eq!(extract_text(&harness), "/var/www/shop");
    assert!(painted(
        &harness,
        &format!("{EXTRACT_HINT} Each archive goes into a folder named after it.")
    ));
    harness.key_press(Key::Enter);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    assert_eq!(
        queue_names(harness.state()),
        vec![
            "Extract backup-2026-12-08.tar.gz".to_owned(),
            "Extract site.zip".to_owned()
        ]
    );
}

#[test]
fn escape_closes_extract_to_without_a_job() {
    let mut harness = sftp_screen("2.18");
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    assert!(harness.state().snapshot().queue.is_empty());
}

// ---------------------------------------------------------------- Queue rows (2.19) and closing (2.10, 1.5)

#[test]
fn archive_rows_have_cancel_only_or_retry_and_no_pause() {
    let harness = sftp_screen("2.19");
    let queue = harness.state().snapshot().queue.clone();
    assert_eq!(
        queue
            .iter()
            .filter(|row| row.icon == RowIcon::Archive)
            .count(),
        4
    );
    // Two archive rows run (Cancel), one failed (Retry), one is done (nothing) and the upload
    // has Pause and Cancel.
    assert_eq!(harness.get_all_by_label("Cancel").count(), 3);
    assert_eq!(harness.get_all_by_label("Retry").count(), 1);
    assert_eq!(harness.get_all_by_label("Pause").count(), 1);
    assert!(harness.query_by_label("Resume").is_none());
    assert!(painted_contains(
        &harness,
        "Extract backup-2026-12-08.tar.gz (1 204 files) · on the server"
    ));
    assert!(painted_contains(
        &harness,
        "1 of 5 done · 0 of 1 file · 1 failed"
    ));
}

#[test]
fn cancel_on_an_archive_row_sends_cancel_row() {
    let mut harness = sftp_screen("2.19");
    let before = harness.state().snapshot().queue.len();
    harness.get_all_by_label("Cancel").next().unwrap().click();
    harness.run_steps(STEPS);
    // The fixture window drops a cancelled row it does not run itself, so the click reached
    // core as CancelRow for the first row (the local compress).
    let names = queue_names(harness.state());
    assert!(
        names
            .iter()
            .all(|name| !name.starts_with("Compress to Holiday.zip")),
        "{names:?}"
    );
    assert!(harness.state().snapshot().queue.len() < before);
}

#[test]
fn closing_with_archive_jobs_asks_and_says_how_many() {
    let mut harness = sftp_screen("2.19");
    let ctx = harness.ctx.clone();
    assert!(!harness.state_mut().allow_close(&ctx));
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), Some(SftpDialog::CloseBusy));
    assert!(painted(
        &harness,
        "Closing stops 2 compress, extract, copy, move or delete jobs."
    ));
    // The transfer is still told about.
    assert!(painted_contains(&harness, "1 transfer is running."));
}

#[test]
fn a_window_with_only_archive_jobs_still_asks_before_closing() {
    let mut harness = super::sftp_window();
    harness.run_steps(STEPS);
    harness.state_mut().change_snapshot(|snapshot| {
        let (rows, _) = fixtures::queue_2_19();
        let only_running: Vec<_> = rows
            .into_iter()
            .filter(|row| row.icon == RowIcon::Archive && row.state == RowState::Running)
            .collect();
        snapshot.busy = queue::busy_counts(&only_running);
        snapshot.queue = std::sync::Arc::new(only_running);
    });
    harness.run_steps(STEPS);
    assert!(!harness.state().may_close_now());
    let ctx = harness.ctx.clone();
    assert!(!harness.state_mut().allow_close(&ctx));
    harness.run_steps(STEPS);
    assert!(painted(
        &harness,
        "Closing stops 2 compress, extract, copy, move or delete jobs."
    ));
    // No sentence about transfers: there are none.
    assert!(!painted_contains(&harness, "transfer"));
    let window = harness.state().busy_window().unwrap();
    assert_eq!(window.archives, 2);
    assert_eq!(window.transfers, 0);
}

#[test]
fn the_quit_line_counts_the_archive_jobs() {
    let harness = sftp_screen("2.19");
    let window = harness.state().busy_window().unwrap();
    assert_eq!(window.archives, 2);
    assert_eq!(window.transfers, 1);
    assert_eq!(
        quit::busy_line(&window).as_deref(),
        Some(format!("{}: 1 transfer, 2 archive jobs", window.title).as_str())
    );
}

/// Counts the 2-point stripes of a hatched bar in the last frame.
///
/// @param harness the window.
/// @return how many line segments have the stripe stroke.
fn bar_stripes(harness: &Harness<'_, SftpWindow>) -> usize {
    /// Counts in one shape and the shapes inside it.
    ///
    /// @param shape the shape.
    /// @return the count.
    fn count(shape: &Shape) -> usize {
        match shape {
            Shape::LineSegment { stroke, .. } => usize::from(
                stroke.width == 2.0 && stroke.color == crate::ui::theme::theme().control,
            ),
            Shape::Vec(shapes) => shapes.iter().map(count).sum(),
            _ => 0,
        }
    }
    harness
        .output()
        .shapes
        .iter()
        .map(|clipped| count(&clipped.shape))
        .sum()
}

#[test]
fn only_a_row_whose_end_is_not_known_has_a_hatched_bar() {
    // Screen 2.19: the extract on the server is hatched.
    let harness = sftp_screen("2.19");
    assert!(bar_stripes(&harness) > 0, "the hatched bar draws stripes");
    // Screen 2.1b has transfers with a known end only.
    let harness = sftp_screen("2.1b");
    assert_eq!(bar_stripes(&harness), 0);
}
