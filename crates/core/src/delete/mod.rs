//! Deletes on the server (docs/spec.md, Milestone 16, "Fast delete on the server"): the targets
//! and the safety rules every delete on the server meets first, the texts the app shows, and
//! the engine.
//!
//! - [`check_targets`] and [`check_real_paths`] hold the safety rules: only plain names of the
//!   pane's own folder, never the root folder, the home folder or a folder holding it, never a
//!   top-level item, also when an item's real path is one of them. If any item breaks a rule,
//!   nothing is deleted.
//! - `remote.rs` deletes the checked paths: with the server's own `rm -rf` in one script on an
//!   exec channel (`script.rs`), or over SFTP with many requests in flight (`sftp.rs`) on a
//!   server without commands or without `rm`, and for names with a line break.

use crate::entry::{Entry, EntryKind};
use crate::errors;
use crate::sftp::Folder;
use crate::sftp::in_flight::{REMOTE_REQUESTS, all_in_order};
use crate::sftp::remote::RemoteFs;

pub mod remote;
pub mod script;
pub mod sftp;

/// The tooltip of Cancel on a delete row.
pub const DELETE_TOOLTIP: &str = "Stop deleting. What was already deleted stays deleted.";
/// The line of the Delete dialog in the remote pane when a folder is selected (screen 2.7b).
pub const FOLDERS_LINE: &str = "Folders are deleted with everything in them.";
/// Why nothing can be deleted without a known home folder.
pub const NOT_CONNECTED: &str = "Not connected.";
/// Why the server's root folder is never deleted.
pub const ROOT_FOLDER: &str = "PenSSH does not delete the server's root folder.";
/// A remote Delete of more items than this (or of a folder) is a job row; fewer files and links
/// are a quick delete without a row.
pub const QUICK_LIMIT: usize = 100;

/// What a delete on the server did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeleteDone {
    /// The entries deleted (the items themselves and everything in them), or None when they
    /// were not counted (`rm` without `-v`).
    pub deleted: Option<u64>,
    /// Each item that failed or was refused, in order: its full path and the reason ("uploads/
    /// 2026/a.jpg: Permission denied", the path under the item's folder when the reason names
    /// one).
    pub failures: Vec<(String, String)>,
}

/// The refusal of a name that is not a plain name of the folder.
///
/// @param name the name.
/// @return "<name> is not a name PenSSH can delete."
pub fn not_a_name(name: &str) -> String {
    format!("{name} is not a name PenSSH can delete.")
}

/// Checks the items of a delete on the server before anything is deleted (rules 1 to 4 and 6
/// of the spec's "Safety rules"): each item is `<folder>/<name>` with a plain name, is not the
/// root folder, the home folder or a folder holding it, and is not directly under `/`. Every
/// item directly under `/` is refused, whatever it is (a link there, such as `/bin`, is as
/// needed as a folder).
///
/// @param folder the pane's folder.
/// @param names the selected names in it.
/// @param home the login folder (`PaneSnapshot::home`), or None when it is not known.
/// @return the full paths in order, or each refused name with its sentence (then nothing may be
///   deleted).
pub fn check_targets(
    folder: &Folder,
    names: &[String],
    home: Option<&Folder>,
) -> Result<Vec<String>, Vec<(String, String)>> {
    let mut paths = Vec::with_capacity(names.len());
    let mut refused = Vec::new();
    for name in names {
        match check_target(folder, name, home) {
            Ok(path) => paths.push(path),
            Err(reason) => refused.push((name.clone(), reason)),
        }
    }
    if refused.is_empty() {
        Ok(paths)
    } else {
        Err(refused)
    }
}

/// The same rules as [`check_targets`] for full paths, each in its own folder: the sources of
/// a pasted cut and the half copies a paste clears. Each path must be absolute and plain (no
/// empty, `.` or `..` part, no trailing `/`).
///
/// @param paths the full paths.
/// @param home the login folder, or None when it is not known.
/// @return the paths, or each refused path's name with its sentence.
pub fn check_paths(
    paths: &[String],
    home: Option<&Folder>,
) -> Result<Vec<String>, Vec<(String, String)>> {
    let refused: Vec<(String, String)> = paths
        .iter()
        .filter_map(|path| {
            let name = path.rsplit('/').next().unwrap_or_default();
            path_problem(path, name, home).map(|reason| (name.to_owned(), reason))
        })
        .collect();
    if refused.is_empty() {
        Ok(paths.to_vec())
    } else {
        Err(refused)
    }
}

