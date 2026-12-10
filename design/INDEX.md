# penssh design screens

One HTML file per screen, drawn at the window's minimum size (client area, without the Windows
title bar). Values come from `tokens.json`. The look is style C in
`demo/style-fluent-vs-pendevo.html` (see `docs/brief.md`, Look).

The files in `screens/` are built by `build-screens.js`. Change the script, then run
`node design/build-screens.js design/screens` from the repo root.

## Main window (900×600)

| Screen | Title | File | Drawn by |
|---|---|---|---|
| 1.1 | Hosts: profiles and ~/.ssh/config hosts, first profile selected; full width, gear button for Settings, Open ~/.ssh/config on the config card, status bar with the unlocked keys and Lock all (no sidebar since milestone 10) | [`screens/1.1-main.html`](screens/1.1-main.html) | `crates/app/src/main_window.rs` |
| 1.1b | Hosts while searching "st" | [`screens/1.1b-main-search.html`](screens/1.1b-main-search.html) | `crates/app/src/main_window.rs` |
| 1.1c | Hosts with an error banner (terminal not started, profiles.toml or ~/.ssh/config error) | [`screens/1.1c-main-error.html`](screens/1.1c-main-error.html) | `crates/app/src/main_window.rs` |
| 1.1d | Hosts with the error banner for a missing ssh.exe and its Install OpenSSH Client button | [`screens/1.1d-main-ssh-missing.html`](screens/1.1d-main-ssh-missing.html) | `crates/app/src/main_window.rs` |
| 1.1e | Hosts while OpenSSH Client installs (spinner, "Installing…") | [`screens/1.1e-main-ssh-installing.html`](screens/1.1e-main-ssh-installing.html) | `crates/app/src/main_window.rs` |
| 1.1f | Hosts after the OpenSSH install failed ("Try again") | [`screens/1.1f-main-ssh-failed.html`](screens/1.1f-main-ssh-failed.html) | `crates/app/src/main_window.rs` |
| 1.1g | Hosts after the OpenSSH install worked (green note, 5 s) | [`screens/1.1g-main-ssh-installed.html`](screens/1.1g-main-ssh-installed.html) | `crates/app/src/main_window.rs` |
| 1.1h | Hosts at start when transfers of an earlier run did not finish: one Open button per host (milestone 9) | [`screens/1.1h-main-unfinished.html`](screens/1.1h-main-unfinished.html) | `crates/app/src/main_window/hosts.rs` |
| 1.2 | Edit profile dialog; Login with Key shows the profile's key file with Change…, its state and a warning (milestone 10) | [`screens/1.2-profile-edit.html`](screens/1.2-profile-edit.html) | `crates/app/src/main_window.rs`, `crates/app/src/ui/dialog.rs` |
| 1.2b | New profile after Save with a missing host, a wrong port and no key | [`screens/1.2b-profile-new-error.html`](screens/1.2b-profile-new-error.html) | `crates/app/src/main_window.rs`, `crates/app/src/ui/dialog.rs` |
| 1.2c | Delete profile confirmation (Cancel is the default) | [`screens/1.2c-profile-delete.html`](screens/1.2c-profile-delete.html) | `crates/app/src/main_window.rs`, `crates/app/src/ui/dialog.rs` |
| 1.2d | Edit profile with Login with Password and a saved password: Forget | [`screens/1.2d-profile-password.html`](screens/1.2d-profile-password.html) | `crates/app/src/main_window.rs`, `crates/app/src/ui/dialog.rs` |
| 1.2e | New profile with Login with Key and no key yet: Import key… (milestone 10) | [`screens/1.2e-profile-no-key.html`](screens/1.2e-profile-no-key.html) | `crates/app/src/main_window/hosts.rs`, `crates/app/src/ui/dialog.rs` |
| 1.2f | Edit profile with a locked .ppk key whose passphrase is saved: Forget (milestone 10) | [`screens/1.2f-profile-key-saved.html`](screens/1.2f-profile-key-saved.html) | `crates/app/src/main_window/hosts.rs`, `crates/app/src/ui/dialog.rs` |
| 1.6 | Passphrase before a terminal: Unlock and open terminal (milestone 10; replaces 1.3b) | [`screens/1.6-unlock-for-terminal.html`](screens/1.6-unlock-for-terminal.html) | `crates/app/src/main_window/keys.rs`, `crates/app/src/ui/dialog.rs` |
| 1.6b | The same after a wrong passphrase (milestone 10; replaces 1.3c) | [`screens/1.6b-unlock-wrong.html`](screens/1.6b-unlock-wrong.html) | `crates/app/src/main_window/keys.rs`, `crates/app/src/ui/dialog.rs` |
| 1.7 | Settings dialog: lock time of unlocked keys and default terminal (milestone 10) | [`screens/1.7-settings.html`](screens/1.7-settings.html) | `crates/app/src/main_window/settings.rs`, `crates/app/src/ui/dialog.rs` |
| 1.7b | Hosts when the agent is not running: red status bar with the reason (milestone 10; replaces 1.3d) | [`screens/1.7b-main-agent-down.html`](screens/1.7b-main-agent-down.html) | `crates/app/src/main_window/mod.rs` |
| 1.4 | About dialog | [`screens/1.4-about.html`](screens/1.4-about.html) | `crates/app/src/main_window.rs`, `crates/app/src/ui/dialog.rs` |
| 1.4b | About after Third-party licences was clicked and THIRD-PARTY-NOTICES.html is not next to penssh.exe | [`screens/1.4b-about-no-notices.html`](screens/1.4b-about-no-notices.html) | `crates/app/src/main_window/mod.rs`, `crates/app/src/ui/dialog.rs` |
| 1.5 | Quit while SFTP windows have unfinished transfers or files open for editing (Cancel is the default) | [`screens/1.5-quit-busy.html`](screens/1.5-quit-busy.html) | `crates/app/src/main_window/quit.rs`, `crates/app/src/main_window/mod.rs`, `crates/app/src/ui/dialog.rs` |

