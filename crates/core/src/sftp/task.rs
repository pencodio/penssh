//! The task of one SFTP window on the engine thread: it connects (and reconnects), passes
//! prompts to the window, lists both panes and runs the file operations, each in a task of its
//! own so a slow server or disk never holds up the others. The snapshot is published after each
//! change.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use russh_sftp::client::SftpSession;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

use super::WindowPlaces;
use super::link::Link;
use super::permissions::{
    self, ChmodItem, ChmodOutcome, ChmodProgress, ChmodRequest, ModeChange, Scope,
};
use super::remote::{self, Lister};
use super::transfers::{self, Transfers};
use super::{
    ErrorBanner, Folder, ListKind, Listing, OpenPrompt, PaneSnapshot, SftpCommand, SftpSnapshot,
    Shared, Side,
};
use crate::agent::{AgentKeys, Notify};
use crate::entry::Entry;
use crate::folder_watch::{Unfollowed, WatchReport};
use crate::local;
use crate::places::PlacesError;
use crate::ssh::connect::{self, Attempt, Failure, Live};
use crate::ssh::plan::Plan;
use crate::ssh::{Answers, Event, LogLevel, PromptAnswer, Settings, SharedAnswers, Talk};
use crate::transfer::journal::{self, Instances, Taken};

mod archives;
mod chmod;
mod connection;
mod listing;
mod operations;
mod queue_commands;
mod watching;

#[cfg(test)]
use listing::{HeldList, StartOutcome, StartTry, remote_folder_while_connecting};

use listing::{
    Cover, ListGate, finish_request, first_that_lists, opening_sender, remote_list,
    remote_start_tries, save_last_folders_within, show_opening, start_folder, start_request,
};

/// What a window's task needs to start.
pub(crate) struct Setup {
    pub plan: Plan,
    pub agent: AgentKeys,
    pub settings: Settings,
    pub notify: Notify,
}

/// A listing (or why there is none) for a pane.
type ListResult = Result<(Folder, Vec<Entry>), String>;

/// What a finished piece of work reports back to the task.
enum Done {
    /// A connection attempt ended.
    Connected {
        generation: u64,
        result: Result<Live, Failure>,
    },
    /// A pane's listing, after an operation or not.
    Pane {
        side: Side,
        request: u64,
        /// The operation failed: the banner to show.
        failed: Option<ErrorBanner>,
        listing: Result<(Folder, Vec<Entry>), ErrorBanner>,
        kind: ListKind,
        select: Option<String>,
        /// A delete ended.
        ends_busy: bool,
        /// A remote New folder, Rename or Delete ended.
        ends_operation: bool,
    },
    /// The drive list was read.
    Drives(Vec<local::Drive>),
    /// Something failed that shows the error banner (a local file that did not open).
    Banner(ErrorBanner),
    /// The rows of earlier journals of this host were taken (the window opened).
    Journal(Taken),
    /// How far the running permissions change is.
    PermissionsProgress {
        serial: u64,
        progress: ChmodProgress,
    },
    /// The permissions change ended.
    PermissionsEnded { serial: u64, outcome: ChmodOutcome },
    /// A start folder of a pane is being tried (the address bar shows it until a listing
    /// arrives).
    Opening {
        side: Side,
        request: u64,
        folder: Folder,
    },
    /// A Log line from work that runs on its own (a last folder that did not open).
    Log(LogLevel, String),
    /// The folder names of a folder were read for the path suggestions, or not.
    FolderNames {
        side: Side,
        folder: Folder,
        result: Result<Vec<String>, String>,
    },
    /// A bookmark change was saved, or not.
    Bookmark {
        path: String,
        add: bool,
        result: Result<bool, PlacesError>,
    },
    /// A quiet listing of a pane ended (Milestone 15).
    Quiet {
        side: Side,
        request: u64,
        /// The folder listed.
        folder: Folder,
        result: ListResult,
        /// It failed because the local folder is gone.
        gone: bool,
    },
    /// The drive of the local pane's folder was checked before its watch starts.
    WatchChecked {
        serial: u64,
        drive: String,
        followable: Result<(), Unfollowed>,
    },
    /// A report of the local pane's watch.
    Watch { serial: u64, report: WatchReport },
    /// The folder to show instead of the local pane's folder that is gone.
    GoneFound {
        /// The local pane's newest request number when the folder was found gone.
        request: u64,
        gone: Folder,
        found: Folder,
    },
}

/// The permissions change that runs.
struct RunningChmod {
    /// Tells its messages from those of an earlier change.
    serial: u64,
    job: JoinHandle<()>,
    /// The folder of the selected items.
    folder: String,
    /// The selected item's name when one item was selected without recursion.
    one_name: Option<String>,
}