/// Rule 1 for a full path whose item's own name is known (the source of a pasted cut, with
/// the name its row was picked by): the name must be plain and be the path's last part, so a
/// server name like `a/b` does not pass as the path `<folder>/a/b`.
///
/// @param path the full path.
/// @param name the item's name as the server listed it.
/// @return Ok, or the refusal.
pub fn check_named_path(path: &str, name: &str) -> Result<(), String> {
    let plain = !(name.is_empty() || name == "." || name == ".." || name.contains(['/', '\0']));
    let last = path.rsplit('/').next().unwrap_or_default();
    if plain && last == name {
        Ok(())
    } else {
        Err(not_a_name(name))
    }
}

/// Checks one item of [`check_targets`].
///
/// @param folder the pane's folder.
/// @param name the name.
/// @param home the login folder, if known.
/// @return the full path, or the refusal.
fn check_target(folder: &Folder, name: &str, home: Option<&Folder>) -> Result<String, String> {
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\0']) {
        return Err(not_a_name(name));
    }
    if folder.is_local() {
        return Err(ROOT_FOLDER.to_owned());
    }
    let path = folder.path_of(name);
    match path_problem(&path, name, home) {
        Some(reason) => Err(reason),
        None => Ok(path),
    }
}

/// What makes a path one PenSSH never deletes (rules 2 to 4).
///
/// @param path the full path (or the real path of a folder).
/// @param name the item's name, for the sentences.
/// @param home the login folder, if known.
/// @return the refusal, or None when the path may be deleted.
fn path_problem(path: &str, name: &str, home: Option<&Folder>) -> Option<String> {
    let Some(inside) = path.strip_prefix('/') else {
        return Some(ROOT_FOLDER.to_owned());
    };
    // A trailing `/` would make rm follow a link.
    if inside.is_empty() || inside.ends_with('/') {
        return Some(ROOT_FOLDER.to_owned());
    }
    let parts: Vec<&str> = inside.split('/').collect();
    let odd = |part: &&str| part.is_empty() || *part == "." || *part == ".." || part.contains('\0');
    if parts.iter().any(odd) {
        return Some(not_a_name(name));
    }
    let Some(home) = home else {
        return Some(NOT_CONNECTED.to_owned());
    };
    if home.parts.len() >= parts.len()
        && home
            .parts
            .iter()
            .zip(&parts)
            .all(|(home_part, part)| home_part == part)
    {
        return Some(if home.parts.len() == parts.len() {
            format!("{name} is your home folder on the server. PenSSH does not delete it.")
        } else {
            format!("{name} holds your home folder on the server. PenSSH does not delete it.")
        });
    }
    if parts.len() == 1 {
        return Some(format!(
            "{name} is a top-level item of the server. PenSSH does not delete it."
        ));
    }
    None
}

/// Rule 5 of the safety rules: each item that is not known to be a link is resolved with SFTP
/// `realpath` (several in flight), and its real path meets rules 2 to 4, so `/data/me`, where
/// `/data` is a link to `/home`, is caught as the home folder. Only an item whose `lstat` says
/// it is a link is not resolved (only the link is deleted); an item of unknown kind (a server
/// that sends no permissions) is resolved, so the rule fails closed. An item that is gone
/// passes (a delete counts it as done).
///
/// @param sftp the window's first session.
/// @param paths the paths [`check_targets`] gave.
/// @param home the login folder, if known.
/// @return each refused item's name with its sentence, in order; empty when all may go.
pub async fn check_real_paths<S: RemoteFs>(
    sftp: &S,
    paths: &[String],
    home: Option<&Folder>,
) -> Vec<(String, String)> {
    let problems = all_in_order(paths.to_vec(), REMOTE_REQUESTS, |path: String| async move {
        let name = path.rsplit('/').next().unwrap_or_default().to_owned();
        let problem = real_path_problem(sftp, &path, &name, home).await;
        problem.map(|reason| (name, reason))
    })
    .await;
    problems.into_iter().flatten().collect()
}

