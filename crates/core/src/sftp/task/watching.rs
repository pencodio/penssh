//! Quiet listings and the local folder watch in the SFTP task (docs/spec.md, Milestone 15, "The
//! window's task"): the watch follows the folder the local pane shows; a change, or a row that
//! ended, asks the pane for a quiet listing, which starts at the pane's pace once no other
//! listing of the pane runs; a folder that is gone gives way to the nearest folder above it.

use std::collections::HashSet;
use std::path::Path;

use super::listing::{Cover, same_folder};
use super::{Core, Done, Duration, Folder, Instant, ListKind, ListResult, LogLevel, Side};
use crate::folder_watch::{self, FolderWatch, Unfollowed, WatchReport};

/// A pane's quiet listings start at most this often.
const LISTING_EVERY: Duration = Duration::from_millis(500);
/// A quiet listing after a queue row ended is due this long after the first ask, so rows that
/// end together give one listing.
pub(super) const ROW_END_WAIT: Duration = Duration::from_millis(200);

/// The watch of the local pane's folder.
struct RunningWatch {
    /// Tells its reports from those of an earlier watch.
    serial: u64,
    /// The folder the local pane shows.
    folder: Folder,
    /// None while the drive is checked, for a drive that is not followed and after the watch
    /// stopped: a listing of the same folder then does not start it again.
    watch: Option<FolderWatch>,
}

/// When a pane's next quiet listing is due.
#[derive(Debug, Default)]
pub(super) struct QuietPace {
    /// When the asked listing is due; None when none is asked.
    due: Option<Instant>,
    /// When the pane's last quiet listing started.
    last_started: Option<Instant>,
}

impl QuietPace {
    /// A quiet listing is asked for. More asks before it is due change nothing.
    ///
    /// @param now the time of the ask.
    /// @param wait how long after the ask it is due at the soonest.
    pub(super) fn ask(&mut self, now: Instant, wait: Duration) {
        if self.due.is_some() {
            return;
        }
        let mut due = now + wait;
        if let Some(last) = self.last_started {
            due = due.max(last + LISTING_EVERY);
        }
        self.due = Some(due);
    }

    /// Takes the asked listing when it is due and no other listing of the pane runs.
    ///
    /// @param now the time.
    /// @param running a listing of the pane runs.
    /// @return true when the listing starts now.
    pub(super) fn start(&mut self, now: Instant, running: bool) -> bool {
        match self.due {
            Some(due) if due <= now && !running => {
                self.due = None;
                self.last_started = Some(now);
                true
            }
            _ => false,
        }
    }

    /// Forgets the asked listing.
    fn drop_due(&mut self) {
        self.due = None;
    }
}

/// The quiet listings of one pane.
#[derive(Debug, Default)]
struct QuietPane {
    pace: QuietPace,
    /// The pane's newest answered request number. A listing of the pane runs while it is below
    /// the pane's newest request number: `loading` cannot tell, quiet listings leave it unset.
    answered: u64,
    /// The folders whose quiet listing failed and was logged, until a listing of them works.
    failed: HashSet<String>,
}

/// The watch and the quiet listings of a window.
#[derive(Default)]
pub(super) struct Watching {
    watch: Option<RunningWatch>,
    /// Counts the watches.
    serial: u64,
    /// The drives whose "not followed" line was logged, in upper case.
    logged_drives: HashSet<String>,
    local: QuietPane,
    remote: QuietPane,
}

impl Watching {
    /// The quiet listings of a pane.
    ///
    /// @param side the pane.
    /// @return its state.
    fn pane(&mut self, side: Side) -> &mut QuietPane {
        match side {
            Side::Local => &mut self.local,
            Side::Remote => &mut self.remote,
        }
    }

    /// Ends the watch (the window closes).
    pub(super) fn stop(&mut self) {
        self.watch = None;
    }

    /// Tells whether a watch of the local pane's folder runs.
    ///
    /// @return true while it runs.
    pub(super) fn watches(&self) -> bool {
        self.watch
            .as_ref()
            .is_some_and(|running| running.watch.is_some())
    }
}

impl Core {
    /// A request of a pane was answered: its listing arrived or failed, shown or dropped.
    ///
    /// @param side the pane.
    /// @param request the request number.
    pub(super) fn answered(&mut self, side: Side, request: u64) {
        let pane = self.watching.pane(side);
        pane.answered = pane.answered.max(request);
    }

    /// Asks a quiet listing of a pane; it starts at the pane's pace.
    ///
    /// @param side the pane.
    /// @param wait how long after now it is due at the soonest: none for a watch report (the
    ///   watch already waited 200 ms), [`ROW_END_WAIT`] for a row that ended.
    pub(super) fn ask_quiet(&mut self, side: Side, wait: Duration) {
        self.watching.pane(side).pace.ask(Instant::now(), wait);
        self.start_due_listings(Instant::now());
    }

