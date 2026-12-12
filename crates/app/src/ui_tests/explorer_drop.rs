// Design screens: 2.9 (the drop target for files from Explorer).

//! UI tests of dropping files and folders from Explorer onto the SFTP window.

use super::main_window::sftp_screen;
use super::sftp_panes::{queue_ids, queue_names};
use super::*;

// ---------------------------------------------------------------- files from Explorer

/// A file dropped from Explorer, as winit hands it over: only its path is used.
#[derive(Debug)]
pub(super) struct ExplorerFile(PathBuf);

impl DroppedFile for ExplorerFile {
    fn path(&self) -> &Path {
        &self.0
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        Err("PenSSH never reads a dropped file through egui.".to_owned())
    }
}

/// A temporary folder with two files and one folder to drag in from Explorer; removed on drop.
pub(super) struct ExplorerFolder(PathBuf);

impl ExplorerFolder {
    /// Makes the folder with a.txt, b.txt and Holiday\.
    ///
    /// @return the folder.
    pub(super) fn new() -> ExplorerFolder {
        let path = std::env::temp_dir().join(format!(
            "penssh-test-explorer-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_nanos())
                .unwrap_or_default()
        ));
        std::fs::create_dir_all(path.join("Holiday")).unwrap();
        std::fs::write(path.join("a.txt"), b"a").unwrap();
        std::fs::write(path.join("b.txt"), b"b").unwrap();
        ExplorerFolder(path)
    }

    /// The paths of some entries.
    ///
    /// @param names the entry names.
    /// @return their paths.
    pub(super) fn paths(&self, names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(|name| self.0.join(name)).collect()
    }
}

impl Drop for ExplorerFolder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Where the test window's client area starts on the screen, in physical pixels.
pub(super) const WINDOW_AT_PX: (i32, i32) = (200, 100);

/// Tells the harness where its window is on the screen, at a scale, as egui-winit does.
///
/// @param harness the SFTP window.
/// @param percent the window's scale in percent (150 for 1.5 pixels per point).
pub(super) fn place_window(harness: &mut Harness<'_, SftpWindow>, percent: i32) {
    let pixels_per_point = percent as f32 / 100.0;
    let min = Pos2::new(WINDOW_AT_PX.0 as f32, WINDOW_AT_PX.1 as f32) / pixels_per_point;
    if let Some(viewport) = harness.input_mut().viewports.get_mut(&ViewportId::ROOT) {
        viewport.inner_rect = Some(Rect::from_min_size(min, Vec2::new(1100.0, 640.0)));
    }
}

/// Puts the screen pointer over a point of the window, as `GetCursorPos` would read it.
///
/// @param harness the SFTP window.
/// @param point the point in window points.
/// @param percent the window's scale in percent.
pub(super) fn point_at(harness: &mut Harness<'_, SftpWindow>, point: (i32, i32), percent: i32) {
    let x = WINDOW_AT_PX.0 + point.0 * percent / 100;
    let y = WINDOW_AT_PX.1 + point.1 * percent / 100;
    harness.state_mut().set_screen_pointer(Some((x, y)));
}

/// Makes files from Explorer hover the window.
///
/// @param harness the SFTP window.
/// @param paths the files and folders, or none when they leave the window.
pub(super) fn hover_files(harness: &mut Harness<'_, SftpWindow>, paths: &[PathBuf]) {
    harness.input_mut().hovered_files = paths
        .iter()
        .map(|path| HoveredFile {
            path: Some(path.clone()),
            ..HoveredFile::default()
        })
        .collect();
    harness.run_steps(STEPS);
}

/// Drops files from Explorer on the window; the hover ends as winit ends it.
///
/// @param harness the SFTP window.
/// @param paths the files and folders.
pub(super) fn drop_files(harness: &mut Harness<'_, SftpWindow>, paths: &[PathBuf]) {
    harness.input_mut().hovered_files.clear();
    harness.input_mut().dropped_files = paths
        .iter()
        .map(|path| {
            let file: DroppedFileHandle = Arc::new(ExplorerFile(path.clone()));
            file
        })
        .collect();
    harness.run_steps(STEPS);
}

/// A point over the remote pane and one over the local pane (screen 2.1).
pub(super) const OVER_REMOTE: (i32, i32) = (800, 324);
pub(super) const OVER_LOCAL: (i32, i32) = (300, 324);

