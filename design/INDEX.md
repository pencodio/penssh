# penssh design screens

One HTML file per screen, drawn at the window's minimum size (client area, without the Windows
title bar). Values come from `tokens.json`. The look is style C in
`demo/style-fluent-vs-pendevo.html` (see `docs/brief.md`, Look).

The files in `screens/` are built by `build-screens.js`. Change the script, then run
`node design/build-screens.js design/screens` from the repo root.

## Main window (900×600)

| Screen | Title | File | Drawn by |
|---|---|---|---|
| 1.1 | Hosts: profiles and ~/.ssh/config hosts, first profile selected | [`screens/1.1-main.html`](screens/1.1-main.html) | `crates/app/ui/main-window.slint` |
| 1.1b | Hosts while searching "st" | [`screens/1.1b-main-search.html`](screens/1.1b-main-search.html) | `crates/app/ui/main-window.slint` |
| 1.2 | Edit profile dialog | [`screens/1.2-profile-edit.html`](screens/1.2-profile-edit.html) | `crates/app/ui/dialogs/main-dialogs.slint` |
| 1.3 | Keys: built-in agent, two keys unlocked, one locked with a warning | [`screens/1.3-keys.html`](screens/1.3-keys.html) | `crates/app/ui/main-window.slint` |
| 1.4 | About dialog | [`screens/1.4-about.html`](screens/1.4-about.html) | `crates/app/ui/dialogs/main-dialogs.slint` |

## SFTP window (1100×640)

| Screen | Title | File | Drawn by |
|---|---|---|---|
| 2.1 | Connected, three local files selected, empty queue | [`screens/2.1-sftp.html`](screens/2.1-sftp.html) | `crates/app/ui/sftp-window.slint` |
| 2.1b | Queue tab: running, done, failed and waiting transfers | [`screens/2.1b-sftp-queue.html`](screens/2.1b-sftp-queue.html) | `crates/app/ui/sftp-window.slint` |
| 2.1c | Log tab | [`screens/2.1c-sftp-log.html`](screens/2.1c-sftp-log.html) | `crates/app/ui/sftp-window.slint` |
| 2.2 | File already exists during an upload | [`screens/2.2-file-exists.html`](screens/2.2-file-exists.html) | `crates/app/ui/dialogs/sftp-dialogs.slint` |
| 2.3 | Unknown host key on first connect | [`screens/2.3-host-key-new.html`](screens/2.3-host-key-new.html) | `crates/app/ui/dialogs/sftp-dialogs.slint` |
| 2.3b | Host key changed (Cancel is the default) | [`screens/2.3b-host-key-changed.html`](screens/2.3b-host-key-changed.html) | `crates/app/ui/dialogs/sftp-dialogs.slint` |
| 2.4 | Password prompt (the passphrase prompt has the same shape) | [`screens/2.4-password.html`](screens/2.4-password.html) | `crates/app/ui/dialogs/sftp-dialogs.slint` |
| 2.5 | Disconnected after 5 failed attempts: banner with Reconnect, remote pane dimmed, transfers paused | [`screens/2.5-disconnected.html`](screens/2.5-disconnected.html) | `crates/app/ui/sftp-window.slint` |
| 2.5b | Reconnecting by itself: attempt 2 of 5 with a countdown, Reconnect now and Stop | [`screens/2.5b-reconnecting.html`](screens/2.5b-reconnecting.html) | `crates/app/ui/sftp-window.slint` |
