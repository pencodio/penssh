//! Tests of the counts a queue row keeps of its files, the next-file mark, the kept views of
//! ended rows and the journal's version: random sequences of starts, ends, answers, pauses,
//! lost connections, retries, cancels, Clear finished, restored journals and Discard keep them
//! equal to a full recount, and the journal's version changes whenever its rows do.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use super::tally::{Tally, waits_one_by_one};
use super::view::failure_note;
use super::{FileJob, FileOutcome, Queue, RowLabel, RowRequest, TarJob, TarOutcome, Work};
use crate::sftp::Folder;
use crate::transfer::Direction;
use crate::transfer::conflict::{ClashAnswer, DestEntry, Planned, PlannedFile, PlannedFolder};
use crate::transfer::journal::JournalRow;
use crate::transfer::pipelined::{download_part_name, upload_part_name};
use crate::transfer::resume::PartFile;
use crate::transfer::tar_stream::StreamEnd;

/// A small random number maker, so every run of the test takes the same steps.
struct Steps(u64);

impl Steps {
    /// A number below a bound.
    ///
    /// @param bound the bound (at least 1).
    /// @return the number.
    fn below(&mut self, bound: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        let high = usize::try_from(self.0 >> 33).unwrap_or(0);
        high % bound.max(1)
    }

    /// True about once in `odds` times.
    ///
    /// @param odds the odds.
    /// @return the draw.
    fn one_in(&mut self, odds: usize) -> bool {
        self.below(odds) == 0
    }
}

/// A destination file that is there already.
///
/// @param name its name.
/// @return the entry.
fn existing(name: &str) -> DestEntry {
    DestEntry {
        name: name.to_owned(),
        folder: false,
        size: 10,
        modified: Some(900),
        permissions: None,
    }
}

/// The checked files of a test row: every `clash_every`th file exists, one file of a few
/// cannot be read.
///
/// @param name the row's folder name.
/// @param files how many files.
/// @param clash_every every how many files one clashes.
/// @return the plan.
fn plan(name: &str, files: usize, clash_every: usize) -> Planned {
    let mut taken = HashMap::new();
    let mut names = HashSet::new();
    let mut planned_files = Vec::new();
    for index in 0..files {
        let file = format!("f{index}.txt");
        let clash = index % clash_every == 0;
        if clash {
            names.insert(file.clone());
        }
        planned_files.push(PlannedFile {
            relative: vec![name.to_owned(), file.clone()],
            source: format!("D:\\Data\\{name}\\{file}"),
            size: 100 + u64::try_from(index).unwrap_or(0),
            modified: Some(1_000),
            existing: clash.then(|| existing(&file)),
            failed: (index == 5).then(|| "Access is denied.".to_owned()),
        });
    }
    taken.insert(Vec::new(), HashSet::new());
    taken.insert(vec![name.to_owned()], names);
    Planned {
        files: planned_files,
        folders: vec![PlannedFolder {
            relative: vec![name.to_owned()],
            modified: Some(500),
            create: true,
        }],
        taken,
    }
}

/// A row of a folder.
///
/// @param name the folder's name.
/// @param direction up or down.
/// @return the request.
fn folder_row(name: &str, direction: Direction) -> RowRequest {
    RowRequest {
        direction,
        sources: vec![format!("D:\\Data\\{name}")],
        destination: match direction {
            Direction::Upload => Folder::remote(vec!["srv".to_owned()]),
            Direction::Download => Folder::local("D:", vec!["Backup".to_owned()]),
        },
        label: RowLabel::One {
            name: name.to_owned(),
            folder: true,
        },
        remove_sources: false,
    }
}

/// A journal file as far as the journal version answers for it: its bytes, size and time left
/// out, and a part file only when it is recorded (a running try's own part file is found by the
/// journal's 2 s look).
type StableFile = (
    Vec<String>,
    String,
    Option<String>,
    Option<(u64, Option<i64>, bool, String)>,
    bool,
);

