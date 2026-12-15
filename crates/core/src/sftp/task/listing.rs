//! Listing folders in the SFTP task: the start folder tries, the local and remote listings, the
//! gate that orders listings against file operations.

use super::watching::gone_after;
use super::{
    Arc, Core, Done, Duration, Entry, ErrorBanner, Folder, ListKind, ListResult, Lister, Listing,
    LogLevel, PaneSnapshot, Side, local, mpsc,
};

impl Core {
    /// Puts the remote folder that will be tried first in the address bar while the window
    /// connects, so the bar does not show "/" until the start listing begins. The start
    /// listing replaces it (a newer request number).
    pub(super) fn show_remote_start_while_connecting(&mut self) {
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
                    side: Side::Remote,
                    request,
                    folder,
                });
            }
        });
    }

    /// Lists the local start folder: the host's last local folder when it opens, otherwise the
    /// Windows user folder. Also logs a places file that could not be read.
    pub(super) fn list_local_start(&mut self) {
        let request = self.request(Side::Local);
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
            let trying = opening_sender(&done, Side::Local, request);
            let outcome = first_that_lists(tries, local_list, trying).await;
            outcome.send(&done, Side::Local, request);
        });
    }

    /// Lists a remote folder; the window must be connected. The listing takes its request
    /// number now, so the newest folder asked for is the one shown, even when it is held back
    /// by a running operation (see [`ListGate`]).
    ///
    /// @param folder the folder.
    /// @param kind why; a [`ListKind::Changed`] listing ends as [`Done::Quiet`].
    /// @param select an entry to select (a new archive), or None.
    /// @param cover whether the pane is marked as loading.
    pub(super) fn list_remote(
        &mut self,
        folder: Folder,
        kind: ListKind,
        select: Option<String>,
        cover: Cover,
    ) {
        if self.lister().is_none() {
            return;
        }
        let request = self.take_request(Side::Remote, cover);
        if let Some(listing) = self.gate.ask(HeldList {
            folder,
            kind,
            request,
            select,
        }) {
            self.start_remote_list(listing);
        }
    }

    /// Starts a remote listing that has its request number.
    ///
    /// @param listing the folder, why, and the request number.
    pub(super) fn start_remote_list(&mut self, listing: HeldList) {
        let HeldList {
            folder,
            kind,
            request,
            select,
        } = listing;
        let Some(lister) = self.lister() else {
            self.answered(Side::Remote, request);
            if request == self.latest_remote && kind != ListKind::Changed {
                self.snapshot.remote.loading = false;
                self.snapshot.remote.failed_lists += 1;
            }
            return;
        };
        let done = self.done.clone();
        tokio::spawn(async move {
            let result = remote_list(&lister, folder.clone()).await;
            if kind == ListKind::Changed {
                let _ = done.send(Done::Quiet {
                    side: Side::Remote,
                    request,
                    folder,
                    result,
                    gone: false,
                });
                return;
            }
            let listing = result.map_err(|reason| open_error(&folder, reason));
            let _ = done.send(Done::Pane {
                side: Side::Remote,
                request,
                failed: None,
                listing,
                kind,
                select,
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
    /// @param side the pane.
    /// @param folder the folder.
    pub(super) fn list_folder_names(&mut self, side: Side, folder: Folder) {
        let done = self.done.clone();
        if side.is_local() {
            tokio::spawn(async move {
                let asked = folder.clone();
                let result =
                    tokio::task::spawn_blocking(move || super::super::local_folder_names(&asked))
                        .await
                        .unwrap_or_else(|_| Err("The folder could not be read.".to_owned()));
                let _ = done.send(Done::FolderNames {
                    side: Side::Local,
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
                .map(|entries| super::super::completion::folder_names(&entries));
            let _ = done.send(Done::FolderNames {
                side: Side::Remote,
                folder,
                result,
            });
        });
    }

    /// Lists a local folder.
    ///
    /// @param folder the folder, as typed or clicked.
    /// @param kind why; a [`ListKind::Changed`] listing ends as [`Done::Quiet`].
    /// @param select an entry to select (a new archive), or None.
    /// @param cover whether the pane is marked as loading.
    pub(super) fn list_local(
        &mut self,
        folder: Folder,
        kind: ListKind,
        select: Option<String>,
        cover: Cover,
    ) {
        let request = self.take_request(Side::Local, cover);
        let done = self.done.clone();
        tokio::spawn(async move {
            let result = local_list(folder.clone()).await;
            if kind == ListKind::Changed {
                let gone = gone_after(&folder, &result).await;
                let _ = done.send(Done::Quiet {
                    side: Side::Local,
                    request,
                    folder,
                    result,
                    gone,
                });
                return;
            }
            let listing = result.map_err(|reason| open_error(&folder, reason));
            let _ = done.send(Done::Pane {
                side: Side::Local,
                request,
                failed: None,
                listing,
                kind,
                select,
                ends_busy: false,
                ends_operation: false,
            });
        });
    }

    /// Opens a local file with its Windows app, off the async loop; a failure shows the error
    /// banner. Nothing goes to the queue.
    ///
    /// @param path the file.
    pub(super) fn open_local(&mut self, path: std::path::PathBuf) {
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
    /// @param side the pane.
    /// @param folder the folder.
    /// @param entries its entries.
    /// @param kind why it was listed.
    /// @param select an entry to select.
    pub(super) fn show_listing(
        &mut self,
        side: Side,
        folder: Folder,
        entries: Vec<Entry>,
        kind: ListKind,
        select: Option<String>,
    ) {
        if side == Side::Remote {
            self.remote_folder = Some(folder.clone());
        }
        self.listing_shown(side, &folder);
        self.serial += 1;
        self.snapshot.pane_mut(side).listing = Some(Listing {
            serial: self.serial,
            folder,
            entries: Arc::new(entries),
            kind,
            select,
        });
    }
}

/// Whether a listing marks its pane as loading, so the app covers the pane after a short while.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Cover {
    /// Opening a folder, Back, Up, F5: the pane is marked as loading.
    Shown,
    /// The quiet listings of Milestone 15, and the listings after the pane's own operations: the
    /// old rows stay usable until the new listing replaces them.
    Quiet,
}

/// Tells whether two folders of a pane are the same: letter case ignored on this PC.
///
/// @param side the pane.
/// @param first a folder.
/// @param second another folder.
/// @return true when they are the same folder.
pub(super) fn same_folder(side: Side, first: &Folder, second: &Folder) -> bool {
    match side {
        Side::Local => first.text().to_lowercase() == second.text().to_lowercase(),
        Side::Remote => first == second,
    }
}

/// A remote listing with its request number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct HeldList {
    pub(super) folder: Folder,
    pub(super) kind: ListKind,
    pub(super) request: u64,
    /// An entry to select when it arrives.
    pub(super) select: Option<String>,
}

/// Holds remote listings back while a remote New folder, Rename or Delete runs. The listing
/// session is another channel than the operations' first session, so a listing sent at once
/// could be answered before the operation is done. Only the newest held listing is kept; it
/// starts with the request number it got when it was asked for.
#[derive(Debug, Default)]
pub(super) struct ListGate {
    /// Operations that have not ended.
    operations: usize,
    held: Option<HeldList>,
}

impl ListGate {
    /// A remote operation starts.
    pub(super) fn begin_operation(&mut self) {
        self.operations += 1;
    }

    /// A listing is asked for.
    ///
    /// @param listing the listing.
    /// @return the listing to start now, or None when it is held back.
    pub(super) fn ask(&mut self, listing: HeldList) -> Option<HeldList> {
        if self.operations == 0 {
            return Some(listing);
        }
        self.held = Some(listing);
        None
    }

    /// A remote operation ended.
    ///
    /// @return the held listing to start now that none runs, if any.
    pub(super) fn end_operation(&mut self) -> Option<HeldList> {
        self.operations = self.operations.saturating_sub(1);
        if self.operations == 0 {
            self.held.take()
        } else {
            None
        }
    }
}

/// The banner of a folder that could not be opened.
///
/// @param folder the folder.
/// @param reason why.
/// @return the banner.
pub(super) fn open_error(folder: &Folder, reason: String) -> ErrorBanner {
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
pub(super) async fn remote_list(lister: &Lister, folder: Folder) -> ListResult {
    let entries = lister.list(&folder.text()).await?;
    Ok((folder, entries))
}

/// Lists a local folder off the async loop, with the real letter case of its names.
///
/// @param folder the folder.
/// @return the folder and its entries, or why not.
pub(super) async fn local_list(folder: Folder) -> ListResult {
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
pub(super) fn real_case(folder: Folder) -> Folder {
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
    pub(super) fn open(folder: Folder) -> StartTry {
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
    pub(super) fn last(folder: Folder) -> StartTry {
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
    /// @param side the pane.
    /// @param request the listing's request number.
    pub(super) fn send(self, done: &mpsc::UnboundedSender<Done>, side: Side, request: u64) {
        for line in self.logs {
            let _ = done.send(Done::Log(LogLevel::Warning, line));
        }
        let _ = done.send(Done::Pane {
            side,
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
pub(super) fn start_request(pane: &mut PaneSnapshot) {
    pane.loading = true;
    pane.opening = None;
}

/// Marks a pane's newest listing as arrived (or failed): the folder being tried no longer
/// shows; the listing's folder (or the one shown before) does.
///
/// @param pane the pane's snapshot.
pub(super) fn finish_request(pane: &mut PaneSnapshot) {
    pane.loading = false;
    pane.opening = None;
}

/// Shows the start folder a pane tries now, unless a newer request replaced the start listing.
///
/// @param pane the pane's snapshot.
/// @param request the request number of the start listing.
/// @param latest the pane's newest request number.
/// @param folder the folder being tried.
pub(super) fn show_opening(pane: &mut PaneSnapshot, request: u64, latest: u64, folder: Folder) {
    if request == latest {
        pane.opening = Some(folder);
    }
}

/// Makes the callback that tells the task which start folder a pane tries now.
///
/// @param done the task's channel.
/// @param side the pane.
/// @param request the request number of the start listing.
/// @return the callback for `first_that_lists`.
pub(super) fn opening_sender(
    done: &mpsc::UnboundedSender<Done>,
    side: Side,
    request: u64,
) -> impl FnMut(&Folder) + use<> {
    let done = done.clone();
    move |folder: &Folder| {
        let _ = done.send(Done::Opening {
            side,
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