    /// Starts the panes' quiet listings that are due, unless another listing of the pane runs.
    /// A remote one is dropped while the window is not connected.
    ///
    /// @param now the time.
    pub(super) fn start_due_listings(&mut self, now: Instant) {
        for side in [Side::Local, Side::Remote] {
            if self.watching.pane(side).pace.due.is_none() {
                continue;
            }
            let shown = self
                .snapshot
                .pane(side)
                .listing
                .as_ref()
                .map(|listing| listing.folder.clone());
            let connected = side.is_local() || (self.link.is_connected() && self.lister.is_some());
            let Some(folder) = shown.filter(|_| connected) else {
                self.watching.pane(side).pace.drop_due();
                continue;
            };
            let latest = self.latest_request(side);
            let pane = self.watching.pane(side);
            let running = pane.answered < latest;
            if !pane.pace.start(now, running) {
                continue;
            }
            match side {
                Side::Local => self.list_local(folder, ListKind::Changed, None, Cover::Quiet),
                Side::Remote => self.list_remote(folder, ListKind::Changed, None, Cover::Quiet),
            }
        }
    }

    /// A quiet listing ended: shown in place, or a Log line once per folder when it failed, or
    /// the nearest folder above when the local folder is gone. Dropped when a newer listing of
    /// the pane was asked for meanwhile.
    ///
    /// @param side the pane.
    /// @param request its request number.
    /// @param folder the folder listed.
    /// @param result the listing, or why not.
    /// @param gone the local folder is gone.
    pub(super) fn quiet_done(
        &mut self,
        side: Side,
        request: u64,
        folder: Folder,
        result: ListResult,
        gone: bool,
    ) {
        self.answered(side, request);
        if request != self.latest_request(side) {
            return;
        }
        match result {
            Ok((listed, entries)) => {
                self.show_listing(side, listed, entries, ListKind::Changed, None);
            }
            Err(_) if gone && side.is_local() => self.local_gone(folder),
            Err(reason) => {
                if self
                    .watching
                    .pane(side)
                    .failed
                    .insert(folder_key(side, &folder))
                {
                    self.log(
                        LogLevel::Warning,
                        &format!("Could not refresh {}: {reason}", folder.text()),
                    );
                }
            }
        }
    }

    /// A pane shows a listing: a folder whose quiet listing failed may log again, and the watch
    /// follows the local pane's folder.
    ///
    /// @param side the pane.
    /// @param folder the folder shown.
    pub(super) fn listing_shown(&mut self, side: Side, folder: &Folder) {
        self.watching
            .pane(side)
            .failed
            .remove(&folder_key(side, folder));
        if side.is_local() {
            self.follow_local(folder);
        }
    }

    /// Moves the watch to the folder the local pane shows, unless it watches it already. The
    /// drive is checked on a blocking thread first ([`Done::WatchChecked`]).
    ///
    /// @param folder the folder shown.
    fn follow_local(&mut self, folder: &Folder) {
        if self
            .watching
            .watch
            .as_ref()
            .is_some_and(|running| same_folder(Side::Local, &running.folder, folder))
        {
            return;
        }
        self.watching.serial += 1;
        let serial = self.watching.serial;
        // The old watch ends here.
        self.watching.watch = Some(RunningWatch {
            serial,
            folder: folder.clone(),
            watch: None,
        });
        let Some(drive) = folder_watch::drive_of(&folder.local_path()) else {
            return;
        };
        let done = self.done.clone();
        tokio::spawn(async move {
            let checked = drive.clone();
            let followable =
                tokio::task::spawn_blocking(move || folder_watch::followable(&checked))
                    .await
                    .unwrap_or(Ok(()));
            let _ = done.send(Done::WatchChecked {
                serial,
                drive,
                followable,
            });
        });
    }

    /// The drive of the watched folder was checked: the watch starts, or the drive's "not
    /// followed" line is logged once.
    ///
    /// @param serial the watch's number.
    /// @param drive the drive.
    /// @param followable whether the drive may be watched.
    pub(super) fn watch_checked(
        &mut self,
        serial: u64,
        drive: &str,
        followable: Result<(), Unfollowed>,
    ) {
        let done = self.done.clone();
        let Some(running) = self
            .watching
            .watch
            .as_mut()
            .filter(|running| running.serial == serial)
        else {
            return;
        };
        match followable {
            Ok(()) => {
                running.watch = Some(FolderWatch::start(
                    running.folder.local_path(),
                    move |report| {
                        let _ = done.send(Done::Watch { serial, report });
                    },
                ));
            }
            Err(Unfollowed::Removable) => self.log_drive_once(
                drive,
                &format!(
                    "Changes on {drive} are not followed, so Windows can remove the drive \
                     safely. Press F5 to refresh."
                ),
            ),
        }
    }