## SFTP window (1100×640)

| Screen | Title | File | Drawn by |
|---|---|---|---|
| 2.1 | Connected, three local files selected, empty queue | [`screens/2.1-sftp.html`](screens/2.1-sftp.html) | `crates/app/src/sftp/window.rs`, `crates/app/src/sftp/pane_view.rs` |
| 2.1b | Queue tab: running, done, failed and waiting transfers | [`screens/2.1b-sftp-queue.html`](screens/2.1b-sftp-queue.html) | `crates/app/src/sftp/queue_view.rs`, `crates/app/src/sftp/window.rs` |
| 2.1c | Log tab | [`screens/2.1c-sftp-log.html`](screens/2.1c-sftp-log.html) | `crates/app/src/sftp/window.rs`, `crates/app/src/sftp/pane_view.rs` |
| 2.1d | First connection failed: banner with the reason and Retry, remote pane empty | [`screens/2.1d-connect-failed.html`](screens/2.1d-connect-failed.html) | `crates/app/src/sftp/window.rs`, `crates/app/src/sftp/pane_view.rs` |
| 2.1e | A file operation failed: red banner with the reason and an x | [`screens/2.1e-operation-error.html`](screens/2.1e-operation-error.html) | `crates/app/src/sftp/window.rs` |
| 2.1f | Queue tab with a remote file open for editing, a download, files sent as one tar stream and a folder being checked | [`screens/2.1f-sftp-queue-edit.html`](screens/2.1f-sftp-queue-edit.html) | `crates/app/src/sftp/window.rs`, `crates/app/src/sftp/queue_view.rs` |
| 2.1g | Queue tab with rows paused by the user, a file resumed where it stopped, Pause all (milestone 9) | [`screens/2.1g-sftp-queue-paused.html`](screens/2.1g-sftp-queue-paused.html) | `crates/app/src/sftp/queue_view.rs` |
| 2.1h | SFTP window opened with unfinished transfers from an earlier run: rows paused, banner with Resume all and Discard (milestone 9) | [`screens/2.1h-sftp-restored.html`](screens/2.1h-sftp-restored.html) | `crates/app/src/sftp/window.rs`, `crates/app/src/sftp/queue_view.rs` |
| 2.2 | File already exists during an upload (a download has the same shape) | [`screens/2.2-file-exists.html`](screens/2.2-file-exists.html) | `crates/app/src/sftp/transfer_dialogs.rs`, `crates/app/src/ui/dialog.rs` |
| 2.2b | A save of an edited file when the file changed on the server (Keep both is the default) | [`screens/2.2b-edit-changed.html`](screens/2.2b-edit-changed.html) | `crates/app/src/sftp/transfer_dialogs.rs`, `crates/app/src/ui/dialog.rs` |
| 2.3 | Unknown host key on first connect | [`screens/2.3-host-key-new.html`](screens/2.3-host-key-new.html) | `crates/app/src/sftp/window.rs`, `crates/app/src/ui/dialog.rs` |
| 2.3b | Host key changed (Cancel is the default) | [`screens/2.3b-host-key-changed.html`](screens/2.3b-host-key-changed.html) | `crates/app/src/sftp/window.rs`, `crates/app/src/ui/dialog.rs` |
| 2.4 | Password prompt (the passphrase prompt has the same shape) | [`screens/2.4-password.html`](screens/2.4-password.html) | `crates/app/src/sftp/window.rs`, `crates/app/src/ui/dialog.rs` |
| 2.5 | Disconnected after 5 failed attempts: banner with Reconnect, remote pane dimmed, transfers paused | [`screens/2.5-disconnected.html`](screens/2.5-disconnected.html) | `crates/app/src/sftp/window.rs`, `crates/app/src/sftp/pane_view.rs` |
| 2.5b | Reconnecting by itself: attempt 2 of 5 with a countdown, Reconnect now and Stop | [`screens/2.5b-reconnecting.html`](screens/2.5b-reconnecting.html) | `crates/app/src/sftp/window.rs`, `crates/app/src/sftp/pane_view.rs` |
| 2.6 | Right-click on the selected files | [`screens/2.6-row-menu.html`](screens/2.6-row-menu.html) | `crates/app/src/ui/menu.rs` |
| 2.6b | Right-click on empty space | [`screens/2.6b-empty-menu.html`](screens/2.6b-empty-menu.html) | `crates/app/src/ui/menu.rs` |
| 2.6c | Drive list open (other drop-down lists look the same) | [`screens/2.6c-drive-list.html`](screens/2.6c-drive-list.html) | `crates/app/src/ui/menu.rs` |
| 2.6d | Right-click on a selected server file | [`screens/2.6d-remote-row-menu.html`](screens/2.6d-remote-row-menu.html) | `crates/app/src/sftp/window.rs`, `crates/app/src/ui/menu.rs` |
| 2.7 | Delete confirmation (Cancel is the default) | [`screens/2.7-delete.html`](screens/2.7-delete.html) | `crates/app/src/sftp/window.rs`, `crates/app/src/ui/dialog.rs` |
| 2.8 | Rename (New folder uses the same dialog) | [`screens/2.8-rename.html`](screens/2.8-rename.html) | `crates/app/src/sftp/window.rs`, `crates/app/src/ui/dialog.rs` |
| 2.9 | Dragging files over the other pane (also from Explorer) | [`screens/2.9-drag.html`](screens/2.9-drag.html) | `crates/app/src/sftp/pane_view.rs`, `crates/app/src/sftp/window.rs` |
| 2.10 | Closing an SFTP window with unfinished transfers or files open for editing (Cancel is the default) | [`screens/2.10-close-busy.html`](screens/2.10-close-busy.html) | `crates/app/src/sftp/transfer_dialogs.rs`, `crates/app/src/sftp/window.rs`, `crates/app/src/ui/dialog.rs` |
| 2.11 | Remote pane with the Permissions and Owner columns; right-click on a server file with Permissions… (milestone 9) | [`screens/2.11-remote-permissions.html`](screens/2.11-remote-permissions.html) | `crates/app/src/sftp/pane_view.rs`, `crates/app/src/sftp/window.rs`, `crates/app/src/ui/menu.rs` |
| 2.12 | Permissions of one server file (milestone 9) | [`screens/2.12-permissions.html`](screens/2.12-permissions.html) | `crates/app/src/sftp/permissions_dialog.rs`, `crates/app/src/ui/dialog.rs` |
| 2.12b | Permissions of several items with differing bits (dash boxes) and "Also change everything inside" (milestone 9) | [`screens/2.12b-permissions-many.html`](screens/2.12b-permissions-many.html) | `crates/app/src/sftp/permissions_dialog.rs`, `crates/app/src/ui/dialog.rs`, `crates/app/src/ui/pen.rs` |
| 2.12c | A recursive permissions change runs: the remote footer counts the items (milestone 9) | [`screens/2.12c-permissions-running.html`](screens/2.12c-permissions-running.html) | `crates/app/src/sftp/pane_view.rs` |
| 2.13 | Bookmarks list of the remote pane, open (the local pane's looks the same) (milestone 9) | [`screens/2.13-bookmarks.html`](screens/2.13-bookmarks.html) | `crates/app/src/sftp/pane_view.rs`, `crates/app/src/sftp/window.rs`, `crates/app/src/ui/menu.rs` |
