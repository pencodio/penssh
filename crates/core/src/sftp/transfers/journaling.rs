//! The window's queue journal (docs/spec.md, Milestone 9, "The journal"): the unfinished rows
//! are written to the window's journal file when they change (at most every 2 s while only
//! bytes move), and rows of earlier journals of the same host are taken back paused.
//!
//! The rows are looked at only when the queue's journal version says they changed, every 2 s
//! while bytes move, or when a change waits for a write in flight. Files are turned into text
//! and written in order on one blocking thread of the engine, so the window's task never waits
//! for the disk; a closing window waits for its last write. The writer reports each write
//! back: a failed one is tried again, journals taken over are deleted only once the window's own
//! journal holding their rows was written, and a write that keeps failing is logged.

use std::path::PathBuf;
use std::sync::{Arc, mpsc};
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
    /// The queue's journal version at the last look.
    seen: Option<u64>,
    /// How often the rows were built (for tests).
    #[cfg(test)]
    built: u32,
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
            seen: None,
            #[cfg(test)]
            built: 0,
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
    /// failed write is tried again 2 s later. The rows are built only when the queue's journal
    /// version changed, the 2 s look is due, a change waits for a write in flight, or on force.
    ///
    /// @param now the time.
    /// @param force write any change now (the connection dropped, the window closes).
    pub(in crate::sftp) fn keep_journal(&mut self, now: Instant, force: bool) {
        let version = self.queue.journal_version();
        let Some(keeping) = &mut self.journal else {
            return;
        };
        if let Some(line) = keeping.collect() {
            self.logs.push((LogLevel::Warning, line));
            self.dirty = true;
        }
        let changed = keeping.seen != Some(version) || keeping.throttle.held_back();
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
        keeping.seen = Some(version);
        #[cfg(test)]
        {
            keeping.built += 1;
        }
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
                Write::Delete
            } else {
                Write::Save(Arc::new(current))
            };
            keeping.send(Writing::Last { write, taken });
        }
        keeping.writes = None;
        keeping.writer.take()
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod timing_tests;
