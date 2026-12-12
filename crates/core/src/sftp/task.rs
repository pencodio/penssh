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
    Shared,
};
use crate::agent::{AgentKeys, Notify};
use crate::entry::Entry;
use crate::local;
use crate::places::PlacesError;
use crate::ssh::connect::{self, Attempt, Failure, Live};
use crate::ssh::plan::Plan;
use crate::ssh::{Answers, Event, LogLevel, PromptAnswer, Settings, SharedAnswers, Talk};
use crate::transfer::journal::{self, Instances, Taken};

mod chmod;
mod listing;

#[cfg(test)]
use listing::{HeldList, StartOutcome, StartTry, remote_folder_while_connecting};

use listing::{
    ListGate, Operation, finish_request, first_that_lists, local_list, open_error, opening_sender,
    remote_list, remote_start_tries, save_last_folders_within, show_opening, start_folder,
    start_request,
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
        local: bool,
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
        local: bool,
        request: u64,
        folder: Folder,
    },
    /// A Log line from work that runs on its own (a last folder that did not open).
    Log(LogLevel, String),
    /// The folder names of a folder were read for the path suggestions, or not.
    FolderNames {
        local: bool,
        folder: Folder,
        result: Result<Vec<String>, String>,
    },
    /// A bookmark change was saved, or not.
    Bookmark {
        path: String,
        add: bool,
        result: Result<bool, PlacesError>,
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

    /// Ends the connection and forgets this window's answers (the window closed, or the app
    /// quits). Unfinished transfers are paused, not cancelled: their jobs stop and keep their
    /// part files (on the server and on this PC), so they can be resumed later. This waits for
    /// the jobs at most [`CLOSE_JOBS_WAIT`] before the connection says goodbye. The copies of
    /// opened files are deleted (a copy its app still holds stays until PenSSH starts again).
    /// The engine waits for this before it stops.
    async fn close(&mut self) {
        if let Some(attempt) = self.attempt.take() {
            attempt.abort();
        }
        if let Some(chmod) = self.chmod.take() {
            chmod.job.abort();
        }
        if let Ok(mut answers) = self.answers.lock() {
            *answers = Answers::default();
        }
        let edit_folders = self.transfers.edit_folders();
        let mut jobs = self.transfers.close();
        let _ = tokio::time::timeout(CLOSE_JOBS_WAIT, async {
            for job in &mut jobs {
                let _ = job.await;
            }
        })
        .await;
        for job in &jobs {
            job.abort();
        }
        // The paused rows and the part files the stopped jobs recorded go to the journal.
        if let Some(writer) = self.transfers.finish_journal() {
            let _ = writer.await;
        }
        // After the journal, and only for a short while: a slow places file never costs the
        // resume data the time to be written.
        self.save_last_folders().await;
        let _ = tokio::task::spawn_blocking(move || {
            for folder in edit_folders {
                let _ = std::fs::remove_dir_all(folder);
            }
        })
        .await;
        if let Some(live) = self.live.take() {
            let _ = tokio::time::timeout(GOODBYE_WAIT, async {
                for handle in live.handles.iter().rev() {
                    let _ = handle
                        .disconnect(russh::Disconnect::ByApplication, "", "en")
                        .await;
                }
            })
            .await;
        }
    }

    /// Drops the live connection after it was lost, saying goodbye to the server.
    fn drop_live(&mut self) {
        self.lister = None;
        if let Some(live) = self.live.take() {
            tokio::spawn(async move {
                for handle in live.handles.iter().rev() {
                    let _ = handle
                        .disconnect(russh::Disconnect::ByApplication, "", "en")
                        .await;
                }
            });
        }
    }

    /// Starts a connection attempt for the link's current generation.
    fn connect(&mut self) {
        if let Some(attempt) = self.attempt.take() {
            attempt.abort();
        }
        self.reply = None;
        self.snapshot.prompt = None;
        let generation = self.link.generation();
        let plan = self.setup.plan.clone();
        let settings = self.setup.settings.clone();
        let agent = self.setup.agent.clone();
        let answers = self.answers.clone();
        let talk = Talk::new(self.events.clone(), generation);
        let done = self.done.clone();
        self.attempt = Some(tokio::spawn(async move {
            let attempt = Attempt {
                plan: &plan,
                settings: &settings,
                agent: &agent,
                answers: &answers,
                talk: &talk,
            };
            let result = connect::connect(&attempt).await;
            let _ = done.send(Done::Connected { generation, result });
        }));
    }

    /// Handles a command of the window.
    ///
    /// @param command the command.
    fn command(&mut self, command: SftpCommand) {
        match command {
            SftpCommand::List {
                local,
                folder,
                kind,
            } => {
                if local {
                    self.list_local(folder, kind);
                } else if self.sftp().is_some() {
                    self.list_remote(folder, kind);
                }
            }
            SftpCommand::ListFolders { local, folder } => self.list_folder_names(local, folder),
            SftpCommand::ChangePermissions {
                folder,
                names,
                change,
                recursive,
            } => self.change_permissions(folder, names, change, recursive),
            SftpCommand::NewFolder {
                local,
                folder,
                name,
            } => {
                let title = format!("Could not create the folder {name}.");
                let path = folder.path_of(&name);
                self.log(LogLevel::Info, &format!("New folder {path}"));
                self.operation(
                    local,
                    folder,
                    title,
                    Some(name),
                    false,
                    Operation::NewFolder(path),
                );
            }
            SftpCommand::Rename {
                local,
                folder,
                from,
                to,
            } => {
                let title = format!("Could not rename {from}.");
                let from_path = folder.path_of(&from);
                let to_path = folder.path_of(&to);
                self.log(LogLevel::Info, &format!("Rename {from_path} to {to}"));
                self.operation(
                    local,
                    folder,
                    title,
                    Some(to),
                    false,
                    Operation::Rename(from_path, to_path),
                );
            }
            SftpCommand::Delete {
                local,
                folder,
                names,
            } => {
                let title = match names.as_slice() {
                    [one] => format!("Could not delete {one}."),
                    _ => format!("Could not delete {} items.", names.len()),
                };
                let paths: Vec<String> = names.iter().map(|name| folder.path_of(name)).collect();
                let action = if local {
                    "Moved to the Recycle Bin"
                } else {
                    "Delete"
                };
                self.log(LogLevel::Info, &format!("{action}: {}", paths.join(", ")));
                self.snapshot.pane_mut(local).busy = true;
                self.operation(local, folder, title, None, true, Operation::Delete(paths));
            }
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
            SftpCommand::Drives => {
                let done = self.done.clone();
                tokio::spawn(async move {
                    if let Ok(drives) = tokio::task::spawn_blocking(local::drives).await {
                        let _ = done.send(Done::Drives(drives));
                    }
                });
            }
            SftpCommand::Upload { paths, to } => {
                self.transfers.upload(paths, to);
            }
            SftpCommand::Download { from, names, to } => {
                let listing = self.snapshot.remote.listing.as_ref();
                let entries: Vec<(String, bool)> = names
                    .into_iter()
                    .map(|name| {
                        let folder = listing
                            .filter(|listing| listing.folder == from)
                            .and_then(|listing| {
                                listing.entries.iter().find(|entry| entry.name == name)
                            })
                            .is_some_and(Entry::opens_as_folder);
                        (name, folder)
                    })
                    .collect();
                self.transfers
                    .download(&from, entries, &to, &mut self.snapshot);
            }
            SftpCommand::CancelRow { row } => self.transfers.cancel(row),
            SftpCommand::PauseRow { row } => self.transfers.pause(row),
            SftpCommand::ResumeRow { row } => self.transfers.resume(row),
            SftpCommand::PauseAll => self.transfers.pause_all(),
            SftpCommand::ResumeAll => self.transfers.resume_all(),
            SftpCommand::DiscardRestored => self.transfers.discard_restored(),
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
            SftpCommand::RetryRow { row } => self.transfers.retry(row),
            SftpCommand::RetryFailed => self.transfers.retry_failed(),
            SftpCommand::ClearFinished => self.transfers.clear_finished(),
            SftpCommand::AnswerFileExists {
                serial,
                answer,
                same_for_others,
            } => self.transfers.answer(serial, answer, same_for_others),
            SftpCommand::OpenLocal { path } => self.open_local(path),
            SftpCommand::OpenRemote { folder, name } => {
                self.transfers.open_remote(&folder, &name);
            }
            SftpCommand::StopEditing { row } => self.transfers.stop_editing(row),
            SftpCommand::AnswerEditChanged { serial, answer } => {
                self.transfers.answer_edit(serial, answer);
            }
            SftpCommand::Bookmark { local, path, add } => self.bookmark(local, path, add),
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

    /// Takes a new request number for a pane; older requests of that pane are then dropped.
    ///
    /// @param local the pane.
    /// @return the number.
    fn request(&mut self, local: bool) -> u64 {
        self.requests += 1;
        if local {
            self.latest_local = self.requests;
        } else {
            self.latest_remote = self.requests;
        }
        start_request(self.snapshot.pane_mut(local));
        self.requests
    }

    /// Runs a file operation, then lists the folder again.
    ///
    /// @param local the pane.
    /// @param folder the folder.
    /// @param title the banner title when it fails.
    /// @param select the entry to select after.
    /// @param busy a delete (the footer spinner).
    /// @param operation what to do.
    fn operation(
        &mut self,
        local: bool,
        folder: Folder,
        title: String,
        select: Option<String>,
        busy: bool,
        operation: Operation,
    ) {
        let sftp = if local {
            None
        } else {
            match self.sftp() {
                Some(sftp) => Some(sftp),
                None => {
                    self.snapshot.pane_mut(local).busy = false;
                    return;
                }
            }
        };
        let lister = if local {
            None
        } else {
            self.lister()
                .or_else(|| sftp.clone().map(|first| Lister::new(None, None, first)))
        };
        if !local {
            self.gate.begin_operation();
        }
        let request = self.request(local);
        let done = self.done.clone();
        tokio::spawn(async move {
            let result = match sftp.as_ref() {
                Some(sftp) => operation.run_remote(sftp).await,
                None => operation.run_local().await,
            };
            let listing = match lister.as_ref() {
                Some(lister) => remote_list(lister, folder.clone()).await,
                None => local_list(folder.clone()).await,
            }
            .map_err(|reason| open_error(&folder, reason));
            let (failed, select) = match result {
                Ok(()) => (None, select),
                Err(reason) => (Some(ErrorBanner { title, reason }), None),
            };
            let _ = done.send(Done::Pane {
                local,
                request,
                failed,
                listing,
                kind: ListKind::Refresh,
                select,
                ends_busy: busy,
                ends_operation: !local,
            });
        });
    }

    /// Handles an event of a connection.
    ///
    /// @param generation the attempt it belongs to.
    /// @param event the event.
    fn event(&mut self, generation: u64, event: Event) {
        if generation != self.link.generation() {
            return;
        }
        match event {
            Event::Ask(prompt, reply) => {
                self.prompt_serial += 1;
                self.reply = Some(reply);
                self.snapshot.prompt = Some(OpenPrompt {
                    serial: self.prompt_serial,
                    prompt,
                });
            }
            Event::Log(level, text) => self.log(level, &text),
            Event::Lost(reason) => self.lost(&reason),
        }
    }

    /// The connection dropped.
    ///
    /// @param reason why.
    fn lost(&mut self, reason: &str) {
        if !self.link.is_connected() {
            return;
        }
        self.transfers.disconnected();
        self.chmod_lost();
        self.drop_live();
        self.link
            .lost(Instant::now(), &crate::time::local_hours_minutes(), reason);
        self.log(LogLevel::Warning, &format!("Connection lost: {reason}"));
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
            Done::Connected { generation, result } => {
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
            Done::Pane {
                local,
                request,
                failed,
                listing,
                kind,
                select,
                ends_busy,
                ends_operation,
            } => {
                if let Some(banner) = failed {
                    self.snapshot.show_error(&banner.title, &banner.reason);
                }
                if ends_busy {
                    // A permissions change keeps the remote spinner going.
                    self.snapshot.pane_mut(local).busy = !local && self.chmod.is_some();
                }
                let waiting = if ends_operation {
                    self.gate.end_operation()
                } else {
                    None
                };
                let latest = if local {
                    self.latest_local
                } else {
                    self.latest_remote
                };
                if request == latest {
                    finish_request(self.snapshot.pane_mut(local));
                    match listing {
                        Ok((folder, entries)) => {
                            self.show_listing(local, folder, entries, kind, select)
                        }
                        Err(banner) => {
                            self.snapshot.pane_mut(local).failed_lists += 1;
                            self.snapshot.show_error(&banner.title, &banner.reason);
                        }
                    }
                }
                if let Some(held) = waiting {
                    self.start_remote_list(held);
                }
            }
            Done::Drives(drives) => self.snapshot.drives = drives,
            Done::Banner(banner) => self.snapshot.show_error(&banner.title, &banner.reason),
            Done::Opening {
                local,
                request,
                folder,
            } => {
                let latest = if local {
                    self.latest_local
                } else {
                    self.latest_remote
                };
                show_opening(self.snapshot.pane_mut(local), request, latest, folder);
            }
            Done::Log(level, text) => self.log(level, &text),
            Done::FolderNames {
                local,
                folder,
                result,
            } => super::report_folder_names(&mut self.snapshot, local, folder, result),
            Done::Bookmark { path, add, result } => {
                super::report_bookmark(&mut self.snapshot, &path, add, &result);
            }
        }
    }

    /// The chain is up: open the folder of before (after a reconnect) or the start folder.
    ///
    /// @param live the connection.
    fn connected(&mut self, live: Live) {
        let reconnected = self.remote_folder.is_some();
        self.link.connected();
        let home = Folder::from_remote_path(&live.home);
        self.snapshot.remote.home = Some(home.clone());
        let lister = Lister::new(
            live.listing.clone(),
            live.handles.last().cloned(),
            live.sftp.clone(),
        );
        self.lister = Some(lister.clone());
        if let Some(destination) = live.handles.last() {
            self.transfers
                .connected(destination.clone(), live.sftp.clone());
        }
        self.live = Some(live);
        if reconnected {
            self.log(LogLevel::Info, "Reconnected");
        } else {
            self.log(
                LogLevel::Info,
                &format!("Connected to {}.", self.snapshot.address),
            );
        }
        let start = start_folder(&self.setup.plan.remote_folder, &home);
        let previous = self.remote_folder.clone();
        let places = self.places.clone();
        let request = self.request(false);
        let done = self.done.clone();
        tokio::spawn(async move {
            // After a reconnect the folder of before opens; the last folder only when the
            // window opens.
            let last = if previous.is_none() {
                tokio::task::spawn_blocking(move || {
                    places
                        .host
                        .as_deref()
                        .and_then(|host| places.store.last_folders(host).remote)
                })
                .await
                .ok()
                .flatten()
            } else {
                None
            };
            let tries = remote_start_tries(previous, last.as_deref(), start, home);
            let trying = opening_sender(&done, false, request);
            let outcome = first_that_lists(
                tries,
                |folder| {
                    let lister = lister.clone();
                    async move { remote_list(&lister, folder).await }
                },
                trying,
            )
            .await;
            outcome.send(&done, false, request);
        });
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
    /// @param local the pane.
    /// @param path the folder.
    /// @param add true to add, false to remove.
    fn bookmark(&mut self, local: bool, path: String, add: bool) {
        let places = self.places.clone();
        let done = self.done.clone();
        tokio::spawn(async move {
            let answer_path = path.clone();
            let result =
                tokio::task::spawn_blocking(move || places.change_bookmark(local, &path, add))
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