    /// A report of the watch: a change asks a quiet listing; a folder that is gone gives way
    /// to the nearest folder above; a watch that stopped logs once per drive.
    ///
    /// @param serial the watch's number; reports of an older watch are dropped.
    /// @param report the report.
    pub(super) fn watch_report(&mut self, serial: u64, report: WatchReport) {
        let Some(running) = self
            .watching
            .watch
            .as_mut()
            .filter(|running| running.serial == serial)
        else {
            return;
        };
        match report {
            WatchReport::Changed => self.ask_quiet(Side::Local, Duration::ZERO),
            WatchReport::Gone => {
                let gone = running.folder.clone();
                self.watching.watch = None;
                self.local_gone(gone);
            }
            WatchReport::NotFollowed(reason) => {
                running.watch = None;
                let folder = running.folder.text();
                let drive = folder_watch::drive_of(Path::new(&folder)).unwrap_or_default();
                self.log_drive_once(
                    &drive,
                    &format!("Changes in {folder} are not followed: {reason} Press F5 to refresh."),
                );
            }
        }
    }

    /// Logs a "not followed" line unless the drive had one in this window.
    ///
    /// @param drive the drive.
    /// @param line the line.
    fn log_drive_once(&mut self, drive: &str, line: &str) {
        if self.watching.logged_drives.insert(drive.to_uppercase()) {
            self.log(LogLevel::Info, line);
        }
    }

    /// The local pane's folder is gone: the nearest folder above that opens is looked for on a
    /// blocking thread, else the Windows user folder ([`Done::GoneFound`]).
    ///
    /// @param gone the folder.
    fn local_gone(&mut self, gone: Folder) {
        if self
            .watching
            .watch
            .as_ref()
            .is_some_and(|running| same_folder(Side::Local, &running.folder, &gone))
        {
            self.watching.watch = None;
        }
        let request = self.latest_local;
        let done = self.done.clone();
        tokio::spawn(async move {
            let search = gone.clone();
            let found = tokio::task::spawn_blocking(move || {
                nearest_open(&search, |path| std::fs::read_dir(path).is_ok())
            })
            .await
            .ok()
            .flatten()
            .or_else(|| crate::paths::home_dir().and_then(|home| Folder::from_local_path(&home)));
            if let Some(found) = found {
                let _ = done.send(Done::GoneFound {
                    request,
                    gone,
                    found,
                });
            }
        });
    }

    /// Opens the folder found for a gone one, with a Log line, unless the user opened another
    /// folder meanwhile. The gone folder is not added to the Back history.
    ///
    /// @param request the local pane's newest request number when the folder was found gone.
    /// @param gone the gone folder.
    /// @param found the folder to show.
    pub(super) fn gone_found(&mut self, request: u64, gone: &Folder, found: Folder) {
        let shows_gone = self
            .snapshot
            .local
            .listing
            .as_ref()
            .is_some_and(|listing| same_folder(Side::Local, &listing.folder, gone));
        if request != self.latest_local || !shows_gone {
            return;
        }
        self.log(
            LogLevel::Info,
            &format!(
                "{} is no longer there; showing {}.",
                gone.text(),
                found.text()
            ),
        );
        self.list_local(found, ListKind::Back, None, Cover::Shown);
    }
}

/// How a pane's folder is remembered for its "Could not refresh" line: letter case ignored on
/// this PC.
///
/// @param side the pane.
/// @param folder the folder.
/// @return the key.
fn folder_key(side: Side, folder: &Folder) -> String {
    match side {
        Side::Local => folder.text().to_lowercase(),
        Side::Remote => folder.text(),
    }
}

/// The nearest folder above a gone one that opens, up to its drive root.
///
/// @param gone the gone folder.
/// @param opens whether a folder opens.
/// @return the folder, or None when none opens.
fn nearest_open(gone: &Folder, opens: impl Fn(&Path) -> bool) -> Option<Folder> {
    let mut folder = gone.clone();
    while folder.parts.pop().is_some() {
        if opens(&folder.local_path()) {
            return Some(folder);
        }
    }
    None
}

/// Tells whether the folder of a quiet listing that failed is a local folder that is gone.
///
/// @param folder the folder.
/// @param result the listing.
/// @return true when the local folder is gone.
pub(super) async fn gone_after(folder: &Folder, result: &ListResult) -> bool {
    if result.is_ok() || !folder.is_local() {
        return false;
    }
    let path = folder.local_path();
    tokio::task::spawn_blocking(move || folder_watch::is_gone(&path))
        .await
        .unwrap_or(false)
}

#[cfg(test)]
mod tests;
