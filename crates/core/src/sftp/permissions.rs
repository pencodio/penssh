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
mod tests;
