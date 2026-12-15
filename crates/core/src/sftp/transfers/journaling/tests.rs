//! Unit tests of the window's queue journal.

use tokio::sync::mpsc;

use super::{Keeping, Transfers, Writing, Written};
use crate::transfer::journal::{self, JournalFile, JournalRow, Taken, Write, from_text};

/// A journal row of one upload that left a part file on the server.
///
/// @return the row.
fn kept_row() -> JournalRow {
    JournalRow {
        upload: true,
        sources: vec![r"D:\Videos\big.mp4".to_owned()],
        drive: String::new(),
        folder: vec!["srv".to_owned()],
        kind: "file".to_owned(),
        name: "big.mp4".to_owned(),
        count: 0,
        paused: false,
        files: vec![JournalFile {
            relative: vec!["big.mp4".to_owned()],
            source: r"D:\Videos\big.mp4".to_owned(),
            destination: "/srv/big.mp4".to_owned(),
            size: 9_000,
            modified: Some(1_700_000_000),
            part: Some("/srv/.big.mp4.penssh-part".to_owned()),
            written: 4_000,
            answer: None,
            skipped: false,
        }],
        remove_sources: false,
    }
}

#[test]
fn the_window_keeps_taken_rows_in_its_own_journal_and_deletes_it_when_none_is_left() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let folder = std::env::temp_dir().join(format!(
            "penssh-journaling-test-{}",
            crate::profiles::new_id(&[])
        ));
        std::fs::create_dir_all(&folder).unwrap();
        let own = folder.join("instance-test-w1.toml");
        let taken_file = folder.join("instance-test-t1.toml");
        std::fs::write(&taken_file, "version = 1").unwrap();

        let (done, _reports) = mpsc::unbounded_channel();
        let mut transfers = Transfers::new(4, false, done);
        transfers.set_journal(Keeping::start(
            own.clone(),
            "profile/ab12".to_owned(),
            "web-01".to_owned(),
        ));
        transfers.restore_journal(Taken {
            rows: vec![kept_row()],
            files: vec![taken_file.clone()],
        });
        transfers.finish_journal().unwrap().await.unwrap();
        assert!(!taken_file.exists(), "the taken journal goes");
        let journal = from_text(&std::fs::read_to_string(&own).unwrap()).unwrap();
        assert_eq!(
            (journal.host.as_str(), journal.title.as_str()),
            ("profile/ab12", "web-01")
        );
        assert_eq!(journal.rows.len(), 1);
        assert!(journal.rows[0].paused, "taken rows wait for Resume");
        assert_eq!(journal.rows[0].files, kept_row().files);

        // Discard leaves no row: the file goes.
        let (done, _reports) = mpsc::unbounded_channel();
        let mut later = Transfers::new(4, false, done);
        let second = folder.join("instance-test-w2.toml");
        later.set_journal(Keeping::start(
            second.clone(),
            "profile/ab12".to_owned(),
            "web-01".to_owned(),
        ));
        later.restore_journal(Taken {
            rows: vec![kept_row()],
            files: Vec::new(),
        });
        later.discard_restored();
        later.finish_journal().unwrap().await.unwrap();
        assert!(!second.exists());
        assert_eq!(
            later.orphans,
            vec!["/srv/.big.mp4.penssh-part".to_owned()],
            "the server part goes at the next connection"
        );
        std::fs::remove_dir_all(&folder).unwrap();
    });
}

