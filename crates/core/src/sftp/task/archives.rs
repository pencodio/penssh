//! Compress and extract in the SFTP task (docs/spec.md, Milestone 12): the commands go to the
//! transfers' archive rows with what the pane listing knows (folders, sizes), and a pane is
//! listed again after a job when it still shows the job's folder.

use super::transfers::{PaneRefresh, selection_text};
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
    fn listed_entry(&self, side: Side, folder: &Folder, name: &str) -> Option<&Entry> {
        self.snapshot
            .pane(side.is_local())
            .listing
            .as_ref()
            .filter(|listing| listing.folder == *folder)
            .and_then(|listing| listing.entries.iter().find(|entry| entry.name == name))
    }

    /// Lists the panes again that show a folder an archive job wrote to: with the new archive
    /// selected after a compress, keeping the selection by name after an extract.
    pub(super) fn refresh_after_jobs(&mut self) {
        for refresh in self.transfers.take_refreshes() {
            let side = refresh.side;
            let Some(shown) = self
                .snapshot
                .pane(side.is_local())
                .listing
                .as_ref()
                .map(|listing| listing.folder.clone())
            else {
                continue;
            };
            let Some(select) = listing_after(&refresh, &shown) else {
                continue;
            };
            match side {
                Side::Local => self.list_local(shown, ListKind::Refresh, select),
                Side::Remote if self.link.is_connected() => {
                    self.list_remote(shown, ListKind::Refresh, select);
                }
                Side::Remote => {}
            }
        }
    }
}

/// Whether a pane is listed again after a job, and with what selected.
///
/// @param refresh what the job asks for.
/// @param shown the folder the pane shows.
/// @return None when the pane shows none of the job's folders; otherwise the entry to select
///   (None keeps the selection by name).
fn listing_after(refresh: &PaneRefresh, shown: &Folder) -> Option<Option<String>> {
    refresh
        .folders
        .iter()
        .any(|folder| same_folder(refresh.side, folder, shown))
        .then(|| refresh.select.clone())
}

/// Tells whether two folders of a pane are the same: letter case ignored on this PC.
///
/// @param side the pane.
/// @param first a folder.
/// @param second another folder.
/// @return true when they are the same folder.
fn same_folder(side: Side, first: &Folder, second: &Folder) -> bool {
    match side {
        Side::Local => first.text().to_lowercase() == second.text().to_lowercase(),
        Side::Remote => first == second,
    }
}

#[cfg(test)]
mod tests {
    use super::{PaneRefresh, listing_after};
    use crate::sftp::{Folder, Side};

    #[test]
    fn a_pane_is_listed_again_only_when_it_shows_a_folder_of_the_job() {
        let photos = Folder::local("D:", vec!["Photos".to_owned()]);
        let compress = PaneRefresh {
            side: Side::Local,
            folders: vec![photos],
            select: Some("Holiday.zip".to_owned()),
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
}
