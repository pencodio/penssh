//! A window whose server did not say its login folder (`realpath .` failed): the remote pane
//! still opens, but a Delete there is refused (docs/spec.md, Milestone 16, "Safety rules":
//! "Without a known home folder: Not connected."). It uses the window harness of these tests.

use super::{Window, run};
use crate::sftp::fake_server::FakeServer;
use crate::sftp::{Folder, SftpCommand, Side};
use crate::ssh::connect::Live;

#[test]
fn with_an_unknown_login_folder_a_remote_delete_is_refused_as_not_connected() {
    run(async {
        let fake = FakeServer::default();
        *fake.names.lock().unwrap() = vec!["a.txt".to_owned()];
        let mut window = Window::new();
        window.core.connected(Live {
            handles: Vec::new(),
            sftp: fake.session().await,
            listing: None,
            home: None,
        });
        assert_eq!(window.core.snapshot.remote.home, None);
        window
            .until("the start folder", |core| {
                core.snapshot.remote.listing.is_some()
            })
            .await;
        window.core.file_command(SftpCommand::Delete {
            side: Side::Remote,
            folder: Folder::from_remote_path("/srv"),
            names: vec!["a.txt".to_owned()],
        });
        let error = window
            .core
            .snapshot
            .error
            .as_ref()
            .map(|banner| banner.reason.as_str());
        assert_eq!(error, Some("Not connected."));
        assert!(!window.core.snapshot.remote.busy);
        let logs: Vec<&str> = window
            .core
            .snapshot
            .log
            .iter()
            .map(|line| line.text.as_str())
            .collect();
        assert!(
            logs.contains(&"Did not delete /srv/a.txt: Not connected."),
            "{logs:?}"
        );
        assert!(
            !logs.iter().any(|line| line.starts_with("Delete:")),
            "{logs:?}"
        );
    });
}
