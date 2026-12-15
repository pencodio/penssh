//! Unit tests of this module.

use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

use tokio::sync::mpsc;

use super::super::Transfers;
use super::{Checked, Downloaded, EditDone, Saved};
use crate::sftp::{Folder, SftpSnapshot};
use crate::ssh::LogLevel;
use crate::transfer::Direction;
use crate::transfer::edit::{CopyFacts, EditAnswer, RemoteFacts, SaveUpload};
use crate::transfer::queue::{RowIcon, RowLabel, RowRequest, RowState};

/// Transfers that are not connected.
///
/// @param root the temp folder of opened files.
/// @return the transfers.
fn transfers(root: Option<PathBuf>) -> Transfers {
    let (done, _reports) = mpsc::unbounded_channel();
    let mut transfers = Transfers::new(4, true, done);
    transfers.set_editing(root, false);
    transfers
}

/// An empty snapshot to fill.
///
/// @return the snapshot.
fn snapshot() -> SftpSnapshot {
    crate::sftp::fake::empty_snapshot("web-01", "")
}

/// The copy as a save left it.
///
/// @param size the size.
/// @param modified seconds since 1970.
/// @return the facts.
fn copy(size: u64, modified: u64) -> CopyFacts {
    CopyFacts {
        size,
        modified: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(modified)),
    }
}

#[test]
fn opening_needs_a_connection_a_windows_name_and_a_temp_folder() {
    let shop = Folder::from_remote_path("/var/www/shop");
    let mut without_temp = transfers(None);
    without_temp.open_remote(&shop, "config.php");
    let mut offline = transfers(Some(PathBuf::from(r"C:\penssh-test-nowhere")));
    offline.open_remote(&shop, "config.php");
    offline.open_remote(&shop, "aux.txt");
    assert!(without_temp.edits.rows().is_empty());
    assert!(offline.edits.rows().is_empty());
    assert_eq!(without_temp.banners[0].0, "Could not open config.php.");
    assert!(without_temp.banners[0].1.contains("LOCALAPPDATA"));
    assert_eq!(offline.banners[0].0, "Could not open config.php.");
    assert_eq!(
        offline.banners[0].1,
        "Not connected. Wait for the connection, then try again."
    );
    assert_eq!(offline.banners[1].0, "Could not open aux.txt.");
    assert!(offline.banners[1].1.contains("not allowed on Windows"));
    let mut filled = snapshot();
    offline.fill(&mut filled, false, Instant::now());
    assert_eq!(
        filled.error.as_ref().map(|banner| banner.title.as_str()),
        Some("Could not open aux.txt."),
        "the banners show"
    );
}

#[test]
fn editing_rows_sit_between_transfers_in_the_order_picked() {
    let mut transfers = transfers(Some(PathBuf::from(r"C:\penssh-test-nowhere")));
    let request = |name: &str| RowRequest {
        direction: Direction::Download,
        sources: vec![format!("/srv/{name}")],
        destination: Folder::local("D:", Vec::new()),
        label: RowLabel::One {
            name: name.to_owned(),
            folder: false,
        },
        remove_sources: false,
    };
    transfers.queue.add(request("a.zip"));
    let id = transfers.queue.new_row_id();
    transfers.edits.add(
        id,
        &Folder::from_remote_path("/srv"),
        "notes.txt",
        PathBuf::from(r"C:\penssh-test-nowhere\0123456789abcdef"),
    );
    transfers.queue.add(request("b.zip"));
    let mut filled = snapshot();
    transfers.fill(&mut filled, true, Instant::now());
    let names: Vec<(&str, RowIcon)> = filled
        .queue
        .iter()
        .map(|row| (row.name.as_str(), row.icon))
        .collect();
    assert_eq!(
        names,
        vec![
            ("a.zip", RowIcon::Download),
            ("notes.txt", RowIcon::Edit),
            ("b.zip", RowIcon::Download)
        ]
    );
    assert_eq!(filled.busy.editing, vec!["notes.txt".to_owned()]);
    assert_eq!(filled.busy.transfers(), 2);
    let summary = filled.queue_summary.unwrap();
    assert!(
        summary.counts.contains("1 open for editing"),
        "{}",
        summary.counts
    );
}

#[test]
fn a_download_opens_the_copy_or_fails_with_a_banner() {
    // A failed download deletes its copy's folder in a task.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _context = runtime.enter();
    let mut transfers = transfers(Some(PathBuf::from(r"C:\penssh-test-nowhere")));
    let shop = Folder::from_remote_path("/var/www/shop");
    for (id, name) in [(1, "config.php"), (2, "gone.php")] {
        transfers.edits.add(
            id,
            &shop,
            name,
            PathBuf::from(format!(r"C:\penssh-test-nowhere\{id}")),
        );
    }
    transfers.edits.start_downloads();
    let now = Instant::now();
    transfers.edit_finished(
        EditDone::Size {
            row: 1,
            size: 3_482,
        },
        now,
    );
    transfers.edit_finished(
        EditDone::Downloaded {
            row: 1,
            result: Downloaded::Done(
                RemoteFacts {
                    size: 3_482,
                    modified: Some(1_000),
                },
                copy(3_482, 1_000),
            ),
        },
        now,
    );
    transfers.edit_finished(
        EditDone::Downloaded {
            row: 2,
            result: Downloaded::Failed("No such file or folder.".to_owned()),
        },
        now,
    );
    assert_eq!(transfers.edits.rows().len(), 1);
    assert!(transfers.edits.rows()[0].is_open());
    assert_eq!(
        transfers.logs,
        vec![
            (
                LogLevel::Info,
                "Opened /var/www/shop/config.php for editing".to_owned()
            ),
            (
                LogLevel::Error,
                "/var/www/shop/gone.php: No such file or folder.".to_owned()
            ),
        ]
    );
    assert_eq!(
        transfers.banners,
        vec![(
            "Could not open gone.php.".to_owned(),
            "No such file or folder.".to_owned()
        )]
    );
}

