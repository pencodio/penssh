//! Permissions and owners of remote entries (docs/spec.md, Milestone 9, "Permissions and Owner
//! columns" and "Changing permissions"): the owner and group names read from a listing's long
//! names, the texts of the Permissions column and its tooltip, the boxes and octal field of the
//! Permissions dialog (screens 2.12, 2.12b), and the change itself: `setstat` with only the
//! permissions field, over a whole folder tree when asked, with up to [`MAX_IN_FLIGHT`]
//! requests in flight and never through a link.

use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};

use russh_sftp::client::SftpSession;
use russh_sftp::protocol::FileAttributes;
use tokio::task::JoinSet;

use super::remote::join;
use crate::entry::{Entry, EntryKind};
use crate::errors;
use crate::transfer::queue::group_thousands;

/// The permission bits a change may touch: set user ID, set group ID, sticky and the nine
/// read, write and execute bits.
pub const MODE_BITS: u32 = 0o7777;
/// The most `setstat` requests a change keeps in flight.
pub const MAX_IN_FLIGHT: usize = 64;
/// Owner and group names longer than this are not trusted.
pub const MAX_NAME_LENGTH: usize = 32;
/// The banner reason when the connection drops during a change.
pub const CONNECTION_LOST: &str = "Connection lost.";
/// The progress is reported at most this often while a change runs.
const REPORT_EVERY: Duration = Duration::from_millis(100);

/// The owner and group names found in a long name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LongNameOwners {
    pub owner: Option<String>,
    pub group: Option<String>,
}

/// Reads the owner and group names from an entry's long name, the `ls -l` text the server
/// sends (OpenSSH: `-rw-r--r--    1 deploy   www-data   612 Nov 30 10:02 .env`). The line
/// is split on runs of spaces; when the first field is 10 characters starting with one of
/// `-dlcbps` and the second is a number, the third and fourth are the owner and group. The
/// fields after them must be where `ls -l` puts them (a size, a month, a day, a time or a
/// year), so an owner or group name with a space in it, which shifts the fields, gives no
/// names. Any other line gives no names, and a name longer than [`MAX_NAME_LENGTH`] is left
/// out.
///
/// @param long_name the long name.
/// @return the names that could be read.
pub fn parse_long_name(long_name: &str) -> LongNameOwners {
    let fields: Vec<&str> = long_name
        .split(' ')
        .filter(|field| !field.is_empty())
        .collect();
    let [mode, links, owner, group, size, month, day, time, ..] = fields.as_slice() else {
        return LongNameOwners::default();
    };
    let mode_ok =
        mode.chars().count() == 10 && mode.starts_with(['-', 'd', 'l', 'c', 'b', 'p', 's']);
    let rest_ok = is_number(size)
        && !month.is_empty()
        && !is_number(month)
        && is_number(day)
        && day.len() <= 2
        && (time.contains(':') || (is_number(time) && time.len() == 4));
    if !mode_ok || !is_number(links) || !rest_ok {
        return LongNameOwners::default();
    }
    LongNameOwners {
        owner: trusted_name(owner),
        group: trusted_name(group),
    }
}

/// Tells whether a field is a whole number.
///
/// @param field the field.
/// @return true for one or more ASCII digits.
fn is_number(field: &str) -> bool {
    !field.is_empty() && field.bytes().all(|byte| byte.is_ascii_digit())
}

/// Keeps a name that is not too long.
///
/// @param name the name from the long name.
/// @return the name, or None when it is longer than [`MAX_NAME_LENGTH`].
fn trusted_name(name: &str) -> Option<String> {
    if name.chars().count() > MAX_NAME_LENGTH {
        None
    } else {
        Some(name.to_owned())
    }
}

/// The nine characters `ls -l` shows after the type letter: `rwxr-xr-x`. Set user ID shows
/// `s` (or `S` without owner execute) in the owner's execute place, set group ID the same in
/// the group's, sticky `t` (or `T`) in the others'.
///
/// @param mode the permission bits, or None.
/// @return the text, or "" when the bits are unknown.
pub fn mode_text(mode: Option<u32>) -> String {
    let Some(mode) = mode else {
        return String::new();
    };
    let mut text = String::with_capacity(9);
    for (shift, special, letter) in [(6, 0o4000, 's'), (3, 0o2000, 's'), (0, 0o1000, 't')] {
        let bits = (mode >> shift) & 0o7;
        text.push(if bits & 0o4 != 0 { 'r' } else { '-' });
        text.push(if bits & 0o2 != 0 { 'w' } else { '-' });
        let execute = bits & 0o1 != 0;
        text.push(match (mode & special != 0, execute) {
            (true, true) => letter,
            (true, false) => letter.to_ascii_uppercase(),
            (false, true) => 'x',
            (false, false) => '-',
        });
    }
    text
}

/// The mode as the Octal field shows it: four digits, "0644".
///
/// @param mode the permission bits.
/// @return the text.
pub fn octal_text(mode: u32) -> String {
    format!("{:04o}", mode & MODE_BITS)
}

/// Reads the Octal field: 3 or 4 digits from 0 to 7 ("644", "0644", "4755").
///
/// @param text what was typed.
/// @return the bits, or None for any other text.
pub fn parse_octal(text: &str) -> Option<u32> {
    let text = text.trim();
    let digits_ok = text.bytes().all(|byte| (b'0'..=b'7').contains(&byte));
    if !(text.len() == 3 || text.len() == 4) || !digits_ok {
        return None;
    }
    u32::from_str_radix(text, 8).ok()
}

/// The tooltip over the Permissions and Owner cells: "Owner deploy (1000) · group www-data
/// (33) · 0644". Names are left out when unknown ("Owner 1000 · group 33 · 0644"), and parts
/// nothing is known about are left out.
///
/// @param entry the entry.
/// @return the text, or "" when nothing is known.
pub fn tooltip_text(entry: &Entry) -> String {
    let mut parts = Vec::new();
    if let Some(owner) = who("owner", entry.owner.as_deref(), entry.uid) {
        parts.push(owner);
    }
    if let Some(group) = who("group", entry.group.as_deref(), entry.gid) {
        parts.push(group);
    }
    if let Some(mode) = entry.permissions {
        parts.push(octal_text(mode));
    }
    let text = parts.join(" · ");
    let mut characters = text.chars();
    match characters.next() {
        Some(first) => first.to_uppercase().chain(characters).collect(),
        None => String::new(),
    }
}

/// One part of the tooltip: "owner deploy (1000)", "owner 1000" or "owner deploy".
///
/// @param label "owner" or "group".
/// @param name the name, when known.
/// @param number the ID, when known.
/// @return the part, or None when neither is known.
fn who(label: &str, name: Option<&str>, number: Option<u32>) -> Option<String> {
    match (name, number) {
        (Some(name), Some(number)) => Some(format!("{label} {name} ({number})")),
        (Some(name), None) => Some(format!("{label} {name}")),
        (None, Some(number)) => Some(format!("{label} {number}")),
        (None, None) => None,
    }
}