/// The window's task state.
struct Core {
    setup: Setup,
    shared: Arc<Mutex<Shared>>,
    snapshot: SftpSnapshot,
    link: Link,
    answers: SharedAnswers,
    events: mpsc::UnboundedSender<(u64, Event)>,
    done: mpsc::UnboundedSender<Done>,
    /// The running connection attempt.
    attempt: Option<JoinHandle<()>>,
    live: Option<Live>,
    /// Where to send the answer of the open prompt.
    reply: Option<oneshot::Sender<PromptAnswer>>,
    prompt_serial: u64,
    /// Counts the pane requests; only the newest of each pane is shown.
    requests: u64,
    latest_local: u64,
    latest_remote: u64,
    /// Counts the listings handed to the window.
    serial: u64,
    /// The remote folder shown last, opened again after reconnecting.
    remote_folder: Option<Folder>,
    /// The window's transfer queue and its running jobs.
    transfers: Transfers,
    /// When the snapshot was last published by the timer.
    last_tick_publish: Instant,
    /// The permissions change that runs.
    chmod: Option<RunningChmod>,
    /// Counts the permissions changes.
    chmod_serial: u64,
    /// Holds remote listings back while remote operations run.
    gate: ListGate,
    /// The session the remote pane lists with, while connected.
    lister: Option<Lister>,
    /// The bookmarks and last folders of the window's host.
    places: WindowPlaces,
    /// The local folder watch and the quiet listings of the panes.
    watching: watching::Watching,
}

/// Without transfers moving, the timer publishes (the reconnect countdown) this often.
const QUIET_PUBLISH: Duration = Duration::from_millis(500);
/// When the window closes, its stopped transfers get this long to delete their part files
/// (and a tar batch its archive or half copies) on the server.
pub(crate) const CLOSE_JOBS_WAIT: Duration = Duration::from_secs(5);
/// Saying goodbye to the servers of a closing window may take this long.
const GOODBYE_WAIT: Duration = Duration::from_secs(1);
/// Saving the last folders of a closing window may take this long.
const LAST_FOLDERS_WAIT: Duration = Duration::from_secs(1);

/// Runs a window until its handle is dropped.
///
/// @param setup what to connect to.
/// @param commands the window's commands.
/// @param shared the snapshot the window reads.
pub(crate) async fn run(
    setup: Setup,
    mut commands: mpsc::UnboundedReceiver<SftpCommand>,
    shared: Arc<Mutex<Shared>>,
) {
    let (events, mut event_receiver) = mpsc::unbounded_channel();
    let (done, mut done_receiver) = mpsc::unbounded_channel();
    let (transfer_done, mut transfer_receiver) = mpsc::unbounded_channel();
    let mut snapshot = SftpSnapshot::starting(&setup.plan);
    snapshot.local.home = crate::paths::home_dir().and_then(|home| Folder::from_local_path(&home));
    let settings = crate::settings::read(setup.settings.settings_file.as_deref());
    if let Some(warning) = settings.warning.as_deref() {
        snapshot.add_log(LogLevel::Warning, warning);
    }
    let tar_stream = setup.settings.tar_stream;
    let mut transfers = Transfers::new(settings.transfers.parallel, tar_stream, transfer_done);
    transfers.set_editing(setup.settings.edit_temp.clone(), setup.settings.open_copies);
    let journal_place = setup.settings.journal.clone().zip(
        setup
            .settings
            .edit_temp
            .as_deref()
            .and_then(Instances::of_folder),
    );
    let host = journal::host_key(&setup.plan.target);
    let places = WindowPlaces {
        store: setup.settings.places.clone(),
        host: Some(host.clone()),
    };
    if let Some((folder, instances)) = &journal_place {
        let path = journal::new_window_path(folder, &instances.own);
        transfers.set_journal(transfers::Keeping::start(
            path,
            host.clone(),
            setup.plan.title.clone(),
        ));
    }
    let mut core = Core {
        setup,
        shared,
        snapshot,
        link: Link::new(),
        answers: Arc::new(Mutex::new(Answers::default())),
        events,
        done,
        attempt: None,
        live: None,
        reply: None,
        prompt_serial: 0,
        requests: 0,
        latest_local: 0,
        latest_remote: 0,
        serial: 0,
        remote_folder: None,
        transfers,
        last_tick_publish: Instant::now(),
        chmod: None,
        chmod_serial: 0,
        gate: ListGate::default(),
        lister: None,
        places,
        watching: watching::Watching::default(),
    };
    core.begin();
    if let Some((folder, instances)) = journal_place {
        let done = core.done.clone();
        tokio::spawn(async move {
            let taken =
                tokio::task::spawn_blocking(move || journal::take(&folder, &instances, &host))
                    .await;
            if let Ok(taken) = taken
                && !taken.files.is_empty()
            {
                let _ = done.send(Done::Journal(taken));
            }
        });
    }
    let mut ticks = tokio::time::interval(transfers::PUBLISH_EVERY);
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        let publish = tokio::select! {
            command = commands.recv() => match command {
                Some(command) => {
                    core.command(command);
                    true
                }
                None => break,
            },
            Some((generation, event)) = event_receiver.recv() => {
                core.event(generation, event);
                true
            }
            Some(result) = done_receiver.recv() => {
                core.finished(result);
                true
            }
            // Transfers finish often (many small files): the timer publishes their changes.
            Some(result) = transfer_receiver.recv() => {
                core.transfers.finished(result);
                core.refresh_after_jobs();
                false
            }
            _ = ticks.tick() => core.tick(),
        };
        if publish {
            core.publish();
        }
    }
    core.close().await;
}

