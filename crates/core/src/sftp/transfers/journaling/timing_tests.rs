//! A timing note of the queue's bookkeeping on the window's task, not a check: a download row
//! of many small files sent one by one (downloads never use tar), and "Overwrite all" on as many
//! files, with the time each 100 ms tick spends in queue events, speed samples, the journal and
//! the publish. It prints a table; the checks of the same paths are the queue's and the
//! journal's own tests.
//!
//! Run it with
//! `scripts\build.ps1 test -p penssh-core --release queue_bookkeeping_timing -- --ignored --nocapture`
//! (it is ignored in normal test runs);
//! `PENSSH_TIMING_FILES` sets the number of files (2 000 when not set).

use std::sync::mpsc;
use std::time::{Duration, Instant};

use super::{Keeping, Transfers, Writing, Written};
use crate::sftp::Folder;
use crate::transfer::Direction;
use crate::transfer::conflict::{ClashAnswer, DestEntry, Planned, PlannedFile, PlannedFolder};
use crate::transfer::queue::{FileJob, FileOutcome, RowLabel, RowRequest, Work};
use crate::transfer::resume::PartFile;

/// Files finished per 100 ms tick in the runs (small files on a fast link).
const ROUNDS_PER_TICK: usize = 10;

/// The time spent in each part of the window's work.
#[derive(Debug, Default)]
struct Spent {
    ticks: u32,
    events: Duration,
    events_max: Duration,
    sample: Duration,
    sample_max: Duration,
    journal: Duration,
    journal_max: Duration,
    publish: Duration,
    publish_max: Duration,
    writes: usize,
}

impl Spent {
    /// Adds one tick's times.
    ///
    /// @param events the queue events of the tick.
    /// @param sample the speed sample.
    /// @param journal the tick's look at the journal.
    /// @param publish the publish (rows, summary, question and its own look at the journal).
    fn add(&mut self, events: Duration, sample: Duration, journal: Duration, publish: Duration) {
        self.ticks += 1;
        self.events += events;
        self.events_max = self.events_max.max(events);
        self.sample += sample;
        self.sample_max = self.sample_max.max(sample);
        self.journal += journal;
        self.journal_max = self.journal_max.max(journal);
        self.publish += publish;
        self.publish_max = self.publish_max.max(publish);
    }

    /// One line of the table.
    ///
    /// @param name the run's name.
    /// @return the line.
    fn line(&self, name: &str) -> String {
        let average = |total: Duration| total / self.ticks.max(1);
        format!(
            "{name}: {} ticks, {} journal writes; per tick average (max) in ms: events {:.3} ({:.3}), \
             sample {:.3} ({:.3}), keep_journal {:.3} ({:.3}), publish {:.3} ({:.3}); total {:.1} ms",
            self.ticks,
            self.writes,
            millis(average(self.events)),
            millis(self.events_max),
            millis(average(self.sample)),
            millis(self.sample_max),
            millis(average(self.journal)),
            millis(self.journal_max),
            millis(average(self.publish)),
            millis(self.publish_max),
            millis(self.events + self.sample + self.journal + self.publish),
        )
    }
}

