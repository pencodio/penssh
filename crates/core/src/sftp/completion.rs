//! Path suggestions of the address bars (docs/spec.md, "Path suggestions", screen 2.14): how a
//! typed path is read, which folder its last part is typed in, and which folder names match.
//! The listing itself is [`super::SftpCommand::ListFolders`].

use crate::entry::Entry;

use super::{Folder, Side};

/// A typed path split for completion: the folder typed so far and the part being typed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypedPath {
    /// The folder whose names are offered.
    pub folder: Folder,
    /// The text up to and with the last separator, as typed ("" without one).
    pub head: String,
    /// The part after the last separator.
    pub prefix: String,
    /// The separator to put after a completed name: the last one typed, or the pane's own.
    pub separator: char,
}

/// The separator of a pane's paths.
///
/// @param side the pane.
/// @return `\` or `/`.
pub fn separator(side: Side) -> char {
    match side {
        Side::Local => '\\',
        Side::Remote => '/',
    }
}

/// Tells whether a character separates path parts in a pane.
///
/// @param side the pane (the local pane takes both `\` and `/`).
/// @param character the character.
/// @return true for a separator.
fn is_separator(side: Side, character: char) -> bool {
    character == '/' || (side.is_local() && character == '\\')
}

/// Reads a path typed in the address bar. Local paths may use `\` or `/`, any letter case, and a
/// drive or not (then they start from the current folder); remote paths are relative unless they
/// start with `/`. `~` alone or before a separator is the home folder. `..` goes up.
///
/// @param typed the text of the address bar.
/// @param side the pane.
/// @param current the pane's folder.
/// @param home the home folder, or None when unknown.
/// @return the folder, or None for an empty text or `~` with no home folder known.
pub fn resolve_typed(
    typed: &str,
    side: Side,
    current: &Folder,
    home: Option<&Folder>,
) -> Option<Folder> {
    let text = typed.trim().trim_matches('"');
    if text.is_empty() {
        return None;
    }
    let text = if side.is_local() {
        text.replace('/', "\\")
    } else {
        text.to_owned()
    };
    let separator = separator(side);
    let (mut folder, rest) = if let Some(rest) = home_rest(&text, separator) {
        (home?.clone(), rest)
    } else if side.is_local() {
        let mut chars = text.chars();
        match (chars.next(), chars.next()) {
            (Some(letter), Some(':')) if letter.is_ascii_alphabetic() => (
                Folder::local(&format!("{}:", letter.to_ascii_uppercase()), Vec::new()),
                text.get(2..).unwrap_or(""),
            ),
            _ => (current.clone(), text.as_str()),
        }
    } else if text.starts_with('/') {
        (Folder::remote(Vec::new()), text.as_str())
    } else {
        (current.clone(), text.as_str())
    };
    apply_parts(&mut folder.parts, rest.split(separator));
    Some(folder)
}

/// The text after a leading `~`, when the text starts with the home folder.
///
/// @param text the typed text.
/// @param separator the pane's separator.
/// @return the rest, or None when the text does not start with `~` alone or `~` and a separator.
fn home_rest(text: &str, separator: char) -> Option<&str> {
    let rest = text.strip_prefix('~')?;
    if rest.is_empty() || rest.starts_with(separator) {
        Some(rest)
    } else {
        None
    }
}

/// Adds typed path parts to a folder's parts: empty parts and `.` are skipped, `..` goes up.
///
/// @param path the parts so far; changed.
/// @param parts the typed parts.
fn apply_parts<'a>(path: &mut Vec<String>, parts: impl Iterator<Item = &'a str>) {
    for part in parts {
        match part.trim() {
            "" | "." => {}
            ".." => {
                path.pop();
            }
            name => path.push(name.to_owned()),
        }
    }
}

/// Splits a typed path into the folder typed so far and the part being typed.
///
/// @param typed the text of the address bar.
/// @param side the pane.
/// @param current the pane's folder.
/// @param home the home folder, or None when unknown.
/// @return the split, or None when nothing can be offered (a local drive alone, `~` alone, or a
///   folder that cannot be read from the text).
pub fn split_typed(
    typed: &str,
    side: Side,
    current: &Folder,
    home: Option<&Folder>,
) -> Option<TypedPath> {
    let last = typed
        .char_indices()
        .rfind(|(_, character)| is_separator(side, *character));
    let Some((index, typed_separator)) = last else {
        let prefix = typed.trim_start().trim_start_matches('"');
        if prefix == "~" || (side.is_local() && is_drive_only(prefix)) {
            return None;
        }
        return Some(TypedPath {
            folder: current.clone(),
            head: String::new(),
            prefix: prefix.to_owned(),
            separator: separator(side),
        });
    };
    let head = typed.get(..=index).unwrap_or(typed);
    let prefix = typed
        .get(index + typed_separator.len_utf8()..)
        .unwrap_or("");
    let folder = resolve_typed(head, side, current, home)?;
    Some(TypedPath {
        folder,
        head: head.to_owned(),
        prefix: prefix.to_owned(),
        separator: typed_separator,
    })
}