/// One box of the Permissions dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BitBox {
    Ticked,
    Empty,
    /// The selected items differ: the bit stays as it is on each item.
    Dash,
}

impl BitBox {
    /// The state after a click: a box that started as a dash goes ticked, empty, dash again;
    /// the others go ticked and empty.
    ///
    /// @param started_mixed the box showed a dash when the dialog opened.
    /// @return the next state.
    pub fn clicked(self, started_mixed: bool) -> BitBox {
        match self {
            BitBox::Dash => BitBox::Ticked,
            BitBox::Ticked => BitBox::Empty,
            BitBox::Empty if started_mixed => BitBox::Dash,
            BitBox::Empty => BitBox::Ticked,
        }
    }
}

/// The bit of each box, in the dialog's order: Owner read, write, execute; Group read, write,
/// execute; Others read, write, execute; Set user ID, Set group ID, Sticky.
pub const BOX_BITS: [u32; 12] = [
    0o400, 0o200, 0o100, 0o040, 0o020, 0o010, 0o004, 0o002, 0o001, 0o4000, 0o2000, 0o1000,
];

/// The boxes for the selected items: ticked when every item has the bit, empty when none has
/// it, a dash when they differ.
///
/// @param modes the items' permission bits.
/// @return the twelve boxes in the order of [`BOX_BITS`].
pub fn boxes_of(modes: &[u32]) -> [BitBox; 12] {
    BOX_BITS.map(|bit| {
        let with = modes.iter().filter(|mode| *mode & bit != 0).count();
        if with == 0 {
            BitBox::Empty
        } else if with == modes.len() {
            BitBox::Ticked
        } else {
            BitBox::Dash
        }
    })
}

/// The boxes of one mode (a full octal typed in the field).
///
/// @param mode the permission bits.
/// @return the twelve boxes, none a dash.
pub fn boxes_of_mode(mode: u32) -> [BitBox; 12] {
    boxes_of(&[mode])
}

/// The mode the boxes show, for the Octal field.
///
/// @param boxes the twelve boxes.
/// @return the bits, or None while a box shows a dash.
pub fn mode_of_boxes(boxes: &[BitBox; 12]) -> Option<u32> {
    let mut mode = 0;
    for (state, bit) in boxes.iter().zip(BOX_BITS) {
        match state {
            BitBox::Ticked => mode |= bit,
            BitBox::Empty => {}
            BitBox::Dash => return None,
        }
    }
    Some(mode)
}

/// What Change does to each item's bits: `(old & !clear) | set`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ModeChange {
    /// Bits every item gets (ticked boxes).
    pub set: u32,
    /// Bits every item loses (empty boxes). Dash boxes are in neither.
    pub clear: u32,
}

impl ModeChange {
    /// The change the boxes ask for.
    ///
    /// @param boxes the twelve boxes.
    /// @return the masks.
    pub fn from_boxes(boxes: &[BitBox; 12]) -> ModeChange {
        let mut change = ModeChange::default();
        for (state, bit) in boxes.iter().zip(BOX_BITS) {
            match state {
                BitBox::Ticked => change.set |= bit,
                BitBox::Empty => change.clear |= bit,
                BitBox::Dash => {}
            }
        }
        change
    }

    /// An item's bits after the change.
    ///
    /// @param old the item's bits.
    /// @return the new bits, `0o7777` only.
    pub fn apply(self, old: u32) -> u32 {
        ((old & !self.clear) | self.set) & MODE_BITS
    }

    /// Tells whether the change would alter any of the given modes (Change with nothing to
    /// change sends nothing).
    ///
    /// @param modes the selected items' bits.
    /// @return true when at least one item would change.
    pub fn changes_any(self, modes: &[u32]) -> bool {
        modes
            .iter()
            .any(|mode| self.apply(*mode) != *mode & MODE_BITS)
    }
}

/// What a change inside folders touches (the dialog's segmented control).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Scope {
    #[default]
    FilesAndFolders,
    OnlyFiles,
    OnlyFolders,
}

impl Scope {
    /// Tells whether an entry of this kind is changed. Links never are.
    ///
    /// @param kind the entry's kind.
    /// @return true when it is changed.
    pub fn includes(self, kind: EntryKind) -> bool {
        match (self, kind) {
            (_, EntryKind::Symlink) => false,
            (Scope::FilesAndFolders, _) => true,
            (Scope::OnlyFiles, EntryKind::File) => true,
            (Scope::OnlyFolders, EntryKind::Folder) => true,
            _ => false,
        }
    }
}

/// One selected item of a change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChmodItem {
    pub name: String,
    /// Its kind as the listing showed it; None to ask the server.
    pub kind: Option<EntryKind>,
    /// Its bits as the listing showed them; None to ask the server.
    pub mode: Option<u32>,
}

/// A permissions change of some items of one folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChmodRequest {
    /// The folder of the selected items.
    pub folder: String,
    pub items: Vec<ChmodItem>,
    pub change: ModeChange,
    /// None: only the selected items. Some: also everything inside the selected folders, and
    /// the scope applies to the selected items too.
    pub recursive: Option<Scope>,
}

/// How far a running change is (screen 2.12c).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ChmodProgress {
    /// Items finished (changed, failed, or already as asked).
    pub done: usize,
    /// Items found so far.
    pub total: usize,
    /// Folders are still being read, so `total` may grow.
    pub more: bool,
}

impl ChmodProgress {
    /// The remote pane's footer text while the change runs: "Changing permissions… 340 of
    /// 1 204+ items".
    ///
    /// @return the text, or None for a change of one item.
    pub fn footer_text(&self) -> Option<String> {
        if self.total <= 1 && !self.more {
            return None;
        }
        Some(format!(
            "Changing permissions… {} of {}{} items",
            group_thousands(self.done),
            group_thousands(self.total),
            if self.more { "+" } else { "" }
        ))
    }
}

/// What a finished change did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChmodOutcome {
    /// The items the change applied to (links and items left out by the scope not counted).
    pub total: usize,
    /// The first item the change applied to: its name and new bits, for the Log of a change of
    /// one item.
    pub first: Option<(String, u32)>,
    /// Each failed item: its path and the reason.
    pub failures: Vec<(String, String)>,
    /// The selected links, which were skipped.
    pub skipped_links: Vec<String>,
}

/// The Log lines and the error banner of a finished change.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChmodMessages {
    /// Info lines, in order.
    pub info: Vec<String>,
    /// Error lines ("<path>: <reason>"), in order.
    pub errors: Vec<String>,
    /// The banner's title and reason, when something failed.
    pub banner: Option<(String, String)>,
}

