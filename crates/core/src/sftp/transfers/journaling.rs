//! The window's queue journal (docs/spec.md, Milestone 9, "The journal"): the unfinished rows
//! are written to the window's journal file when they change (at most every 2 s while only
//! bytes move), and rows of earlier journals of the same host are taken back paused.
//!
//! Files are written in order on one blocking thread of the engine, so the window's task never
//! waits for the disk; a closing window waits for its last write.

use std::path::PathBuf;
use std::time::Instant;

use tokio::task::JoinHandle;

use super::Transfers;
use crate::transfer::journal::{self, Journal, Taken, Throttle, Write};

/// What the journal's writer thread does.
enum Writing {
    Apply(Write),
    /// The journal holds the rows of these taken files now: they go.
    DropTaken(Vec<PathBuf>),
}

/// A window's journal file and its writer.
pub(in crate::sftp) struct Keeping {
    host: String,
    title: String,
    throttle: Throttle,
    writes: Option<std::sync::mpsc::Sender<Writing>>,
    writer: Option<JoinHandle<()>>,
    /// When the rows were last looked at.
    looked: Option<Instant>,
    /// Journals taken over that go once the window's own journal was written.
    taken: Vec<PathBuf>,
}

impl Keeping {
    /// Starts keeping a window's journal: names its file and starts its writer on the engine.
    ///
    /// @param path the window's journal file (see [`journal::new_window_path`]).
    /// @param host the host key.
    /// @param title the window title.
    /// @return the keeping.
    pub(in crate::sftp) fn start(path: PathBuf, host: String, title: String) -> Keeping {
        let (writes, received) = std::sync::mpsc::channel::<Writing>();
        let file = path;
        let writer = tokio::task::spawn_blocking(move || {
            for writing in received {
                match writing {
                    Writing::Apply(write) => {
                        let _ = journal::apply(&file, &write);
                    }
                    Writing::DropTaken(files) => journal::drop_taken(&files),
                }
            }
            // The window closed: a later window of this host may take the file now.
            journal::release(&file);
        });
        Keeping {
            host,
            title,
            throttle: Throttle::default(),
            writes: Some(writes),
            writer: Some(writer),
            looked: None,
            taken: Vec::new(),
        }
    }

    /// Hands a write to the writer thread.
    ///
    /// @param writing the write.
    fn send(&self, writing: Writing) {
        if let Some(writes) = &self.writes {
            let _ = writes.send(writing);
        }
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
    pub(in crate::sftp) fn restore_journal(&mut self, taken: Taken) {
        self.queue.restore(taken.rows);
        if let Some(keeping) = &mut self.journal {
            keeping.taken.extend(taken.files);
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

    /// Writes the journal when the rows changed, or every 2 s at most while only bytes move.
    ///
    /// @param now the time.
    /// @param force write any change now (the connection dropped, the window closes).
    pub(in crate::sftp) fn keep_journal(&mut self, now: Instant, force: bool) {
        let changed = self.dirty;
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
        let decided = keeping.throttle.decide(&current, now, force);
        if let Some(write) = decided {
            keeping.send(Writing::Apply(write));
        }
        // Taken files go once the rows they held are in this window's file (written first).
        if !keeping.taken.is_empty() {
            let files = std::mem::take(&mut keeping.taken);
            keeping.send(Writing::DropTaken(files));
        }
    }

    /// The window closes: writes the journal a last time; its file is let go once written.
    ///
    /// @return the writer, which ends after the last write.
    pub(in crate::sftp) fn finish_journal(&mut self) -> Option<JoinHandle<()>> {
        self.keep_journal(Instant::now(), true);
        let mut keeping = self.journal.take()?;
        keeping.writes = None;
        keeping.writer.take()
    }
}

#[cfg(test)]
mod tests {
    use tokio::sync::mpsc;

    use super::{Keeping, Transfers};
    use crate::transfer::journal::{JournalFile, JournalRow, Taken, from_text};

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
}