/// A journal row as far as the journal version answers for it.
type StableRow = (
    bool,
    Vec<String>,
    Vec<String>,
    String,
    String,
    usize,
    bool,
    Vec<StableFile>,
);

/// The queue's journal rows as far as the journal version answers for them.
///
/// @param queue the queue.
/// @return the rows.
fn stable_journal(queue: &Queue) -> Vec<StableRow> {
    let rows = queue
        .rows
        .iter()
        .filter(|row| !row.finished() || failure_note(row).is_some());
    let mut stable = Vec::new();
    for (kept, row) in queue.journal_rows().into_iter().zip(rows) {
        let mut files = Vec::new();
        for file in kept.files {
            let item = row.items.iter().find(|item| item.relative == file.relative);
            let part = match item {
                Some(item) => item.part.as_ref().map(|part| part.path.clone()),
                None => file.part.clone(),
            };
            let answer = file.answer.map(|answer| {
                (
                    answer.existing_size,
                    answer.existing_modified,
                    answer.overwrite,
                    answer.name,
                )
            });
            if part.is_some() || answer.is_some() || file.skipped {
                files.push((file.relative, file.destination, part, answer, file.skipped));
            }
        }
        stable.push((
            kept.upload,
            kept.sources,
            kept.folder,
            kept.kind,
            kept.name,
            kept.count,
            kept.paused,
            files,
        ));
    }
    stable
}

/// Checks that the journal version changed when what the journal keeps changed.
///
/// @param queue the queue.
/// @param last the version and the journal rows after the step before.
/// @param step the step, for the failure message.
fn assert_journal_version(queue: &Queue, last: &mut Option<(u64, Vec<StableRow>)>, step: usize) {
    let version = queue.journal_version();
    let stable = stable_journal(queue);
    if let Some((before, rows)) = last.as_ref()
        && *rows != stable
    {
        assert_ne!(
            *before, version,
            "step {step}: the journal changed but its version did not"
        );
    }
    *last = Some((version, stable));
}

/// Checks that every row's counts equal a full recount, that no file waiting to start one by
/// one lies before the row's next-file mark, that the running files' jobs point at them, and
/// that a kept view of an ended row is the view the row has now.
///
/// @param queue the queue.
/// @param now the time.
/// @param step the step, for the failure message.
fn assert_in_step(queue: &Queue, now: Instant, step: usize) {
    for row in &queue.rows {
        assert_eq!(row.tally, Tally::count(&row.items), "step {step}");
        let early = row
            .items
            .iter()
            .take(row.first_waiting)
            .any(waits_one_by_one);
        assert!(!early, "step {step}: a waiting file before the mark");
        if let Some(kept) = row.kept_view.get() {
            assert_eq!(*kept, queue.view(row, now), "step {step}");
        }
    }
    for (job, item_index) in &queue.file_jobs {
        let found = queue
            .jobs
            .get(job)
            .and_then(|row| queue.rows.iter().find(|candidate| candidate.id == *row))
            .and_then(|row| row.items.get(*item_index));
        assert!(
            found.is_some_and(|item| item.state == super::ItemState::Running(*job)),
            "step {step}: job {job} points at another file"
        );
    }
}

/// Ends a tar batch in one of the ways a batch ends.
///
/// @param steps the random steps.
/// @param batch the batch.
/// @return the outcome.
fn tar_outcome(steps: &mut Steps, batch: &TarJob) -> TarOutcome {
    let count = batch.files.len();
    let mut outcome = TarOutcome {
        end: StreamEnd::Finished,
        clashes: Vec::new(),
        already: Vec::new(),
        unreadable: Vec::new(),
        whole: None,
    };
    if count > 0 && steps.one_in(3) {
        outcome
            .clashes
            .push((steps.below(count), existing("late.txt")));
    }
    if count > 0 && steps.one_in(4) {
        outcome.already.push(steps.below(count));
    }
    if count > 0 && steps.one_in(5) {
        outcome
            .unreadable
            .push((steps.below(count), "Access is denied.".to_owned()));
    }
    match steps.below(4) {
        0 => {
            outcome.end = StreamEnd::Failed("Connection reset.".to_owned());
            outcome.whole = Some((0..count).filter(|_| steps.one_in(2)).collect());
        }
        1 => outcome.end = StreamEnd::Failed("Connection reset.".to_owned()),
        _ => {}
    }
    outcome
}

