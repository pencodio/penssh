//! Names for compress and extract (docs/spec.md, Milestone 12): the archive kind of a name, its
//! stem, the default archive name of a selection, a free name by the Keep both rule, the checks
//! of the Compress dialog's name, and the checks of a member's path before it is extracted.
//!
//! All pure: the dialogs call them while the user types, the jobs before they write.

use super::ArchiveKind;
use crate::transfer::conflict::{free_name, windows_name_problem};

/// The endings PenSSH reads, longest first so `.tar.gz` wins over a plain `.gz`.
const ENDINGS: [(&str, ArchiveKind); 4] = [
    (".tar.gz", ArchiveKind::TarGz),
    (".tgz", ArchiveKind::TarGz),
    (".tar", ArchiveKind::Tar),
    (".zip", ArchiveKind::Zip),
];

/// The archive kind of a name and the length of its ending, letter case ignored.
///
/// @param name a file name.
/// @return the kind and the ending's length in bytes, or None for another name.
fn ending_of(name: &str) -> Option<(ArchiveKind, usize)> {
    let lower = name.to_ascii_lowercase();
    ENDINGS
        .iter()
        .find(|(ending, _)| lower.len() > ending.len() && lower.ends_with(ending))
        .map(|(ending, kind)| (*kind, ending.len()))
}

/// The archive kind of a file name: `.zip`, `.tar`, `.tar.gz` or `.tgz`, letter case ignored
/// (`A.TAR.GZ` is a .tar.gz; `x.tar.gz.bak` is none).
///
/// @param name the file name.
/// @return the kind, or None when PenSSH cannot extract the file.
pub fn archive_kind(name: &str) -> Option<ArchiveKind> {
    ending_of(name).map(|(kind, _)| kind)
}

/// The name without its archive ending: `site.tar.gz` gives `site`, `x.tgz` gives `x`. A name
/// without an archive ending is returned as it is.
///
/// @param name the file name.
/// @return the stem.
pub fn stem(name: &str) -> &str {
    match ending_of(name) {
        Some((_, length)) => name.get(..name.len() - length).unwrap_or(name),
        None => name,
    }
}

/// What the user picked for a compress, for its default name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Selection<'a> {
    /// One folder, by its name.
    OneFolder(&'a str),
    /// One file (or a link to one), by its name.
    OneFile(&'a str),
    /// More than one entry.
    Several,
}

/// The default name of a new archive (screen 2.17), not yet made free: one folder
/// `<folder>.<ext>`; one file its name without its last extension (`index.php` → `index.zip`,
/// `.env` → `.env.zip`); several entries the pane folder's name (`2026.zip`), or `archive` at a
/// drive root or `/`.
///
/// @param selection what is compressed.
/// @param pane_folder_name the last part of the pane's folder, or None at a drive root or `/`.
/// @param format the archive's format (`Zip` or `TarGz`).
/// @return the name.
pub fn default_archive_name(
    selection: Selection<'_>,
    pane_folder_name: Option<&str>,
    format: ArchiveKind,
) -> String {
    let base = match selection {
        Selection::OneFolder(name) => name.to_owned(),
        Selection::OneFile(name) => match name.rfind('.') {
            Some(dot) if dot > 0 => name.get(..dot).unwrap_or(name).to_owned(),
            _ => name.to_owned(),
        },
        Selection::Several => match pane_folder_name {
            Some(folder) if !folder.is_empty() => folder.to_owned(),
            _ => "archive".to_owned(),
        },
    };
    format!("{base}{}", format.extension())
}

/// The first free name for an archive by the Keep both rule: the number goes before the whole
/// archive ending (`2026 (1).tar.gz`, not `2026.tar (1).gz`). Other names follow
/// [`free_name`].
///
/// @param name the wanted name.
/// @param taken tells whether a name is taken in the folder (the caller compares in any letter
///   case).
/// @return the name itself when it is free, otherwise the first free numbered name.
pub fn free_archive_name(name: &str, taken: &dyn Fn(&str) -> bool) -> String {
    if !taken(name) {
        return name.to_owned();
    }
    let Some((_, length)) = ending_of(name) else {
        return free_name(name, taken);
    };
    let split = name.len() - length;
    let base = name.get(..split).unwrap_or(name);
    let ending = name.get(split..).unwrap_or("");
    let mut number: u64 = 1;
    loop {
        let candidate = format!("{base} ({number}){ending}");
        if !taken(&candidate) {
            return candidate;
        }
        number += 1;
    }
}

/// The Compress dialog's own checks of an archive name (screen 2.17), after the checks of 2.8
/// (empty, reserved, characters), which the dialog runs first: the name must end in the chosen
/// format's extension, and it must not be taken.
///
/// @param name the typed name, trimmed.
/// @param format the chosen format (`Zip` or `TarGz`).
/// @param taken tells whether a name is in the listing (the caller compares in any letter
///   case).
/// @return the red hint, or None when the name can be used.
pub fn archive_name_problem(
    name: &str,
    format: ArchiveKind,
    taken: &dyn Fn(&str) -> bool,
) -> Option<String> {
    let extension = format.extension();
    if !name.to_ascii_lowercase().ends_with(extension) {
        return Some(format!("The name must end in {extension}."));
    }
    if name.len() == extension.len() {
        return Some(format!("Type a name before {extension}."));
    }
    if taken(name) {
        return Some(format!("{name} already exists in this folder."));
    }
    None
}

/// The remote Compress dialog's check of the selected names: the server's tools read the names
/// one per line, so a name with a line break cannot be compressed there.
///
/// @param names the selected names.
/// @return the hint for the first such name, or None.
pub fn line_break_problem(names: &[String]) -> Option<String> {
    names
        .iter()
        .find(|name| name.contains(['\n', '\r']))
        .map(|name| {
            format!("{name} has a line break in its name, which the server's tools cannot take.")
        })
}

/// What a member's path in an archive allows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MemberPath {
    /// Every part is a plain name: the parts below the destination (`.` parts dropped, so
    /// `./` alone is the destination itself and gives no parts).
    Inside(Vec<String>),
    /// The path is empty, has `..`, a root, a drive (`C:`) or a `\\server`: the member is
    /// skipped with [`leaves_line`].
    Leaves,
    /// A part is a name Windows does not allow: the member fails with this sentence.
    NotAllowed(String),
}

