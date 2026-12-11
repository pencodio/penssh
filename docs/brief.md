# Brief: penssh, an SSH/SFTP manager for Windows (Rust + egui)

penssh is a **Windows-only SSH profile manager and two-pane SFTP client written in Rust with an
egui UI**. It manages profiles, opens terminals through Windows Terminal / PowerShell with
automatic login, and uploads fast.

It reuses parts of e-sh (github.com/Nexetry/e-sh, MIT, egui). The owner's private fork is
`github.com/trananhmanh89/e-sh` (the local copy at `E:\e-sh` was removed on 2026-12-10; clone the
fork to a temporary folder if you need to read it): read it for reference, never build penssh
from it and never change it for penssh's sake.

Start with a **UI-only prototype** (no real connections) so the user can approve the look first.

Toolkit (decided 2026-12-09): the prototype was first built in Slint, then rewritten in egui to
follow pendevo's framework (same theme, pen helpers, preview and tests). No Slint code is left.

## Project structure

Follow the approach of `E:\pendevo` (read its `CLAUDE.md`, `Cargo.toml`, `design/README.md`,
`design/tokens.json`), with the same UI toolkit, egui:

- Cargo workspace: `crates/core` (`penssh-core`: all SSH/SFTP/file/process logic, no UI) and
  `crates/app` (`penssh.exe`: UI only, reads state, sends commands). A third crate
  `crates/cli` (milestone 11) builds the `penssh` command (shipped as `cli\penssh.exe`) and
  the `SSH_ASKPASS` helper `penssh-askpass.exe`.
- UI in egui and eframe (glow renderer), pinned exactly, as in pendevo. `crates/app/src/ui/` holds
  the shared drawing code: `theme.rs` (kept in sync with `design/tokens.json`), `fonts.rs`,
  `icons.rs` (the mockups' SVG icons in `assets/icons/`), `pen.rs` (buttons, chips, inputs,
  checkboxes, segmented controls, hatching, spinner), `menu.rs` and `dialog.rs`.
- Look (chosen 2026-12-09, style C in `design/demo/style-fluent-vs-pendevo.html`): pendevo's
  colours, font (Noto Sans, shipped with the app), 1.5 px bordered buttons and 7/10 px radii, with
  Fluent's compact spacing: a toolbar instead of a page title, 12 px gutters, 22 px file rows. The
  widgets (button, input, tabs, menu, list rows) are our own in `crates/app/src/ui/`, drawn from
  the tokens. Light theme only at first.
- Each window has its own Rust files and design screens: `main_window.rs` (screens 1.x) and
  `sftp/` (`window.rs`, `pane.rs` for a pane's state, `pane_view.rs` for drawing it; screens
  2.x). Each SFTP window is a native window of its own (an egui viewport).
- Design first: one HTML mockup per screen in `design/screens/`, `design/tokens.json`,
  `design/INDEX.md`, and a preview mode (`--preview <screen> --screenshot <png>`, feature
  `design-preview`, with fixture data, `crates/app/src/dev/`) to compare the app with the
  mockup; `design/render.ps1` renders both. UI tests drive the windows with `egui_kittest`. Planned screens:
  1.1 main, 1.1b main with search, 1.2 profile edit, 1.4 about (no keys screen since milestone 10); 2.1 SFTP, 2.1b queue,
  2.1c log, 2.2 file exists, 2.3 host key, 2.4 password, 2.5 disconnected, 2.5b reconnecting.
- Planned core modules: `command.rs`, `snapshot.rs`, `engine.rs` (tokio thread), `profiles/`
  (`store.rs`, `ssh_config.rs`), `secrets.rs`, `agent/` (`keys.rs`, `pipe.rs`, `server.rs`),
  `ssh/` (`connect.rs`, `auth.rs`, `host_keys.rs`), `sftp/`, `transfer/` (`queue.rs`,
  `tar_stream.rs`, `pipelined.rs`, `conflict.rs`), `terminal.rs`, `fixtures.rs`.
- `docs/spec.md` and `docs/roadmap.md`, `rust-toolchain.toml`, `clippy.toml`, `deny.toml` like
  pendevo. CI (GitHub Actions, Windows build and tests) after the prototype.

## Prototype screens (Bitvise-style)

