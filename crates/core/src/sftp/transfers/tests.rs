//! Unit tests of this module.

use std::time::Instant;

use tokio::sync::mpsc;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64};

use super::{PaneRefresh, TransferDone, Transfers, classify, lock, upload_rows, written_files};
use crate::sftp::{Folder, Side};
use crate::ssh::LogLevel;
use crate::transfer::Direction;
use crate::transfer::conflict::DestEntry;
use crate::transfer::conflict::{Planned, PlannedFile};
use crate::transfer::queue::Work;
use crate::transfer::queue::{RowLabel, RowRequest, RowState, TarJob};
use crate::transfer::resume::PartFile;
use crate::transfer::tar_stream::{SentFile, StreamFile, TarReport};

fn request() -> RowRequest {
    RowRequest {
        direction: Direction::Upload,
        sources: vec![r"D:\Photos\IMG_1.jpg".to_owned()],
        destination: Folder::remote(vec!["srv".to_owned()]),
        label: RowLabel::One {
            name: "IMG_1.jpg".to_owned(),
            folder: false,
        },
        remove_sources: false,
    }
}

#[test]
fn a_stale_check_result_is_ignored() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let (done, mut reports) = mpsc::unbounded_channel();
        let mut transfers = Transfers::new(4, true, done);
        transfers.queue.set_online(true);
        transfers.finished(TransferDone::Rows {
            line: "Upload IMG_1.jpg to /srv".to_owned(),
            rows: vec![request()],
        });
        let serial = transfers
            .checking
            .as_ref()
            .map(|(serial, _)| *serial)
            .unwrap();
        let row = transfers.queue.rows(Instant::now())[0].id;
        transfers.finished(TransferDone::Checked {
            serial: serial - 1,
            row,
            result: Err("An older check.".to_owned()),
        });
        assert!(
            transfers.checking.is_some(),
            "the running check can still be stopped"
        );
        assert_eq!(
            transfers.queue.rows(Instant::now())[0].state,
            RowState::Checking
        );
        // The running check ends (no session here) and counts.
        let report = reports.recv().await.unwrap();
        transfers.finished(report);
        assert!(transfers.checking.is_none());
        assert_eq!(
            transfers.queue.rows(Instant::now())[0].state,
            RowState::Failed
        );
    });
}

#[test]
fn cancel_deletes_the_part_files_its_row_left() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let (done, _reports) = mpsc::unbounded_channel();
        let mut transfers = Transfers::new(4, false, done);
        let temp = std::env::temp_dir().join(format!(
            "penssh-cancel-test-{}",
            crate::profiles::new_id(&[])
        ));
        std::fs::create_dir_all(&temp).unwrap();
        let local_part = temp.join("IMG_1.jpg.penssh-part");
        std::fs::write(&local_part, b"half").unwrap();
        let now = Instant::now();
        let row = transfers.queue.add(RowRequest {
            direction: Direction::Download,
            sources: vec!["/srv/IMG_1.jpg".to_owned()],
            destination: Folder::from_local_path(&temp).unwrap(),
            label: RowLabel::One {
                name: "IMG_1.jpg".to_owned(),
                folder: false,
            },
            remove_sources: false,
        });
        transfers.queue.set_online(true);
        transfers.queue.next_work(now);
        let planned = Planned {
            files: vec![PlannedFile {
                relative: vec!["IMG_1.jpg".to_owned()],
                source: "/srv/IMG_1.jpg".to_owned(),
                size: 8,
                modified: Some(1_700_000_000),
                existing: None,
                failed: None,
            }],
            ..Planned::default()
        };
        transfers
            .queue
            .checked(row, planned, Vec::new(), Some(false), now);
        let work = transfers.queue.next_work(now);
        let Some(Work::File(job)) = work.first() else {
            panic!("the file starts: {work:?}");
        };
        // The download stopped after writing half its part file on this PC.
        job.track.set_part(PartFile {
            path: local_part.to_string_lossy().into_owned(),
            size: 8,
            modified: Some(1_700_000_000),
        });
        transfers.pause(row);
        assert!(local_part.exists(), "Pause keeps the part file");
        // An upload part a cancelled job could not remove waits for the clean-up too.
        lock(&transfers.pool)
            .leftovers
            .push("/srv/.a.jpg.penssh-part".to_owned());

        transfers.cancel(row);
        assert_eq!(
            transfers.orphans,
            vec!["/srv/.a.jpg.penssh-part".to_owned()],
            "not connected: the clean-up waits for the next connection"
        );
        assert!(!transfers.cleaning);
        for _ in 0..100 {
            if !local_part.exists() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert!(!local_part.exists(), "Cancel deletes the part file");
        std::fs::remove_dir_all(&temp).unwrap();
    });
}