#[test]
fn files_from_explorer_over_the_remote_pane_show_the_drop_target_with_their_count() {
    let folder = ExplorerFolder::new();
    let mut harness = sftp_window();
    place_window(&mut harness, 100);
    harness.run_steps(STEPS);
    point_at(&mut harness, OVER_REMOTE, 100);
    hover_files(&mut harness, &folder.paths(&["a.txt", "b.txt"]));
    assert_eq!(
        harness.state().explorer_hint(),
        Some("Drop to upload 2 files to /var/www/shop")
    );
    hover_files(&mut harness, &folder.paths(&["a.txt", "b.txt", "Holiday"]));
    assert_eq!(
        harness.state().explorer_hint(),
        Some("Drop to upload 3 items to /var/www/shop")
    );
    hover_files(&mut harness, &folder.paths(&["Holiday"]));
    assert_eq!(
        harness.state().explorer_hint(),
        Some("Drop to upload 1 folder to /var/www/shop")
    );

    // Moving over the local pane: no target there.
    point_at(&mut harness, OVER_LOCAL, 100);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().explorer_hint(), None);

    // Back over the remote pane, then leaving the window (or Escape in Explorer) ends the hover.
    point_at(&mut harness, OVER_REMOTE, 100);
    harness.run_steps(STEPS);
    assert!(harness.state().explorer_hint().is_some());
    hover_files(&mut harness, &[]);
    assert_eq!(harness.state().explorer_hint(), None);
    assert!(harness.state().snapshot().queue.is_empty());
}

#[test]
fn files_from_explorer_are_found_over_the_remote_pane_at_150_percent() {
    let folder = ExplorerFolder::new();
    let mut harness = Harness::builder()
        .with_size([1100.0, 640.0])
        .with_pixels_per_point(1.5)
        .with_accessibility_check(false)
        .with_context_setup(crate::ui::fonts::install)
        .build_ui_state(
            |ui, window: &mut SftpWindow| {
                window.show(ui);
            },
            SftpWindow::with_fixtures("web-01"),
        );
    place_window(&mut harness, 150);
    harness.run_steps(STEPS);
    point_at(&mut harness, OVER_REMOTE, 150);
    hover_files(&mut harness, &folder.paths(&["a.txt"]));
    assert_eq!(
        harness.state().explorer_hint(),
        Some("Drop to upload 1 file to /var/www/shop")
    );
    // The physical point of OVER_REMOTE at 100 % lies over the local pane at 150 %.
    point_at(&mut harness, OVER_REMOTE, 100);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().explorer_hint(), None);
}

#[test]
fn files_and_folders_dropped_on_the_remote_pane_are_uploaded_to_its_folder() {
    let folder = ExplorerFolder::new();
    let mut harness = sftp_window();
    place_window(&mut harness, 100);
    harness.run_steps(STEPS);
    harness.state_mut().bottom_tab = BottomTab::Log;
    point_at(&mut harness, OVER_REMOTE, 100);
    let paths = folder.paths(&["a.txt", "Holiday"]);
    hover_files(&mut harness, &paths);
    drop_files(&mut harness, &paths);
    assert_eq!(queue_names(harness.state()), ["a.txt", "Holiday"]);
    assert_eq!(harness.state().bottom_tab(), BottomTab::Queue);
    assert_eq!(harness.state().explorer_hint(), None);
    assert!(harness.state().snapshot().error.is_none());
}

#[test]
fn files_dropped_on_the_local_pane_are_ignored() {
    let folder = ExplorerFolder::new();
    let mut harness = sftp_window();
    place_window(&mut harness, 100);
    harness.run_steps(STEPS);
    point_at(&mut harness, OVER_LOCAL, 100);
    let paths = folder.paths(&["a.txt", "b.txt"]);
    hover_files(&mut harness, &paths);
    assert_eq!(harness.state().explorer_hint(), None);
    drop_files(&mut harness, &paths);
    assert!(harness.state().snapshot().queue.is_empty());
    assert!(harness.state().snapshot().error.is_none());
}

#[test]
fn files_dropped_while_not_connected_show_the_error_banner() {
    let folder = ExplorerFolder::new();
    let mut harness = sftp_screen("2.5");
    place_window(&mut harness, 100);
    harness.run_steps(STEPS);
    let before = queue_ids(harness.state());
    point_at(&mut harness, OVER_REMOTE, 100);
    let paths = folder.paths(&["a.txt", "b.txt"]);
    hover_files(&mut harness, &paths);
    assert_eq!(
        harness.state().explorer_hint(),
        None,
        "no drop target while not connected"
    );
    drop_files(&mut harness, &paths);
    assert_eq!(queue_ids(harness.state()), before);
    let error = harness.state().snapshot().error.clone();
    assert_eq!(
        error.map(|banner| (banner.title, banner.reason)),
        Some((
            "Could not upload 2 files.".to_owned(),
            "Not connected.".to_owned()
        ))
    );
}
