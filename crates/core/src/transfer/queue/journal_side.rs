//! The queue's side of the journal (docs/spec.md, Milestone 9, "The journal"): the rows the
//! journal keeps, and the rows restored from it.

use super::{
    Answered, Carried, DestEntry, Direction, Folder, ItemState, JournalAnswer, JournalFile,
    JournalRow, LogLevel, PartFile, Queue, Row, RowLabel, RowRequest, failure_note, journal,
};

/// The queue's side of the journal (docs/spec.md, Milestone 9, "The journal").
impl Queue {
    /// The unfinished rows as the journal keeps them: every row that is not done (failed rows
    /// too, so their part files stay known), with its started, answered and skipped files.
    ///
    /// @return the rows.
    pub fn journal_rows(&self) -> Vec<JournalRow> {
        self.rows
            .iter()
            .filter(|row| !row.finished() || failure_note(row).is_some())
            .map(journal_row)
            .collect()
    }

    /// Takes back rows a journal kept: they come back paused, with the note "interrupted", and
    /// are checked again on Resume; their part files and answers wait for that check.
    ///
    /// @param rows the journal rows.
    /// @return how many rows were added.
    pub fn restore(&mut self, rows: Vec<JournalRow>) -> usize {
        let mut added = 0;
        for kept in rows {
            // A journal that does not hold what PenSSH writes is never acted on.
            if let Err(reason) = journal::check_row(&kept) {
                let line =
                    format!("An unfinished transfer kept from last time was left out: {reason}.");
                self.logs.push((LogLevel::Warning, line));
                continue;
            }
            let Some(request) = request_of(&kept) else {
                continue;
            };
            let direction = request.direction;
            let id = self.add(request);
            let Some(row) = self.rows.iter_mut().find(|row| row.id == id) else {
                continue;
            };
            let mut on_disk: u64 = 0;
            for file in kept.files {
                let carried = carried_of(&file);
                if carried.part.is_some() {
                    on_disk = on_disk.saturating_add(carried.written);
                }
                row.carried.insert(file.relative, carried);
            }
            row.restored = true;
            row.user_paused = true;
            row.interrupted = Some(on_disk);
            let line = format!(
                "{} {} did not finish last time; it waits for Resume.",
                direction.verb(),
                row.short_label()
            );
            self.logs.push((LogLevel::Info, line));
            added += 1;
        }
        added
    }

    /// The rows taken back from a journal that were not resumed yet (the banner of 2.1h).
    ///
    /// @return how many.
    pub fn restored_count(&self) -> usize {
        self.rows
            .iter()
            .filter(|row| row.interrupted.is_some())
            .count()
    }

    /// Discard (2.1h): removes the rows taken back that were not resumed; their part files are
    /// handed over to be deleted ([`Queue::take_dropped_parts`]).
    ///
    /// @return how many rows were removed.
    pub fn discard_restored(&mut self) -> usize {
        let (gone, kept): (Vec<Row>, Vec<Row>) = std::mem::take(&mut self.rows)
            .into_iter()
            .partition(|row| row.interrupted.is_some());
        self.rows = kept;
        for row in &gone {
            let direction = row.request.direction;
            for carried in row.carried.values() {
                if let Some(part) = carried.part.clone() {
                    self.dropped_parts.push((direction, part));
                }
            }
        }
        if !gone.is_empty() {
            let line = format!("Discarded {} unfinished transfers", gone.len());
            self.logs.push((LogLevel::Info, line));
        }
        gone.len()
    }
}