/// A duration in milliseconds.
///
/// @param duration the duration.
/// @return the milliseconds.
fn millis(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

/// Plays the journal's writer: every write is confirmed at once, without the disk.
///
/// @param received the writes the window handed over.
/// @param report where the writer reports.
/// @return how many writes there were.
fn confirm_writes(received: &mpsc::Receiver<Writing>, report: &mpsc::Sender<Written>) -> usize {
    let mut count = 0;
    while let Ok(writing) = received.try_recv() {
        if let Writing::Apply { write, .. } = writing {
            count += 1;
            let _ = report.send(Written {
                write,
                error: None,
                taken: Vec::new(),
            });
        }
    }
    count
}

/// The checked files of the run's row.
///
/// @param files how many.
/// @param clash every file exists already (older) in the destination.
/// @return the plan.
fn plan(files: usize, clash: bool) -> Planned {
    let mut planned = Planned {
        files: Vec::new(),
        folders: vec![PlannedFolder {
            relative: vec!["Photos".to_owned()],
            modified: Some(1_700_000_000),
            create: !clash,
        }],
        taken: std::collections::HashMap::new(),
    };
    planned.taken.insert(Vec::new(), Default::default());
    let mut names = std::collections::HashSet::new();
    for index in 0..files {
        let name = format!("IMG_{index:05}.jpg");
        let existing = clash.then(|| DestEntry {
            name: name.clone(),
            folder: false,
            size: 150_000,
            modified: Some(1_600_000_000),
            permissions: None,
        });
        names.insert(name.clone());
        planned.files.push(PlannedFile {
            relative: vec!["Photos".to_owned(), name.clone()],
            source: format!("/srv/Photos/{name}"),
            size: 200_000,
            modified: Some(1_700_000_000),
            existing,
            failed: None,
        });
    }
    if clash {
        planned.taken.insert(vec!["Photos".to_owned()], names);
    }
    planned
}

/// Starts what the queue says and notes the files that run; a file's job made its part file
/// and wrote half of it.
///
/// @param transfers the transfers.
/// @param now the time.
/// @param running where the running files go.
fn start_work(transfers: &mut Transfers, now: Instant, running: &mut Vec<FileJob>) {
    for work in transfers.queue.next_work(now) {
        match work {
            Work::Folders { job, .. } => transfers.queue.folders_made(job, Vec::new(), now),
            Work::FolderTimes { job, .. } => transfers.queue.times_set(job, now),
            Work::File(job) => {
                job.track.set_part(PartFile {
                    path: format!(r"D:\Backup\Photos\.{}.penssh-part", job.name),
                    size: job.size,
                    modified: job.modified,
                });
                job.progress
                    .store(job.size / 2, std::sync::atomic::Ordering::Relaxed);
                running.push(job);
            }
            Work::Check { .. } | Work::Tar(_) | Work::TarCleanup { .. } => {}
        }
    }
}

/// Runs one download row through the window's loop and times it.
///
/// @param files how many files.
/// @param clash every file exists: the dialog's Overwrite with "do the same" answers them.
/// @return the times.
fn run(files: usize, clash: bool) -> Spent {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let (done, _reports) = tokio::sync::mpsc::unbounded_channel();
        let mut transfers = Transfers::new(4, false, done);
        let mut keeping = Keeping::start(
            std::env::temp_dir().join("penssh-timing-unused.toml"),
            "profile/ab12".to_owned(),
            "web-01".to_owned(),
        );
        let (writes, received) = mpsc::channel::<Writing>();
        let (report, results) = mpsc::channel::<Written>();
        keeping.writes = Some(writes);
        keeping.results = results;
        transfers.set_journal(keeping);
        transfers.queue.set_online(true);
        transfers.queue.set_tar_found(Some(false));
        transfers.queue.add(RowRequest {
            direction: Direction::Download,
            sources: vec!["/srv/Photos".to_owned()],
            destination: Folder::local("D:", vec!["Backup".to_owned()]),
            label: RowLabel::One {
                name: "Photos".to_owned(),
                folder: true,
            },
            remove_sources: false,
        });
        let mut now = Instant::now();
        let row = transfers
            .queue
            .next_work(now)
            .into_iter()
            .find_map(|work| match work {
                Work::Check { row, .. } => Some(row),
                _ => None,
            })
            .expect("the check starts");
        transfers
            .queue
            .checked(row, plan(files, clash), Vec::new(), Some(true), now);
        let mut snapshot = crate::sftp::fake::empty_snapshot("web-01", "");
        let mut spent = Spent::default();
        let mut running: Vec<FileJob> = Vec::new();
        while transfers.queue.active() {
            now += Duration::from_millis(100);
            let started = Instant::now();
            for _ in 0..ROUNDS_PER_TICK {
                for job in running.drain(..) {
                    transfers
                        .queue
                        .file_finished(job.job, FileOutcome::Done, now);
                }
                start_work(&mut transfers, now, &mut running);
                if let Some(question) = transfers.queue.question() {
                    transfers
                        .queue
                        .answer(question.serial, ClashAnswer::Overwrite, true);
                    start_work(&mut transfers, now, &mut running);
                }
            }
            transfers.dirty = true;
            let events = started.elapsed();
            let started = Instant::now();
            transfers.queue.sample(now);
            let sample = started.elapsed();
            let started = Instant::now();
            transfers.keep_journal(now, false);
            let journal = started.elapsed();
            spent.writes += confirm_writes(&received, &report);
            let started = Instant::now();
            transfers.fill(&mut snapshot, true, now);
            let publish = started.elapsed();
            spent.writes += confirm_writes(&received, &report);
            spent.add(events, sample, journal, publish);
            assert!(spent.ticks < 100_000, "the row never ends");
        }
        spent
    })
}

#[test]
#[ignore = "a timing note, not a check: run it by hand (see the file comment)"]
fn queue_bookkeeping_timing() {
    let files = std::env::var("PENSSH_TIMING_FILES")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(2_000);
    let download = run(files, false);
    let overwrite = run(files, true);
    eprintln!("{}", download.line(&format!("download of {files} files")));
    eprintln!(
        "{}",
        overwrite.line(&format!("overwrite all of {files} files"))
    );
    assert!(download.ticks > 0 && overwrite.ticks > 0);
}