/// Tells whether a text is only a drive: "D:".
///
/// @param text the text.
/// @return true for a letter and a colon.
fn is_drive_only(text: &str) -> bool {
    let mut chars = text.chars();
    matches!(
        (chars.next(), chars.next(), chars.next()),
        (Some(letter), Some(':'), None) if letter.is_ascii_alphabetic()
    )
}

/// The names of the entries that open as folders, sorted by name ignoring case.
///
/// @param entries a listing.
/// @return the folder names.
pub fn folder_names(entries: &[Entry]) -> Vec<String> {
    let mut names: Vec<String> = entries
        .iter()
        .filter(|entry| entry.opens_as_folder())
        .map(|entry| entry.name.clone())
        .collect();
    sort_names(&mut names);
    names
}

/// Sorts names ignoring case, then by their exact text.
///
/// @param names the names; sorted in place.
fn sort_names(names: &mut [String]) {
    // Each name is lowered once, not at every comparison.
    names.sort_by_cached_key(|name| (name.to_lowercase(), name.clone()));
}

/// The names that start with a typed part. Names starting with `.` match only a part that starts
/// with `.`.
///
/// @param names the folder names, in the order to offer them.
/// @param prefix the typed part.
/// @param ignore_case true for local folders (Windows names ignore case).
/// @return the matching names in the same order.
pub fn matching(names: &[String], prefix: &str, ignore_case: bool) -> Vec<String> {
    let lower_prefix = prefix.to_lowercase();
    names
        .iter()
        .filter(|name| prefix.starts_with('.') || !name.starts_with('.'))
        .filter(|name| {
            if ignore_case {
                name.to_lowercase().starts_with(&lower_prefix)
            } else {
                name.starts_with(prefix)
            }
        })
        .cloned()
        .collect()
}

/// The longest start the names share, in the letter case of the first name.
///
/// @param names the names.
/// @param ignore_case true to compare letters ignoring case.
/// @return the shared start; empty without names.
pub fn common_prefix(names: &[String], ignore_case: bool) -> String {
    let Some((first, others)) = names.split_first() else {
        return String::new();
    };
    let mut length = first.chars().count();
    for other in others {
        let shared = first
            .chars()
            .zip(other.chars())
            .take_while(|(mine, theirs)| same_letter(*mine, *theirs, ignore_case))
            .count();
        length = length.min(shared);
    }
    first.chars().take(length).collect()
}