/// Runs one random sequence and checks the counts after each step.
///
/// @param seed the sequence.
fn run_sequence(seed: u64) {
    let mut steps = Steps(seed);
    let mut queue = Queue::new(3);
    queue.set_online(true);
    queue.set_tar_found(Some(true));
    queue.add(folder_row("Up", Direction::Upload));
    queue.add(folder_row("Down", Direction::Download));
    queue.add(folder_row("Few", Direction::Upload));
    // Rows taken back from a journal get new ids: their plans go by name.
    let plans: HashMap<&str, (usize, usize)> =
        [("Up", (70, 9)), ("Down", (30, 3)), ("Few", (8, 2))]
            .into_iter()
            .collect();
    let mut saved: Vec<JournalRow> = Vec::new();
    let mut last = None;
    let mut now = Instant::now();
    let mut files: Vec<FileJob> = Vec::new();
    let mut batches: Vec<TarJob> = Vec::new();
    let mut cleanups: Vec<u64> = Vec::new();
    for step in 0..1_500 {
        now += Duration::from_millis(50);
        match steps.below(17) {
            0..=3 => {
                for work in queue.next_work(now) {
                    match work {
                        Work::Check { row, request, .. } => {
                            let name = match &request.label {
                                RowLabel::One { name, .. } => name.clone(),
                                RowLabel::Files(_) => String::new(),
                            };
                            let (count, clash_every) = plans[name.as_str()];
                            queue.checked(
                                row,
                                plan(&name, count, clash_every),
                                Vec::new(),
                                Some(true),
                                now,
                            );
                        }
                        Work::Folders { job, folders, .. } => {
                            let failures = if steps.one_in(8) {
                                folders
                                    .first()
                                    .map(|(relative, _)| {
                                        vec![(relative.clone(), "Access is denied.".to_owned())]
                                    })
                                    .unwrap_or_default()
                            } else {
                                Vec::new()
                            };
                            queue.folders_made(job, failures, now);
                        }
                        Work::FolderTimes { job, .. } => queue.times_set(job, now),
                        Work::File(job) => {
                            if steps.one_in(2) {
                                let path = match job.direction {
                                    Direction::Upload => {
                                        format!("{}/{}", job.folder, upload_part_name(&job.name))
                                    }
                                    Direction::Download => {
                                        format!("{}\\{}", job.folder, download_part_name(&job.name))
                                    }
                                };
                                job.track.set_part(PartFile {
                                    path,
                                    size: job.size,
                                    modified: job.modified,
                                });
                            }
                            files.push(job);
                        }
                        Work::Tar(batch) => batches.push(batch),
                        Work::TarCleanup { job, .. } => cleanups.push(job),
                    }
                }
            }
            4..=6 if !files.is_empty() => {
                let job = files.swap_remove(steps.below(files.len()));
                let outcome = match steps.below(6) {
                    0 => FileOutcome::Failed("Connection reset.".to_owned()),
                    1 => FileOutcome::Exists(existing(&job.name)),
                    2 => FileOutcome::Cancelled,
                    3 => FileOutcome::AlreadyThere,
                    _ => FileOutcome::Done,
                };
                queue.file_finished(job.job, outcome, now);
            }
            7 if !batches.is_empty() => {
                let batch = batches.swap_remove(steps.below(batches.len()));
                let outcome = tar_outcome(&mut steps, &batch);
                queue.tar_finished(batch.job, outcome, now);
            }
            7 if !cleanups.is_empty() => {
                let job = cleanups.swap_remove(steps.below(cleanups.len()));
                let done = steps.one_in(2);
                queue.tar_cleaned(job, done, now);
            }
            8 => {
                if let Some(question) = queue.question() {
                    let answer = match steps.below(5) {
                        0 => ClashAnswer::Overwrite,
                        1 => ClashAnswer::Skip,
                        2 => ClashAnswer::KeepBoth,
                        3 => ClashAnswer::OverwriteIfNewer,
                        _ => ClashAnswer::Overwrite,
                    };
                    queue.answer(question.serial, answer, steps.one_in(2));
                }
            }
            9 => {
                let rows: Vec<u64> = queue.rows.iter().map(|row| row.id).collect();
                if let Some(row) = rows.get(steps.below(rows.len())) {
                    if steps.one_in(2) {
                        queue.pause(*row);
                    } else {
                        queue.resume(*row);
                    }
                }
            }
            10 => {
                // The jobs of before may still report; the queue ignores them.
                queue.set_online(false);
                queue.set_online(true);
            }
            11 => queue.retry_failed(),
            14 => queue.clear_finished(),
            15 => {
                // The journal as it is now comes back later, as after a restart.
                // A few rows at most, so the queue does not keep growing.
                if saved.is_empty() {
                    saved = queue.journal_rows();
                    saved.truncate(2);
                } else if queue.rows.len() < 6 {
                    queue.restore(std::mem::take(&mut saved));
                }
            }
            16 if steps.one_in(3) => {
                queue.discard_restored();
            }
            12 if steps.one_in(20) => {
                let rows: Vec<u64> = queue.rows.iter().map(|row| row.id).collect();
                if let Some(row) = rows.get(steps.below(rows.len())) {
                    queue.cancel(*row);
                }
            }
            _ => {
                queue.sample(now);
                let _ = queue.rows(now);
            }
        }
        assert_in_step(&queue, now, step);
        assert_journal_version(&queue, &mut last, step);
    }
}