1. **Main window**: profile list from the app's own profile store (add / edit / delete), plus the
   hosts of `~/.ssh/config` (Host, HostName, User, Port, IdentityFile, ProxyJump; read and import
   only, never write that file, except the two lines "Add to ~/.ssh/config" puts at its top
   after the user confirms, milestone 11), with per-host actions "New terminal" and "New SFTP". No Keys
   screen (milestone 10): a key is unlocked the first time a profile uses it, and the status bar
   shows the unlocked keys and Lock all (see "Profiles, secrets and keys").
2. **SFTP window** (its own OS window, one per server): toolbar (Open terminal and the connection
   status), local pane left with an Upload button and remote pane right with a Download button,
   both with New folder, Delete and Refresh buttons and address bars,
   sortable Name/Size/Modified columns, multi-select, drag-and-drop; bottom panel with tabs
   "Queue" (progress, speed, cancel) and "Log".
3. **Terminal**: no built-in terminal. "New terminal" runs `ssh <Host>` in Windows Terminal
   (`wt.exe`), `pwsh` or Windows PowerShell (`powershell`), one window per server. A default in
   the settings, overridable per profile. Login is automatic through the built-in agent
   (`-o IdentityAgent=<pipe>`); for password hosts, later through `SSH_ASKPASS` (see below).

Also in the prototype screens (fake data, no real actions):

- SFTP panes: per-pane name filter, clickable breadcrumb plus editable path, Back/Up buttons, a drive
  list (C:, D:, …) in the local pane, show/hide hidden files, folder/file/symlink icons.
  Folders that are mount points of another drive (decided 2026-12-09) get no special display: they
  open and list like any folder, also when the path is typed in. Rust's `is_symlink()` is true for
  them, so the local listing follows them as folders. Delete removes the mount point, never the
  files of the mounted drive.
- Right-click menu on rows (Open, Upload/Download, Rename, Delete, Copy path) and on empty space
  (New folder, Refresh, Up). Delete asks for confirmation.
- Keyboard in the file list: arrows, Enter (open), Backspace (up), F2 (rename), Del (delete), F5
  (refresh), Ctrl+A.
- Queue: per-item and total progress, speed, ETA, Cancel, Retry for failed items, Clear finished.
- File-exists dialog for transfers: Overwrite, Skip, Rename, Overwrite if newer, with "apply to all".
- Host key prompt (first connect and changed key), password / key passphrase prompt, and a
  "Reconnecting, attempt n of 5" state followed by "Disconnected, Reconnect" in the SFTP window.
- Main window: search box over the host list, and a top-level menu with an About dialog (version,
  licence, e-sh credit, third-party licences).

Use fake fixture data (the user's photo folder has about 10 500 entries: fixtures should be that
big).

## Known egui limits

- Dropping files from Explorer: egui gets the hovered and dropped paths, but winit gives no pointer
  position while files hover. The pane under the pointer is found with Win32 `GetCursorPos`
  (`crates/app/src/win.rs`), turned into each window's own points with its rect and scale
  (`crates/app/src/sftp/explorer_drop.rs`), and checked against the panes' rects.
