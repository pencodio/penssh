//! The server's archive tools as the SFTP window knows them (docs/spec.md, Milestone 12, "Tools
//! probe" and "Menu lines"), and the texts the menus and the Compress dialog show for them: the
//! tooltips of lines that are off and the format hints. The same probe looks for `cp` and `mv`,
//! which a paste on the server uses (Milestone 13, "Server copy and move"), and for `rm`, `find`
//! and two `rm` options, which a delete on the server uses (Milestone 16, "Tools probe").
//!
//! The probe itself runs after each connection (`remote::probe`); until it answered the tools are
//! [`ArchiveTools::Unknown`].

use super::ArchiveKind;
use super::names::archive_kind;
use crate::sftp::Side;

/// The tooltip of the remote lines while the probe has not answered.
pub const CHECKING_TOOLS: &str = "Checking the server's tools…";
/// The tooltip of the remote lines on a server that refuses exec channels.
pub const NO_COMMANDS: &str = "The server does not run commands (SFTP only).";
/// The tooltip of Paste for copied server items on a server without `cp`.
pub const NO_CP: &str = "cp was not found on the server.";

/// What the server of a window has for compress and extract.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ArchiveTools {
    /// The probe has not answered yet (or the window is not connected).
    #[default]
    Unknown,
    /// The server refuses exec channels: Compress and Extract are off in the remote pane.
    NoCommands,
    /// The tools the probe found (a probe that timed out found none).
    Found(ToolSet),
}

/// The tools found on the server.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ToolSet {
    pub tar: bool,
    pub gzip: bool,
    pub zip: bool,
    pub unzip: bool,
    /// A copy on the server (a paste of copied server items).
    pub cp: bool,
    /// A move on the server whose SFTP rename failed (a paste of cut server items).
    pub mv: bool,
    /// A delete on the server with `rm -rf` (without it, deletes go over SFTP).
    pub rm: bool,
    /// The total of a delete on the server, counted before it starts.
    pub find: bool,
    /// `rm` takes `-v` (it names each entry it removes, so a delete counts them).
    pub rm_verbose: bool,
    /// `rm` takes `--one-file-system` (GNU), so a delete stays on one file system.
    pub rm_one_fs: bool,
}

impl ToolSet {
    /// Every tool, as the fixture server has them.
    ///
    /// @return the set.
    pub fn all() -> ToolSet {
        ToolSet {
            tar: true,
            gzip: true,
            zip: true,
            unzip: true,
            cp: true,
            mv: true,
            rm: true,
            find: true,
            rm_verbose: true,
            rm_one_fs: true,
        }
    }

    /// Tells whether the server can make an archive of a format.
    ///
    /// @param format `Zip` or `TarGz` (`Tar` is never made).
    /// @return true when its tools are there.
    pub fn can_make(self, format: ArchiveKind) -> bool {
        match format {
            ArchiveKind::Zip => self.zip,
            ArchiveKind::TarGz => self.tar && self.gzip,
            ArchiveKind::Tar => false,
        }
    }

    /// Why the server cannot extract an archive of a kind.
    ///
    /// @param kind the archive's kind.
    /// @return the tooltip, or None when its tools are there.
    fn extract_problem(self, kind: ArchiveKind) -> Option<&'static str> {
        match kind {
            ArchiveKind::Zip if !self.unzip => Some("unzip was not found on the server."),
            ArchiveKind::Tar if !self.tar => Some("tar was not found on the server."),
            ArchiveKind::TarGz if !(self.tar && self.gzip) => {
                Some("tar and gzip are needed on the server.")
            }
            _ => None,
        }
    }
}

