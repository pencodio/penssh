//! The window's queue journal (docs/spec.md, Milestone 9, "The journal"): the unfinished rows
//! are written to the window's journal file when they change (at most every 2 s while only
//! bytes move), and rows of earlier journals of the same host are taken back paused.
//!
//! Files are written in order on one blocking thread of the engine, so the window's task never
//! waits for the disk; a closing window waits for its last write. The writer reports each write
//! back: a failed one is tried again, journals taken over are deleted only once the window's own
//! journal holding their rows was written, and a write that keeps failing is logged.

use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Instant;

use tokio::task::JoinHandle;

use super::Transfers;
use crate::ssh::LogLevel;
use crate::transfer::journal::{self, Journal, Taken, Throttle, Write};

/// Failed writes in a row before the Log says so.
const FAILURES_LOGGED: u32 = 3;

/// What the journal's writer thread does.
enum Writing {
    /// Write the file; once it is on disk, delete these taken journals.
    Apply { write: Write, taken: Vec<PathBuf> },
    /// The file already holds the rows of these taken journals: they go.
    DropTaken(Vec<PathBuf>),
    /// The window's last write, after every write before it: the taken journals go when it
    /// works, else they are free again for the next window.
    Last { write: Write, taken: Vec<PathBuf> },
}

/// How a write ended, reported to the window.
struct Written {
    write: Write,
    /// Why it failed.
    error: Option<String>,
    /// The taken journals of a failed write, still to delete later.
    taken: Vec<PathBuf>,
}

/// A window's journal file and its writer.
pub(in crate::sftp) struct Keeping {
    host: String,
    title: String,
    throttle: Throttle,
    writes: Option<mpsc::Sender<Writing>>,
    results: mpsc::Receiver<Written>,
    writer: Option<JoinHandle<()>>,
    /// When the rows were last looked at.
    looked: Option<Instant>,
    /// Journals taken over that go once the window's own journal holds their rows.
    taken: Vec<PathBuf>,
    /// Failed writes since the last one that worked.
    failures: u32,
}

impl Keeping {
    /// Starts keeping a window's journal: names its file and starts its writer on the engine.
    ///
    /// @param path the window's journal file (see [`journal::new_window_path`]).
    /// @param host the host key.
    /// @param title the window title.
    /// @return the keeping.
    pub(in crate::sftp) fn start(path: PathBuf, host: String, title: String) -> Keeping {
        let (writes, received) = mpsc::channel::<Writing>();
        let (report, results) = mpsc::channel::<Written>();
        let writer = tokio::task::spawn_blocking(move || {
            for writing in received {
                match writing {
                    Writing::Apply { write, taken } => {
                        let outcome = journal::apply(&path, &write);
                        let failed = outcome.as_ref().err().map(ToString::to_string);
                        let back = if failed.is_none() {
                            journal::drop_taken(&taken);
                            Vec::new()
                        } else {
                            taken
                        };
                        let written = Written {
                            write,
                            error: failed,
                            taken: back,
                        };
                        if let Err(unsent) = report.send(written) {
                            // The window is gone: its taken journals are free again.
                            for file in &unsent.0.taken {
                                journal::release(file);
                            }
                        }
                    }
                    Writing::DropTaken(files) => journal::drop_taken(&files),
                    Writing::Last { write, taken } => {
                        if journal::apply(&path, &write).is_ok() {
                            journal::drop_taken(&taken);
                        } else {
                            for file in &taken {
                                journal::release(file);
                            }
                        }
                    }
                }
            }
            // The window closed: a later window of this host may take the file now.
            journal::release(&path);
        });
        Keeping {
            host,
            title,
            throttle: Throttle::default(),
            writes: Some(writes),
            results,
            writer: Some(writer),
            looked: None,
            taken: Vec::new(),
            failures: 0,
        }
    }

    /// Hands work to the writer thread.
    ///
    /// @param writing the work.
    fn send(&self, writing: Writing) {
        if let Some(writes) = &self.writes {
            let _ = writes.send(writing);
        }
    }

