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
| 1.2 | Edit profile dialog; Login with Key shows the profile's key file with Change…, its state and a warning (milestone 10); the Name hint gives the ssh host name (milestone 11) | [`screens/1.2-profile-edit.html`](screens/1.2-profile-edit.html) | `crates/app/src/main_window.rs`, `crates/app/src/ui/dialog.rs` |
| 1.2b | New profile after Save with a missing host, a wrong port and no key | [`screens/1.2b-profile-new-error.html`](screens/1.2b-profile-new-error.html) | `crates/app/src/main_window.rs`, `crates/app/src/ui/dialog.rs` |
| 1.2c | Delete profile confirmation (Cancel is the default) | [`screens/1.2c-profile-delete.html`](screens/1.2c-profile-delete.html) | `crates/app/src/main_window.rs`, `crates/app/src/ui/dialog.rs` |
| 1.2d | Edit profile with Login with Password and a saved password: Forget | [`screens/1.2d-profile-password.html`](screens/1.2d-profile-password.html) | `crates/app/src/main_window.rs`, `crates/app/src/ui/dialog.rs` |
| 1.2e | New profile with Login with Key and no key yet: Import key… (milestone 10); the Name hint (milestone 11) | [`screens/1.2e-profile-no-key.html`](screens/1.2e-profile-no-key.html) | `crates/app/src/main_window/hosts.rs`, `crates/app/src/ui/dialog.rs` |
| 1.2f | Edit profile with a locked .ppk key whose passphrase is saved: Forget (milestone 10); the Name hint (milestone 11) | [`screens/1.2f-profile-key-saved.html`](screens/1.2f-profile-key-saved.html) | `crates/app/src/main_window/hosts.rs`, `crates/app/src/ui/dialog.rs` |
| 1.4 | About dialog | [`screens/1.4-about.html`](screens/1.4-about.html) | `crates/app/src/main_window.rs`, `crates/app/src/ui/dialog.rs` |
| 1.4b | About after Third-party licences was clicked and THIRD-PARTY-NOTICES.html is not next to penssh.exe | [`screens/1.4b-about-no-notices.html`](screens/1.4b-about-no-notices.html) | `crates/app/src/main_window/mod.rs`, `crates/app/src/ui/dialog.rs` |
| 1.5 | Quit while SFTP windows have unfinished transfers or files open for editing (Cancel is the default) | [`screens/1.5-quit-busy.html`](screens/1.5-quit-busy.html) | `crates/app/src/main_window/quit.rs`, `crates/app/src/main_window/mod.rs`, `crates/app/src/ui/dialog.rs` |
| 1.6 | Passphrase before a terminal: Unlock and open terminal (milestone 10; replaces 1.3b) | [`screens/1.6-unlock-for-terminal.html`](screens/1.6-unlock-for-terminal.html) | `crates/app/src/main_window/keys.rs`, `crates/app/src/ui/dialog.rs` |
| 1.6b | The same after a wrong passphrase (milestone 10; replaces 1.3c) | [`screens/1.6b-unlock-wrong.html`](screens/1.6b-unlock-wrong.html) | `crates/app/src/main_window/keys.rs`, `crates/app/src/ui/dialog.rs` |
| 1.7 | Settings dialog: lock time, default terminal (milestone 10) and Other programs, not set up (milestone 11) | [`screens/1.7-settings.html`](screens/1.7-settings.html) | `crates/app/src/main_window/settings.rs`, `crates/app/src/ui/dialog.rs` |
| 1.7b | Hosts when the agent is not running: red status bar with the reason (milestone 10; replaces 1.3d) | [`screens/1.7b-main-agent-down.html`](screens/1.7b-main-agent-down.html) | `crates/app/src/main_window/mod.rs` |
| 1.7c | Settings with Other programs set up (milestone 11) | [`screens/1.7c-settings-set-up.html`](screens/1.7c-settings-set-up.html) | `crates/app/src/main_window/settings.rs`, `crates/app/src/ui/dialog.rs` |
| 1.7d | Add PenSSH's hosts to ~/.ssh/config, over Settings: the exact two lines (milestone 11) | [`screens/1.7d-add-include.html`](screens/1.7d-add-include.html) | `crates/app/src/main_window/settings.rs`, `crates/app/src/ui/dialog.rs` |
| 1.7e | Add the penssh command to PATH, over Settings, with the note about the folder of a moved PenSSH (milestone 11) | [`screens/1.7e-add-path.html`](screens/1.7e-add-path.html) | `crates/app/src/main_window/settings.rs`, `crates/app/src/ui/dialog.rs` |
| 1.7f | Settings in a build from source: the PATH row says "Not available in this build" (milestone 11) | [`screens/1.7f-settings-no-cli.html`](screens/1.7f-settings-no-cli.html) | `crates/app/src/main_window/settings.rs`, `crates/app/src/ui/dialog.rs` |
| 1.8 | Another program asks to use a profile: Program, Process, Started by, Command, Profile; Deny, Allow once, 1 hour, until PenSSH closes; Escape hides it without answering (milestone 11) | [`screens/1.8-access-key.html`](screens/1.8-access-key.html) | new `crates/app/src/main_window/access.rs`, `crates/app/src/ui/dialog.rs` |
| 1.8b | The same when the key is locked: one combined prompt with the passphrase; unsigned program, ended parent, root login with Allow once as the primary button (milestone 11) | [`screens/1.8b-access-key-locked.html`](screens/1.8b-access-key-locked.html) | new `crates/app/src/main_window/access.rs`, `crates/app/src/ui/dialog.rs` |
| 1.8c | Another program asks for a profile's password (penssh-askpass), none saved (milestone 11) | [`screens/1.8c-access-password.html`](screens/1.8c-access-password.html) | new `crates/app/src/main_window/access.rs`, `crates/app/src/ui/dialog.rs` |
| 1.8d | An allowed program needs a locked key: unlock prompt naming the program and profile (milestone 11) | [`screens/1.8d-unlock-for-program.html`](screens/1.8d-unlock-for-program.html) | `crates/app/src/main_window/unlock.rs`, `crates/app/src/ui/dialog.rs` |
| 1.8e | Access requests: two requests at once, one card each, answered on their own (milestone 11) | [`screens/1.8e-access-requests.html`](screens/1.8e-access-requests.html) | new `crates/app/src/main_window/access.rs`, `crates/app/src/ui/dialog.rs` |
| 1.8f | An allowed program needs a password that is not saved, after the server refused one (milestone 11) | [`screens/1.8f-password-for-program.html`](screens/1.8f-password-for-program.html) | new `crates/app/src/main_window/access.rs`, `crates/app/src/ui/dialog.rs` |
| 1.8g | Access prompt after the program stopped waiting; the status bar names the waiting request and offers Open once the dialog is hidden (milestone 11) | [`screens/1.8g-access-stopped-waiting.html`](screens/1.8g-access-stopped-waiting.html) | new `crates/app/src/main_window/access.rs`, `crates/app/src/main_window/mod.rs` |
| 1.9 | Program access log, with the status bar's programs part and Activity (milestone 11) | [`screens/1.9-program-access.html`](screens/1.9-program-access.html) | new `crates/app/src/main_window/access.rs`, `crates/app/src/main_window/mod.rs` |
| 1.11 | Unknown host key met by another program's ssh (milestone 11, drawn like 2.3) | [`screens/1.11-program-host-key.html`](screens/1.11-program-host-key.html) | new `crates/app/src/main_window/access.rs`, `crates/app/src/ui/dialog.rs` |
| 1.11b | Changed host key met by another program's ssh (milestone 11, drawn like 2.3b; Cancel is the default) | [`screens/1.11b-program-host-key-changed.html`](screens/1.11b-program-host-key-changed.html) | new `crates/app/src/main_window/access.rs`, `crates/app/src/ui/dialog.rs` |

