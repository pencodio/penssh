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

    /// Puts the remote folder that will be tried first in the address bar while the window
    /// connects, so the bar does not show "/" until the start listing begins. The start
    /// listing replaces it (a newer request number).
    fn show_remote_start_while_connecting(&mut self) {
        let request = self.latest_remote;
        let done = self.done.clone();
        let places = self.places.clone();
        let profile_setting = self.setup.plan.remote_folder.clone();
        tokio::spawn(async move {
            let last = tokio::task::spawn_blocking(move || {
                places
                    .host
                    .as_deref()
                    .and_then(|host| places.store.last_folders(host).remote)
            })
            .await
            .ok()
            .flatten();
            if let Some(folder) = remote_folder_while_connecting(last.as_deref(), &profile_setting)
            {
                let _ = done.send(Done::Opening {
                    local: false,
                    request,
                    folder,
                });
            }
        });
    }

    /// Lists the local start folder: the host's last local folder when it opens, otherwise the
    /// Windows user folder. Also logs a places file that could not be read.
    fn list_local_start(&mut self) {
        let request = self.request(true);
        let done = self.done.clone();
        let places = self.places.clone();
        tokio::spawn(async move {
            let (problem, last) = tokio::task::spawn_blocking(move || {
                let problem = places.store.read_problem();
                let last = places
                    .host
                    .as_deref()
                    .and_then(|host| places.store.last_folders(host).local);
                (problem, last)
            })
            .await
            .unwrap_or((None, None));
            if let Some(problem) = problem {
                let _ = done.send(Done::Log(
                    LogLevel::Warning,
                    crate::places::read_problem_text(&problem),
                ));
            }
            let home = crate::paths::home_dir()
                .and_then(|home| Folder::from_local_path(&home))
                .unwrap_or_else(|| Folder::local("C:", Vec::new()));
            let mut tries = Vec::new();
            if let Some(last) = last
                .as_deref()
                .and_then(|path| Folder::from_local_path(std::path::Path::new(path)))
            {
                tries.push(StartTry::last(last));
            }
            tries.push(StartTry::open(home));
            let trying = opening_sender(&done, true, request);
            let outcome = first_that_lists(tries, local_list, trying).await;
            outcome.send(&done, true, request);
        });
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

    /// Lists a remote folder; the window must be connected. The listing takes its request
    /// number now, so the newest folder asked for is the one shown, even when it is held back
    /// by a running operation (see [`ListGate`]).
    ///
    /// @param folder the folder.
    /// @param kind why.
    fn list_remote(&mut self, folder: Folder, kind: ListKind) {
        if self.lister().is_none() {
            return;
        }
        let request = self.request(false);
        if let Some(listing) = self.gate.ask(HeldList {
            folder,
            kind,
            request,
        }) {
            self.start_remote_list(listing);
        }
    }

    /// Starts a remote listing that has its request number.
    ///
    /// @param listing the folder, why, and the request number.
    fn start_remote_list(&mut self, listing: HeldList) {
        let HeldList {
            folder,
            kind,
            request,
        } = listing;
        let Some(lister) = self.lister() else {
            if request == self.latest_remote {
                self.snapshot.remote.loading = false;
                self.snapshot.remote.failed_lists += 1;
            }
            return;
        };
        let done = self.done.clone();
        tokio::spawn(async move {
            let listing = remote_list(&lister, folder.clone())
                .await
                .map_err(|reason| open_error(&folder, reason));
            let _ = done.send(Done::Pane {
                local: false,
                request,
                failed: None,
                listing,
                kind,
                select: None,
                ends_busy: false,
                ends_operation: false,
            });
        });
    }

    /// Reads the folder names of a folder for the path suggestions (screen 2.14): a local folder
    /// on a blocking thread, a remote folder through the listing session, outside the listing
    /// gate. The pane's folder, history, loading state and banner do not change. While not
    /// connected there is no answer (the bar asks again once connected).
    ///
    /// @param local the pane.
    /// @param folder the folder.
    fn list_folder_names(&mut self, local: bool, folder: Folder) {
        let done = self.done.clone();
        if local {
            tokio::spawn(async move {
                let asked = folder.clone();
                let result = tokio::task::spawn_blocking(move || super::local_folder_names(&asked))
                    .await
                    .unwrap_or_else(|_| Err("The folder could not be read.".to_owned()));
                let _ = done.send(Done::FolderNames {
                    local: true,
                    folder,
                    result,
                });
            });
            return;
        }
        // Not connected: no answer, so the bar asks again once the window is connected.
        let Some(lister) = self.lister().filter(|_| self.link.is_connected()) else {
            return;
        };
        tokio::spawn(async move {
            let result = lister
                .list(&folder.text())
                .await
                .map(|entries| super::completion::folder_names(&entries));
            let _ = done.send(Done::FolderNames {
                local: false,
                folder,
                result,
            });
        });
    }

    /// Starts a permissions change of remote entries (screens 2.12, 2.12b). The kinds and bits
    /// of the entries come from the listing the pane shows; the change itself runs on the
    /// first session. Nothing starts while another change runs.
    ///
    /// @param folder the folder of the entries.
    /// @param names the selected entries.
    /// @param change the masks.
    /// @param recursive the scope inside the selected folders, or None.
    fn change_permissions(
        &mut self,
        folder: Folder,
        names: Vec<String>,
        change: ModeChange,
        recursive: Option<Scope>,
    ) {
        if self.chmod.is_some() || names.is_empty() {
            return;
        }
        let Some(sftp) = self.sftp() else {
            return;
        };
        let listing = self
            .snapshot
            .remote
            .listing
            .as_ref()
            .filter(|listing| listing.folder == folder);
        let items: Vec<ChmodItem> = names
            .iter()
            .map(|name| {
                let entry = listing
                    .and_then(|listing| listing.entries.iter().find(|entry| entry.name == *name));
                ChmodItem {
                    name: name.clone(),
                    kind: entry.map(|entry| entry.kind),
                    mode: entry.and_then(|entry| entry.permissions),
                }
            })
            .collect();
        let one_name = match (names.as_slice(), recursive) {
            ([one], None) => Some(one.clone()),
            _ => None,
        };
        self.chmod_serial += 1;
        let serial = self.chmod_serial;
        let request = ChmodRequest {
            folder: folder.text(),
            items,
            change,
            recursive,
        };
        let done = self.done.clone();
        let job = tokio::spawn(async move {
            let progress_done = done.clone();
            let outcome = permissions::change(sftp, request, move |progress| {
                let _ = progress_done.send(Done::PermissionsProgress { serial, progress });
            })
            .await;
            let _ = done.send(Done::PermissionsEnded { serial, outcome });
        });
        self.chmod = Some(RunningChmod {
            serial,
            job,
            folder: folder.text(),
            one_name,
        });
        self.snapshot.permissions = Some(ChmodProgress {
            done: 0,
            total: names.len(),
            more: recursive.is_some(),
        });
        self.snapshot.remote.busy = true;
    }

    /// Ends the running permissions change: the spinner and footer go, and the remote folder
    /// shown is listed again (keeping the selection by name).
    ///
    /// @return the change that ran, or None.
    fn end_chmod(&mut self) -> Option<RunningChmod> {
        let running = self.chmod.take()?;
        self.snapshot.permissions = None;
        self.snapshot.remote.busy = false;
        Some(running)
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

    /// Lists a local folder.
    ///
    /// @param folder the folder, as typed or clicked.
    /// @param kind why.
    fn list_local(&mut self, folder: Folder, kind: ListKind) {
        let request = self.request(true);
        let done = self.done.clone();
        tokio::spawn(async move {
            let listing = local_list(folder.clone())
                .await
                .map_err(|reason| open_error(&folder, reason));
            let _ = done.send(Done::Pane {
                local: true,
                request,
                failed: None,
                listing,
                kind,
                select: None,
                ends_busy: false,
                ends_operation: false,
            });
        });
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

    /// Stops the running permissions change because the connection dropped; it does not start
    /// again after reconnecting.
    fn chmod_lost(&mut self) {
        let progress = self.snapshot.permissions.unwrap_or_default();
        let Some(running) = self.end_chmod() else {
            return;
        };
        running.job.abort();
        let unfinished = progress.total.saturating_sub(progress.done).max(1);
        let title =
            permissions::failure_title(running.one_name.as_deref(), unfinished, progress.total);
        self.snapshot
            .show_error(&title, permissions::CONNECTION_LOST);
    }

    /// The permissions change ended: its Log lines, the banner when something failed, and the
    /// remote folder listed again.
    ///
    /// @param serial the change's number.
    /// @param outcome what it did.
    fn chmod_done(&mut self, serial: u64, outcome: &ChmodOutcome) {
        if self
            .chmod
            .as_ref()
            .is_none_or(|running| running.serial != serial)
        {
            return;
        }
        let Some(running) = self.end_chmod() else {
            return;
        };
        let messages = outcome.messages(&running.folder);
        for line in &messages.info {
            self.log(LogLevel::Info, line);
        }
        for line in &messages.errors {
            self.log(LogLevel::Error, line);
        }
        if let Some((title, reason)) = messages.banner {
            self.snapshot.show_error(&title, &reason);
        }
        if self.link.is_connected()
            && let Some(folder) = self.remote_folder.clone()
        {
            self.list_remote(folder, ListKind::Refresh);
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

    /// Opens a local file with its Windows app, off the async loop; a failure shows the error
    /// banner. Nothing goes to the queue.
    ///
    /// @param path the file.
    fn open_local(&mut self, path: std::path::PathBuf) {
        let done = self.done.clone();
        tokio::spawn(async move {
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string());
            let opened = tokio::task::spawn_blocking(move || local::open_with_app(&path))
                .await
                .unwrap_or_else(|_| Err("The app could not be started.".to_owned()));
            if let Err(reason) = opened {
                let _ = done.send(Done::Banner(ErrorBanner {
                    title: format!("Could not open {name}."),
                    reason,
                }));
            }
        });
    }

    /// Hands a listing to the window.
    ///
    /// @param local the pane.
    /// @param folder the folder.
    /// @param entries its entries.
    /// @param kind why it was listed.
    /// @param select an entry to select.
    fn show_listing(
        &mut self,
        local: bool,
        folder: Folder,
        entries: Vec<Entry>,
        kind: ListKind,
        select: Option<String>,
    ) {
        if !local {
            self.remote_folder = Some(folder.clone());
        }
        self.serial += 1;
        self.snapshot.pane_mut(local).listing = Some(Listing {
            serial: self.serial,
            folder,
            entries: Arc::new(entries),
            kind,
            select,
        });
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

/// A remote listing with its request number.
#[derive(Debug, Clone, PartialEq, Eq)]
struct HeldList {
    folder: Folder,
    kind: ListKind,
    request: u64,
}

/// Holds remote listings back while a remote New folder, Rename or Delete runs. The listing
/// session is another channel than the operations' first session, so a listing sent at once
/// could be answered before the operation is done. Only the newest held listing is kept; it
/// starts with the request number it got when it was asked for.
#[derive(Debug, Default)]
struct ListGate {
    /// Operations that have not ended.
    operations: usize,
    held: Option<HeldList>,
}

impl ListGate {
    /// A remote operation starts.
    fn begin_operation(&mut self) {
        self.operations += 1;
    }

    /// A listing is asked for.
    ///
    /// @param listing the listing.
    /// @return the listing to start now, or None when it is held back.
    fn ask(&mut self, listing: HeldList) -> Option<HeldList> {
        if self.operations == 0 {
            return Some(listing);
        }
        self.held = Some(listing);
        None
    }

    /// A remote operation ended.
    ///
    /// @return the held listing to start now that none runs, if any.
    fn end_operation(&mut self) -> Option<HeldList> {
        self.operations = self.operations.saturating_sub(1);
        if self.operations == 0 {
            self.held.take()
        } else {
            None
        }
    }
}

/// A file operation of a pane.
enum Operation {
    NewFolder(String),
    Rename(String, String),
    Delete(Vec<String>),
}

impl Operation {
    /// Runs it on the server.
    ///
    /// @param sftp the session.
    /// @return the reason when it failed.
    async fn run_remote(&self, sftp: &SftpSession) -> Result<(), String> {
        match self {
            Operation::NewFolder(path) => remote::create_folder(sftp, path).await,
            Operation::Rename(from, to) => remote::rename(sftp, from, to).await,
            Operation::Delete(paths) => {
                for path in paths {
                    remote::delete(sftp, path).await?;
                }
                Ok(())
            }
        }
    }

    /// Runs it on the local disk, off the async loop.
    ///
    /// @return the reason when it failed.
    async fn run_local(&self) -> Result<(), String> {
        let work: Box<dyn FnOnce() -> Result<(), String> + Send> = match self {
            Operation::NewFolder(path) => {
                let path = std::path::PathBuf::from(path);
                Box::new(move || local::create_folder(&path))
            }
            Operation::Rename(from, to) => {
                let from = std::path::PathBuf::from(from);
                let to = std::path::PathBuf::from(to);
                Box::new(move || local::rename(&from, &to))
            }
            Operation::Delete(paths) => {
                let paths: Vec<std::path::PathBuf> =
                    paths.iter().map(std::path::PathBuf::from).collect();
                Box::new(move || local::recycle(&paths))
            }
        };
        tokio::task::spawn_blocking(work)
            .await
            .unwrap_or_else(|_| Err("The operation stopped unexpectedly.".to_owned()))
    }
}

/// The banner of a folder that could not be opened.
///
/// @param folder the folder.
/// @param reason why.
/// @return the banner.
fn open_error(folder: &Folder, reason: String) -> ErrorBanner {
    ErrorBanner {
        title: format!("Could not open {}.", folder.text()),
        reason,
    }
}

/// Lists a remote folder.
///
/// @param lister the session the pane lists with.
/// @param folder the folder.
/// @return the folder and its entries, or why not.
async fn remote_list(lister: &Lister, folder: Folder) -> ListResult {
    let entries = lister.list(&folder.text()).await?;
    Ok((folder, entries))
}

/// Lists a local folder off the async loop, with the real letter case of its names.
///
/// @param folder the folder.
/// @return the folder and its entries, or why not.
async fn local_list(folder: Folder) -> ListResult {
    tokio::task::spawn_blocking(move || {
        let folder = real_case(folder);
        let entries = local::list(&folder.local_path())?;
        Ok((folder, entries))
    })
    .await
    .unwrap_or_else(|_| Err("The folder could not be read.".to_owned()))
}

/// Gives a typed local folder the letter case of the names on disk.
///
/// @param folder the folder as typed.
/// @return the folder with the real names where they were found.
fn real_case(folder: Folder) -> Folder {
    let mut real = Folder::local(&folder.drive.to_uppercase(), Vec::new());
    for part in folder.parts {
        let found = std::fs::read_dir(real.local_path())
            .ok()
            .and_then(|reader| {
                reader
                    .filter_map(Result::ok)
                    .map(|item| item.file_name().to_string_lossy().into_owned())
                    .find(|name| name.eq_ignore_ascii_case(&part))
            });
        real.parts.push(found.unwrap_or(part));
    }
    real
}

/// Saves a host's last folders off the async loop, waiting at most `wait` (the file may sit on
/// a slow network folder, or another PenSSH may hold its lock).
///
/// @param store the places store.
/// @param host the host key.
/// @param remote the remote folder, or None.
/// @param local the local folder, or None.
/// @param wait how long to wait.
/// @return the Log line when it was not saved in time or failed, else None.
pub(crate) async fn save_last_folders_within(
    store: crate::places::Places,
    host: String,
    remote: Option<String>,
    local: Option<String>,
    wait: Duration,
) -> Option<String> {
    let saving = tokio::task::spawn_blocking(move || {
        store.save_last_folders(&host, remote.as_deref(), local.as_deref())
    });
    match tokio::time::timeout(wait, saving).await {
        Ok(Ok(Ok(()))) => None,
        Ok(Ok(Err(error))) => Some(format!(
            "Could not save the last folders: {}",
            error.reason()
        )),
        Ok(Err(_)) => Some("Could not save the last folders: the save stopped.".to_owned()),
        Err(_) => {
            Some("Could not save the last folders: the file did not answer in time.".to_owned())
        }
    }
}

/// One folder a pane tries when the window opens or reconnects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StartTry {
    pub folder: Folder,
    pub kind: ListKind,
    /// The host's last folder: when it does not open, a Log line says so instead of the
    /// error banner.
    pub last: bool,
}

impl StartTry {
    /// A folder to open.
    ///
    /// @param folder the folder.
    /// @return the try.
    fn open(folder: Folder) -> StartTry {
        StartTry {
            folder,
            kind: ListKind::Open,
            last: false,
        }
    }

    /// The host's last folder.
    ///
    /// @param folder the folder.
    /// @return the try.
    fn last(folder: Folder) -> StartTry {
        StartTry {
            folder,
            kind: ListKind::Open,
            last: true,
        }
    }
}

/// The remote folders to try in order: after a reconnect the folder of before; otherwise the
/// host's last folder; then the profile's folder and the login folder.
///
/// @param previous the folder shown before a reconnect, or None when the window opens.
/// @param last the host's last remote folder, or None.
/// @param profile the profile's start folder (the login folder without one).
/// @param home the login folder.
/// @return the tries.
pub(crate) fn remote_start_tries(
    previous: Option<Folder>,
    last: Option<&str>,
    profile: Folder,
    home: Folder,
) -> Vec<StartTry> {
    let mut tries = Vec::new();
    if let Some(previous) = previous {
        tries.push(StartTry {
            folder: previous,
            kind: ListKind::Refresh,
            last: false,
        });
    } else if let Some(last) = last.filter(|path| path.starts_with('/')) {
        tries.push(StartTry::last(Folder::from_remote_path(last)));
    }
    tries.push(StartTry::open(profile));
    tries.push(StartTry::open(home));
    tries
}

/// The remote folder shown in the address bar while the window connects: the host's last
/// remote folder, otherwise the profile's start folder when it is a full path. A start folder
/// under the home folder is unknown until the connection gives the home folder.
///
/// @param last the host's last remote folder, if saved.
/// @param profile_setting the profile's remote start folder setting.
/// @return the folder, or None to keep the bar as it is.
pub(crate) fn remote_folder_while_connecting(
    last: Option<&str>,
    profile_setting: &str,
) -> Option<Folder> {
    if let Some(last) = last.filter(|path| path.starts_with('/')) {
        return Some(Folder::from_remote_path(last));
    }
    let setting = profile_setting.trim();
    if setting.starts_with('/') {
        return Some(Folder::from_remote_path(setting));
    }
    None
}

/// What the start tries of a pane found.
#[derive(Debug)]
pub(crate) struct StartOutcome {
    pub listing: Result<(Folder, Vec<Entry>), ErrorBanner>,
    pub kind: ListKind,
    /// The first failure that shows the banner, when a later folder opened.
    pub banner: Option<ErrorBanner>,
    /// "Could not open the last folder <path>: <reason>".
    pub logs: Vec<String>,
}

impl StartOutcome {
    /// Hands the outcome to the task: the Log lines, then the listing.
    ///
    /// @param done the task's channel.
    /// @param local the pane.
    /// @param request the listing's request number.
    fn send(self, done: &mpsc::UnboundedSender<Done>, local: bool, request: u64) {
        for line in self.logs {
            let _ = done.send(Done::Log(LogLevel::Warning, line));
        }
        let _ = done.send(Done::Pane {
            local,
            request,
            failed: self.banner,
            listing: self.listing,
            kind: self.kind,
            select: None,
            ends_busy: false,
            ends_operation: false,
        });
    }
}

/// Marks a pane as waiting for a new listing. A newer request (a typed path, a clicked folder)
/// replaces the start folder being tried, so the address bar no longer shows it.
///
/// @param pane the pane's snapshot.
fn start_request(pane: &mut PaneSnapshot) {
    pane.loading = true;
    pane.opening = None;
}

/// Marks a pane's newest listing as arrived (or failed): the folder being tried no longer
/// shows; the listing's folder (or the one shown before) does.
///
/// @param pane the pane's snapshot.
fn finish_request(pane: &mut PaneSnapshot) {
    pane.loading = false;
    pane.opening = None;
}

/// Shows the start folder a pane tries now, unless a newer request replaced the start listing.
///
/// @param pane the pane's snapshot.
/// @param request the request number of the start listing.
/// @param latest the pane's newest request number.
/// @param folder the folder being tried.
fn show_opening(pane: &mut PaneSnapshot, request: u64, latest: u64, folder: Folder) {
    if request == latest {
        pane.opening = Some(folder);
    }
}

/// Makes the callback that tells the task which start folder a pane tries now.
///
/// @param done the task's channel.
/// @param local the pane.
/// @param request the request number of the start listing.
/// @return the callback for `first_that_lists`.
fn opening_sender(
    done: &mpsc::UnboundedSender<Done>,
    local: bool,
    request: u64,
) -> impl FnMut(&Folder) + use<> {
    let done = done.clone();
    move |folder: &Folder| {
        let _ = done.send(Done::Opening {
            local,
            request,
            folder: folder.clone(),
        });
    }
}

/// Lists the start tries in order until one opens.
///
/// @param tries the folders.
/// @param list lists one folder.
/// @param trying told each folder just before it is listed.
/// @return the first listing, or the last failure when none opened.
pub(crate) async fn first_that_lists<F, Fut, T>(
    tries: Vec<StartTry>,
    list: F,
    mut trying: T,
) -> StartOutcome
where
    F: Fn(Folder) -> Fut,
    Fut: std::future::Future<Output = ListResult>,
    T: FnMut(&Folder),
{
    let mut outcome = StartOutcome {
        listing: Err(ErrorBanner {
            title: "Could not open a folder.".to_owned(),
            reason: crate::errors::NOT_FOUND.to_owned(),
        }),
        kind: ListKind::Open,
        banner: None,
        logs: Vec::new(),
    };
    let mut first_failure: Option<ErrorBanner> = None;
    for start in tries {
        trying(&start.folder);
        match list(start.folder.clone()).await {
            Ok(found) => {
                outcome.listing = Ok(found);
                outcome.kind = start.kind;
                outcome.banner = first_failure;
                return outcome;
            }
            Err(reason) if start.last => {
                outcome.logs.push(format!(
                    "Could not open the last folder {}: {reason}",
                    start.folder.text()
                ));
            }
            Err(reason) => {
                let banner = open_error(&start.folder, reason);
                if first_failure.is_none() {
                    first_failure = Some(banner.clone());
                }
                outcome.listing = Err(banner);
            }
        }
    }
    outcome
}

/// The remote start folder: the profile's folder (`~` is the login folder; a relative path
/// starts there), or the login folder.
///
/// @param setting the profile's remote folder, or "".
/// @param home the login folder.
/// @return the folder.
pub(crate) fn start_folder(setting: &str, home: &Folder) -> Folder {
    let setting = setting.trim();
    if setting.is_empty() {
        return home.clone();
    }
    if setting.starts_with('/') {
        return Folder::from_remote_path(setting);
    }
    let rest = setting
        .strip_prefix('~')
        .map_or(setting, |rest| rest.trim_start_matches('/'));
    let mut folder = home.clone();
    for part in rest.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                folder.parts.pop();
            }
            name => folder.parts.push(name.to_owned()),
        }
    }
    folder
}

#[cfg(test)]
mod tests {
    use super::{
        Folder, HeldList, ListGate, ListKind, ListResult, StartTry, first_that_lists,
        remote_start_tries, start_folder,
    };

    /// Runs the start tries against a fake disk where only some folders open.
    fn run_tries(tries: Vec<StartTry>, opening: &[&str]) -> super::StartOutcome {
        let opening: Vec<String> = opening.iter().map(|path| (*path).to_owned()).collect();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        runtime.block_on(first_that_lists(
            tries,
            |folder: Folder| {
                let opens = opening.contains(&folder.text());
                async move {
                    let result: ListResult = if opens {
                        Ok((folder, Vec::new()))
                    } else {
                        Err(crate::errors::NOT_FOUND.to_owned())
                    };
                    result
                }
            },
            |_: &Folder| {},
        ))
    }

    #[test]
    fn the_last_remote_folder_shows_while_connecting() {
        let shown = super::remote_folder_while_connecting(Some("/srv/www/2026"), "/var/www");
        assert_eq!(
            shown.map(|folder| folder.text()).as_deref(),
            Some("/srv/www/2026")
        );
    }

    #[test]
    fn a_full_profile_folder_shows_while_connecting_without_a_last_folder() {
        let shown = super::remote_folder_while_connecting(None, " /var/www ");
        assert_eq!(
            shown.map(|folder| folder.text()).as_deref(),
            Some("/var/www")
        );
    }

    #[test]
    fn nothing_shows_while_connecting_when_the_start_is_under_home() {
        assert!(super::remote_folder_while_connecting(None, "~/sites").is_none());
        assert!(super::remote_folder_while_connecting(None, "").is_none());
        assert!(super::remote_folder_while_connecting(Some("relative"), "").is_none());
    }

    /// Runs the start tries of a pane (start request 1) with the task's rules for the folder
    /// shown in the address bar.
    ///
    /// @param tries the folders.
    /// @param opening the folders that open.
    /// @param newer the index of the try just before which the user asks for another folder
    ///   (request 2), if any.
    /// @return for each try, the folder the pane showed while it was listed; and the pane after
    ///   the start outcome arrived.
    fn run_shown(
        tries: Vec<StartTry>,
        opening: &[&str],
        newer: Option<usize>,
    ) -> (Vec<Option<String>>, super::PaneSnapshot) {
        use std::cell::{Cell, RefCell};
        let opening: Vec<String> = opening.iter().map(|path| (*path).to_owned()).collect();
        let pane = RefCell::new(super::PaneSnapshot::default());
        let latest = Cell::new(1_u64);
        let index = Cell::new(0_usize);
        let shown = RefCell::new(Vec::new());
        super::start_request(&mut pane.borrow_mut());
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        runtime.block_on(first_that_lists(
            tries,
            |folder: Folder| {
                shown
                    .borrow_mut()
                    .push(pane.borrow().opening.as_ref().map(Folder::text));
                let opens = opening.contains(&folder.text());
                async move {
                    let result: ListResult = if opens {
                        Ok((folder, Vec::new()))
                    } else {
                        Err(crate::errors::NOT_FOUND.to_owned())
                    };
                    result
                }
            },
            |folder: &Folder| {
                if newer == Some(index.get()) {
                    // The user clicks a crumb or types a path: a newer request.
                    latest.set(2);
                    super::start_request(&mut pane.borrow_mut());
                }
                index.set(index.get() + 1);
                super::show_opening(&mut pane.borrow_mut(), 1, latest.get(), folder.clone());
            },
        ));
        // The start outcome arrives; it counts only while it is the newest request.
        if latest.get() == 1 {
            super::finish_request(&mut pane.borrow_mut());
        }
        (shown.into_inner(), pane.into_inner())
    }

    #[test]
    fn the_pane_shows_each_start_folder_while_it_is_tried() {
        let home = Folder::from_remote_path("/home/deploy");
        let profile = Folder::from_remote_path("/var/www");
        let tries = remote_start_tries(None, Some("/srv/shop"), profile, home);
        // The last folder opens: only it was shown.
        let (shown, _) = run_shown(tries.clone(), &["/srv/shop"], None);
        assert_eq!(shown, vec![Some("/srv/shop".to_owned())]);
        // Two fail: the bar moves on to each next folder.
        let (shown, pane) = run_shown(tries, &["/home/deploy"], None);
        assert_eq!(
            shown,
            vec![
                Some("/srv/shop".to_owned()),
                Some("/var/www".to_owned()),
                Some("/home/deploy".to_owned()),
            ]
        );
        // The listing arrived: the bar shows the listing's folder, not a try.
        assert_eq!(pane.opening, None);
        assert!(!pane.loading);
        // The local pane: the last local folder, then the Windows user folder.
        let local_tries = vec![
            StartTry::last(Folder::local("D:", vec!["Photos".to_owned()])),
            StartTry::open(Folder::local(
                "C:",
                vec!["Users".to_owned(), "an".to_owned()],
            )),
        ];
        let (shown, _) = run_shown(local_tries, &[r"C:\Users\an"], None);
        assert_eq!(
            shown,
            vec![
                Some(r"D:\Photos".to_owned()),
                Some(r"C:\Users\an".to_owned())
            ]
        );
    }

    #[test]
    fn a_newer_request_hides_the_start_folder_being_tried() {
        let home = Folder::from_remote_path("/home/deploy");
        let profile = Folder::from_remote_path("/var/www");
        let tries = remote_start_tries(None, Some("/srv/shop"), profile, home);
        // The user asks for a folder after the last folder failed: the later tries of the
        // start listing no longer show.
        let (shown, pane) = run_shown(tries, &["/home/deploy"], Some(1));
        assert_eq!(shown, vec![Some("/srv/shop".to_owned()), None, None]);
        assert_eq!(pane.opening, None);
        assert!(pane.loading);
    }

    #[test]
    fn the_last_folder_wins_over_the_profile_folder() {
        let home = Folder::from_remote_path("/home/deploy");
        let profile = Folder::from_remote_path("/var/www");
        let tries = remote_start_tries(None, Some("/srv/shop"), profile, home);
        let paths: Vec<(String, bool)> = tries
            .iter()
            .map(|start| (start.folder.text(), start.last))
            .collect();
        assert_eq!(
            paths,
            vec![
                ("/srv/shop".to_owned(), true),
                ("/var/www".to_owned(), false),
                ("/home/deploy".to_owned(), false),
            ]
        );
        // It opens: no banner, no Log line.
        let outcome = run_tries(tries.clone(), &["/srv/shop", "/var/www", "/home/deploy"]);
        assert_eq!(outcome.listing.unwrap().0.text(), "/srv/shop");
        assert!(outcome.banner.is_none());
        assert!(outcome.logs.is_empty());
        // It fails: a Log line, no banner, and the profile folder opens.
        let outcome = run_tries(tries.clone(), &["/var/www", "/home/deploy"]);
        assert_eq!(outcome.listing.unwrap().0.text(), "/var/www");
        assert!(outcome.banner.is_none());
        assert_eq!(
            outcome.logs,
            vec!["Could not open the last folder /srv/shop: No such file or folder.".to_owned()]
        );
        // The profile folder fails too: the login folder opens with the M6 banner.
        let outcome = run_tries(tries, &["/home/deploy"]);
        assert_eq!(outcome.listing.unwrap().0.text(), "/home/deploy");
        assert_eq!(
            outcome.banner.map(|banner| banner.title),
            Some("Could not open /var/www.".to_owned())
        );
        assert_eq!(outcome.logs.len(), 1);
    }

    #[test]
    fn without_a_last_folder_the_profile_then_the_login_folder_open() {
        let home = Folder::from_remote_path("/home/deploy");
        let profile = Folder::from_remote_path("/var/www");
        let tries = remote_start_tries(None, None, profile.clone(), home.clone());
        assert_eq!(
            tries,
            vec![
                StartTry::open(profile.clone()),
                StartTry::open(home.clone())
            ]
        );
        // A saved path that is not absolute is not used.
        assert_eq!(
            remote_start_tries(None, Some("relative"), profile.clone(), home.clone()).len(),
            2
        );
        // After a reconnect the folder of before comes first, never the last folder.
        let previous = Folder::from_remote_path("/tmp");
        let tries = remote_start_tries(Some(previous.clone()), Some("/srv"), profile, home);
        assert_eq!(
            tries.first().map(|start| start.folder.clone()),
            Some(previous)
        );
        assert_eq!(
            tries.first().map(|start| start.kind),
            Some(ListKind::Refresh)
        );
        assert!(tries.iter().all(|start| !start.last));
        // Nothing opens: the last failure is the error, with no extra banner.
        let outcome = run_tries(tries, &[]);
        assert!(outcome.listing.is_err());
        assert!(outcome.banner.is_none());
    }

    #[test]
    fn saving_last_folders_gives_up_after_a_short_wait() {
        let folder = std::env::temp_dir().join(format!(
            "penssh-task-places-{}",
            crate::profiles::new_id(&[])
        ));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("places.toml");
        let places = crate::places::Places::open(Some(file));
        assert_eq!(places.read_problem(), None);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        // Saved in time: no Log line.
        let saved = runtime.block_on(super::save_last_folders_within(
            places.clone(),
            "profile/a".to_owned(),
            Some("/srv".to_owned()),
            None,
            std::time::Duration::from_secs(10),
        ));
        assert_eq!(saved, None);
        // Another PenSSH holds the lock: the window does not wait for it.
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(folder.join("places.toml.lock"))
            .unwrap();
        lock.lock().unwrap();
        let started = std::time::Instant::now();
        let stalled = runtime.block_on(super::save_last_folders_within(
            places,
            "profile/a".to_owned(),
            Some("/var".to_owned()),
            None,
            std::time::Duration::from_millis(200),
        ));
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        assert_eq!(
            stalled.as_deref(),
            Some("Could not save the last folders: the file did not answer in time.")
        );
        runtime.shutdown_background();
        drop(lock);
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_local_last_folder_that_fails_falls_back_to_the_user_folder() {
        let last = Folder::local("D:", vec!["Gone".to_owned()]);
        let home = Folder::local("C:", vec!["Users".to_owned(), "me".to_owned()]);
        let tries = vec![StartTry::last(last), StartTry::open(home)];
        let outcome = run_tries(tries, &[r"C:\Users\me"]);
        assert_eq!(outcome.listing.unwrap().0.text(), r"C:\Users\me");
        assert!(outcome.banner.is_none());
        assert_eq!(
            outcome.logs,
            vec![r"Could not open the last folder D:\Gone: No such file or folder.".to_owned()]
        );
    }

    fn held(path: &str, request: u64) -> HeldList {
        HeldList {
            folder: Folder::from_remote_path(path),
            kind: ListKind::Refresh,
            request,
        }
    }

    #[test]
    fn a_listing_waits_for_new_folder_rename_and_delete() {
        let mut gate = ListGate::default();
        assert_eq!(gate.ask(held("/a", 1)), Some(held("/a", 1)));
        // New folder and Delete run: a refresh of /a waits for both.
        gate.begin_operation();
        gate.begin_operation();
        assert_eq!(gate.ask(held("/a", 4)), None);
        assert_eq!(gate.end_operation(), None);
        assert_eq!(gate.end_operation(), Some(held("/a", 4)));
        assert_eq!(gate.end_operation(), None);
        // With nothing running, it starts at once again.
        assert_eq!(gate.ask(held("/a", 5)), Some(held("/a", 5)));
    }

    #[test]
    fn the_newest_held_listing_wins_with_its_own_request_number() {
        let mut gate = ListGate::default();
        gate.begin_operation();
        // A refresh of /a, then opening /b, while a Rename in /a runs.
        assert_eq!(gate.ask(held("/a", 6)), None);
        assert_eq!(gate.ask(held("/b", 7)), None);
        let started = gate.end_operation();
        assert_eq!(started, Some(held("/b", 7)));
        // The Rename's own listing of /a had request 5: older than /b's, so it is not shown.
        assert!(started.is_some_and(|listing| listing.request > 5));
    }

    #[test]
    fn the_start_folder_follows_the_profile() {
        let home = Folder::from_remote_path("/home/deploy");
        assert_eq!(start_folder("", &home).text(), "/home/deploy");
        assert_eq!(start_folder("~", &home).text(), "/home/deploy");
        assert_eq!(start_folder("~/site", &home).text(), "/home/deploy/site");
        assert_eq!(
            start_folder("site/../www", &home).text(),
            "/home/deploy/www"
        );
        assert_eq!(start_folder("/var/www/", &home).text(), "/var/www");
    }
}