#[test]
fn fifty_plain_files_of_one_folder_are_one_row() {
    let temp =
        std::env::temp_dir().join(format!("penssh-rows-test-{}", crate::profiles::new_id(&[])));
    std::fs::create_dir_all(temp.join("sub")).unwrap();
    let mut paths = vec![temp.join("sub")];
    for index in 0..50 {
        let path = temp.join(format!("f{index:02}.txt"));
        std::fs::write(&path, b"x").unwrap();
        paths.push(path);
    }
    let to = Folder::remote(vec!["srv".to_owned()]);
    let rows = upload_rows(&paths, &to, false);
    let few = upload_rows(&paths[..40], &to, false);
    let _ = std::fs::remove_dir_all(&temp);
    assert_eq!(rows.len(), 2);
    assert_eq!(
        rows[0].label,
        RowLabel::One {
            name: "sub".to_owned(),
            folder: true
        }
    );
    assert_eq!(rows[1].label, RowLabel::Files(50));
    assert_eq!(rows[1].sources.len(), 50);
    assert_eq!(few.len(), 40);
}

/// A batch of three files under /srv.
fn batch(overwrite: bool, recheck: bool) -> TarJob {
    let file = |name: &str| StreamFile {
        relative: vec![name.to_owned()],
        source: format!("D:\\{name}"),
        size: 10,
        modified: Some(1_000),
        mode: None,
    };
    TarJob {
        job: 1,
        row: 1,
        destination: "/srv".to_owned(),
        folders: Vec::new(),
        files: vec![file("a"), file("b"), file("c")],
        sent: Vec::new(),
        existing_folders: vec!["/srv".to_owned()],
        overwrite,
        recheck,
        progress: Arc::new(AtomicU64::new(0)),
        unpacking: Arc::new(AtomicBool::new(false)),
        report: Default::default(),
    }
}

#[test]
fn a_batch_sorts_what_it_finds_at_its_paths() {
    let found = |name: &str, folder: bool, size: u64| DestEntry {
        name: name.to_owned(),
        folder,
        size,
        modified: Some(1_000),
        permissions: None,
    };
    let present = vec![
        (0, found("a", false, 10)),
        (1, found("b", false, 4)),
        (2, found("c", true, 0)),
    ];
    // A first try: anything there asks or fails.
    let (clashes, already) = classify(&batch(false, false), present.clone());
    assert_eq!(
        clashes.iter().map(|(index, _)| *index).collect::<Vec<_>>(),
        [0, 1, 2]
    );
    assert!(already.is_empty());
    // A restart: the same size and time is done.
    let (clashes, already) = classify(&batch(false, true), present.clone());
    assert_eq!(already, [0]);
    assert_eq!(
        clashes.iter().map(|(index, _)| *index).collect::<Vec<_>>(),
        [1, 2]
    );
    // An overwrite batch replaces files, never a folder.
    let (clashes, already) = classify(&batch(true, false), present);
    assert!(already.is_empty());
    assert_eq!(
        clashes.iter().map(|(index, _)| *index).collect::<Vec<_>>(),
        [2]
    );
}