## SFTP window (1100×640)

| Screen | Title | File | Drawn by |
|---|---|---|---|
| 2.1 | Connected, three local files selected, empty queue; the status sits in the bottom status bar and each pane has Open terminal here (milestone 14) | [`screens/2.1-sftp.html`](screens/2.1-sftp.html) | `crates/app/src/sftp/window.rs`, `crates/app/src/sftp/pane_view.rs` |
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
| 2.6 | Right-click on the selected files; Compress… (milestone 12); Cut, Copy, Paste (milestone 13); Open in terminal (milestone 14) | [`screens/2.6-row-menu.html`](screens/2.6-row-menu.html) | `crates/app/src/ui/menu.rs` |
| 2.6b | Right-click on empty space; Paste (milestone 13); Open in terminal (milestone 14) | [`screens/2.6b-empty-menu.html`](screens/2.6b-empty-menu.html) | `crates/app/src/ui/menu.rs` |
| 2.6c | Drive list open (other drop-down lists look the same) | [`screens/2.6c-drive-list.html`](screens/2.6c-drive-list.html) | `crates/app/src/ui/menu.rs` |
| 2.6d | Right-click on a selected server file; Compress… (milestone 12); Cut, Copy, Paste (milestone 13); Open in terminal (milestone 14) | [`screens/2.6d-remote-row-menu.html`](screens/2.6d-remote-row-menu.html) | `crates/app/src/sftp/window.rs`, `crates/app/src/ui/menu.rs` |
| 2.7 | Delete confirmation (Cancel is the default) | [`screens/2.7-delete.html`](screens/2.7-delete.html) | `crates/app/src/sftp/window.rs`, `crates/app/src/ui/dialog.rs` |
| 2.7b | Delete on the server with a folder selected: the red line "Folders are deleted with everything in them." (milestone 16) | [`screens/2.7b-delete-remote.html`](screens/2.7b-delete-remote.html) | `crates/app/src/sftp/window/dialogs.rs`, `crates/app/src/ui/dialog.rs` |
| 2.8 | Rename (New folder uses the same dialog) | [`screens/2.8-rename.html`](screens/2.8-rename.html) | `crates/app/src/sftp/window.rs`, `crates/app/src/ui/dialog.rs` |
| 2.9 | Dragging files over the other pane (also from Explorer) | [`screens/2.9-drag.html`](screens/2.9-drag.html) | `crates/app/src/sftp/pane_view.rs`, `crates/app/src/sftp/window.rs` |
| 2.10 | Closing an SFTP window with unfinished transfers or files open for editing (Cancel is the default) | [`screens/2.10-close-busy.html`](screens/2.10-close-busy.html) | `crates/app/src/sftp/transfer_dialogs.rs`, `crates/app/src/sftp/window.rs`, `crates/app/src/ui/dialog.rs` |
| 2.11 | Remote pane with the Permissions and Owner columns; right-click on a server file with Permissions… (milestone 9) | [`screens/2.11-remote-permissions.html`](screens/2.11-remote-permissions.html) | `crates/app/src/sftp/pane_view.rs`, `crates/app/src/sftp/window.rs`, `crates/app/src/ui/menu.rs` |
| 2.12 | Permissions of one server file (milestone 9) | [`screens/2.12-permissions.html`](screens/2.12-permissions.html) | `crates/app/src/sftp/permissions_dialog.rs`, `crates/app/src/ui/dialog.rs` |
| 2.12b | Permissions of several items with differing bits (dash boxes) and "Also change everything inside" (milestone 9) | [`screens/2.12b-permissions-many.html`](screens/2.12b-permissions-many.html) | `crates/app/src/sftp/permissions_dialog.rs`, `crates/app/src/ui/dialog.rs`, `crates/app/src/ui/pen.rs` |
| 2.12c | A recursive permissions change runs: the remote footer counts the items (milestone 9) | [`screens/2.12c-permissions-running.html`](screens/2.12c-permissions-running.html) | `crates/app/src/sftp/pane_view.rs` |
| 2.13 | Bookmarks list of the remote pane, open (the local pane's looks the same) (milestone 9) | [`screens/2.13-bookmarks.html`](screens/2.13-bookmarks.html) | `crates/app/src/sftp/pane_view.rs`, `crates/app/src/sftp/window.rs`, `crates/app/src/ui/menu.rs` |
| 2.15 | Keyboard in the remote pane: the local pane's selection and cursor row in grey, the remote one in blue | [`screens/2.15-inactive-pane.html`](screens/2.15-inactive-pane.html) | `crates/app/src/sftp/pane_view.rs` |
| 2.14 | Path suggestions: a path typed in the remote address bar, the list of matching folders under it with one chosen (the local pane's looks the same) | [`screens/2.14-path-suggestions.html`](screens/2.14-path-suggestions.html) | `crates/app/src/sftp/path_suggest.rs`, `crates/app/src/sftp/pane_view.rs` |
| 2.16 | Right-click on a server archive: Compress…, Extract here, Extract to… (milestone 12; the local pane's menu has the same lines) | [`screens/2.16-archive-menu.html`](screens/2.16-archive-menu.html) | `crates/app/src/sftp/window/menus.rs`, `crates/app/src/ui/menu.rs` |
| 2.17 | Compress three local files: the archive name with its stem selected, format .zip or .tar.gz (milestone 12) | [`screens/2.17-compress.html`](screens/2.17-compress.html) | new `crates/app/src/sftp/archive_dialogs.rs`, `crates/app/src/ui/dialog.rs` |
| 2.17b | Compress on the server with zip not found (.zip off) and a name that exists (milestone 12) | [`screens/2.17b-compress-remote.html`](screens/2.17b-compress-remote.html) | new `crates/app/src/sftp/archive_dialogs.rs`, `crates/app/src/ui/dialog.rs` |
| 2.18 | Extract to…: the folder field starts as the archive's name in the pane's folder (milestone 12) | [`screens/2.18-extract-to.html`](screens/2.18-extract-to.html) | new `crates/app/src/sftp/archive_dialogs.rs`, `crates/app/src/ui/dialog.rs` |
| 2.19 | Queue tab with compress and extract rows: archive icon, Cancel only, a hatched bar when the end is not known (milestone 12) | [`screens/2.19-sftp-queue-archives.html`](screens/2.19-sftp-queue-archives.html) | `crates/app/src/sftp/queue_view.rs` |
| 2.20 | Paste into a folder that already has some of the names: Keep both or Skip them, asked once (milestone 13) | [`screens/2.20-paste-exists.html`](screens/2.20-paste-exists.html) | new `crates/app/src/sftp/paste_dialog.rs`, `crates/app/src/ui/dialog.rs` |
| 2.21 | Cut rows faded in the remote pane; Queue with copy and move rows of pastes in one pane, and an upload of a cut (milestone 13) | [`screens/2.21-sftp-queue-paste.html`](screens/2.21-sftp-queue-paste.html) | `crates/app/src/sftp/pane_view/list.rs`, `crates/app/src/sftp/queue_view.rs` |
| 2.21b | Copied items waiting for a paste, shown at the left of the status bar with × to clear the clipboard (milestone 13) | [`screens/2.21b-sftp-clipboard-copied.html`](screens/2.21b-sftp-clipboard-copied.html) | `crates/app/src/sftp/window/panels.rs` |
| 2.22 | Queue tab with delete rows on the server: counted against the total, hatched over SFTP, Failed with the item, Cancelled (grey); Cancel only, no Retry (milestone 16) | [`screens/2.22-sftp-queue-delete.html`](screens/2.22-sftp-queue-delete.html) | `crates/app/src/sftp/queue_view.rs` |