    /// Takes in the writer's reports.
    ///
    /// @return a Log line when writes keep failing.
    fn collect(&mut self) -> Option<String> {
        let mut line = None;
        while let Ok(written) = self.results.try_recv() {
            match written.error {
                None => {
                    self.throttle.confirm(&written.write);
                    self.failures = 0;
                }
                Some(reason) => {
                    self.throttle.failed(&written.write);
                    self.taken.extend(written.taken);
                    self.failures = self.failures.saturating_add(1);
                    if self.failures == FAILURES_LOGGED {
                        line = Some(format!(
                            "The list of unfinished transfers could not be saved: {reason}. \
                             Trying again; until it works they may not come back after PenSSH \
                             closes."
                        ));
                    }
                }
            }
        }
        line
    }
}

impl Transfers {
    /// Keeps the window's unfinished rows in a journal file from now on.
    ///
    /// @param keeping the journal file and its writer.
    pub(in crate::sftp) fn set_journal(&mut self, keeping: Keeping) {
        self.journal = Some(keeping);
    }

    /// Takes back the rows of earlier journals of this host: they come back paused, and the
    /// taken files are deleted once this window's journal holds their rows.
    ///
    /// @param taken the rows and files.
    pub(in crate::sftp) fn restore_journal(&mut self, mut taken: Taken) {
        self.queue.restore(std::mem::take(&mut taken.rows));
        if let Some(keeping) = &mut self.journal {
            keeping.taken.append(&mut taken.files);
        }
        self.dirty = true;
        self.keep_journal(Instant::now(), true);
    }

    /// Discard (2.1h): removes the rows taken back that were not resumed and deletes their part
    /// files (local ones at once, remote ones when connected).
    pub(in crate::sftp) fn discard_restored(&mut self) {
        self.queue.discard_restored();
        self.drop_parts();
        self.dirty = true;
        self.keep_journal(Instant::now(), true);
    }

    /// Writes the journal when the rows changed, or every 2 s at most while only bytes move; a
    /// failed write is tried again 2 s later.
    ///
    /// @param now the time.
    /// @param force write any change now (the connection dropped, the window closes).
    pub(in crate::sftp) fn keep_journal(&mut self, now: Instant, force: bool) {
        let changed = self.dirty;
        let Some(keeping) = &mut self.journal else {
            return;
        };
        if let Some(line) = keeping.collect() {
            self.logs.push((LogLevel::Warning, line));
            self.dirty = true;
        }
        let Some(keeping) = &mut self.journal else {
            return;
        };
        // Only moving bytes: the rows are looked at every 2 s at most.
        let recently = keeping
            .looked
            .is_some_and(|looked| now.saturating_duration_since(looked) < journal::THROTTLE);
        if !force && !changed && recently {
            return;
        }
        keeping.looked = Some(now);
        let rows = self.queue.journal_rows();
        let Some(keeping) = &mut self.journal else {
            return;
        };
        let current = Journal {
            version: journal::VERSION,
            host: keeping.host.clone(),
            title: keeping.title.clone(),
            rows,
        };
        if let Some(write) = keeping.throttle.decide(&current, now, force) {
            let taken = std::mem::take(&mut keeping.taken);
            keeping.send(Writing::Apply { write, taken });
        } else if !keeping.taken.is_empty() && keeping.throttle.settled(&current) {
            let files = std::mem::take(&mut keeping.taken);
            keeping.send(Writing::DropTaken(files));
        }
    }

    /// The window closes: writes the journal a last time; its file is let go once written.
    /// Taken journals still waiting go with a last write after every write in flight, so they
    /// are never let go while a write of their rows may still land; when it fails they stay,
    /// free for the next window.
    ///
    /// @return the writer, which ends after the last write.
    pub(in crate::sftp) fn finish_journal(&mut self) -> Option<JoinHandle<()>> {
        self.keep_journal(Instant::now(), true);
        let rows = self.queue.journal_rows();
        let mut keeping = self.journal.take()?;
        if !keeping.taken.is_empty() {
            // Taken journals still waiting go with one last write of the rows as they are,
            // after every write in flight: deleted only when it works, else free again.
            let current = Journal {
                version: journal::VERSION,
                host: keeping.host.clone(),
                title: keeping.title.clone(),
                rows,
            };
            let taken = std::mem::take(&mut keeping.taken);
            let write = if current.rows.is_empty() {
                Some(Write::Delete)
            } else {
                journal::to_text(&current).ok().map(Write::Save)
            };
            match write {
                Some(write) => keeping.send(Writing::Last { write, taken }),
                None => {
                    for file in &taken {
                        journal::release(file);
                    }
                }
            }
        }
        keeping.writes = None;
        keeping.writer.take()
    }
}

#[cfg(test)]
mod tests {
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
}