/// Checks a member's path before it is extracted on this PC. `\` counts as a separator (some
/// Windows tools write it); one trailing separator (a folder entry) is allowed.
///
/// @param member the member's name as the archive stores it.
/// @return where it may go.
pub fn member_path(member: &str) -> MemberPath {
    let trimmed = member.trim_end_matches(['/', '\\']);
    // Empty, "/" alone, a root or a `\\server`.
    if trimmed.is_empty() || trimmed.starts_with(['/', '\\']) {
        return MemberPath::Leaves;
    }
    let mut parts = Vec::new();
    for (index, part) in trimmed.split(['/', '\\']).enumerate() {
        if part.is_empty() || part == ".." || (index == 0 && is_drive(part)) {
            return MemberPath::Leaves;
        }
        if part != "." {
            parts.push(part.to_owned());
        }
    }
    for part in &parts {
        if let Some(problem) = windows_name_problem(part) {
            return MemberPath::NotAllowed(problem);
        }
    }
    MemberPath::Inside(parts)
}

/// Tells whether the first part of a path names a drive: `C:`, `C:x` (relative to that drive).
///
/// @param part the first part.
/// @return true for a letter and a colon.
fn is_drive(part: &str) -> bool {
    let mut characters = part.chars();
    matches!(
        (characters.next(), characters.next()),
        (Some(letter), Some(':')) if letter.is_ascii_alphabetic()
    )
}

/// The Log line of a member whose path leaves the destination.
///
/// @param member the member's name.
/// @return the line.
pub fn leaves_line(member: &str) -> String {
    format!("Skipped {member}: its path leaves the destination folder.")
}

/// The Log line of a member whose folder on this PC is a link, junction or mount point.
///
/// @param member the member's name.
/// @return the line.
pub fn through_link_line(member: &str) -> String {
    format!("Skipped {member}: its folder is a link.")
}

/// The Log line of a link member.
///
/// @param member the member's name.
/// @return the line.
pub fn link_line(member: &str) -> String {
    format!("Skipped the link {member}: links in archives are not made on this PC.")
}

/// The Log line of a device or pipe member.
///
/// @param member the member's name.
/// @return the line.
pub fn not_file_line(member: &str) -> String {
    format!("Skipped {member}: not a file or folder.")
}

#[cfg(test)]
mod tests {
    use super::{
        ArchiveKind, MemberPath, Selection, archive_kind, archive_name_problem,
        default_archive_name, free_archive_name, line_break_problem, member_path, stem,
    };

    #[test]
    fn kinds_come_from_the_ending_in_any_letter_case() {
        assert_eq!(archive_kind("A.TAR.GZ"), Some(ArchiveKind::TarGz));
        assert_eq!(archive_kind("x.tgz"), Some(ArchiveKind::TarGz));
        assert_eq!(archive_kind("x.tar"), Some(ArchiveKind::Tar));
        assert_eq!(archive_kind("x.zip"), Some(ArchiveKind::Zip));
        assert_eq!(archive_kind("X.Zip"), Some(ArchiveKind::Zip));
        assert_eq!(archive_kind("x.tar.gz.bak"), None);
        assert_eq!(archive_kind("x.gz"), None);
        assert_eq!(archive_kind(".zip"), None);
    }