impl ChmodOutcome {
    /// The Log lines and banner of this change.
    ///
    /// @param folder the folder of the selected items, for "… items in <folder>."
    /// @return the messages.
    pub fn messages(&self, folder: &str) -> ChmodMessages {
        let mut messages = ChmodMessages::default();
        for name in &self.skipped_links {
            messages.info.push(format!(
                "Skipped the link {name}: the permissions of links are not changed."
            ));
        }
        // One line per item: a folder that could not be read nor changed shows its first reason.
        let mut logged: HashSet<&str> = HashSet::new();
        for (path, reason) in &self.failures {
            if logged.insert(path.as_str()) {
                messages.errors.push(format!("{path}: {reason}"));
            }
        }
        let one_name = self.first.as_ref().map(|(name, _)| name.as_str());
        match self.failures.first() {
            Some((_, reason)) => {
                // A folder that could not be read and could not be changed is one item.
                let failed: HashSet<&str> = self
                    .failures
                    .iter()
                    .map(|(path, _)| path.as_str())
                    .collect();
                let title = failure_title(one_name, failed.len(), self.total);
                messages.banner = Some((title, reason.clone()));
            }
            None if self.total == 1 => {
                if let Some((name, mode)) = &self.first {
                    messages.info.push(format!(
                        "Changed the permissions of {name} to {}.",
                        mode_text(Some(*mode))
                    ));
                }
            }
            None if self.total > 1 => messages.info.push(format!(
                "Changed the permissions of {} items in {folder}.",
                group_thousands(self.total)
            )),
            None => {}
        }
        messages
    }
}

/// The error banner's title: "Could not change the permissions of index.php." or "Could not
/// change the permissions of 3 of 1 204 items."
///
/// @param one_name the item's name when the change was of one item.
/// @param failed how many items failed.
/// @param total how many items the change applied to.
/// @return the title.
pub fn failure_title(one_name: Option<&str>, failed: usize, total: usize) -> String {
    match one_name {
        Some(name) if total <= 1 => format!("Could not change the permissions of {name}."),
        _ => format!(
            "Could not change the permissions of {} of {} items.",
            group_thousands(failed),
            group_thousands(total)
        ),
    }
}

/// One entry of a folder as the change reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderItem {
    pub name: String,
    pub kind: EntryKind,
    /// The bits `& 0o7777`, or None when the server sent none.
    pub mode: Option<u32>,
}

/// What the change needs from the server; the SFTP session in the app, a fake tree in tests.
pub trait ChmodSession: Send + Sync + 'static {
    /// Reads a folder (one `read_dir`), without `.` and `..`.
    ///
    /// @param path the folder.
    /// @return its entries with their own kind (links not followed), or the reason.
    fn read_folder(
        &self,
        path: &str,
    ) -> impl Future<Output = Result<Vec<FolderItem>, String>> + Send;

    /// Reads an entry's own kind and bits (`lstat`).
    ///
    /// @param path the entry.
    /// @return the kind and bits, or the reason.
    fn kind_and_mode(
        &self,
        path: &str,
    ) -> impl Future<Output = Result<(EntryKind, Option<u32>), String>> + Send;

    /// Sets an entry's permission bits: `setstat` with only the permissions field.
    ///
    /// @param path the entry.
    /// @param mode the new bits.
    /// @return the reason when it failed.
    fn set_mode(&self, path: &str, mode: u32) -> impl Future<Output = Result<(), String>> + Send;
}

/// The kind of an entry from its attributes.
///
/// @param attributes the attributes.
/// @return the kind; anything that is not a folder or a link counts as a file.
fn kind_of(attributes: &FileAttributes) -> EntryKind {
    if attributes.is_symlink() {
        EntryKind::Symlink
    } else if attributes.is_dir() {
        EntryKind::Folder
    } else {
        EntryKind::File
    }
}

impl ChmodSession for SftpSession {
    async fn read_folder(&self, path: &str) -> Result<Vec<FolderItem>, String> {
        let read = self
            .read_dir(path)
            .await
            .map_err(|error| errors::sftp_text(&error))?;
        let mut items = Vec::new();
        for item in read {
            let name = item.file_name();
            if name == "." || name == ".." {
                continue;
            }
            let attributes = item.metadata();
            items.push(FolderItem {
                name,
                kind: kind_of(&attributes),
                mode: attributes.permissions.map(|bits| bits & MODE_BITS),
            });
        }
        Ok(items)
    }

    async fn kind_and_mode(&self, path: &str) -> Result<(EntryKind, Option<u32>), String> {
        let attributes = self
            .symlink_metadata(path)
            .await
            .map_err(|error| errors::sftp_text(&error))?;
        Ok((
            kind_of(&attributes),
            attributes.permissions.map(|bits| bits & MODE_BITS),
        ))
    }

    async fn set_mode(&self, path: &str, mode: u32) -> Result<(), String> {
        let attributes = FileAttributes {
            permissions: Some(mode & MODE_BITS),
            ..FileAttributes::empty()
        };
        self.set_metadata(path, attributes)
            .await
            .map_err(|error| errors::sftp_text(&error))
    }
}

/// One `setstat` to send.
struct Pending {
    path: String,
    mode: u32,
}

/// The running state of one change.
///
/// A folder that is entered is changed in the order that keeps it readable: when its new bits
/// still let the owner read and enter it (`r-x` for the owner), the `setstat` goes first and
/// the folder is read once it is answered, so a folder that gains those bits (the fix of a
/// `chmod -R 644`) can be read; otherwise the folder is read with its old bits and changed at
/// the very end, after every folder was read, the deepest first, so a folder that loses them
/// does not stop the walk or the changes inside it.
struct Walk<S: ChmodSession> {
    session: Arc<S>,
    change: ModeChange,
    scope: Option<Scope>,
    outcome: ChmodOutcome,
    done: usize,
    pending: VecDeque<Pending>,
    /// Folders to read now, with their bits at that time when known.
    folders: VecDeque<(String, Option<u32>)>,
    /// Folders read once their own `setstat` is answered, with their old and new bits.
    read_after_set: HashMap<String, (u32, u32)>,
    /// Folder `setstat`s sent at the end, with the depth of each folder.
    last: Vec<(usize, Pending)>,
}

impl<S: ChmodSession> Walk<S> {
    /// Counts an item the change applies to and queues its `setstat` when its bits change. A
    /// folder that is entered is queued for reading too, in the order described at [`Walk`].
    ///
    /// @param path its path.
    /// @param name its name.
    /// @param known its bits, if known; otherwise they are read first.
    /// @param enter true for a folder whose inside is changed too.
    async fn consider(&mut self, path: String, name: String, known: Option<u32>, enter: bool) {
        self.outcome.total += 1;
        let old = match known {
            Some(mode) => Ok(mode),
            None => match self.session.kind_and_mode(&path).await {
                Ok((_, Some(mode))) => Ok(mode),
                Ok((_, None)) => Err("The server did not say the permissions.".to_owned()),
                Err(reason) => Err(reason),
            },
        };
        let old = match old {
            Ok(old) => old,
            Err(reason) => {
                if enter {
                    self.folders.push_back((path.clone(), None));
                }
                self.fail(path, reason);
                return;
            }
        };
        let mode = self.change.apply(old);
        if self.outcome.first.is_none() {
            self.outcome.first = Some((name, mode));
        }
        if mode == old & MODE_BITS {
            self.done += 1;
            if enter {
                self.folders.push_back((path, Some(old)));
            }
            return;
        }
        let pending = Pending {
            path: path.clone(),
            mode,
        };
        if !enter {
            self.pending.push_back(pending);
        } else if mode & OWNER_READ_ENTER == OWNER_READ_ENTER {
            self.read_after_set.insert(path, (old, mode));
            self.pending.push_back(pending);
        } else {
            self.folders.push_back((path.clone(), Some(old)));
            self.last.push((depth(&path), pending));
        }
    }

