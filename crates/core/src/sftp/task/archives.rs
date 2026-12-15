//! Compress and extract in the SFTP task (docs/spec.md, Milestone 12): the commands go to the
//! transfers' archive rows with what the pane listing knows (folders, sizes), and a pane is
//! listed again after a job when it still shows the job's folder.

use super::listing::{Cover, same_folder};
use super::transfers::{PaneRefresh, selection_text};
use super::watching::ROW_END_WAIT;
use super::{Core, Folder, ListKind};
use crate::entry::Entry;
use crate::sftp::Side;

impl Core {
    /// Compress: adds the row; the Log names the selection as the listing shows it.
    ///
    /// @param side the pane.
    /// @param folder the pane's folder.
    /// @param names the selected names.
    /// @param archive the new archive's name.
    pub(super) fn compress(
        &mut self,
        side: Side,
        folder: Folder,
        names: Vec<String>,
        archive: String,
    ) {
        let entries: Vec<(String, bool)> = names
            .iter()
            .map(|name| {
                let folder_entry = self
                    .listed_entry(side, &folder, name)
                    .is_some_and(Entry::opens_as_folder);
                (name.clone(), folder_entry)
            })
            .collect();
        let what = selection_text(&entries);
        self.transfers.compress(side, folder, names, archive, &what);
    }

    /// Extract here or Extract to…: adds a row per archive, with its size from the listing.
    ///
    /// @param side the pane.
    /// @param folder the folder of the archives.
    /// @param names the selected archives.
    /// @param into None for Extract here, or the folder of Extract to….
    pub(super) fn extract(
        &mut self,
        side: Side,
        folder: &Folder,
        names: Vec<String>,
        into: Option<&Folder>,
    ) {
        let archives: Vec<(String, Option<u64>)> = names
            .into_iter()
            .map(|name| {
                let size = self
                    .listed_entry(side, folder, &name)
                    .map(|entry| entry.size);
                (name, size)
            })
            .collect();
        self.transfers.extract(side, folder, archives, into);
    }

    /// An entry of the pane's listing, when the pane shows the folder.
    ///
    /// @param side the pane.
    /// @param folder the folder.
    /// @param name the entry's name.
    /// @return the entry, or None.
    pub(super) fn listed_entry(&self, side: Side, folder: &Folder, name: &str) -> Option<&Entry> {
        self.snapshot
            .pane(side)
            .listing
            .as_ref()
            .filter(|listing| listing.folder == *folder)
            .and_then(|listing| listing.entries.iter().find(|entry| entry.name == name))
    }

    /// Lists the panes again that show a folder an archive job wrote to: with the new archive
    /// selected after a compress, keeping the selection by name after an extract. The listing
    /// is quiet (no loading cover). After a queue row ended, the pane asks its quiet listing.
    pub(super) fn refresh_after_jobs(&mut self) {
        for refresh in self.transfers.take_refreshes() {
            self.refresh_pane(&refresh);
        }
    }

    /// Lists a pane again after a job or a queue row ended, when it shows one of its folders.
    /// A row's refresh asks the pane's quiet listing (Milestone 15); a download's is left to
    /// the watch when the local folder has one. A pane that shows a folder a delete removed
    /// opens the job's folder instead (Milestone 16).
    ///
    /// @param refresh the pane and its folders.
    pub(super) fn refresh_pane(&mut self, refresh: &PaneRefresh) {
        let side = refresh.side;
        let Some(shown) = self
            .snapshot
            .pane(side)
            .listing
            .as_ref()
            .map(|listing| listing.folder.clone())
        else {
            return;
        };
        if let Some(instead) = opens_instead(refresh, &shown) {
            match side {
                Side::Local => self.list_local(instead, ListKind::Back, None, Cover::Shown),
                Side::Remote if self.link.is_connected() => {
                    self.list_remote(instead, ListKind::Back, None, Cover::Shown);
                }
                Side::Remote => {}
            }
            return;
        }
        let Some(select) = listing_after(refresh, &shown) else {
            return;
        };
        if refresh.quiet {
            if !(side.is_local() && self.watching.watches()) {
                self.ask_quiet(side, ROW_END_WAIT);
            }
            return;
        }
        match side {
            Side::Local => self.list_local(shown, ListKind::Refresh, select, Cover::Quiet),
            Side::Remote if self.link.is_connected() => {
                self.list_remote(shown, ListKind::Refresh, select, Cover::Quiet);
            }
            Side::Remote => {}
        }
    }
}

/// Whether a pane is listed again after a job, and with what selected.
///
/// @param refresh what the job asks for.
/// @param shown the folder the pane shows.
/// @return None when the pane shows none of the job's folders (for a row's quiet refresh: none
///   of them nor a folder inside one); otherwise the entry to select (None keeps the selection
///   by name).
fn listing_after(refresh: &PaneRefresh, shown: &Folder) -> Option<Option<String>> {
    refresh
        .folders
        .iter()
        .any(|folder| {
            if refresh.quiet {
                within(refresh.side, folder, shown)
            } else {
                same_folder(refresh.side, folder, shown)
            }
        })
        .then(|| refresh.select.clone())
}