    #[test]
    fn stems_drop_the_whole_archive_ending() {
        assert_eq!(stem("A.TAR.GZ"), "A");
        assert_eq!(stem("site.backup.tar.gz"), "site.backup");
        assert_eq!(stem("x.tgz"), "x");
        assert_eq!(stem("x.tar"), "x");
        assert_eq!(stem("photos.zip"), "photos");
        assert_eq!(stem("x.tar.gz.bak"), "x.tar.gz.bak");
    }

    #[test]
    fn default_names_follow_the_selection() {
        let zip = ArchiveKind::Zip;
        let tar_gz = ArchiveKind::TarGz;
        assert_eq!(
            default_archive_name(Selection::OneFolder("shop"), Some("www"), tar_gz),
            "shop.tar.gz"
        );
        assert_eq!(
            default_archive_name(Selection::OneFolder("v1.2"), Some("www"), zip),
            "v1.2.zip"
        );
        assert_eq!(
            default_archive_name(Selection::OneFile("index.php"), Some("www"), zip),
            "index.zip"
        );
        assert_eq!(
            default_archive_name(Selection::OneFile(".env"), Some("www"), zip),
            ".env.zip"
        );
        assert_eq!(
            default_archive_name(Selection::OneFile("README"), Some("www"), zip),
            "README.zip"
        );
        assert_eq!(
            default_archive_name(Selection::Several, Some("2026"), zip),
            "2026.zip"
        );
        assert_eq!(
            default_archive_name(Selection::Several, None, tar_gz),
            "archive.tar.gz"
        );
    }

    #[test]
    fn free_names_number_before_the_archive_ending() {
        let taken = |name: &str| {
            ["2026.zip", "2026 (1).zip", "site.tar.gz", "notes"]
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(name))
        };
        assert_eq!(free_archive_name("2026.zip", &taken), "2026 (2).zip");
        assert_eq!(free_archive_name("SITE.tar.gz", &taken), "SITE (1).tar.gz");
        assert_eq!(free_archive_name("new.zip", &taken), "new.zip");
        assert_eq!(free_archive_name("notes", &taken), "notes (1)");
    }

    #[test]
    fn archive_names_must_end_in_the_format_and_be_free() {
        let taken = |name: &str| name.eq_ignore_ascii_case("2026.zip");
        assert_eq!(
            archive_name_problem("2026.tar.gz", ArchiveKind::Zip, &taken),
            Some("The name must end in .zip.".to_owned())
        );
        assert_eq!(
            archive_name_problem("site.zip", ArchiveKind::TarGz, &taken),
            Some("The name must end in .tar.gz.".to_owned())
        );
        assert_eq!(
            archive_name_problem("2026.ZIP", ArchiveKind::Zip, &taken),
            Some("2026.ZIP already exists in this folder.".to_owned())
        );
        assert_eq!(
            archive_name_problem(".zip", ArchiveKind::Zip, &taken),
            Some("Type a name before .zip.".to_owned())
        );
        assert_eq!(
            archive_name_problem(".TAR.GZ", ArchiveKind::TarGz, &taken),
            Some("Type a name before .tar.gz.".to_owned())
        );
        assert_eq!(
            archive_name_problem("2027.zip", ArchiveKind::Zip, &taken),
            None
        );
    }

    #[test]
    fn a_line_break_in_a_selected_name_is_named() {
        let names = vec!["a.txt".to_owned(), "two\nlines".to_owned()];
        assert_eq!(
            line_break_problem(&names),
            Some(
                "two\nlines has a line break in its name, which the server's tools cannot take."
                    .to_owned()
            )
        );
        assert_eq!(line_break_problem(&names[..1]), None);
    }

    #[test]
    fn member_paths_must_stay_inside_the_destination() {
        for leaving in [
            "../x",
            "a/../../b",
            "a/..",
            "/etc/x",
            "C:\\x",
            "C:x",
            "a:b",
            "\\\\srv\\x",
            "a\\..\\b",
            "a//b",
            "",
            "/",
        ] {
            assert_eq!(member_path(leaving), MemberPath::Leaves, "{leaving}");
        }
        assert_eq!(
            member_path("CON"),
            MemberPath::NotAllowed("The name CON is not allowed on Windows.".to_owned())
        );
        assert_eq!(
            member_path("docs/a:b"),
            MemberPath::NotAllowed("The name a:b is not allowed on Windows.".to_owned())
        );
        assert_eq!(
            member_path("site/img/a.jpg"),
            MemberPath::Inside(vec!["site".into(), "img".into(), "a.jpg".into()])
        );
        assert_eq!(
            member_path("./site\\empty/"),
            MemberPath::Inside(vec!["site".into(), "empty".into()])
        );
        assert_eq!(member_path("./"), MemberPath::Inside(Vec::new()));
        assert_eq!(
            member_path("Ảnh/ngày 1.jpg"),
            MemberPath::Inside(vec!["Ảnh".into(), "ngày 1.jpg".into()])
        );
    }
}