impl Core {
    /// Starts the first connection, the local pane and the drive list.
    fn begin(&mut self) {
        self.list_local_start();
        let done = self.done.clone();
        tokio::spawn(async move {
            if let Ok(drives) = tokio::task::spawn_blocking(local::drives).await {
                let _ = done.send(Done::Drives(drives));
            }
        });
        self.show_remote_start_while_connecting();
        self.connect();
        self.publish();
    }

    /// Copies the snapshot for the window and wakes it.
    fn publish(&mut self) {
        self.snapshot.connection = self.link.state();
        if self.transfers.dirty() {
            let connected = self.link.is_connected();
            self.transfers
                .fill(&mut self.snapshot, connected, Instant::now());
        }
        // Copied before locking, and the old copy freed after, so the window never waits for
        // either.
        let copy = self.snapshot.clone();
        let old = {
            let mut shared = match self.shared.lock() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
            shared.version += 1;
            std::mem::replace(&mut shared.snapshot, copy)
        };
        drop(old);
        (self.setup.notify)();
    }

    /// Handles a command of the window.
    ///
    /// @param command the command.
    fn command(&mut self, command: SftpCommand) {
        match command {
            SftpCommand::List { side, folder, kind } => match side {
                Side::Local => self.list_local(folder, kind, None, Cover::Shown),
                Side::Remote => {
                    if self.sftp().is_some() {
                        self.list_remote(folder, kind, None, Cover::Shown);
                    }
                }
            },
            SftpCommand::ListFolders { side, folder } => self.list_folder_names(side, folder),
            SftpCommand::ChangePermissions {
                folder,
                names,
                change,
                recursive,
            } => self.change_permissions(folder, names, change, recursive),
            command @ (SftpCommand::NewFolder { .. }
            | SftpCommand::Rename { .. }
            | SftpCommand::Delete { .. }) => self.file_command(command),
            SftpCommand::Answer { serial, answer } => {
                if serial == self.prompt_serial
                    && let Some(reply) = self.reply.take()
                {
                    let _ = reply.send(answer);
                }
                self.snapshot.prompt = None;
            }
            SftpCommand::Reconnect => {
                if self.link.reconnect_now() {
                    self.log(LogLevel::Info, "Reconnecting…");
                    self.connect();
                }
            }
            SftpCommand::StopReconnecting => {
                self.link.stop();
                if let Some(attempt) = self.attempt.take() {
                    attempt.abort();
                }
                self.reply = None;
                self.snapshot.prompt = None;
                self.log(LogLevel::Warning, "Stopped reconnecting.");
            }
            SftpCommand::DismissError => self.snapshot.error = None,
            SftpCommand::ClearLog => self.snapshot.log = Arc::new(Vec::new()),
            SftpCommand::ReportError { title, reason } => self.snapshot.show_error(&title, &reason),
            SftpCommand::AddLog { level, text } => self.snapshot.add_log(level, &text),
            SftpCommand::Drives => {
                let done = self.done.clone();
                tokio::spawn(async move {
                    if let Ok(drives) = tokio::task::spawn_blocking(local::drives).await {
                        let _ = done.send(Done::Drives(drives));
                    }
                });
            }
            command @ (SftpCommand::Upload { .. }
            | SftpCommand::Download { .. }
            | SftpCommand::CancelRow { .. }
            | SftpCommand::PauseRow { .. }
            | SftpCommand::ResumeRow { .. }
            | SftpCommand::PauseAll
            | SftpCommand::ResumeAll
            | SftpCommand::DiscardRestored
            | SftpCommand::RetryRow { .. }
            | SftpCommand::RetryFailed
            | SftpCommand::ClearFinished
            | SftpCommand::AnswerFileExists { .. }
            | SftpCommand::OpenRemote { .. }
            | SftpCommand::StopEditing { .. }
            | SftpCommand::AnswerEditChanged { .. }
            | SftpCommand::Compress { .. }
            | SftpCommand::Extract { .. }
            | SftpCommand::Paste { .. }) => self.queue_command(command),
            #[cfg(feature = "test-hooks")]
            SftpCommand::DropConnectionForTests => {
                if let Some(destination) = self.live.as_ref().and_then(|live| live.handles.last()) {
                    let destination = destination.clone();
                    tokio::spawn(async move {
                        let _ = destination
                            .disconnect(russh::Disconnect::ByApplication, "", "en")
                            .await;
                    });
                }
            }
            SftpCommand::OpenLocal { path } => self.open_local(path),
            SftpCommand::Bookmark { side, path, add } => self.bookmark(side, path, add),
        }
    }