#[test]
fn taken_journals_stay_until_the_own_journal_is_written_and_a_failing_write_is_logged() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let folder = std::env::temp_dir().join(format!(
            "penssh-journaling-fail-{}",
            crate::profiles::new_id(&[])
        ));
        // A folder where the journal file should be: every write fails.
        let own = folder.join("instance-test-w1.toml");
        std::fs::create_dir_all(own.join("in-the-way")).unwrap();
        let taken_file = folder.join("instance-test-t1.toml");
        std::fs::write(&taken_file, "version = 1").unwrap();

        let (done, _reports) = mpsc::unbounded_channel();
        let mut transfers = Transfers::new(4, false, done);
        transfers.set_journal(Keeping::start(
            own.clone(),
            "profile/ab12".to_owned(),
            "web-01".to_owned(),
        ));
        transfers.restore_journal(Taken {
            rows: vec![kept_row()],
            files: vec![taken_file.clone()],
        });
        let mut now = std::time::Instant::now();
        let mut logged = false;
        for _ in 0..200 {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            now += crate::transfer::journal::THROTTLE;
            transfers.keep_journal(now, false);
            if transfers.logs.iter().any(|(_, line)| {
                line.starts_with("The list of unfinished transfers could not be saved")
            }) {
                logged = true;
                break;
            }
        }
        assert!(logged, "{:?}", transfers.logs);
        assert!(taken_file.exists(), "kept while its rows are not saved");
        // The disk works again: the next try writes, then the taken journal goes.
        std::fs::remove_dir_all(&own).unwrap();
        for _ in 0..200 {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            now += crate::transfer::journal::THROTTLE;
            transfers.keep_journal(now, false);
            if own.is_file() && !taken_file.exists() {
                break;
            }
        }
        assert!(own.is_file());
        assert!(!taken_file.exists());
        transfers.finish_journal().unwrap().await.unwrap();
        std::fs::remove_dir_all(&folder).unwrap();
    });
}

#[test]
fn a_taken_journal_stays_in_use_while_a_later_write_without_it_is_in_flight() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let folder = std::env::temp_dir().join(format!(
            "penssh-journaling-race-{}",
            crate::profiles::new_id(&[])
        ));
        std::fs::create_dir_all(&folder).unwrap();
        // Held by this window, as a take holds it.
        let taken_file = journal::new_window_path(&folder, "instance-race");
        let taken_name = taken_file
            .file_name()
            .unwrap()
            .to_string_lossy()
            .to_string();

        let (done, _reports) = mpsc::unbounded_channel();
        let mut transfers = Transfers::new(4, false, done);
        let mut keeping = Keeping::start(
            folder.join("instance-race-own.toml"),
            "profile/ab12".to_owned(),
            "web-01".to_owned(),
        );
        // The test plays the writer thread, to order the writes and their reports.
        let (writes, received) = std::sync::mpsc::channel::<Writing>();
        let (report, results) = std::sync::mpsc::channel::<Written>();
        keeping.writes = Some(writes);
        keeping.results = results;
        transfers.set_journal(keeping);
        transfers.restore_journal(Taken {
            rows: vec![kept_row()],
            files: vec![taken_file.clone()],
        });

        // The first write carries the taken journal.
        let now = std::time::Instant::now();
        transfers.keep_journal(now, true);
        let Ok(Writing::Apply {
            write: first,
            taken,
        }) = received.try_recv()
        else {
            panic!("the first write is sent");
        };
        assert_eq!(taken, vec![taken_file.clone()]);
        // A forced second write goes before the first one's report came in.
        transfers.discard_restored();
        transfers.keep_journal(now, true);
        let Ok(Writing::Apply {
            write: second,
            taken: none,
        }) = received.try_recv()
        else {
            panic!("the second write is sent");
        };
        assert_eq!(second, Write::Delete);
        assert!(none.is_empty());
        // The first write failed; the second may still land.
        report
            .send(Written {
                write: first,
                error: Some("disk full".to_owned()),
                taken,
            })
            .unwrap();

        let _writer = transfers.finish_journal();
        assert!(
            journal::is_live(&taken_name),
            "never let go while a write of its rows may still land"
        );
        let Ok(Writing::Last { taken, .. }) = received.try_recv() else {
            panic!("the last write carries the taken journal");
        };
        assert_eq!(taken, vec![taken_file.clone()]);
        journal::release(&taken_file);
        std::fs::remove_dir_all(&folder).unwrap();
    });
}

/// Hands the window's writes back as written, playing the writer thread.
///
/// @param received the writes.
/// @param report where the writer reports.
/// @return the journals saved.
fn confirm_all(
    received: &std::sync::mpsc::Receiver<Writing>,
    report: &std::sync::mpsc::Sender<Written>,
) -> Vec<journal::Journal> {
    let mut saved = Vec::new();
    while let Ok(writing) = received.try_recv() {
        if let Writing::Apply { write, taken } = writing {
            if let Write::Save(kept) = &write {
                saved.push((**kept).clone());
            }
            report
                .send(Written {
                    write,
                    error: None,
                    taken,
                })
                .unwrap();
        }
    }
    saved
}