#[test]
fn a_failed_unpack_cleans_up_only_the_files_tar_named() {
    let job = batch(false, false);
    let sent: Vec<SentFile> = ["a", "b", "c"]
        .iter()
        .map(|name| SentFile {
            path: format!("/srv/{name}"),
            size: 10,
            modified: Some(1_000),
            original: None,
        })
        .collect();
    // "a" appeared in the destination after the batch listed /srv: tar -k refused it.
    // "b" was written. tar never got to "c".
    *job.report.lock().unwrap() = TarReport::new(
        b"a\nb\n",
        b"tar: a: Cannot open: File exists\ntar: Exiting with failure status due to previous errors\n",
    );
    let touched = written_files(&job, &[0, 1, 2], &sent);
    assert_eq!(
        touched
            .iter()
            .map(|file| file.path.as_str())
            .collect::<Vec<_>>(),
        ["/srv/b"]
    );
    // The indexes are those of the job's files: a file left out of the archive is skipped.
    let touched = written_files(&job, &[1, 2], &sent[1..]);
    assert_eq!(touched.len(), 1);
    assert_eq!(touched[0].path, "/srv/b");
    // tar printed nothing (it never ran): nothing is touched.
    *job.report.lock().unwrap() = TarReport::default();
    assert!(written_files(&job, &[0, 1, 2], &sent).is_empty());
}

#[test]
fn transfers_start_once_the_server_is_prepared() {
    let (done, _reports) = mpsc::unbounded_channel();
    let mut transfers = Transfers::new(4, true, done);
    transfers.queue.set_ready(false);
    // An answer for an older connection is ignored.
    transfers.prepared(7, Some(true), Ok("/home/a/.penssh-tmp".to_owned()));
    assert!(lock(&transfers.pool).temp.is_none());
    assert!(transfers.logs.is_empty());

    transfers.prepared(0, Some(true), Ok("/home/a/.penssh-tmp".to_owned()));
    assert_eq!(
        lock(&transfers.pool).temp.as_deref(),
        Some("/home/a/.penssh-tmp")
    );
    assert_eq!(
        transfers.logs,
        vec![(LogLevel::Info, "tar found on the server".to_owned())]
    );

    transfers.logs.clear();
    transfers.prepared(0, None, Err("Permission denied.".to_owned()));
    assert!(lock(&transfers.pool).temp.is_none());
    assert_eq!(
        transfers.logs,
        vec![(
            LogLevel::Warning,
            "Could not use the server temp folder ~/.penssh-tmp/: Permission denied. Tar \
             batches and part files go to the destination folders."
                .to_owned()
        )]
    );
}

/// An upload of `a.jpg` into a folder.
///
/// @param folder the destination folder.
/// @return the job.
fn upload_into(folder: &str) -> crate::transfer::queue::FileJob {
    crate::transfer::queue::FileJob {
        job: 1,
        row: 1,
        direction: Direction::Upload,
        source: r"D:\a.jpg".to_owned(),
        folder: folder.to_owned(),
        name: "a.jpg".to_owned(),
        size: 5,
        modified: None,
        overwrite: false,
        recheck: false,
        agreed: None,
        resume: None,
        progress: Arc::new(AtomicU64::new(0)),
        track: Arc::default(),
    }
}

/// Chooses an upload's part file with a rename try that takes a few turns and works everywhere
/// but in /other.
///
/// @param pool the sessions.
/// @param job the upload.
/// @param tries records each try as "<temp> -> <folder>".
/// @return the part file's path.
async fn choose_part(
    pool: &super::SharedPool,
    job: &crate::transfer::queue::FileJob,
    tries: &std::cell::RefCell<Vec<String>>,
) -> String {
    let folder = job.folder.clone();
    super::runners::choose_upload_part(pool, job, move |temp: String| async move {
        tries.borrow_mut().push(format!("{temp} -> {folder}"));
        for _ in 0..5 {
            tokio::task::yield_now().await;
        }
        folder != "/other"
    })
    .await
}