/// The folder a pane opens instead of listing its own again: the job's folder, when the pane
/// shows a folder the job deleted or a folder inside one.
///
/// @param refresh what the job asks for.
/// @param shown the folder the pane shows.
/// @return the folder to open, or None.
fn opens_instead(refresh: &PaneRefresh, shown: &Folder) -> Option<Folder> {
    refresh
        .gone
        .iter()
        .any(|gone| within(refresh.side, gone, shown))
        .then(|| refresh.folders.first().cloned())
        .flatten()
}

/// Tells whether a folder of a pane is another folder or inside it, at any depth.
///
/// @param side the pane.
/// @param outer the other folder.
/// @param shown the folder.
/// @return true when `shown` is `outer` or below it.
fn within(side: Side, outer: &Folder, shown: &Folder) -> bool {
    let Some(parts) = shown.parts.get(..outer.parts.len()) else {
        return false;
    };
    let top = Folder {
        drive: shown.drive.clone(),
        parts: parts.to_vec(),
    };
    same_folder(side, outer, &top)
}

#[cfg(test)]
mod tests {
    use super::{PaneRefresh, listing_after, opens_instead};
    use crate::sftp::{Folder, Side};

    #[test]
    fn a_pane_inside_a_deleted_folder_opens_the_job_folder_instead() {
        let shop = Folder::from_remote_path("/var/www/shop");
        let delete = PaneRefresh {
            side: Side::Remote,
            folders: vec![shop.clone()],
            select: None,
            quiet: false,
            gone: vec![Folder::from_remote_path("/var/www/shop/logs")],
        };
        for shown in ["/var/www/shop/logs", "/var/www/shop/logs/2026/01"] {
            assert_eq!(
                opens_instead(&delete, &Folder::from_remote_path(shown)),
                Some(shop.clone()),
                "{shown}"
            );
        }
        for shown in ["/var/www/shop", "/var/www/shop/logs-old", "/var/www"] {
            assert_eq!(
                opens_instead(&delete, &Folder::from_remote_path(shown)),
                None,
                "{shown}"
            );
        }
        assert_eq!(listing_after(&delete, &shop), Some(None));
    }

    #[test]
    fn a_pane_is_listed_again_only_when_it_shows_a_folder_of_the_job() {
        let photos = Folder::local("D:", vec!["Photos".to_owned()]);
        let compress = PaneRefresh {
            side: Side::Local,
            folders: vec![photos],
            select: Some("Holiday.zip".to_owned()),
            quiet: false,
            gone: Vec::new(),
        };
        assert_eq!(
            listing_after(&compress, &Folder::local("d:", vec!["PHOTOS".to_owned()])),
            Some(Some("Holiday.zip".to_owned())),
            "letter case does not matter on this PC"
        );
        assert_eq!(
            listing_after(&compress, &Folder::local("D:", Vec::new())),
            None
        );
        let out = Folder::from_remote_path("/srv/out");
        let extract = PaneRefresh {
            side: Side::Remote,
            folders: vec![out.clone(), Folder::from_remote_path("/srv")],
            select: None,
            quiet: false,
            gone: Vec::new(),
        };
        assert_eq!(listing_after(&extract, &out), Some(None));
        assert_eq!(
            listing_after(&extract, &Folder::from_remote_path("/srv")),
            Some(None)
        );
        assert_eq!(
            listing_after(&extract, &Folder::from_remote_path("/SRV")),
            None,
            "letter case matters on the server"
        );
    }

    #[test]
    fn a_row_that_ended_lists_its_destination_and_the_folders_inside_it() {
        let upload = PaneRefresh {
            side: Side::Remote,
            folders: vec![Folder::from_remote_path("/srv")],
            select: None,
            quiet: true,
            gone: Vec::new(),
        };
        for shown in ["/srv", "/srv/Holiday", "/srv/Holiday/2024"] {
            assert_eq!(
                listing_after(&upload, &Folder::from_remote_path(shown)),
                Some(None),
                "{shown}"
            );
        }
        for shown in ["/", "/srv2", "/SRV/Holiday", "/home/srv"] {
            assert_eq!(
                listing_after(&upload, &Folder::from_remote_path(shown)),
                None,
                "{shown}"
            );
        }
        let download = PaneRefresh {
            side: Side::Local,
            folders: vec![Folder::local("D:", vec!["Downloads".to_owned()])],
            select: None,
            quiet: true,
            gone: Vec::new(),
        };
        let inside = Folder::local("d:", vec!["DOWNLOADS".to_owned(), "Holiday".to_owned()]);
        assert_eq!(listing_after(&download, &inside), Some(None));
        assert_eq!(
            listing_after(
                &download,
                &Folder::local("E:", vec!["Downloads".to_owned()])
            ),
            None
        );
        assert_eq!(
            listing_after(&download, &Folder::local("D:", Vec::new())),
            None
        );
    }
}