    /// The SFTP session, or an error banner when the window is not connected.
    ///
    /// @return the session.
    fn sftp(&mut self) -> Option<Arc<SftpSession>> {
        match self.live.as_ref() {
            Some(live) if self.link.is_connected() => Some(live.sftp.clone()),
            _ => {
                self.snapshot
                    .show_error("Not connected.", "Wait for the connection, then try again.");
                None
            }
        }
    }

    /// The session the remote pane lists with: the listing session, or the first session when
    /// the server refused it. None while not connected.
    ///
    /// @return the session.
    fn lister(&self) -> Option<Lister> {
        self.live.as_ref()?;
        self.lister.clone()
    }

    /// Takes a new request number for a pane and marks the pane as loading; older requests of
    /// that pane are then dropped.
    ///
    /// @param side the pane.
    /// @return the number.
    fn request(&mut self, side: Side) -> u64 {
        self.take_request(side, Cover::Shown)
    }

    /// Takes a new request number for a pane; older requests of that pane are then dropped.
    ///
    /// @param side the pane.
    /// @param cover whether the pane is marked as loading (the app's cover).
    /// @return the number.
    fn take_request(&mut self, side: Side, cover: Cover) -> u64 {
        self.requests += 1;
        match side {
            Side::Local => self.latest_local = self.requests,
            Side::Remote => self.latest_remote = self.requests,
        }
        if cover == Cover::Shown {
            start_request(self.snapshot.pane_mut(side));
        }
        self.requests
    }

    /// The number of the newest request of a pane.
    ///
    /// @param side the pane.
    /// @return the number; a result with an older number is dropped.
    fn latest_request(&self, side: Side) -> u64 {
        match side {
            Side::Local => self.latest_local,
            Side::Remote => self.latest_remote,
        }
    }

    /// Handles finished work.
    ///
    /// @param result what finished.
    fn finished(&mut self, result: Done) {
        match result {
            Done::PermissionsProgress { serial, progress } => {
                if self
                    .chmod
                    .as_ref()
                    .is_some_and(|running| running.serial == serial)
                {
                    self.snapshot.permissions = Some(progress);
                }
            }
            Done::PermissionsEnded { serial, outcome } => self.chmod_done(serial, &outcome),
            Done::Journal(taken) => self.transfers.restore_journal(taken),
            Done::Connected { generation, result } => self.attempt_ended(generation, result),
            pane @ Done::Pane { .. } => self.pane_done(pane),
            Done::Drives(drives) => self.snapshot.drives = drives,
            Done::Banner(banner) => self.snapshot.show_error(&banner.title, &banner.reason),
            Done::Opening {
                side,
                request,
                folder,
            } => {
                let latest = self.latest_request(side);
                show_opening(self.snapshot.pane_mut(side), request, latest, folder);
            }
            Done::Log(level, text) => self.log(level, &text),
            Done::FolderNames {
                side,
                folder,
                result,
            } => super::report_folder_names(&mut self.snapshot, side, folder, result),
            Done::Bookmark { path, add, result } => {
                super::report_bookmark(&mut self.snapshot, &path, add, &result);
            }
            Done::Quiet {
                side,
                request,
                folder,
                result,
                gone,
            } => self.quiet_done(side, request, folder, result, gone),
            Done::WatchChecked {
                serial,
                drive,
                followable,
            } => self.watch_checked(serial, &drive, followable),
            Done::Watch { serial, report } => self.watch_report(serial, report),
            Done::GoneFound {
                request,
                gone,
                found,
            } => self.gone_found(request, &gone, found),
        }
        // A listing that ended may let a due quiet listing start.
        self.start_due_listings(Instant::now());
    }