#[test]
fn uploads_into_one_folder_share_one_rename_try() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    runtime.block_on(async {
        let pool: super::SharedPool = Arc::new(std::sync::Mutex::new(super::Pool::default()));
        let tries = std::cell::RefCell::new(Vec::new());
        let srv = upload_into("/srv");
        let other = upload_into("/other");

        // No temp folder: the part file goes in the destination folder, nothing is tried.
        assert_eq!(
            choose_part(&pool, &srv, &tries).await,
            "/srv/.a.jpg.penssh-part"
        );
        assert!(tries.borrow().is_empty());

        lock(&pool).temp = Some("/home/a/.penssh-tmp".to_owned());
        let (first, second, third, elsewhere) = tokio::join!(
            choose_part(&pool, &srv, &tries),
            choose_part(&pool, &srv, &tries),
            choose_part(&pool, &srv, &tries),
            choose_part(&pool, &other, &tries)
        );
        assert_eq!(
            *tries.borrow(),
            [
                "/home/a/.penssh-tmp -> /srv",
                "/home/a/.penssh-tmp -> /other"
            ],
            "one try per folder while the jobs wait for it"
        );
        for part in [&first, &second, &third] {
            assert!(part.starts_with("/home/a/.penssh-tmp/"), "{part}");
        }
        assert_ne!(first, second, "each upload has its own part file");
        assert_eq!(elsewhere, "/other/.a.jpg.penssh-part");

        // Later uploads use what the try found; a new connection tries again.
        choose_part(&pool, &srv, &tries).await;
        assert_eq!(tries.borrow().len(), 2);
        lock(&pool).renames.clear();
        choose_part(&pool, &srv, &tries).await;
        assert_eq!(tries.borrow().len(), 3);
    });
}

#[test]
fn a_rename_try_runs_to_its_end_when_its_job_stops_waiting() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    runtime.block_on(async {
        let cleaned = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = Arc::clone(&cleaned);
        let waiting = super::runners::try_to_end(async move {
            // The rename, then the removal of the empty file, take a few turns.
            for _ in 0..5 {
                tokio::task::yield_now().await;
            }
            flag.store(true, std::sync::atomic::Ordering::SeqCst);
            true
        });
        // The job is stopped while the try runs: it stops waiting at once.
        tokio::select! {
            biased;
            _ = waiting => panic!("the try cannot have ended yet"),
            () = std::future::ready(()) => {}
        }
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
        assert!(cleaned.load(std::sync::atomic::Ordering::SeqCst));
    });
}

#[test]
fn a_row_that_ended_asks_a_quiet_refresh_of_its_destination_pane() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    runtime.block_on(async {
        let (done, _reports) = mpsc::unbounded_channel();
        let mut transfers = Transfers::new(4, false, done);
        transfers.queue.set_online(true);
        let downloads = Folder::local("D:", vec!["Downloads".to_owned()]);
        let mut download = request();
        download.direction = Direction::Download;
        download.destination = downloads.clone();
        let now = Instant::now();
        for row in [request(), download] {
            let id = transfers.queue.add(row);
            let _ = transfers.queue.next_work(now);
            transfers
                .queue
                .check_failed(id, "No such file or folder.", now);
            let _ = transfers.queue.next_work(now);
        }
        let quiet = |side, folder| PaneRefresh {
            side,
            folders: vec![folder],
            select: None,
            quiet: true,
            gone: Vec::new(),
        };
        assert_eq!(
            transfers.take_refreshes(),
            vec![
                quiet(Side::Remote, Folder::remote(vec!["srv".to_owned()])),
                quiet(Side::Local, downloads),
            ]
        );
        assert!(transfers.take_refreshes().is_empty());
    });
}