    /// Records a failed item.
    ///
    /// @param path its path.
    /// @param reason why.
    fn fail(&mut self, path: String, reason: String) {
        self.done += 1;
        self.outcome.failures.push((path, reason));
    }

    /// The progress now.
    ///
    /// @param reading a folder is being read.
    /// @return the progress.
    fn progress(&self, reading: bool) -> ChmodProgress {
        ChmodProgress {
            done: self.done,
            total: self.outcome.total,
            more: reading || !self.folders.is_empty() || !self.read_after_set.is_empty(),
        }
    }

    /// Takes in a folder's listing: its folders are entered, its links skipped silently, and
    /// the entries the scope includes are changed.
    ///
    /// @param folder the folder's path.
    /// @param listing its entries, or why it could not be read.
    async fn folder_read(&mut self, folder: String, listing: Result<Vec<FolderItem>, String>) {
        let scope = self.scope.unwrap_or_default();
        let items = match listing {
            Ok(items) => items,
            Err(reason) => {
                // A folder the change applies to is counted already; one it leaves out (Only
                // files) counts as an item of its own here.
                if !scope.includes(EntryKind::Folder) {
                    self.outcome.total += 1;
                    self.done += 1;
                }
                self.outcome.failures.push((folder, reason));
                return;
            }
        };
        for item in items {
            let path = join(&folder, &item.name);
            match item.kind {
                EntryKind::Symlink => {}
                EntryKind::Folder => {
                    if scope.includes(EntryKind::Folder) {
                        self.consider(path, item.name, item.mode, true).await;
                    } else {
                        self.folders.push_back((path, item.mode));
                    }
                }
                EntryKind::File => {
                    if scope.includes(EntryKind::File) {
                        self.consider(path, item.name, item.mode, false).await;
                    }
                }
            }
        }
    }

    /// Moves the deepest of the folder `setstat`s kept for the end to the queue.
    ///
    /// @return false when none was left.
    fn release_last_level(&mut self) -> bool {
        let Some(deepest) = self.last.iter().map(|(level, _)| *level).max() else {
            return false;
        };
        let (now, later): (Vec<_>, Vec<_>) = std::mem::take(&mut self.last)
            .into_iter()
            .partition(|(level, _)| *level == deepest);
        self.last = later;
        self.pending
            .extend(now.into_iter().map(|(_, pending)| pending));
        true
    }
}

/// The owner's read and execute bits: with both, the owner can list a folder.
const OWNER_READ_ENTER: u32 = 0o500;
/// The owner's execute bit: without it the names in a folder cannot be looked at.
const OWNER_ENTER: u32 = 0o100;

/// How deep a path is: its number of `/`.
///
/// @param path the path.
/// @return the depth.
fn depth(path: &str) -> usize {
    path.matches('/').count()
}