/// What rule 5 finds for one item.
///
/// @param sftp the session.
/// @param path the item's path.
/// @param name its name.
/// @param home the login folder, if known.
/// @return the refusal, or None.
async fn real_path_problem<S: RemoteFs>(
    sftp: &S,
    path: &str,
    name: &str,
    home: Option<&Folder>,
) -> Option<String> {
    let attributes = match sftp.lstat(path).await {
        Ok(attributes) => attributes,
        Err(reason) if is_gone(&reason) => return None,
        Err(reason) => return Some(reason),
    };
    // `is_symlink` is true only when the server sent the kind; the real path of a file is as
    // safe to ask for as a folder's.
    if attributes.is_symlink() {
        return None;
    }
    match sftp.real_path(path).await {
        Ok(real) => path_problem(&real, name, home),
        Err(reason) => Some(reason),
    }
}

/// Tells whether a remote Delete needs a job row: it holds a folder (a link to a folder does
/// not count; it is deleted as a link), or more than [`QUICK_LIMIT`] items.
///
/// @param entries the selected entries, from the pane's listing.
/// @return true for a job row, false for a quick delete.
pub fn needs_job<'a>(entries: impl IntoIterator<Item = &'a Entry>) -> bool {
    let mut count = 0;
    for entry in entries {
        count += 1;
        if entry.kind == EntryKind::Folder || count > QUICK_LIMIT {
            return true;
        }
    }
    false
}

/// The reason of a delete whose connection broke.
///
/// @param deleted the entries deleted so far, or None when they were not counted.
/// @param rm true when the server's `rm` was deleting (it may still run).
/// @return "Connection lost after 4,210 items. rm may still be running on the server; delete
///   again to finish." and the like.
pub fn connection_lost(deleted: Option<u64>, rm: bool) -> String {
    let start = match deleted {
        Some(count) => format!(
            "Connection lost after {}.",
            crate::paste::items_text(usize::try_from(count).unwrap_or(usize::MAX))
        ),
        None => "Connection lost.".to_owned(),
    };
    if rm {
        format!("{start} rm may still be running on the server; delete again to finish.")
    } else {
        start
    }
}

/// Tells whether an SFTP answer says the entry is not there (it counts as gone).
///
/// @param reason the answer's sentence.
/// @return true for "no such file".
pub(crate) fn is_gone(reason: &str) -> bool {
    reason == errors::NOT_FOUND
}

/// The Log line of an item that failed, naming the path once: a reason that starts with a
/// path under the item's folder ("uploads/2026/a.jpg: Permission denied") gets the folder in
/// front ("/srv/www/uploads/2026/a.jpg: Permission denied"); any other reason follows the
/// item's path.
///
/// @param item the item's full path.
/// @param reason the reason [`DeleteDone::failures`] holds.
/// @return the line.
pub fn failure_line(item: &str, reason: &str) -> String {
    if let Some((folder, name)) = item.rsplit_once('/')
        && let Some(rest) = reason.strip_prefix(name)
        && (rest.starts_with('/') || rest.starts_with(':'))
    {
        return format!("{folder}/{reason}");
    }
    format!("{item}: {reason}")
}

/// A path under an item's folder, for a reason: `/srv/www/uploads/2026/a.jpg` of the item
/// `/srv/www/uploads` is `uploads/2026/a.jpg`.
///
/// @param item the item's full path.
/// @param path a path the reason names.
/// @return the path under the item's folder, or the path as it is when it is not under it.
pub(crate) fn under_item_folder(item: &str, path: &str) -> String {
    let folder = match item.rfind('/') {
        Some(slash) => item.get(..=slash).unwrap_or("/"),
        None => return path.to_owned(),
    };
    match path.strip_prefix(folder) {
        Some(rest) if !rest.is_empty() => rest.to_owned(),
        _ => path.to_owned(),
    }
}

#[cfg(test)]
mod tests;