- Dragging files out to Explorer: egui cannot start an outgoing drag, so the app runs a Win32 OLE
  drag itself and always cancels the drop; PenSSH finds the Explorer or desktop folder under the
  pointer and downloads through its queue, otherwise the folder picker opens (spec "Dragging to
  Explorer"; tried and accepted by the owner on 2026-12-10). The window does not repaint during
  the drag (Windows' modal drag loop).
- Lists have no built-in multi-select: the selection lives in the pane state (`sftp/pane.rs`).
  Pressing an already selected row must not clear the selection until release, or dragging a
  selection carries only one row.
- Long lists use `ScrollArea::show_rows`, so only the visible rows of 10 500 are drawn.

## Later milestones (not in the prototype)

- SSH/SFTP with `russh` + `russh-sftp`, borrowing from e-sh (`src/proto/ssh.rs`,
  `src/proto/sftp.rs`, `src/core/connection.rs` in the fork).
- Fast upload. e-sh uploads a folder one file at a time and awaits every 64 KB write, which is
  slow over ~200 ms latency. Instead:
  - Files of at most 1 MiB, when a row has at least 50 of them, go in tar batches (built in Rust,
    idea from Faro's `src-tauri/src/transfer/tarstream.rs`, github.com/jhd3197/faro): each batch
    is uploaded whole to `~/.penssh-tmp/` and then unpacked over an SSH exec channel (changed by
    the owner in milestone 7 from one tar stream; details in docs/spec.md, "Tar batches"). Probe
    once per connection that `tar` exists; fall back to per-file SFTP.
  - Other files: several at once (default 4, configurable) with pipelined writes.
- Connection basics (e-sh has most of these):
  - Host key check on first connect and on change, in `~/.ssh/known_hosts` (see "Profiles,
    secrets and keys"). Ask the user before the app writes to `known_hosts`.
  - Auth: key (built-in agent or passphrase prompt), password, as in e-sh `ssh.rs`; secrets per
    "Profiles, secrets and keys".
  - ProxyJump chains (borrow e-sh's nested handshake) and keepalive from `ServerAliveInterval`.
  - Automatic reconnect (decided 2026-12-09): after a dropped connection, retry up to 5 times,
    waiting 2, 5, 10, 20 and 30 s. The SFTP window shows "Reconnecting, attempt n of 5" with a
    countdown, Reconnect now and Stop (screen 2.5b). After the last attempt, or on Stop, it shows
    the Disconnected banner with a manual Reconnect (screen 2.5). No retry when retrying cannot
    help: host key changed, password or key rejected; those stop at once and ask the user.
    Transfers pause while disconnected and continue after reconnecting.
  - ssh config: support `Include` and `Host *` defaults, and reload when the file changes.
- Transfer behaviour e-sh lacks:
  - Never overwrite silently (e-sh opens remote files with TRUNCATE): use the file-exists dialog.
  - Keep the modification time on upload and download (photos must keep their dates; the tar
    stream keeps it by itself).
  - A queue with a limit on parallel transfers (e-sh starts one unbounded task per command), and
    Retry for failed items.
  - Open/edit a remote file: download to a temp folder, open with the default app, upload again
    when it is saved.
  - Later (milestone 9, planned 2026-12-10): pause and resume of queue rows, resuming
    interrupted transfers (also after PenSSH was closed or crashed), permission/owner columns
    and chmod, last folder and bookmarks per host, one SSH connection shared by windows of the
    same host.
- Out of scope (e-sh has them, penssh does not): built-in terminal, tunnels, X11, pre/post
  scripts, RDP, VNC, session recording, command palette. Tunnels and the like come from the ssh
  config through `ssh.exe`.

## Profiles, secrets and keys (decided)

- **Profile store**: plain TOML in `%APPDATA%\penssh\profiles.toml` (host, port, user, key path,
  terminal, default folders…). Not encrypted: it holds no secrets, like `~/.ssh/config`.
- **Passwords and key passphrases**: only in Windows Credential Manager (DPAPI), written, read and
  deleted by the app itself (`CredWriteW` / `CredReadW` / `CredDeleteW`), target name
  `penssh/<profile-id>`. Saved only when the user ticks "Remember" and the login succeeded; asked
  again and replaced when rejected; deleted with the profile or by "Forget password". Never in the
  TOML, logs, the Log tab, command lines or environment variables. No master password.
- **Private keys** (milestone 11): Import key… copies the private key file, unchanged, into
  `%APPDATA%\penssh\keys\`, encrypted with DPAPI for the Windows account; profiles name the
  stored key (profiles from before keep a path until imported). Export… writes it back out.
  The app never converts key files. Public keys are written to `%LOCALAPPDATA%\penssh\public\`
  for `ssh.exe`. DPAPI keeps the copy from other Windows accounts and other PCs, not from
  programs running as the same user.
  `.ppk` (PPK v2 and v3, with passphrase) is read directly (russh 0.62 → `ssh-key` `from_ppk`), so
  no OpenSSH copy is needed. Warn about keys without a passphrase and key files with loose ACLs.
  No agent forwarding.
- **Built-in agent, keys in RAM only** (instead of Windows ssh-agent, which keeps keys in the
  registry across reboots, and instead of Pageant: the installed one is 0.69, too old for
  ssh.exe and PPK v3):
  - A key is unlocked the first time a profile uses it: the app reads the key file, asks for the
    passphrase, keeps the decrypted key in its memory; Lock all, a timeout and closing the app
    wipe it (`zeroize`).
  - Served on a named pipe `\\.\pipe\penssh-agent-<user>` with russh's `agent::server::serve`.
    The pipe gets an explicit security descriptor that allows only the current user (the default
    pipe DACL lets Everyone read).
  - Terminals get `-o IdentityAgent=<pipe>` on the ssh command line (not `SSH_AUTH_SOCK`,
    which Windows Terminal tabs may not inherit), with a pipe of their own made at each start
    (milestone 11); SFTP windows use the key in memory directly.
  - Other programs (milestone 11) reach the agent through `\\.\pipe\penssh-agent-<user>`,
    named in the generated `%LOCALAPPDATA%\penssh\ssh_config` (which `~/.ssh/config` may
    Include) and used by `penssh ssh`. PenSSH asks the user before a program uses a profile.
    Only Windows OpenSSH can use the pipe (Git's MSYS ssh cannot).
  - No Keys screen; the status bar shows the unlocked keys and Lock all.
  - Later: a "Rotate key" helper (add the new public key to the servers, test, remove the old one
    from `authorized_keys`).
- **Host keys**: `~/.ssh/known_hosts` through russh's `check_known_hosts_path` /
  `learn_known_hosts_path`, shared with `ssh.exe`.
- Other leak points: temp files of "open remote file" live in `%LOCALAPPDATA%\penssh\temp` and
  are deleted on close; profile export never includes secrets; the `SSH_ASKPASS` helper passes
  passwords through a pipe, never on a command line.

## What is reused and what is not

- From e-sh (about 1 000–1 500 of its 18 500 lines): in `ssh.rs`, connect, ProxyJump chain,
  authenticate (password / key / agent), host key check; in `sftp.rs`, the `SftpCommand` /
  `SftpEvent` shape, listing, mkdir, rename, recursive delete, realpath, cancel (the 64 KB
  upload/download loops are replaced); in `connection.rs`, host, port, user, auth, jump chain,
  keepalive. Read `ui/sftp_tab.rs` for behaviour only; penssh's egui UI is written anew.
- Not taken: RDP, VNC, built-in terminal and PTY, tunnels, X11, scripts, recording, updater,
  `age` secrets, command palette, e-sh's egui fonts, theme and widgets, and crates penssh does not
  need (egui_dock, alacritty_terminal, portable-pty, des, image, age, nucleo-matcher, reqwest,
  semver, zip, flate2, arboard).
- External programs the app runs (not ours): `ssh.exe` (Windows OpenSSH), `wt.exe` / `pwsh` /
  `powershell`; on the server, the `sftp` subsystem and `tar`/`mkdir` for the tar stream. No PuTTY
  or Pageant.
- Libraries compiled in (not ours): egui, eframe and egui_extras (MIT or Apache-2.0), russh, russh-sftp, ssh-key and the
  RustCrypto crates under them, tokio, tar, rfd (folder picker), windows-sys, serde/toml,
  directories, anyhow/thiserror, tracing, uuid, zeroize. Their licences ship with the app.

## Licence and credit (decided)

- penssh is public and MIT (`LICENSE`, copyright trananhmanh89).
- egui, eframe and egui_extras are MIT or Apache-2.0: their notices ship with the other crates'
  licences; no badge or About widget is needed.
- e-sh code: MIT allows reuse in a new repository on one condition, keeping e-sh's notice.
  - `LICENSES/e-sh-MIT.txt` is e-sh's LICENSE word for word ("Copyright (c) 2026 Nexetry").
  - Every file that borrows e-sh code starts with:
    `// Based on e-sh (https://github.com/Nexetry/e-sh), Copyright (c) 2026 Nexetry, MIT License.`
  - README credits e-sh; the About dialog does too.
- Ship the notices with releases (About box or install folder), together with the crates'
  licences, generated with `cargo-about`; check licences with `cargo deny check`.
- Never use the name "e-sh" or its branding.

## Environment

- Rust lives in `E:\BuildTools\Rust` (`CARGO_HOME`, `RUSTUP_HOME`). Run cargo from **PowerShell**:
  in Git Bash `cargo` resolves to a broken rustup shim. `rust-toolchain.toml` pins
  1.100.1-x86_64-pc-windows-msvc.
- Test servers are in `~/.ssh/config` (`cayhost`, `cayhost-buondua`, `storage2`, `buondua-i2`,
  key `~/.ssh/servers_rsa`). Use `cayhost-buondua` and its `~/tmp` folder for upload tests, never
  site folders.
- Git: local repo identity trananhmanh89 with the GitHub no-reply email
  `20571336+trananhmanh89@users.noreply.github.com` (the repo will be public). No remote yet: the
  user creates `trananhmanh89/penssh` on GitHub first.