impl ArchiveTools {
    /// Why the remote lines are off before the tools are known or on a server without commands.
    ///
    /// @return the tooltip, or None when the tools were found.
    fn unavailable(self) -> Option<&'static str> {
        match self {
            ArchiveTools::Unknown => Some(CHECKING_TOOLS),
            ArchiveTools::NoCommands => Some(NO_COMMANDS),
            ArchiveTools::Found(_) => None,
        }
    }

    /// Why Paste of server items is off in the remote pane (docs/spec.md, Milestone 13, "Menu
    /// lines and keys"). A cut moves by SFTP renames first, so it needs no tool until a rename
    /// fails; a copy needs `cp`.
    ///
    /// @param cut the items were cut.
    /// @return the tooltip, or None when Paste is on.
    pub fn paste_off_reason(self, cut: bool) -> Option<&'static str> {
        match self {
            ArchiveTools::NoCommands => Some(NO_COMMANDS),
            ArchiveTools::Unknown if !cut => Some(CHECKING_TOOLS),
            ArchiveTools::Found(tools) if !cut && !tools.cp => Some(NO_CP),
            _ => None,
        }
    }

    /// Tells whether the server has `mv`, for a move whose SFTP rename failed.
    ///
    /// @return true when the probe found it.
    pub fn has_mv(self) -> bool {
        matches!(self, ArchiveTools::Found(tools) if tools.mv)
    }

    /// Why Compress… is off in the remote pane.
    ///
    /// @return the tooltip, or None when the server can make at least one format.
    pub fn compress_off_reason(self) -> Option<&'static str> {
        if let Some(reason) = self.unavailable() {
            return Some(reason);
        }
        match self {
            ArchiveTools::Found(tools)
                if !tools.can_make(ArchiveKind::Zip) && !tools.can_make(ArchiveKind::TarGz) =>
            {
                Some("tar and zip were not found on the server.")
            }
            _ => None,
        }
    }

    /// Why Extract here and Extract to… are off in the remote pane for selected archives: the
    /// first archive that cannot be extracted gives the tooltip.
    ///
    /// @param names the selected names (each an archive name).
    /// @return the tooltip, or None when every archive can be extracted.
    pub fn extract_off_reason(self, names: &[String]) -> Option<&'static str> {
        if let Some(reason) = self.unavailable() {
            return Some(reason);
        }
        let ArchiveTools::Found(tools) = self else {
            return None;
        };
        names
            .iter()
            .filter_map(|name| archive_kind(name))
            .find_map(|kind| tools.extract_problem(kind))
    }

    /// Tells whether a format of the Compress dialog is off: on the server, when its tools were
    /// not found (screen 2.17b). On this PC no format is off.
    ///
    /// @param side the pane.
    /// @param format `Zip` or `TarGz`.
    /// @return true when the format cannot be chosen.
    pub fn format_off(self, side: Side, format: ArchiveKind) -> bool {
        match (side, self) {
            (Side::Local, _) => false,
            (Side::Remote, ArchiveTools::Found(tools)) => !tools.can_make(format),
            (Side::Remote, _) => true,
        }
    }

    /// The hint under the Compress dialog's format (screens 2.17, 2.17b): in the remote pane it
    /// starts with a sentence for each format whose tools are missing, then the chosen format's
    /// hint.
    ///
    /// @param side the pane.
    /// @param chosen the chosen format (`Zip` or `TarGz`).
    /// @return the hint.
    pub fn format_hint(self, side: Side, chosen: ArchiveKind) -> String {
        let hint = match (side, chosen) {
            (Side::Local, ArchiveKind::Zip) => "Windows opens .zip files by itself.",
            (Side::Local, _) => "Windows 11 opens .tar.gz files in Explorer.",
            (Side::Remote, ArchiveKind::Zip) => ".zip keeps no permissions or links.",
            (Side::Remote, _) => ".tar.gz keeps permissions and links.",
        };
        let ArchiveTools::Found(tools) = self else {
            return hint.to_owned();
        };
        if side == Side::Local {
            return hint.to_owned();
        }
        let mut parts: Vec<&str> = Vec::new();
        if !tools.can_make(ArchiveKind::Zip) {
            parts.push(".zip needs zip on the server, which was not found.");
        }
        if !tools.can_make(ArchiveKind::TarGz) {
            parts.push(".tar.gz needs tar and gzip on the server, which were not found.");
        }
        parts.push(hint);
        parts.join(" ")
    }
}

#[cfg(test)]
mod tests {
    use super::{ArchiveTools, CHECKING_TOOLS, NO_COMMANDS, NO_CP, ToolSet};
    use crate::archive::ArchiveKind;
    use crate::sftp::Side;

    /// Owned names.
    ///
    /// @param list the names.
    /// @return the names.
    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn remote_lines_are_off_until_the_tools_are_known_and_without_commands() {
        let archives = names(&["site.zip"]);
        assert_eq!(
            ArchiveTools::Unknown.compress_off_reason(),
            Some(CHECKING_TOOLS)
        );
        assert_eq!(
            ArchiveTools::Unknown.extract_off_reason(&archives),
            Some(CHECKING_TOOLS)
        );
        assert_eq!(
            ArchiveTools::NoCommands.compress_off_reason(),
            Some(NO_COMMANDS)
        );
        assert_eq!(
            ArchiveTools::NoCommands.extract_off_reason(&archives),
            Some(NO_COMMANDS)
        );
        let all = ArchiveTools::Found(ToolSet::all());
        assert_eq!(all.compress_off_reason(), None);
        assert_eq!(all.extract_off_reason(&archives), None);
    }