#[test]
fn the_counts_stay_equal_to_a_recount_through_random_steps() {
    for seed in 1..=12 {
        run_sequence(seed);
    }
}

#[test]
fn the_journal_version_changes_only_with_what_the_journal_keeps() {
    let mut queue = Queue::new(2);
    queue.set_online(true);
    queue.set_tar_found(Some(false));
    let now = Instant::now();
    let row = queue.add(folder_row("Down", Direction::Download));
    let added = queue.journal_version();
    let _ = queue.next_work(now);
    queue.checked(row, plan("Down", 6, 4), Vec::new(), Some(true), now);
    let checked = queue.journal_version();
    assert_ne!(checked, added, "a check changes the files");

    // Folders, starting files, samples, views and a finished file without a part file or an
    // answer change nothing the journal keeps.
    let mut started: Vec<FileJob> = Vec::new();
    for _ in 0..3 {
        for work in queue.next_work(now) {
            match work {
                Work::Folders { job, .. } => queue.folders_made(job, Vec::new(), now),
                Work::File(job) => started.push(job),
                _ => {}
            }
        }
    }
    queue.sample(now);
    let _ = queue.rows(now);
    let first = started.remove(0);
    queue.file_finished(first.job, FileOutcome::Done, now);
    assert_eq!(queue.journal_version(), checked);

    // An answer is kept.
    let question = queue.question().expect("a clash asks");
    queue.answer(question.serial, ClashAnswer::Overwrite, false);
    let answered = queue.journal_version();
    assert_ne!(answered, checked);

    // A pause is kept, and a cancel; the version never comes back to an earlier value.
    queue.pause(row);
    let paused = queue.journal_version();
    assert!(paused != answered && paused != checked);
    queue.cancel(row);
    let cancelled = queue.journal_version();
    assert!(![added, checked, answered, paused].contains(&cancelled));
}