#[test]
fn saves_are_uploaded_asked_or_reported() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let mut transfers = transfers(Some(PathBuf::from(r"C:\penssh-test-nowhere")));
        let shop = Folder::from_remote_path("/var/www/shop");
        transfers.edits.add(
            1,
            &shop,
            "config.php",
            PathBuf::from(r"C:\penssh-test-nowhere\1"),
        );
        transfers.edits.start_downloads();
        let remote = RemoteFacts {
            size: 3_482,
            modified: Some(1_000),
        };
        transfers.edits.opened(1, remote, copy(3_482, 1_000));
        let start = Instant::now();
        let saved = copy(3_500, 2_000);
        for after in [0, 1] {
            transfers.edit_finished(
                EditDone::Looked {
                    looks: vec![(1, Some((saved, true)))],
                },
                start + Duration::from_secs(after),
            );
        }
        // Not connected: the save waits and nothing is checked.
        transfers.edits_pump();
        assert!(transfers.edit_jobs.is_empty());
        let mut filled = snapshot();
        transfers.fill(&mut filled, false, start);
        assert_eq!(filled.queue[0].status, "Paused");

        // A changed server file asks.
        assert_eq!(transfers.edits.start_checks().len(), 1);
        transfers.edit_finished(
            EditDone::Checked {
                row: 1,
                result: Checked::Changed {
                    server: None,
                    free_name: "config (1).php".to_owned(),
                },
            },
            start,
        );
        transfers.fill(&mut filled, true, start);
        let question = filled.edit_changed.clone().unwrap();
        assert_eq!(question.server, None);
        assert_eq!(question.free_name, "config (1).php");
        transfers.answer_edit(question.serial, EditAnswer::DontUpload);
        assert_eq!(
            transfers.logs.last().map(|(_, line)| line.as_str()),
            Some("Did not upload a save of /var/www/shop/config.php")
        );
        transfers.fill(&mut filled, true, start);
        assert!(filled.edit_changed.is_none());

        // An upload that ends well, then one that fails.
        let upload = SaveUpload {
            row: 1,
            copy: PathBuf::from(r"C:\penssh-test-nowhere\1\config.php"),
            facts: saved,
            folder: "/var/www/shop".to_owned(),
            name: "config.php".to_owned(),
            original: true,
        };
        transfers.edit_finished(
            EditDone::Saved {
                row: 1,
                upload: upload.clone(),
                result: Saved::Done(Some(RemoteFacts {
                    size: 3_500,
                    modified: Some(2_000),
                })),
            },
            start,
        );
        assert_eq!(
            transfers.logs.last().map(|(_, line)| line.as_str()),
            Some("Uploaded /var/www/shop/config.php after a save")
        );
        transfers.fill(&mut filled, true, start);
        assert!(filled.queue[0].status.starts_with("Saved "));
        transfers.edit_finished(
            EditDone::Saved {
                row: 1,
                upload,
                result: Saved::Failed("Permission denied.".to_owned()),
            },
            start,
        );
        transfers.fill(&mut filled, true, start);
        assert_eq!(filled.queue[0].status, "Not saved");
        assert_eq!(filled.queue[0].state, RowState::Editing);
        assert_eq!(
            filled.error.as_ref().map(|banner| banner.title.as_str()),
            Some("Could not upload config.php.")
        );
    });
}

#[test]
fn stop_removes_the_row_and_deletes_the_copy() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let root =
            std::env::temp_dir().join(format!("penssh-test-stop-{}", crate::profiles::new_id(&[])));
        let copy_folder = root.join("0123456789abcdef");
        std::fs::create_dir_all(&copy_folder).unwrap();
        std::fs::write(copy_folder.join("config.php"), b"<?php").unwrap();
        let mut transfers = transfers(Some(root.clone()));
        transfers.edits.add(
            5,
            &Folder::from_remote_path("/var/www/shop"),
            "config.php",
            copy_folder.clone(),
        );
        assert_eq!(transfers.edit_folders(), vec![copy_folder.clone()]);
        transfers.stop_editing(5);
        assert!(transfers.edits.rows().is_empty());
        assert_eq!(
            transfers.logs,
            vec![(
                LogLevel::Info,
                "Stopped editing /var/www/shop/config.php".to_owned()
            )]
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        while copy_folder.exists() && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(!copy_folder.exists(), "the copy is deleted");
        std::fs::remove_dir_all(&root).unwrap();
    });
}