#[test]
fn the_rows_are_built_again_only_after_a_change_or_every_2_s() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let (done, _reports) = mpsc::unbounded_channel();
        let mut transfers = Transfers::new(4, false, done);
        let mut keeping = Keeping::start(
            std::env::temp_dir().join("penssh-journaling-unused.toml"),
            "profile/ab12".to_owned(),
            "web-01".to_owned(),
        );
        let (writes, received) = std::sync::mpsc::channel::<Writing>();
        let (report, results) = std::sync::mpsc::channel::<Written>();
        keeping.writes = Some(writes);
        keeping.results = results;
        transfers.set_journal(keeping);
        transfers.restore_journal(Taken {
            rows: vec![kept_row()],
            files: Vec::new(),
        });
        let built = |transfers: &Transfers| transfers.journal.as_ref().unwrap().built;
        assert_eq!(built(&transfers), 1);
        assert_eq!(confirm_all(&received, &report).len(), 1);

        // Other changes of the window (a publish, a tick) do not build the rows again.
        let start = std::time::Instant::now();
        let mut now = start;
        for _ in 0..10 {
            now += std::time::Duration::from_millis(100);
            transfers.dirty = true;
            transfers.keep_journal(now, false);
            let mut snapshot = crate::sftp::fake::empty_snapshot("web-01", "");
            transfers.fill(&mut snapshot, true, now);
        }
        assert_eq!(built(&transfers), 1, "nothing the journal keeps changed");
        assert!(confirm_all(&received, &report).is_empty());

        // The 2 s look builds them, and writes nothing when they are the same.
        now = start + journal::THROTTLE;
        transfers.keep_journal(now, false);
        assert_eq!(built(&transfers), 2);
        assert!(confirm_all(&received, &report).is_empty());

        // A change the journal keeps is written at once.
        let row = transfers.queue.rows(now)[0].id;
        transfers.queue.resume(row);
        now += std::time::Duration::from_millis(100);
        transfers.keep_journal(now, false);
        assert_eq!(built(&transfers), 3);
        let saved = confirm_all(&received, &report);
        assert_eq!(saved.len(), 1);
        assert!(
            !saved[0].rows[0].paused,
            "the resumed row is written at once"
        );
        transfers.keep_journal(now + std::time::Duration::from_millis(100), false);
        assert_eq!(built(&transfers), 3);
    });
}

#[test]
fn a_journal_that_cannot_become_text_is_logged_after_3_tries() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let folder = std::env::temp_dir().join(format!(
            "penssh-journaling-no-text-{}",
            crate::profiles::new_id(&[])
        ));
        std::fs::create_dir_all(&folder).unwrap();
        let own = folder.join("instance-test-w1.toml");
        let taken_file = folder.join("instance-test-t1.toml");
        std::fs::write(&taken_file, "version = 1").unwrap();
        let (done, _reports) = mpsc::unbounded_channel();
        let mut transfers = Transfers::new(4, false, done);
        transfers.set_journal(Keeping::start(
            own.clone(),
            "profile/ab12".to_owned(),
            journal::UNWRITABLE_TITLE.to_owned(),
        ));
        transfers.restore_journal(Taken {
            rows: vec![kept_row()],
            files: vec![taken_file.clone()],
        });
        let mut now = std::time::Instant::now();
        let mut tries = 0;
        let is_logged = |transfers: &Transfers| {
            transfers.logs.iter().any(|(_, line)| {
                line.starts_with("The list of unfinished transfers could not be saved")
            })
        };
        while !is_logged(&transfers) && tries < 200 {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            now += journal::THROTTLE;
            transfers.keep_journal(now, false);
            tries += 1;
        }
        assert!(is_logged(&transfers), "{:?}", transfers.logs);
        assert!(!own.exists(), "nothing was written");
        assert!(taken_file.exists(), "kept while its rows are not saved");
        transfers.finish_journal().unwrap().await.unwrap();
        assert!(taken_file.exists(), "the last write failed too: it stays");
        std::fs::remove_dir_all(&folder).unwrap();
    });
}