    #[test]
    fn paste_of_server_items_needs_commands_and_cp_for_a_copy() {
        let no_cp = ArchiveTools::Found(ToolSet {
            cp: false,
            ..ToolSet::all()
        });
        assert_eq!(no_cp.paste_off_reason(false), Some(NO_CP));
        // A cut moves by renames first.
        assert_eq!(no_cp.paste_off_reason(true), None);
        assert_eq!(
            ArchiveTools::NoCommands.paste_off_reason(true),
            Some(NO_COMMANDS)
        );
        assert_eq!(
            ArchiveTools::Unknown.paste_off_reason(false),
            Some(CHECKING_TOOLS)
        );
        assert_eq!(ArchiveTools::Unknown.paste_off_reason(true), None);
        let all = ArchiveTools::Found(ToolSet::all());
        assert_eq!(all.paste_off_reason(false), None);
        let no_mv = ArchiveTools::Found(ToolSet {
            mv: false,
            ..ToolSet::all()
        });
        assert!(!no_mv.has_mv());
        assert!(all.has_mv());
        assert!(!ArchiveTools::Unknown.has_mv());
    }

    #[test]
    fn compress_needs_tar_and_gzip_or_zip() {
        let only_tar = ArchiveTools::Found(ToolSet {
            tar: true,
            ..ToolSet::default()
        });
        assert_eq!(
            only_tar.compress_off_reason(),
            Some("tar and zip were not found on the server.")
        );
        let zip = ArchiveTools::Found(ToolSet {
            zip: true,
            ..ToolSet::default()
        });
        assert_eq!(zip.compress_off_reason(), None);
        let tar_gzip = ArchiveTools::Found(ToolSet {
            tar: true,
            gzip: true,
            ..ToolSet::default()
        });
        assert_eq!(tar_gzip.compress_off_reason(), None);
    }

    #[test]
    fn the_first_archive_that_cannot_be_extracted_gives_the_tooltip() {
        let tar_only = ArchiveTools::Found(ToolSet {
            tar: true,
            ..ToolSet::default()
        });
        assert_eq!(tar_only.extract_off_reason(&names(&["a.tar"])), None);
        assert_eq!(
            tar_only.extract_off_reason(&names(&["a.tar", "b.zip", "c.tgz"])),
            Some("unzip was not found on the server.")
        );
        assert_eq!(
            tar_only.extract_off_reason(&names(&["c.TAR.GZ", "b.zip"])),
            Some("tar and gzip are needed on the server.")
        );
        let unzip_only = ArchiveTools::Found(ToolSet {
            unzip: true,
            ..ToolSet::default()
        });
        assert_eq!(
            unzip_only.extract_off_reason(&names(&["b.zip", "a.tar"])),
            Some("tar was not found on the server.")
        );
    }

    #[test]
    fn format_hints_per_pane_and_missing_tools() {
        let all = ArchiveTools::Found(ToolSet::all());
        assert_eq!(
            all.format_hint(Side::Local, ArchiveKind::Zip),
            "Windows opens .zip files by itself."
        );
        assert_eq!(
            all.format_hint(Side::Local, ArchiveKind::TarGz),
            "Windows 11 opens .tar.gz files in Explorer."
        );
        assert_eq!(
            all.format_hint(Side::Remote, ArchiveKind::Zip),
            ".zip keeps no permissions or links."
        );
        assert_eq!(
            all.format_hint(Side::Remote, ArchiveKind::TarGz),
            ".tar.gz keeps permissions and links."
        );
        let no_zip = ArchiveTools::Found(ToolSet {
            zip: false,
            ..ToolSet::all()
        });
        // Screen 2.17b.
        assert_eq!(
            no_zip.format_hint(Side::Remote, ArchiveKind::TarGz),
            ".zip needs zip on the server, which was not found. .tar.gz keeps permissions and \
             links."
        );
        assert!(no_zip.format_off(Side::Remote, ArchiveKind::Zip));
        assert!(!no_zip.format_off(Side::Remote, ArchiveKind::TarGz));
        assert!(!no_zip.format_off(Side::Local, ArchiveKind::Zip));
        let no_gzip = ArchiveTools::Found(ToolSet {
            gzip: false,
            ..ToolSet::all()
        });
        assert_eq!(
            no_gzip.format_hint(Side::Remote, ArchiveKind::Zip),
            ".tar.gz needs tar and gzip on the server, which were not found. .zip keeps no \
             permissions or links."
        );
        // The local pane never looks at the server's tools.
        assert_eq!(
            no_zip.format_hint(Side::Local, ArchiveKind::Zip),
            "Windows opens .zip files by itself."
        );
    }
}