/// Compares two characters, ignoring case when asked.
///
/// @param first a character.
/// @param second another.
/// @param ignore_case true to ignore case.
/// @return true when they count as the same.
fn same_letter(first: char, second: char, ignore_case: bool) -> bool {
    if ignore_case {
        first.to_lowercase().eq(second.to_lowercase())
    } else {
        first == second
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::EntryKind;

    /// Owned names.
    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn typed_paths_resolve_like_enter() {
        let current = Folder::local("D:", names(&["Photos", "2026"]));
        let home = Folder::local("C:", names(&["Users", "me"]));
        let resolve = |text: &str| {
            resolve_typed(text, Side::Local, &current, Some(&home)).map(|folder| folder.text())
        };
        assert_eq!(resolve("d:/photos").as_deref(), Some("D:\\photos"));
        assert_eq!(resolve("..\\2025").as_deref(), Some("D:\\Photos\\2025"));
        assert_eq!(resolve("~").as_deref(), Some("C:\\Users\\me"));
        assert_eq!(
            resolve("~/Desktop").as_deref(),
            Some("C:\\Users\\me\\Desktop")
        );
        assert_eq!(resolve("~x").as_deref(), Some("D:\\Photos\\2026\\~x"));
        assert_eq!(resolve("  "), None);
        assert_eq!(resolve_typed("~", Side::Local, &current, None), None);

        let remote = Folder::from_remote_path("/var/www");
        let remote_home = Folder::from_remote_path("/home/deploy");
        let resolve = |text: &str| {
            resolve_typed(text, Side::Remote, &remote, Some(&remote_home))
                .map(|folder| folder.text())
        };
        assert_eq!(resolve("shop/../log").as_deref(), Some("/var/www/log"));
        assert_eq!(resolve("/etc").as_deref(), Some("/etc"));
        assert_eq!(resolve("~/sites").as_deref(), Some("/home/deploy/sites"));
        assert_eq!(resolve("a\\b").as_deref(), Some("/var/www/a\\b"));
    }

    #[test]
    fn the_last_part_is_typed_in_the_folder_before_it() {
        let current = Folder::from_remote_path("/var/www");
        let home = Folder::from_remote_path("/home/deploy");
        let split = split_typed("/var/www/sh", Side::Remote, &current, Some(&home)).unwrap();
        assert_eq!(split.folder.text(), "/var/www");
        assert_eq!(split.head, "/var/www/");
        assert_eq!(split.prefix, "sh");
        assert_eq!(split.separator, '/');

        let split = split_typed("/", Side::Remote, &current, Some(&home)).unwrap();
        assert_eq!(split.folder.text(), "/");
        assert_eq!(split.prefix, "");

        let split = split_typed("sh", Side::Remote, &current, Some(&home)).unwrap();
        assert_eq!(split.folder.text(), "/var/www");
        assert_eq!(split.head, "");

        let split = split_typed("~/si", Side::Remote, &current, Some(&home)).unwrap();
        assert_eq!(split.folder.text(), "/home/deploy");
        assert_eq!(split.head, "~/");
        assert_eq!(split_typed("~", Side::Remote, &current, Some(&home)), None);
        assert_eq!(split_typed("~/si", Side::Remote, &current, None), None);
    }

    #[test]
    fn local_text_splits_at_either_slash_and_keeps_the_typed_one() {
        let current = Folder::local("D:", names(&["Photos"]));
        let split = split_typed("c:/Users/m", Side::Local, &current, None).unwrap();
        assert_eq!(split.folder.text(), "C:\\Users");
        assert_eq!(split.head, "c:/Users/");
        assert_eq!(split.prefix, "m");
        assert_eq!(split.separator, '/');

        let split = split_typed("D:\\", Side::Local, &current, None).unwrap();
        assert_eq!(split.folder.text(), "D:\\");
        assert_eq!(split.separator, '\\');
        assert_eq!(split_typed("D:", Side::Local, &current, None), None);

        let split = split_typed("20", Side::Local, &current, None).unwrap();
        assert_eq!(split.folder.text(), "D:\\Photos");
        assert_eq!(split.separator, '\\');
    }

    #[test]
    fn only_folders_and_links_to_folders_are_offered() {
        let link_to_folder = Entry {
            link_to_folder: true,
            ..Entry::new("current", EntryKind::Symlink, 0, None)
        };
        let link_to_file = Entry::new("latest.log", EntryKind::Symlink, 0, None);
        let entries = vec![
            Entry::new("uploads", EntryKind::Folder, 0, None),
            Entry::new("index.php", EntryKind::File, 10, None),
            link_to_folder,
            link_to_file,
            Entry::new("Html", EntryKind::Folder, 0, None),
        ];
        assert_eq!(
            folder_names(&entries),
            names(&["current", "Html", "uploads"])
        );
    }

    #[test]
    fn local_matching_ignores_case_and_remote_matching_does_not() {
        let list = names(&["Photos", "photos-old", "Projects", "public"]);
        assert_eq!(
            matching(&list, "pH", true),
            names(&["Photos", "photos-old"])
        );
        assert_eq!(matching(&list, "Ph", false), names(&["Photos"]));
        assert_eq!(matching(&list, "ph", false), names(&["photos-old"]));
        assert_eq!(matching(&list, "", false), list);
        assert!(matching(&list, "x", true).is_empty());
    }

    #[test]
    fn dot_folders_match_only_a_dot() {
        let list = names(&[".cache", ".ssh", "site"]);
        assert_eq!(matching(&list, "", false), names(&["site"]));
        assert_eq!(matching(&list, ".", false), names(&[".cache", ".ssh"]));
    }

    #[test]
    fn the_common_start_follows_the_case_rule() {
        assert_eq!(
            common_prefix(&names(&["shop", "shop-old", "shopping"]), false),
            "shop"
        );
        assert_eq!(
            common_prefix(&names(&["Photos", "photos-old"]), true),
            "Photos"
        );
        assert_eq!(common_prefix(&names(&["Photos", "photos-old"]), false), "");
        assert_eq!(common_prefix(&names(&["logs"]), false), "logs");
        assert_eq!(common_prefix(&[], false), "");
    }

    #[test]
    fn names_sort_ignoring_case() {
        let mut list = names(&["b", "A", "a", "C"]);
        sort_names(&mut list);
        assert_eq!(list, names(&["A", "a", "b", "C"]));
    }
}