/// A row as the journal keeps it.
///
/// @param row the row.
/// @return the journal row.
pub(super) fn journal_row(row: &Row) -> JournalRow {
    let (kind, name, count) = match &row.request.label {
        RowLabel::One { name, folder } => {
            let kind = if *folder { "folder" } else { "file" };
            (kind, name.clone(), 0)
        }
        RowLabel::Files(count) => ("files", String::new(), *count),
    };
    let mut files: Vec<JournalFile> = row
        .items
        .iter()
        .filter_map(|item| {
            let carried = item.carried();
            let kept = carried.part.is_some()
                || carried.answer.is_some()
                || carried.finished == Some(ItemState::Skipped);
            kept.then(|| {
                let destination = row.folder_of(&item.relative).path_of(&item.name);
                journal_file(
                    item.relative.clone(),
                    &carried,
                    item.source.clone(),
                    destination,
                )
            })
        })
        .collect();
    // Files not checked again yet keep what an earlier journal gave them.
    for (relative, carried) in &row.carried {
        let source = carried_source(row, relative);
        let destination = row
            .folder_of(relative)
            .path_of(&carried.answer.as_ref().map_or_else(
                || relative.last().cloned().unwrap_or_default(),
                |answer| answer.name.clone(),
            ));
        files.push(journal_file(relative.clone(), carried, source, destination));
    }
    files.sort_by(|first, second| first.relative.cmp(&second.relative));
    JournalRow {
        upload: row.request.direction == Direction::Upload,
        sources: row.request.sources.clone(),
        drive: row.request.destination.drive.clone(),
        folder: row.request.destination.parts.clone(),
        kind: kind.to_owned(),
        name,
        count,
        paused: row.user_paused,
        files,
    }
}

/// The source path of a file that was not checked again yet: the picked source it is under.
///
/// @param row the row.
/// @param relative its path under the destination.
/// @return the source path, or empty when unknown.
pub(super) fn carried_source(row: &Row, relative: &[String]) -> String {
    let separator = match row.request.direction {
        Direction::Upload => "\\",
        Direction::Download => "/",
    };
    let Some(first) = relative.first() else {
        return String::new();
    };
    let picked = row.request.sources.iter().find(|source| {
        source
            .rsplit(['/', '\\'])
            .next()
            .is_some_and(|name| name == first)
    });
    match picked {
        Some(source) => {
            let mut path = source.clone();
            for part in relative.iter().skip(1) {
                path.push_str(separator);
                path.push_str(part);
            }
            path
        }
        None => String::new(),
    }
}

/// A file as the journal keeps it.
///
/// @param relative its path under the destination.
/// @param carried what it keeps.
/// @param source its source path.
/// @param destination its destination path.
/// @return the journal file.
pub(super) fn journal_file(
    relative: Vec<String>,
    carried: &Carried,
    source: String,
    destination: String,
) -> JournalFile {
    JournalFile {
        relative,
        source,
        destination,
        size: carried
            .part
            .as_ref()
            .map_or(carried.facts.0, |part| part.size),
        modified: carried
            .part
            .as_ref()
            .map_or(carried.facts.1, |part| part.modified),
        part: carried.part.as_ref().map(|part| part.path.clone()),
        written: carried.written,
        answer: carried.answer.as_ref().map(|answer| JournalAnswer {
            existing_size: answer.existing.size,
            existing_modified: answer.existing.modified,
            overwrite: answer.overwrite,
            name: answer.name.clone(),
        }),
        skipped: carried.finished == Some(ItemState::Skipped),
    }
}

/// What the user picked for a row a journal kept.
///
/// @param kept the journal row.
/// @return the request, or None for a row kind this PenSSH does not know.
pub(super) fn request_of(kept: &JournalRow) -> Option<RowRequest> {
    let label = match kept.kind.as_str() {
        "file" | "folder" => RowLabel::One {
            name: kept.name.clone(),
            folder: kept.kind == "folder",
        },
        "files" => RowLabel::Files(kept.count),
        _ => return None,
    };
    if kept.sources.is_empty() {
        return None;
    }
    Some(RowRequest {
        direction: if kept.upload {
            Direction::Upload
        } else {
            Direction::Download
        },
        sources: kept.sources.clone(),
        destination: Folder {
            drive: kept.drive.clone(),
            parts: kept.folder.clone(),
        },
        label,
    })
}

/// What a file a journal kept carries into its row's next check.
///
/// @param file the journal file.
/// @return the kept facts.
pub(super) fn carried_of(file: &JournalFile) -> Carried {
    let name = file.relative.last().cloned().unwrap_or_default();
    Carried {
        finished: file.skipped.then_some(ItemState::Skipped),
        part: file.part.as_ref().map(|path| PartFile {
            path: path.clone(),
            size: file.size,
            modified: file.modified,
        }),
        written: file.written,
        facts: (file.size, file.modified),
        answer: file.answer.as_ref().map(|answer| Answered {
            existing: DestEntry {
                name,
                folder: false,
                size: answer.existing_size,
                modified: answer.existing_modified,
                permissions: None,
            },
            overwrite: answer.overwrite,
            name: answer.name.clone(),
        }),
    }
}