/// Changes the permissions of the selected items, and of everything inside the selected
/// folders when the request says so. Folders are read one at a time while up to
/// [`MAX_IN_FLIGHT`] `setstat` requests are in flight; links are never entered or changed. A
/// failed item is recorded and the rest goes on. Dropping the future stops the change.
///
/// @param session the session to use (the window's first session).
/// @param request what to change.
/// @param report called with the progress, at most every 100 ms and once at the end.
/// @return what was done.
pub async fn change<S: ChmodSession>(
    session: Arc<S>,
    request: ChmodRequest,
    mut report: impl FnMut(ChmodProgress),
) -> ChmodOutcome {
    let mut walk = Walk {
        session,
        change: request.change,
        scope: request.recursive,
        outcome: ChmodOutcome::default(),
        done: 0,
        pending: VecDeque::new(),
        folders: VecDeque::new(),
        read_after_set: HashMap::new(),
        last: Vec::new(),
    };
    for item in request.items {
        let path = join(&request.folder, &item.name);
        let (kind, mode) = match (item.kind, item.mode) {
            (Some(kind), Some(mode)) => (kind, Some(mode)),
            _ => match walk.session.kind_and_mode(&path).await {
                Ok(found) => found,
                Err(reason) => {
                    walk.outcome.total += 1;
                    walk.fail(path, reason);
                    continue;
                }
            },
        };
        if kind == EntryKind::Symlink {
            walk.outcome.skipped_links.push(item.name);
            continue;
        }
        let enter = walk.scope.is_some() && kind == EntryKind::Folder;
        if walk.scope.is_none_or(|scope| scope.includes(kind)) {
            walk.consider(path, item.name, mode, enter).await;
        } else if enter {
            walk.folders.push_back((path, mode));
        }
    }

    let mut in_flight: JoinSet<(Pending, Result<(), String>)> = JoinSet::new();
    let mut reading: JoinSet<(String, Result<Vec<FolderItem>, String>)> = JoinSet::new();
    let mut last_report: Option<Instant> = None;
    loop {
        while in_flight.len() < MAX_IN_FLIGHT
            && let Some(pending) = walk.pending.pop_front()
        {
            let session = Arc::clone(&walk.session);
            in_flight.spawn(async move {
                let result = session.set_mode(&pending.path, pending.mode).await;
                (pending, result)
            });
        }
        if reading.is_empty()
            && let Some((folder, mode)) = walk.folders.pop_front()
        {
            // The owner cannot enter it: OpenSSH would list it empty (each name's lstat fails),
            // which must not pass for a folder with nothing inside.
            if mode.is_some_and(|bits| bits & OWNER_ENTER == 0) {
                walk.folder_read(folder, Err(errors::PERMISSION_DENIED.to_owned()))
                    .await;
                continue;
            }
            let session = Arc::clone(&walk.session);
            reading.spawn(async move {
                let listing = session.read_folder(&folder).await;
                (folder, listing)
            });
        }
        let now = Instant::now();
        if last_report.is_none_or(|last| now.saturating_duration_since(last) >= REPORT_EVERY) {
            last_report = Some(now);
            report(walk.progress(!reading.is_empty()));
        }
        if in_flight.is_empty() && reading.is_empty() {
            // Every folder is read and every other change answered: the folders kept for the
            // end go, the deepest first, one level at a time.
            if walk.pending.is_empty() && walk.folders.is_empty() && walk.release_last_level() {
                continue;
            }
            if walk.pending.is_empty() && walk.folders.is_empty() {
                break;
            }
            continue;
        }
        tokio::select! {
            Some(joined) = in_flight.join_next(), if !in_flight.is_empty() => {
                walk.done += 1;
                match joined {
                    Ok((pending, result)) => {
                        if let Some((old, new)) = walk.read_after_set.remove(&pending.path) {
                            let now = if result.is_ok() { new } else { old };
                            walk.folders.push_back((pending.path.clone(), Some(now)));
                        }
                        if let Err(reason) = result {
                            walk.outcome.failures.push((pending.path, reason));
                        }
                    }
                    Err(_) => walk.outcome.failures.push((
                        request.folder.clone(),
                        "The change stopped unexpectedly.".to_owned(),
                    )),
                }
            }
            Some(joined) = reading.join_next(), if !reading.is_empty() => {
                if let Ok((folder, listing)) = joined {
                    walk.folder_read(folder, listing).await;
                }
            }
        }
    }
    report(walk.progress(false));
    walk.outcome
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::{
        BitBox, ChmodItem, ChmodOutcome, ChmodProgress, ChmodRequest, ChmodSession, FolderItem,
        MAX_IN_FLIGHT, ModeChange, Scope, boxes_of, change, mode_of_boxes, mode_text, octal_text,
        parse_long_name, parse_octal,
    };
    use crate::entry::{Entry, EntryKind};

    #[test]
    fn long_names_of_openssh_give_owner_and_group() {
        let names = parse_long_name("-rw-r--r--    1 deploy   www-data   612 Nov 30 10:02 .env");
        assert_eq!(names.owner.as_deref(), Some("deploy"));
        assert_eq!(names.group.as_deref(), Some("www-data"));
        let folder = parse_long_name("drwxr-xr-x    5 root     root         4096 Dec  1 08:00 etc");
        assert_eq!(folder.owner.as_deref(), Some("root"));
        assert_eq!(folder.group.as_deref(), Some("root"));
    }

    #[test]
    fn a_file_name_with_spaces_after_the_date_does_not_matter() {
        let names = parse_long_name(
            "lrwxrwxrwx    1 deploy   deploy       11 Dec  5 11:21 my current -> releases/42",
        );
        assert_eq!(names.owner.as_deref(), Some("deploy"));
        assert_eq!(names.group.as_deref(), Some("deploy"));
    }

    #[test]
    fn short_or_odd_lines_give_no_names() {
        for line in [
            "",
            "-rw-r--r-- 1 deploy",
            "drwxr-xr-x 2",
            "index.php",
            "-rw-r--r-- x deploy www-data 612 Nov 30 10:02 a",
            "-rw-r--r--+ 1 deploy www-data 612 Nov 30 10:02 a",
            "?rw-r--r-- 1 deploy www-data 612 Nov 30 10:02 a",
            // An owner or group name with a space shifts the fields after it.
            "-rw-r--r-- 1 john smith www-data 612 Nov 30 10:02 a",
            "-rw-r--r-- 1 deploy domain users 612 Nov 30 10:02 a",
            "-rw-r--r-- 1 deploy www-data 612 Nov 30",
        ] {
            assert_eq!(
                parse_long_name(line),
                super::LongNameOwners::default(),
                "{line:?}"
            );
        }
        // A server without names writes numbers: they are taken as they are.
        let numbers = parse_long_name("drwxr-xr-x 0 1000 33 0 Jan  1  1970 foo");
        assert_eq!(numbers.owner.as_deref(), Some("1000"));
        assert_eq!(numbers.group.as_deref(), Some("33"));
    }

    #[test]
    fn a_forty_character_name_is_not_trusted() {
        let long = "a".repeat(40);
        let line = format!("-rw-r--r--    1 {long} www-data   612 Nov 30 10:02 .env");
        let names = parse_long_name(&line);
        assert_eq!(names.owner, None);
        assert_eq!(names.group.as_deref(), Some("www-data"));
        let just_fits = "b".repeat(32);
        let line = format!("-rw-r--r--    1 {just_fits} www-data   612 Nov 30 10:02 .env");
        assert_eq!(parse_long_name(&line).owner, Some(just_fits));
    }

    #[test]
    fn the_permission_text_follows_ls() {
        assert_eq!(mode_text(Some(0o644)), "rw-r--r--");
        assert_eq!(mode_text(Some(0o4755)), "rwsr-xr-x");
        assert_eq!(mode_text(Some(0o2750)), "rwxr-s---");
        assert_eq!(mode_text(Some(0o1777)), "rwxrwxrwt");
        assert_eq!(mode_text(Some(0o4644)), "rwSr--r--");
        assert_eq!(mode_text(Some(0o1640)), "rw-r----T");
        assert_eq!(mode_text(None), "");
    }

    #[test]
    fn the_octal_field_takes_three_or_four_digits_from_0_to_7() {
        assert_eq!(parse_octal("644"), Some(0o644));
        assert_eq!(parse_octal("0644"), Some(0o644));
        assert_eq!(parse_octal(" 4755 "), Some(0o4755));
        assert_eq!(parse_octal("648"), None);
        assert_eq!(parse_octal("8"), None);
        assert_eq!(parse_octal(""), None);
        assert_eq!(parse_octal("64"), None);
        assert_eq!(parse_octal("07777"), None);
        assert_eq!(parse_octal("+644"), None);
        assert_eq!(octal_text(0o644), "0644");
        assert_eq!(octal_text(0o104_755), "4755");
    }

    #[test]
    fn masks_keep_dash_bits_of_each_item() {
        use BitBox::{Dash, Empty, Ticked};
        // 2.12b: html 0755, uploads 0775, index.php 0644.
        let modes = [0o755, 0o775, 0o644];
        let mut boxes = boxes_of(&modes);
        assert_eq!(
            boxes,
            [
                Ticked, Ticked, Dash, Ticked, Dash, Dash, Ticked, Empty, Dash, Empty, Empty, Empty
            ]
        );
        assert_eq!(mode_of_boxes(&boxes), None);
        // Untick group write's dash: group write goes, the other dashes stay per item.
        boxes[4] = Empty;
        let masks = ModeChange::from_boxes(&boxes);
        assert_eq!(masks.set, 0o644);
        assert_eq!(masks.clear, 0o7000 | 0o020 | 0o002);
        assert_eq!(masks.apply(0o755), 0o755);
        assert_eq!(masks.apply(0o775), 0o755);
        assert_eq!(masks.apply(0o644), 0o644);
        assert_eq!(masks.apply(0o104_775), 0o755);
        assert!(masks.changes_any(&modes));
        assert!(!masks.changes_any(&[0o755, 0o644]));
        // A full octal removes every dash.
        let typed = super::boxes_of_mode(0o640);
        assert_eq!(mode_of_boxes(&typed), Some(0o640));
        let full = ModeChange::from_boxes(&typed);
        assert_eq!(full.apply(0o4777), 0o640);
    }

    #[test]
    fn a_dash_box_cycles_back_to_a_dash() {
        assert_eq!(BitBox::Dash.clicked(true), BitBox::Ticked);
        assert_eq!(BitBox::Ticked.clicked(true), BitBox::Empty);
        assert_eq!(BitBox::Empty.clicked(true), BitBox::Dash);
        assert_eq!(BitBox::Empty.clicked(false), BitBox::Ticked);
        assert_eq!(BitBox::Ticked.clicked(false), BitBox::Empty);
    }

    #[test]
    fn the_scope_never_includes_links() {
        assert!(Scope::FilesAndFolders.includes(EntryKind::File));
        assert!(Scope::FilesAndFolders.includes(EntryKind::Folder));
        assert!(!Scope::FilesAndFolders.includes(EntryKind::Symlink));
        assert!(Scope::OnlyFiles.includes(EntryKind::File));
        assert!(!Scope::OnlyFiles.includes(EntryKind::Folder));
        assert!(Scope::OnlyFolders.includes(EntryKind::Folder));
        assert!(!Scope::OnlyFolders.includes(EntryKind::File));
        assert!(!Scope::OnlyFolders.includes(EntryKind::Symlink));
    }

    #[test]
    fn the_tooltip_leaves_out_what_is_unknown() {
        let mut entry = Entry::new(".env", EntryKind::File, 612, None);
        assert_eq!(entry.rights_tooltip(), "");
        entry.uid = Some(1000);
        entry.gid = Some(33);
        entry.permissions = Some(0o644);
        assert_eq!(entry.rights_tooltip(), "Owner 1000 · group 33 · 0644");
        entry.owner = Some("deploy".to_owned());
        entry.group = Some("www-data".to_owned());
        assert_eq!(
            entry.rights_tooltip(),
            "Owner deploy (1000) · group www-data (33) · 0644"
        );
        entry.uid = None;
        entry.gid = None;
        entry.owner = None;
        entry.group = Some("www-data".to_owned());
        assert_eq!(entry.rights_tooltip(), "Group www-data · 0644");
    }

    #[test]
    fn the_footer_counts_items_with_a_plus_while_folders_are_read() {
        let running = ChmodProgress {
            done: 340,
            total: 1204,
            more: true,
        };
        assert_eq!(
            running.footer_text().as_deref(),
            Some("Changing permissions… 340 of 1 204+ items")
        );
        let known = ChmodProgress {
            done: 2,
            total: 3,
            more: false,
        };
        assert_eq!(
            known.footer_text().as_deref(),
            Some("Changing permissions… 2 of 3 items")
        );
        let one = ChmodProgress {
            done: 0,
            total: 1,
            more: false,
        };
        assert_eq!(one.footer_text(), None);
    }

    #[test]
    fn messages_name_one_item_or_count_many() {
        let one = ChmodOutcome {
            total: 1,
            first: Some(("index.php".to_owned(), 0o644)),
            failures: Vec::new(),
            skipped_links: vec!["current".to_owned()],
        };
        let messages = one.messages("/var/www/shop");
        assert_eq!(
            messages.info,
            [
                "Skipped the link current: the permissions of links are not changed.",
                "Changed the permissions of index.php to rw-r--r--."
            ]
        );
        assert_eq!(messages.banner, None);

        let many = ChmodOutcome {
            total: 1204,
            first: Some(("html".to_owned(), 0o755)),
            ..ChmodOutcome::default()
        };
        assert_eq!(
            many.messages("/var/www/shop").info,
            ["Changed the permissions of 1 204 items in /var/www/shop."]
        );

        let failed = ChmodOutcome {
            total: 12,
            first: Some(("html".to_owned(), 0o755)),
            failures: vec![
                (
                    "/var/www/shop/html/a".to_owned(),
                    "Permission denied.".to_owned(),
                ),
                (
                    "/var/www/shop/html/b".to_owned(),
                    "No such file or folder.".to_owned(),
                ),
            ],
            skipped_links: Vec::new(),
        };
        let messages = failed.messages("/var/www/shop");
        assert!(messages.info.is_empty());
        assert_eq!(
            messages.errors,
            [
                "/var/www/shop/html/a: Permission denied.",
                "/var/www/shop/html/b: No such file or folder."
            ]
        );
        assert_eq!(
            messages.banner,
            Some((
                "Could not change the permissions of 2 of 12 items.".to_owned(),
                "Permission denied.".to_owned()
            ))
        );

        let one_failed = ChmodOutcome {
            total: 1,
            first: Some(("config.php".to_owned(), 0o600)),
            failures: vec![(
                "/var/www/shop/config.php".to_owned(),
                "Permission denied.".to_owned(),
            )],
            skipped_links: Vec::new(),
        };
        assert_eq!(
            one_failed.messages("/var/www/shop").banner,
            Some((
                "Could not change the permissions of config.php.".to_owned(),
                "Permission denied.".to_owned()
            ))
        );
    }

    /// A fake server tree: paths to kind and bits, with links that point into another tree.
    struct FakeTree {
        entries: Mutex<BTreeMap<String, (EntryKind, u32)>>,
        /// Paths whose `setstat` fails.
        refuse: Vec<String>,
        /// `setstat` requests now in flight, and the most seen at once.
        in_flight: AtomicUsize,
        most_in_flight: AtomicUsize,
        set_calls: Mutex<Vec<String>>,
    }

    impl FakeTree {
        fn new(entries: &[(&str, EntryKind, u32)]) -> FakeTree {
            FakeTree {
                entries: Mutex::new(
                    entries
                        .iter()
                        .map(|(path, kind, mode)| ((*path).to_owned(), (*kind, *mode)))
                        .collect(),
                ),
                refuse: Vec::new(),
                in_flight: AtomicUsize::new(0),
                most_in_flight: AtomicUsize::new(0),
                set_calls: Mutex::new(Vec::new()),
            }
        }

        fn mode(&self, path: &str) -> u32 {
            self.entries.lock().unwrap()[path].1
        }

        fn set_calls(&self) -> Vec<String> {
            let mut calls = self.set_calls.lock().unwrap().clone();
            calls.sort();
            calls
        }
    }

    /// Fails like a server when a folder above a path cannot be entered by its owner.
    fn searchable(entries: &BTreeMap<String, (EntryKind, u32)>, path: &str) -> Result<(), String> {
        let mut above = path;
        while let Some(slash) = above.rfind('/') {
            above = &above[..slash];
            if let Some((EntryKind::Folder, mode)) = entries.get(above)
                && mode & 0o100 == 0
            {
                return Err("Permission denied.".to_owned());
            }
        }
        Ok(())
    }

    impl ChmodSession for FakeTree {
        async fn read_folder(&self, path: &str) -> Result<Vec<FolderItem>, String> {
            // As a real server for its owner: every folder above must be enterable, the
            // folder readable; without its own execute bit the names cannot be looked at, so
            // OpenSSH leaves them out.
            let entries = self.entries.lock().unwrap();
            searchable(&entries, path)?;
            match entries.get(path) {
                Some((EntryKind::Folder, mode)) if mode & 0o400 == 0 => {
                    return Err("Permission denied.".to_owned());
                }
                Some((EntryKind::Folder, mode)) if mode & 0o100 == 0 => return Ok(Vec::new()),
                Some((EntryKind::Folder, _)) => {}
                _ => return Err("No such file or folder.".to_owned()),
            }
            let prefix = format!("{path}/");
            Ok(entries
                .iter()
                .filter_map(|(child, (kind, mode))| {
                    let name = child.strip_prefix(&prefix)?;
                    (!name.contains('/')).then(|| FolderItem {
                        name: name.to_owned(),
                        kind: *kind,
                        mode: Some(*mode),
                    })
                })
                .collect())
        }

        async fn kind_and_mode(&self, path: &str) -> Result<(EntryKind, Option<u32>), String> {
            let entries = self.entries.lock().unwrap();
            searchable(&entries, path)?;
            entries
                .get(path)
                .map(|(kind, mode)| (*kind, Some(*mode)))
                .ok_or_else(|| "No such file or folder.".to_owned())
        }

        async fn set_mode(&self, path: &str, mode: u32) -> Result<(), String> {
            let now = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
            self.most_in_flight.fetch_max(now, Ordering::SeqCst);
            tokio::time::sleep(std::time::Duration::from_millis(2)).await;
            self.in_flight.fetch_sub(1, Ordering::SeqCst);
            self.set_calls.lock().unwrap().push(path.to_owned());
            if self.refuse.iter().any(|refused| refused == path) {
                return Err("Permission denied.".to_owned());
            }
            let mut entries = self.entries.lock().unwrap();
            searchable(&entries, path)?;
            match entries.get_mut(path) {
                // setstat on a link changes its target; the walk must never send one.
                Some((EntryKind::Symlink, _)) => panic!("setstat sent for the link {path}"),
                Some(entry) => {
                    entry.1 = mode;
                    Ok(())
                }
                None => Err("No such file or folder.".to_owned()),
            }
        }
    }

    fn run(
        tree: &std::sync::Arc<FakeTree>,
        request: ChmodRequest,
    ) -> (ChmodOutcome, Vec<ChmodProgress>) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let mut reports = Vec::new();
        let outcome = runtime.block_on(change(std::sync::Arc::clone(tree), request, |progress| {
            reports.push(progress);
        }));
        (outcome, reports)
    }

    fn item(name: &str, kind: EntryKind, mode: u32) -> ChmodItem {
        ChmodItem {
            name: name.to_owned(),
            kind: Some(kind),
            mode: Some(mode),
        }
    }

    /// `/w/site` with files, a sub folder and a link to `/outside`, plus a link selected next
    /// to it.
    fn site_tree() -> FakeTree {
        use EntryKind::{File, Folder, Symlink};
        FakeTree::new(&[
            ("/w/site", Folder, 0o755),
            ("/w/site/a.php", File, 0o600),
            ("/w/site/b.php", File, 0o644),
            ("/w/site/sub", Folder, 0o700),
            ("/w/site/sub/c.txt", File, 0o600),
            ("/w/site/to-outside", Symlink, 0o777),
            ("/w/current", Symlink, 0o777),
            ("/w/note.txt", File, 0o600),
            ("/outside", Folder, 0o700),
            ("/outside/secret", File, 0o600),
        ])
    }

    #[test]
    fn only_files_changes_every_file_inside_and_no_folder_or_link() {
        let tree = std::sync::Arc::new(site_tree());
        let request = ChmodRequest {
            folder: "/w".to_owned(),
            items: vec![
                item("site", EntryKind::Folder, 0o755),
                item("current", EntryKind::Symlink, 0o777),
            ],
            change: ModeChange::from_boxes(&super::boxes_of_mode(0o644)),
            recursive: Some(Scope::OnlyFiles),
        };
        let (outcome, reports) = run(&tree, request);
        assert_eq!(tree.mode("/w/site/a.php"), 0o644);
        assert_eq!(tree.mode("/w/site/sub/c.txt"), 0o644);
        // b.php was 0644 already: counted, no request.
        assert_eq!(tree.set_calls(), ["/w/site/a.php", "/w/site/sub/c.txt"]);
        assert_eq!(tree.mode("/w/site"), 0o755);
        assert_eq!(tree.mode("/w/site/sub"), 0o700);
        assert_eq!(tree.mode("/outside/secret"), 0o600);
        assert_eq!(outcome.total, 3);
        assert!(outcome.failures.is_empty());
        assert_eq!(outcome.skipped_links, ["current"]);
        assert_eq!(
            reports.last(),
            Some(&ChmodProgress {
                done: 3,
                total: 3,
                more: false
            })
        );
    }

    #[test]
    fn only_folders_changes_the_selected_folder_and_those_inside() {
        let tree = std::sync::Arc::new(site_tree());
        let request = ChmodRequest {
            folder: "/w".to_owned(),
            items: vec![
                item("site", EntryKind::Folder, 0o755),
                item("note.txt", EntryKind::File, 0o600),
            ],
            change: ModeChange {
                set: 0o2000,
                clear: 0,
            },
            recursive: Some(Scope::OnlyFolders),
        };
        let (outcome, _) = run(&tree, request);
        assert_eq!(tree.set_calls(), ["/w/site", "/w/site/sub"]);
        assert_eq!(tree.mode("/w/site"), 0o2755);
        assert_eq!(tree.mode("/w/site/sub"), 0o2700);
        assert_eq!(tree.mode("/w/note.txt"), 0o600);
        assert_eq!(tree.mode("/outside"), 0o700);
        assert_eq!(outcome.total, 2);
    }

    #[test]
    fn without_recursion_only_the_selected_items_change() {
        let tree = std::sync::Arc::new(site_tree());
        let request = ChmodRequest {
            folder: "/w".to_owned(),
            items: vec![
                item("site", EntryKind::Folder, 0o755),
                ChmodItem {
                    name: "note.txt".to_owned(),
                    kind: None,
                    mode: None,
                },
            ],
            change: ModeChange {
                set: 0,
                clear: 0o022,
            },
            recursive: None,
        };
        let (outcome, _) = run(&tree, request);
        // site was 0755 already: no request; note.txt was read with lstat first.
        assert_eq!(tree.set_calls(), Vec::<String>::new());
        assert_eq!(outcome.total, 2);
        let request = ChmodRequest {
            folder: "/w".to_owned(),
            items: vec![item("site", EntryKind::Folder, 0o755)],
            change: ModeChange::from_boxes(&super::boxes_of_mode(0o750)),
            recursive: None,
        };
        let (outcome, _) = run(&tree, request);
        assert_eq!(tree.set_calls(), ["/w/site"]);
        assert_eq!(tree.mode("/w/site"), 0o750);
        assert_eq!(tree.mode("/w/site/a.php"), 0o600);
        assert_eq!(
            outcome.messages("/w").info,
            ["Changed the permissions of site to rwxr-x---."]
        );
    }

    #[test]
    fn a_folder_is_read_before_it_loses_its_execute_bit() {
        let tree = std::sync::Arc::new(site_tree());
        let request = ChmodRequest {
            folder: "/w".to_owned(),
            items: vec![item("site", EntryKind::Folder, 0o755)],
            change: ModeChange::from_boxes(&super::boxes_of_mode(0o644)),
            recursive: Some(Scope::FilesAndFolders),
        };
        let (outcome, _) = run(&tree, request);
        assert!(outcome.failures.is_empty(), "{:?}", outcome.failures);
        assert_eq!(tree.mode("/w/site"), 0o644);
        assert_eq!(tree.mode("/w/site/sub"), 0o644);
        assert_eq!(tree.mode("/w/site/sub/c.txt"), 0o644);
        assert_eq!(tree.mode("/w/site/a.php"), 0o644);
        // The deepest folder lost its bits first, its parent last.
        let calls = tree.set_calls.lock().unwrap().clone();
        let last_two: Vec<&str> = calls.iter().rev().take(2).map(String::as_str).collect();
        assert_eq!(last_two, ["/w/site", "/w/site/sub"]);
    }

    #[test]
    fn a_recursive_755_fixes_a_tree_after_chmod_644() {
        use EntryKind::{File, Folder};
        let tree = std::sync::Arc::new(FakeTree::new(&[
            ("/w/site", Folder, 0o644),
            ("/w/site/a.php", File, 0o644),
            ("/w/site/sub", Folder, 0o644),
            ("/w/site/sub/deeper", Folder, 0o644),
            ("/w/site/sub/deeper/c.txt", File, 0o644),
        ]));
        let request = ChmodRequest {
            folder: "/w".to_owned(),
            items: vec![item("site", Folder, 0o644)],
            change: ModeChange::from_boxes(&super::boxes_of_mode(0o755)),
            recursive: Some(Scope::FilesAndFolders),
        };
        let (outcome, _) = run(&tree, request);
        assert!(outcome.failures.is_empty(), "{:?}", outcome.failures);
        assert_eq!(outcome.total, 5);
        for path in [
            "/w/site",
            "/w/site/a.php",
            "/w/site/sub",
            "/w/site/sub/deeper",
            "/w/site/sub/deeper/c.txt",
        ] {
            assert_eq!(tree.mode(path), 0o755, "{path}");
        }
    }

    #[test]
    fn a_folder_that_cannot_be_read_counts_once() {
        use EntryKind::{File, Folder};
        let tree = std::sync::Arc::new(FakeTree::new(&[
            ("/w/site", Folder, 0o755),
            ("/w/site/a.php", File, 0o644),
            ("/w/site/locked", Folder, 0o311),
        ]));
        let request = ChmodRequest {
            folder: "/w".to_owned(),
            items: vec![item("site", Folder, 0o755)],
            change: ModeChange {
                set: 0o002,
                clear: 0,
            },
            recursive: Some(Scope::FilesAndFolders),
        };
        let (outcome, reports) = run(&tree, request);
        assert_eq!(outcome.total, 3);
        assert_eq!(
            outcome.failures,
            [("/w/site/locked".to_owned(), "Permission denied.".to_owned())]
        );
        assert_eq!(tree.mode("/w/site/locked"), 0o313);
        assert_eq!(reports.last().map(|progress| progress.done), Some(3));
        assert_eq!(
            outcome.messages("/w").banner.map(|(title, _)| title),
            Some("Could not change the permissions of 1 of 3 items.".to_owned())
        );
    }

    #[test]
    fn a_folder_the_owner_cannot_enter_is_a_failure_not_an_empty_success() {
        use EntryKind::{File, Folder};
        let make_tree = || {
            FakeTree::new(&[
                ("/w/site", Folder, 0o755),
                ("/w/site/closed", Folder, 0o600),
                ("/w/site/closed/inside.txt", File, 0o600),
            ])
        };
        let request = ChmodRequest {
            folder: "/w".to_owned(),
            items: vec![item("site", Folder, 0o755)],
            change: ModeChange {
                set: 0o002,
                clear: 0,
            },
            recursive: Some(Scope::FilesAndFolders),
        };
        let tree = std::sync::Arc::new(make_tree());
        let (outcome, _) = run(&tree, request.clone());
        // It got its own bit, but nothing inside could be reached.
        assert_eq!(tree.mode("/w/site/closed"), 0o602);
        assert_eq!(tree.mode("/w/site/closed/inside.txt"), 0o600);
        assert_eq!(outcome.total, 2);
        assert_eq!(
            outcome.failures,
            [("/w/site/closed".to_owned(), "Permission denied.".to_owned())]
        );

        // Not read and not changed either: still one item and one Log line.
        let mut refusing = make_tree();
        refusing.refuse = vec!["/w/site/closed".to_owned()];
        let tree = std::sync::Arc::new(refusing);
        let (outcome, _) = run(&tree, request);
        assert_eq!(outcome.failures.len(), 2);
        let messages = outcome.messages("/w");
        assert_eq!(messages.errors, ["/w/site/closed: Permission denied."]);
        assert_eq!(
            messages.banner.map(|(title, _)| title),
            Some("Could not change the permissions of 1 of 2 items.".to_owned())
        );
    }

    #[test]
    fn failures_are_recorded_and_the_rest_goes_on() {
        let mut tree = site_tree();
        tree.refuse = vec!["/w/site/a.php".to_owned()];
        let tree = std::sync::Arc::new(tree);
        let request = ChmodRequest {
            folder: "/w".to_owned(),
            items: vec![
                item("site", EntryKind::Folder, 0o755),
                ChmodItem {
                    name: "gone.txt".to_owned(),
                    kind: None,
                    mode: None,
                },
            ],
            change: ModeChange::from_boxes(&super::boxes_of_mode(0o640)),
            recursive: Some(Scope::OnlyFiles),
        };
        let (outcome, reports) = run(&tree, request);
        assert_eq!(tree.mode("/w/site/b.php"), 0o640);
        assert_eq!(tree.mode("/w/site/sub/c.txt"), 0o640);
        let mut failures = outcome.failures.clone();
        failures.sort();
        assert_eq!(
            failures,
            [
                (
                    "/w/gone.txt".to_owned(),
                    "No such file or folder.".to_owned()
                ),
                ("/w/site/a.php".to_owned(), "Permission denied.".to_owned()),
            ]
        );
        assert_eq!(outcome.total, 4);
        assert_eq!(reports.last().map(|progress| progress.done), Some(4));
        assert_eq!(
            outcome.messages("/w").banner.map(|(title, _)| title),
            Some("Could not change the permissions of 2 of 4 items.".to_owned())
        );
    }

    #[test]
    fn at_most_64_requests_are_in_flight() {
        let mut entries = vec![("/big".to_owned(), EntryKind::Folder, 0o755)];
        for number in 0..300 {
            entries.push((format!("/big/file-{number}"), EntryKind::File, 0o600));
        }
        let borrowed: Vec<(&str, EntryKind, u32)> = entries
            .iter()
            .map(|(path, kind, mode)| (path.as_str(), *kind, *mode))
            .collect();
        let tree = std::sync::Arc::new(FakeTree::new(&borrowed));
        let request = ChmodRequest {
            folder: "/".to_owned(),
            items: vec![item("big", EntryKind::Folder, 0o755)],
            change: ModeChange::from_boxes(&super::boxes_of_mode(0o644)),
            recursive: Some(Scope::OnlyFiles),
        };
        let (outcome, _) = run(&tree, request);
        assert_eq!(outcome.total, 300);
        assert_eq!(tree.set_calls().len(), 300);
        assert_eq!(tree.most_in_flight.load(Ordering::SeqCst), MAX_IN_FLIGHT);
    }
}