    /// A connection attempt ended.
    ///
    /// @param generation the attempt's generation.
    /// @param result the connection, or why not.
    fn attempt_ended(&mut self, generation: u64, result: Result<Live, Failure>) {
        if generation != self.link.generation() || !self.link.is_trying() {
            return;
        }
        self.attempt = None;
        self.reply = None;
        self.snapshot.prompt = None;
        match result {
            Ok(live) => self.connected(live),
            Err(failure) => {
                self.log(LogLevel::Error, &failure.reason);
                self.link
                    .failed(Instant::now(), &failure.reason, failure.retry_can_help);
            }
        }
    }

    /// A pane's listing ended, after an operation or not.
    ///
    /// @param pane the [`Done::Pane`]; others are ignored.
    fn pane_done(&mut self, pane: Done) {
        let Done::Pane {
            side,
            request,
            failed,
            listing,
            kind,
            select,
            ends_busy,
            ends_operation,
        } = pane
        else {
            return;
        };
        self.answered(side, request);
        if let Some(banner) = failed {
            self.snapshot.show_error(&banner.title, &banner.reason);
        }
        if ends_busy {
            // A permissions change keeps the remote spinner going.
            self.snapshot.pane_mut(side).busy = side == Side::Remote && self.chmod.is_some();
        }
        let waiting = if ends_operation {
            self.gate.end_operation()
        } else {
            None
        };
        let latest = self.latest_request(side);
        if request == latest {
            finish_request(self.snapshot.pane_mut(side));
            match listing {
                Ok((folder, entries)) => self.show_listing(side, folder, entries, kind, select),
                Err(banner) => {
                    self.snapshot.pane_mut(side).failed_lists += 1;
                    self.snapshot.show_error(&banner.title, &banner.reason);
                }
            }
        }
        if let Some(held) = waiting {
            self.start_remote_list(held);
        }
    }

    /// Saves the folders the panes show as the host's last folders (the window closes). A pane
    /// that never listed leaves its saved folder. A failure only goes to the Log.
    async fn save_last_folders(&mut self) {
        let Some(host) = self.places.host.clone() else {
            return;
        };
        let remote = self.remote_folder.as_ref().map(Folder::text);
        let local = self
            .snapshot
            .local
            .listing
            .as_ref()
            .map(|listing| listing.folder.text());
        let store = self.places.store.clone();
        if let Some(line) =
            save_last_folders_within(store, host, remote, local, LAST_FOLDERS_WAIT).await
        {
            self.log(LogLevel::Warning, &line);
        }
    }

    /// Saves a bookmark change off the async loop; the answer comes back as
    /// [`Done::Bookmark`].
    ///
    /// @param side the pane.
    /// @param path the folder.
    /// @param add true to add, false to remove.
    fn bookmark(&mut self, side: Side, path: String, add: bool) {
        let places = self.places.clone();
        let done = self.done.clone();
        tokio::spawn(async move {
            let answer_path = path.clone();
            let result =
                tokio::task::spawn_blocking(move || places.change_bookmark(side, &path, add))
                    .await
                    .unwrap_or_else(|_| {
                        Err(PlacesError::Write(
                            "The change stopped unexpectedly.".to_owned(),
                        ))
                    });
            let _ = done.send(Done::Bookmark {
                path: answer_path,
                add,
                result,
            });
        });
    }

    /// Runs the automatic reconnect, notices a closed connection and lets the transfers
    /// publish their progress.
    ///
    /// @return true when the snapshot should be published now.
    fn tick(&mut self) -> bool {
        let now = Instant::now();
        let mut changed = false;
        if self.link.tick(now) {
            self.log(LogLevel::Info, "Reconnecting…");
            self.connect();
            changed = true;
        }
        if self.link.is_connected() && self.live.as_ref().is_some_and(Live::is_closed) {
            self.lost(crate::errors::RESET);
            changed = true;
        }
        if self.transfers.tick(now) {
            let connected = self.link.is_connected();
            self.transfers.fill(&mut self.snapshot, connected, now);
            changed = true;
        }
        self.start_due_listings(now);
        if changed || now.saturating_duration_since(self.last_tick_publish) >= QUIET_PUBLISH {
            self.last_tick_publish = now;
            return true;
        }
        false
    }

    /// Adds a Log line.
    ///
    /// @param level how serious.
    /// @param text the line.
    fn log(&mut self, level: LogLevel, text: &str) {
        self.snapshot.add_log(level, text);
    }
}

#[cfg(test)]
mod tests;
