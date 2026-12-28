# penssh spec

The detailed behaviour of each screen and feature, written as each milestone is planned
(`docs/roadmap.md`). Where this file says nothing, `docs/brief.md` is the source of truth.

## Milestone 4: profiles and terminals

The main window's Hosts page shows real data: the app's own profiles and the hosts of
`~/.ssh/config`. "Terminal" opens `ssh` in a terminal window. SFTP windows, the Keys page and the
agent card still show fixture data (milestones 5 and 6).

### Profile store

- File: `%APPDATA%\penssh\profiles.toml`. The folder is created on the first save. No file means
  no profiles.
- One `[[profile]]` table per profile, in the order they are shown:

  ```toml
  [[profile]]
  id = "4f1c9a7d03b2e856"          # made by PenSSH, never shown; later the Credential Manager target
  name = "web-01"
  host = "web-01.example.com"
  port = 22
  user = "deploy"                  # may be empty: ssh then uses the Windows user name
  login = "key"                    # key | password | agent
  key_file = "~/.ssh/servers_ed25519"
  proxy_jump = ""
  remote_folder = "/var/www/shop"
  ```

- Missing optional fields take their defaults (port 22, login agent, empty texts, the default
  terminal). Unknown fields are ignored.
- Saving writes `profiles.toml.tmp` next to it and renames it over the old file, so a crash never
  leaves half a file. The file holds no secrets.
- If the file cannot be read or parsed, the Hosts page shows the error banner (screen 1.1c) with
  the file's error, the profile list is empty, and Save / Import / Delete refuse to write (they
  show the same banner), so a broken file is never overwritten.
- When the file's modified time changes (checked every second, like `~/.ssh/config`), it is
  read again, so a file fixed or changed by hand shows up without a restart.

### Edit profile and New profile (screens 1.2, 1.2b, 1.2c)

- "New profile" (toolbar or File menu) opens the dialog titled "New profile" with port 22, login
  Key and the default terminal; it has no Delete button. "…" on a profile row opens "Edit profile"
  with that profile.
- Save checks the fields; with any error nothing is saved, the fields with errors get a red frame
  and the messages show under their row (screen 1.2b):
  - Name: required, at most 64 characters, unique among profiles (any case).
    "Enter a name." / "Another profile is called <name>."
  - Host: required, only letters, digits and `. - _ : [ ] %`, not starting with `-`.
    "Enter a host name or address." / "The host has characters ssh does not accept."
  - Port: a number from 1 to 65535. "The port is a number from 1 to 65535."
  - User: optional, only letters, digits and `. - _ \ $`, not starting with `-`.
    "The user name has characters ssh does not accept."
  - Key file: required when Login with is Key; `~` means the Windows user folder; the file must
    exist. "Choose a key file." / "No file at <path>."
  - ProxyJump: optional; comma-separated `[user@]host[:port]` hops or `~/.ssh/config` names, with
    the same characters as Host plus `@` and `,`. "ProxyJump has characters ssh does not accept."
  - Remote folder: optional; starts with `/` or `~`. "The remote folder starts with / or ~."
- Browse… opens the Windows file picker (all files, starting in `~/.ssh`).
- Delete profile opens the confirmation (screen 1.2c). Cancel (the default, also Escape) goes back
  to Edit profile; Delete removes the profile and closes both dialogs.
- Cancel or Escape closes the dialog without saving.

### Hosts from `~/.ssh/config`

- File: `%USERPROFILE%\.ssh\config`. PenSSH reads it and never writes it. No file: the card shows
  the empty state "No ~/.ssh/config file."
- Read like OpenSSH: keywords in any case, `Keyword value` or `Keyword=value`, `#` comments,
  double-quoted values. `Include` is followed (paths relative to `~/.ssh`, `*` and `?` in the file
  name, at most 16 levels); `Match` blocks are skipped.
- Each name on a `Host` line without `*`, `?` or `!` is one host, in file order, each name once.
- A host's values come from every `Host` block that matches it, first value wins, as in OpenSSH
  (so `Host *` blocks give defaults). Used: HostName (`%h` is the name), User, Port,
  IdentityFile (the first one), ProxyJump.
- The Login column shows the key file name, else "via <first ProxyJump hop>", else "Default".
- Read again by itself, every second, when the modified time of the file or an included file
  changes, or a file appears in or leaves the folder of an `Include` with `*` or `?`. There is
  no Reload button.
- A file that cannot be read shows the error banner; the hosts read before stay listed.

### Import

"Import" on a config host adds a profile: name, host (HostName, else the name), port, user and
ProxyJump from the config; Login with Key and the first IdentityFile when there is one, else Agent;
the default terminal. When the name is taken, " (2)", " (3)"… is added. The new profile is
selected and saved at once.

### Terminals

- Terminal kinds: Windows Terminal (`wt.exe`), PowerShell 7 (`pwsh.exe`) and Windows PowerShell
  (`powershell.exe`). The default terminal is the first one found on `PATH` in that order;
  Windows PowerShell is always there. A Settings page to choose it comes later.
- "Terminal" on a profile runs, in the profile's terminal:
  `ssh [-p <port>] [-i <key> -o IdentitiesOnly=yes] [-o PreferredAuthentications=password,keyboard-interactive] [-J <jump>] [<user>@]<host>`
  (`-i` for Key, the password option for Password, neither for Agent).
- "Terminal" on a config host runs `ssh <name>` in the default terminal; ssh reads the config.
- Windows Terminal: `wt.exe new-tab --title <name> ssh …` (opens in a Windows Terminal window).
  PowerShell: a new console window running `pwsh -NoLogo -NoExit -Command` with the window title
  set to the profile name and `& ssh …`; the window stays open after ssh ends, so errors stay
  readable.
- Command lines never hold a password, passphrase or key. Arguments are quoted for the program
  that reads them; the field checks above keep `;`, quotes and spaces out of host, user and
  ProxyJump.
- If the program cannot start, the error banner says which terminal and why (screen 1.1c).
- **ssh.exe missing** (added 2026-12-10, owner request): OpenSSH Client is an optional Windows
  feature and can be missing (Windows 10 before 1809, removed by the user or a policy, older
  Windows Server). Before opening a terminal, core looks for `ssh.exe` the way the terminal
  will: on `PATH`, then `%SystemRoot%\System32\OpenSSH\ssh.exe`. When it is not found, no
  terminal opens and the error banner (a new state of 1.1c, mockup "1.1d ssh missing") says:
  bold "ssh.exe was not found." then "Terminals need the OpenSSH Client of Windows. Install it in
  Settings > System > Optional features > Add a feature > OpenSSH Client, or run in an admin
  PowerShell: Add-WindowsCapability -Online -Name OpenSSH.Client~~~~0.0.1.0. SFTP windows work
  without it." The look-up runs each time (a user may install it while PenSSH runs), off the UI
  thread, and skips empty or relative `PATH` entries. When `ssh.exe` is found only in
  `System32\OpenSSH` (not on `PATH`), the terminal command uses its full path instead of `ssh`.
  System32 comes from `GetSystemDirectoryW`, never from `%SystemRoot%` alone. SFTP windows never need `ssh.exe`. The user guide has a short "Installing OpenSSH
  Client" section.
- **Check at start** (owner request, 2026-12-10): core also looks for `ssh.exe` when PenSSH
  starts (off the UI thread). When it is missing, the Hosts page shows the same banner at once,
  with a button **Install OpenSSH Client**. The x hides it until the next start (opening a
  terminal still shows it again).
- **Install button**: core starts `%SystemRoot%\System32\dism.exe` elevated (`ShellExecuteExW`
  with the `runas` verb, so Windows shows its UAC prompt) with
  `/Online /Add-Capability /CapabilityName:OpenSSH.Client~~~~0.0.1.0`, in a **visible** console
  window so the user sees what runs (owner decision 2026-12-10: no hidden window and no
  PowerShell, so antivirus heuristics have less to object to), and waits for it. While it runs the button reads "Installing…" (off) with a spinner; the banner text stays.
  Then core looks for `ssh.exe` again: found → the banner closes and a green note "OpenSSH
  Client is installed." shows in its place for 5 s; still missing → the banner says bold "OpenSSH
  Client could not be installed." with the reason (UAC declined: "Windows did not give
  permission."; exit code not 0: "Windows could not add the feature (it may need Windows Update
  or be blocked by your organisation)."), then the manual steps from above, and the button
  becomes "Try again". The install can take a minute or more; PenSSH stays usable. Mockups:
  1.1d (banner with the button), 1.1e (installing), 1.1f (failed).

### Error banner (screen 1.1c)

One banner above the cards on the Hosts page, red, with a bold first sentence and the detail. A
new error replaces the old one. The x closes it.

## Milestone 5: keys and the built-in agent

The Keys page, the agent card in the sidebar and terminals use real keys. PenSSH runs its own
SSH agent on a named pipe; unlocked keys live only in PenSSH's memory. Passphrases can be kept
in Windows Credential Manager. Passwords (and "Forget password") come with the SFTP login in
milestone 6, using the same Credential Manager code.

### Decisions

- **Own agent server, not `russh::keys::agent::server::serve`.** That function keeps its own key
  list inside and lets any program on the pipe add, remove or lock keys (`ssh-add`). PenSSH
  needs the key list shared with its UI and a pipe that can only list keys and sign. So
  `crates/core/src/agent/` has a small server for the agent protocol: it answers
  `SSH_AGENTC_REQUEST_IDENTITIES` (11) and `SSH_AGENTC_SIGN_REQUEST` (13, with the
  `rsa-sha2-256` / `rsa-sha2-512` flags) and returns `SSH_AGENT_FAILURE` (5) for everything
  else, including add, remove, lock and extensions. Frames over 256 KiB close the connection.
- **Crates**: `russh` 0.62 with `default-features = false, features = ["ring", "rsa",
  "flate2"]` (no aws-lc-rs: it needs CMake and NASM to build on Windows), its `ssh-key` for key
  files (OpenSSH and PPK v2/v3) and signing, `tokio` for the pipe, `zeroize` for passphrases.
  Check the crates' licences with `cargo deny check`.
- **Keys reach terminals through `-o IdentityAgent=<pipe>`** on the ssh command line, not
  through `SSH_AUTH_SOCK`: Windows Terminal starts new tabs with its own environment, so a
  variable set by PenSSH may not reach them. The value must survive ssh's own argument parsing
  (it treats `\` as an escape); check the exact spelling with `ssh -G` and a real login. The
  option is added for profiles and config hosts alike while the agent runs. The pipe name is not
  a secret.
- One engine thread in core with a tokio runtime runs the pipe server. The UI reads the key
  list and agent state from a shared snapshot and sends commands (unlock, lock, remove); it never
  blocks on the pipe.

### The pipe

- Name: `\\.\pipe\penssh-agent-<Windows user name>`.
- Created with an explicit security descriptor that gives access to the current user only (the
  default lets Everyone read), and as the first instance, so a second PenSSH cannot take it over.
- If the pipe cannot be created (another PenSSH runs, or an error), the agent card says
  "Agent not running", the Keys page note gives the reason, and terminals get no
  `IdentityAgent` option.
- A client that fails to connect costs only its pipe instance: a new one listens and the pipe
  goes on. A new instance that Windows refuses is tried again, 6 times with a wait from 50 ms
  that doubles. A pipe that still gets no instance has stopped for good (Milestone 11's two
  pipes, the pipe for other programs and the terminals' pipe, stop on their own):
  - one pipe stopped, the other still serves: the agent keeps running and the main window's
    error banner ("The key agent reported a problem.") names it: "The agent pipe for other
    programs stopped working: <error>. PenSSH's own terminals still use the agent." or "The
    agent pipe of PenSSH's terminals stopped working: <error>. New terminals ask for
    passphrases; other programs still use the agent." (new terminals then get no
    `IdentityAgent` option);
  - both stopped: "Agent not running" with the reason "Both agent pipes stopped working:
    <error>".

### Key list (`%APPDATA%\penssh\keys.toml`)

- The paths of the keys on the Keys page and the lock time, nothing secret:

  ```toml
  lock_after = "1h"          # 15m | 1h | 4h | never
  [[key]]
  path = "~/.ssh/servers_ed25519"
  ```

- Written like `profiles.toml` (temporary file, then rename; never over a file that could not
  be read). A missing file is an empty list with a lock time of 1 hour.
- For each key the page shows: file name, type chip ("ED25519", "RSA 3072", "RSA 4096 · PPK v3",
  "ECDSA P-256"), path, SHA256 fingerprint (shortened in the middle like the mockup), state and
  warnings. Type and fingerprint come from the public part, read without a passphrase. A file
  that cannot be read shows "File not found" or the read error as its warning and cannot be
  unlocked.

### Keys page (screens 1.3, 1.3b, 1.3c)

- **Unlock key…** opens the Windows file picker in `~/.ssh` (all files). The picked file is
  added to the list (once; the same path is not added twice) and then unlocked as below.
- **Unlock** on a locked key: a key without a passphrase is unlocked at once. Otherwise, if a
  passphrase is in Credential Manager it is tried first; if it is missing or wrong, the Unlock
  key dialog asks (1.3b). A wrong passphrase empties and marks the field and keeps the dialog
  open (1.3c). Cancel or Escape leaves the key locked.
- **Remember in Windows Credential Manager** (off by default): saved only after the passphrase
  worked, as a generic credential `penssh/key/<SHA256 fingerprint>`; replaced when a new one
  works.
- **Lock** wipes the decrypted key from memory. **Lock all** does this for every key.
- **Remove** locks the key, takes it off the list and deletes its stored passphrase. The key file
  is never touched.
- **Lock unlocked keys after** (15 minutes, 1 hour, 4 hours, Never; saved in `keys.toml`): each
  key locks that long after it was unlocked. The state shows "locks in N min" (rounded up).
  Closing PenSSH wipes every key.
- Warnings under a key, in the mockup's warning style:
  - "No passphrase: anyone who copies this file can log in" for a key file without encryption.
  - "Other Windows accounts can read this file" when the file's DACL lets anyone other than the
    owner, SYSTEM and Administrators read it.
- The note under the list shows the real pipe name.

### Agent card (sidebar)

- "Agent running" with a green dot and "N keys unlocked", or "Agent not running" with a red dot
  and "Terminals ask for passphrases".

### Secrets

- Passphrases and decrypted keys never go to files, logs, the Log tab, command lines or
  environment variables. Passphrase text is wiped (`zeroize`) after use; the text field is
  cleared when the dialog closes.
- Credential Manager is used through `CredWriteW` / `CredReadW` / `CredDeleteW`
  (`CRED_TYPE_GENERIC`, `CRED_PERSIST_LOCAL_MACHINE`) in `crates/core/src/secrets.rs`, with
  functions for any target, so milestone 6 can store passwords as `penssh/<profile id>`.

### Tests

- Unit tests: agent protocol answers (list, sign with each RSA flag, refuse add, remove and
  lock), key list file, fingerprint shortening, lock timer.
- A real test (`--ignored`) that starts the agent on a test pipe name, unlocks
  `~/.ssh/servers_rsa`, and runs `ssh -F none -o BatchMode=yes -o IdentityAgent=<pipe>
  <user>@<host> true` with the user and host of `cayhost-buondua` from `~/.ssh/config`
  (`-F none` so ssh cannot fall back to the key file; nothing changes on the server).
- A Credential Manager round trip with a test target (`penssh/test/<random>`), deleted
  afterwards.

## Milestone 6: SFTP connection, browsing and file operations

SFTP windows connect for real: host key check, login, ProxyJump, keepalive and automatic
reconnect. Both panes show real folders (the local disk and the server) and New folder, Rename,
Delete, Refresh and Copy path work on both. Transfers (Upload, Download, drag and drop, the queue,
the file-exists dialog, opening a remote file) are milestone 7: in this milestone their buttons
and menu items are off, with the tooltip "Transfers come in the next version", and the Queue tab
shows its empty state.

### Decisions

- **Crates**: `russh` 0.66.1 as in milestone 5 and `russh-sftp` 4.0 (its session takes any
  async stream, so a russh 0.66 channel stream works; 2.4 pulled in the unmaintained `chrono`). Check the licence with `cargo deny check`.
  No new tokio runtime: connections run as tasks on the engine thread; local folder reads and key
  decryption go through `spawn_blocking`.
- **One connection per SFTP window.** Two windows to the same host have two connections (sharing
  comes later). Closing the window disconnects.
- **What a window connects to**: `MainAction::OpenSftp` carries a target, either a profile (by
  id) or a `~/.ssh/config` host (by name), not only a name. The window title is the profile or
  host name; the status shows `user@host:port`.
- **Code layout** (brief, "Planned core modules"): `crates/core/src/ssh/` (`connect.rs` with the
  ProxyJump chain and keepalive, `auth.rs`, `host_keys.rs`), `crates/core/src/sftp/` (the session
  task, commands and events, remote listing and operations) and `crates/core/src/local.rs` (local
  drives and folders). Files that borrow e-sh code (`ssh.rs`, `sftp.rs`, `connection.rs`) start
  with the e-sh credit line.
- **Commands and snapshots** like the agent: each window has a handle with a shared snapshot
  (connection state, both pane listings, prompts, log lines) and sends commands (connect, answer
  a prompt, list, mkdir, rename, delete, reconnect, stop, close). The UI never waits on the
  network or the disk.
- Errors are turned into plain sentences in core: "No such file or folder", "Permission
  denied", "Connection timed out", "Connection refused", "Host not found", "Connection reset by
  the server", "Authentication failed", and for anything else the server's or system's own text.

### Connection settings

- **Profile**: host, port, user (empty: the Windows user name), login kind, key file, ProxyJump,
  remote folder. Keepalive every 15 s; the connection counts as lost after 3 missed replies.
  Connect timeout 15 s per hop.
- **`~/.ssh/config` host**: HostName, User, Port, IdentityFile (every one, in order, not only the
  first), ProxyJump, and now also ServerAliveInterval and ServerAliveCountMax (keepalive; 0 or
  missing means 15 s and 3 as for profiles, since reconnect needs a dead connection to be
  noticed) and ConnectTimeout. Other keywords are ignored; `Match` blocks are still skipped.
- **ProxyJump** (profiles and config hosts): a comma-separated list of hops. A hop that is the
  name of a `~/.ssh/config` host takes that host's settings (but not its own ProxyJump);
  otherwise it is `[user@]host[:port]` with the defaults above. Each hop is reached through a
  `direct-tcpip` channel of the previous one (like e-sh). At most 8 hops. Each hop has its own
  host key check and login, and every prompt names the hop it is for.

### Host keys (screens 2.3, 2.3b)

- Checked against `~/.ssh/known_hosts` with russh's `check_known_hosts_path`, so PenSSH and
  ssh.exe share one file. Non-22 ports use the `[host]:port` form; hashed lines are read.
- Unknown key: the window shows 2.3 with host, port, key type and SHA256 fingerprint. "Save it
  in ~/.ssh/known_hosts" is ticked by default. Trust and connect saves the key when ticked
  (`learn_known_hosts_path`) and goes on; unticked trusts it for this window only (reconnects
  included). Cancel or Escape stops: banner 2.1d with "Host key not trusted."
- Changed key: the connection stops at once and 2.3b shows the saved and the new fingerprint.
  Cancel is the default (Escape too). "Replace the saved key" removes the old line(s) for that
  host and port from `known_hosts` (written like `profiles.toml`: temporary file, then rename),
  saves the new key and connects again. A changed key never triggers automatic reconnect.
- Only keys of other types saved for the host: counts as unknown, as in OpenSSH.

### Login (screen 2.4)

- **Order of methods**, stopping at the first that works:
  1. Keys unlocked in the built-in agent, used in memory (not through the pipe). For a profile
     with Login = Key only the key whose fingerprint matches the key file; for Agent and config
     hosts every unlocked key.
  2. A key file that is not unlocked (the profile's key file, or the config host's IdentityFiles
     in order): unlocked as on the Keys page. A saved passphrase in Credential Manager is tried
     first; otherwise the window asks with the 2.4 dialog titled "Passphrase for <file name>"
     (Remember, and the wrong-passphrase message of 1.3c). The key is then added to the Keys
     page and unlocked there, so it follows the lock timer and Lock all. Cancel skips this key.
  3. Password, for profiles with Login = Password and for config hosts when the server offers
     it: the saved password if there is one, otherwise the 2.4 dialog "Password for
     user@host". `keyboard-interactive` with one hidden prompt is answered the same way.
- RSA keys sign with the best hash the server supports (`best_supported_rsa_hash`), SHA-1 only
  when the server offers nothing else.
- **Passwords in Credential Manager**: target `penssh/<profile id>` for profiles and
  `penssh/host/<config host name>` for config hosts and hops named after one. Saved only when
  Remember is ticked and the login worked. A saved password that is rejected is deleted and the
  dialog asks again with "The password was not accepted."
- All methods rejected: banner 2.1d "Login failed: the server did not accept <the methods
  tried>." No automatic reconnect.
- **Forget password** (screen 1.2d): Edit profile with Login = Password shows "Password: saved in
  Windows Credential Manager" with a Forget button when one is saved, or "Password: asked when
  connecting" when not. Deleting a profile also deletes its password.

### Connection states (screens 2.1d, 2.5, 2.5b)

- Opening the window shows "Connecting to user@host:port…" (plus "via <first hop>" with
  ProxyJump) with the spinner over the remote pane. The local pane works at once.
- A first connection that fails (network, timeout, login, host key) shows the red banner of 2.1d:
  "Could not connect.", the reason, and Retry. No automatic retries for a first connection.
- A connection that was up and drops (keepalive timeout, reset, server closed) starts the
  automatic reconnect of the brief: 5 attempts after 2, 5, 10, 20 and 30 s, banner 2.5b with the
  countdown, Reconnect now and Stop; then banner 2.5 with Reconnect. The remote pane keeps its
  last listing, dimmed, with remote actions off. After reconnecting it opens the folder it showed
  before (or the start folder if that is gone) and the Log says "Reconnected".
- Reconnects reuse this window's answers (a host key trusted this time and a password typed this
  time, kept in memory for this window only and wiped on close), so they do not ask again for
  those. The window keeps no decrypted key: a key it unlocked is held by the agent only, so a
  reconnect uses it while the agent has it unlocked, and a key that Lock all or the lock timer
  has locked since is asked for again (the passphrase prompt of 2.4). A prompt that is still
  needed stops the automatic retries and shows the prompt.

### Remote pane

- Start folder: the profile's remote folder, otherwise the login folder (`realpath .`); `~` at
  the start means the login folder. If the start folder cannot be opened, the login folder opens
  and the error banner (2.1e) says why.
- Listing with `read_dir` (no stat per entry): name, size, modified time, kind. `.` and `..` are
  dropped. A symlink shows its target (`read_link`) and opens as a folder when the target is a
  folder (one `metadata` call per link, not per file). Hidden means the name starts with a dot.
- The listing is built in core and handed over in one piece; the pane shows the spinner cover
  until it arrives. 10 500 entries must list and scroll without stutter.
- Typing a path or clicking the breadcrumb lists that folder; an error (no such folder,
  permission denied) keeps the current folder and shows the error banner.
- No ".." row at the top of the list (removed by the owner on 2026-12-12, like the local pane):
  the parent folder is reached with Up, Backspace or the address bar. Ctrl+A selects every row.

### Local pane

- Drives from `GetLogicalDrives`, with their labels, in the drive list (2.6c). Start folder: the
  Windows user folder.
- Listing with `std::fs::read_dir` in `spawn_blocking`. Hidden means the Hidden attribute or a
  name starting with a dot. Symlinks and junctions (mount points too, see the brief) show and
  open as folders.

### File operations (screens 2.6, 2.6b, 2.7, 2.8, 2.1e)

- Each pane head has New folder, Delete and Refresh icon buttons (after Upload or Download),
  each with its name as a tooltip. They act on that pane.
- **New folder** and **Rename** use 2.8 with the prototype's name checks (local: none of
  `\/:*?"<>|`, no existing name in any case; remote: no `/`, no existing name). Rename never
  overwrites.
- **Delete** asks with 2.7 (Cancel is the default).
  - Remote: permanent, folders recursively; a symlink is removed, never followed.
  - Local: to the Recycle Bin (`IFileOperation` with the recycle flag). Junctions, mount points
    and symlinks are removed as links, never followed.
  - The pane footer shows a small spinner while a delete runs; the list refreshes after.
- **Refresh** (F5) lists the folder again and keeps the selection by name.
- **Copy path** copies the full paths of the selected rows, one per line.
- **Open** (Enter, double-click) on a folder opens it; on a file it does nothing until
  milestone 7.
- **Open terminal** (toolbar) opens a terminal for the same profile or config host as the Hosts
  page does (milestone 4), not in the current folder.
- Any failure shows the error banner (2.1e): red, bold "Could not <action> <name>.", the reason,
  and an x to close it; a new error replaces it. The Log tab gets the same line.

### Log tab (screen 2.1c)

- Real lines with time and level: connecting (each hop), host key result, the login method that
  worked (never a password, passphrase or key), the start folder, operations, errors,
  disconnects and reconnects. At most 1 000 lines per window, oldest dropped.

### Tests

- Unit tests: `known_hosts` check, save and replace on a temporary file (plain, hashed and
  `[host]:port` lines); ProxyJump parsing and resolving config hosts (8-hop limit, a host that
  names itself); the new config keywords; error sentences; local listing (hidden attribute,
  junction) in a temporary folder; window state for connect failed, lost, reconnecting and the
  reconnect delays (with a fake clock).
- UI tests with `egui_kittest` for the new screens and the off transfer buttons.
- Real tests (`--ignored`), only on `cayhost-buondua` in `~/tmp/penssh-test-<random>` (created
  and removed by the test): connect with the unlocked `~/.ssh/servers_rsa` key, list, mkdir,
  rename, recursive delete; the same through ProxyJump `cayhost`; host key unknown and changed
  against a temporary known_hosts file.

## Milestone 7: transfers

Upload, Download, drag and drop between the panes and from Explorer, the Queue tab, the
file-exists dialog and opening files are real. Uploads and downloads keep the modification time,
never overwrite without asking, run several at once with pipelined requests, and send many small
files to the server as one tar stream. A remote file can be opened in its Windows app and its
saves go back to the server. Resuming a half-finished file, downloads as a tar stream, a Settings
page and one connection shared by windows of the same host stay for later (brief, "Later").

### Decisions

- **Code layout** (brief, "Planned core modules"): `crates/core/src/transfer/` with `queue.rs`
  (rows, the parallel limit, pause, cancel, retry), `pipelined.rs` (one file up or down over
  SFTP), `tar_stream.rs`, `conflict.rs` (scan, clashes, the dialog's answers, free names),
  `walk.rs` (source trees) and `edit.rs` (opened files, the watch, the temp folder). The window's
  task in `sftp/task.rs` owns one queue. In the app, the Queue tab moves to
  `crates/app/src/sftp/queue_view.rs` and the transfer dialogs to
  `crates/app/src/sftp/transfer_dialogs.rs`, so `window.rs` stops growing.
- **Rows live in core.** `SftpSnapshot` gets the queue rows, the Queue summary, the open
  file-exists question and the counts that 2.10 and 1.5 need; the app's own `QueueItem` list and
  the fixture-only queue code go. While transfers run the snapshot is published at most 10 times
  a second, and the rows are shared (`Arc`), not copied whole on each change, so 10 000 rows stay
  smooth. The fixture handle (`SftpHandle::fixtures`) answers the new commands in memory, like
  the milestone 6 operations.
- **Pipelining comes from russh-sftp 4.0**: its `File` already keeps several write and read
  requests in flight (`Config::max_concurrent_writes` / `max_concurrent_reads`). PenSSH uses it
  instead of a loop that awaits each write, and raises the in-flight count and the request size
  (up to what the server's `limits@openssh.com` allows). The numbers are the coder's, measured on
  `cayhost-buondua` (see Tests).
- **One SFTP channel per parallel slot**: each running transfer uses its own SFTP session on the
  window's SSH connection (opened when needed, closed after 30 s without work), so one channel's
  SSH window does not cap all transfers together. The pane listings keep the first session. If
  the server refuses another channel, transfers share the sessions already open.
- **Channel window 8 MiB** (step 2, measured): every channel of an SFTP window's connection
  offers the server an 8 MiB receive window instead of russh's 2 MiB, since a download moves at
  most one window per round trip. On `cayhost-buondua` (~210 ms) a 64 MiB download went from
  4.3 to 9.1 MB/s (scp.exe 5.4 MB/s). Requests: 32 in flight of 128 KiB, so the unacknowledged
  data of one file stays near 4 MiB. Only SFTP windows use `ssh/connect.rs`.
- **Never a half file under the real name**: an upload writes `<random>.penssh-part` in the
  server temp folder when a rename from there into the destination folder works (tried once per
  destination folder with an empty file and remembered for the connection; it fails when the
  two are on different file systems), otherwise `.<name>.penssh-part` in the destination
  folder; a download writes `<name>.penssh-part` (hidden attribute) in the local
  folder; the part file gets its name only when it is complete and its time is set. For an
  agreed overwrite the existing file's permission bits are copied to the part file first, then
  the part file replaces it (`posix-rename@openssh.com` when the server has it, otherwise remove
  and rename). A part file is deleted when its transfer fails or is cancelled. A rename that
  would replace a file the user did not agree to replace fails instead.
- **Tar batches** (changed by the owner after step 4; replaces the single stream of the brief):
  small files go in tar batches that are uploaded whole to a temporary file on the server and
  only then unpacked, so a stop during the upload never leaves a cut file under its real name.
  Unpacking: `mkdir -p -- '<dest>' && env LC_ALL=C tar -xvokf '<temp>' -C '<dest>' && rm -f --
  '<temp>'` (paths in single quotes, `'` written as `'\''`; `-k` so tar never replaces a file;
  `-v` so tar names each file before it writes it, see Stops in step 4b). The tar is
  built in Rust with the `tar` crate in `spawn_blocking`. The probe (`tar --version`, exit 0)
  runs once per connection, after the SFTP session opens.
- **The server temp folder** is `~/.penssh-tmp/` in the user's home (created with mode 0700,
  outside any web root). It holds the tar batches and, where possible, upload part files. On
  each connection, before any transfer, PenSSH deletes entries there that were not modified for
  1 hour (left by a crash or a killed PenSSH). If the folder cannot be created, batches and part
  files go to the destination folder as before, with a Log warning. Known limit: a part file
  made in the temp folder does not take the setgid group or default ACL of the destination
  folder.
- **Parallel transfers**: default 4, read from `%APPDATA%\penssh\settings.toml` when a window
  opens (no Settings page yet). A missing file or key, or a value outside 1 to 8, means 4; a
  wrong value adds a Log warning.

  ```toml
  [transfers]
  parallel = 4      # 1 to 8
  ```

### What can be transferred

- **Upload**: the local pane's selection, files dropped from Explorer, or local rows dragged
  onto the remote pane. **Download**: the remote pane's selection, or remote rows dragged onto
  the local pane. The destination is the current folder of the other pane (or the folder picked
  with "Download to…"), never the folder under the pointer.
- A selected file, folder or link is followed: a link to a file sends that file, a link to a
  folder sends the folder's content under the link's name. Inside a folder, links to files are
  sent as files; links to folders, junctions and mount points are skipped with the Log line
  "Skipped the link <path>: links to folders inside a folder are not followed." (so a mount
  point never copies a whole drive).
- Empty folders are created. Hidden and system files are sent like the others. New remote
  files and folders get the server's default permissions (tar runs with `-o` and without `-p`).
- A remote name Windows does not allow (`\ / : * ? " < > |`, a trailing dot or space, `CON`,
  `NUL`, `COM1`…) fails that file: "The name <name> is not allowed on Windows." Two remote names
  that differ only in letter case meet the file-exists rules like any other clash.
- Local paths longer than 260 characters work.

### Keeping the modification time

- Upload: after the part file is written and closed, its access and modified time are set to
  the local file's modified time (whole seconds, `setstat`), then it is renamed. Folders get
  their time after their content is written. Times before 1970 are not set.
- Download: the part file gets the remote modified time (`File::set_modified`) before the
  rename; folders after their content. A remote entry without a time keeps the download time.
- Tar: the headers carry each file's and folder's modified time; tar sets them by itself.

### Queue rows (screens 2.1b, 2.1f)

- **Rows** are what the user picked, in the order picked: one row per file, one per folder
  ("Holiday/ (128 files)", the count known after Checking), and for an upload of 50 or more
  selected plain files from one folder, one row for all of them ("412 files"). A row sent as a
  tar stream adds it to the brackets: "Holiday/ (128 files, tar stream)", "412 files (tar
  stream)". Uploads show the upload icon, downloads the download icon, opened files the eye.
- **States and the status column**: Checking ("1,240 found": the source is walked, with the
  files found so far, and the destination listed; "Counting…" before the first file and for a
  single file; the sliding bar says that the row is being counted, see "Batches and the summary"), Waiting ("Waiting"), Running (time left: "37 s", "2 min", "1 h 5 min"),
  Asking ("Asking…": a file of the row waits for the file-exists dialog), Paused ("Paused"),
  Done ("Done", green), Failed ("Failed", red, with the reason after the name: "· Permission
  denied (uploads/ is read-only)"; for a folder "· 2 of 128 files failed: <first reason>"), and
  for opened files Editing ("Watching", then "Saved 12:47" after each uploaded save, with the
  note "· open for editing, saves are uploaded").
- **Columns**: icon, name and note, progress bar (bytes of the row; green when Done or
  Editing, red when Failed), size, speed (average of the last 3 s, only while Running), status,
  action: Cancel (Checking, Waiting, Asking, Running, Paused), Retry (Failed), Stop (Editing),
  none for Done. Only the visible rows are drawn (`show_rows`).
- **Summary** next to the tabs: the files of the current batch, a bar and the percent by file
  count, and the speed (see "Batches and the summary" below; changed 2026-12-18, it was a row
  count and a percent over bytes with the time left). The Queue tab's count is the number of
  rows.
- **The list follows the work** (screen 2.1b): the Queue tab's list scrolls so the first row
  with work left (not Done, Failed, Cancelled or Editing) is at the top, so finished rows do not
  push the running ones out of view; a row that is Asking (a file-exists question waits) is
  followed instead, it needs the user. The order of the rows does not change and finished rows
  are not hidden. Scrolling by hand (wheel or scrollbar) stops the following so the view does not
  jump, and a small `Follow` button shows at the bottom right of the list (over the speed column); clicking it, or
  scrolling back until the followed row is at the top, follows again. It is per SFTP window, in
  memory only, starts on, and applies to the Queue tab only. UI: `sftp/queue_follow.rs`
  (`follow_target(&[QueueRow]) -> Option<usize>`, `QueueFollow`).
- **The bottom panel is resizable** (screen 2.1b): dragging the 12-point gap between the panes
  and the bottom panel (Queue and Log) changes the panel's height, with a vertical-resize cursor;
  a double-click on the gap resets it to 172. The panel keeps at least the tab bar and about three
  queue rows (140 points) and leaves the panes about 200 points; a window too small for the saved
  height shows a smaller panel and keeps the saved value. One height is saved for all SFTP
  windows, in the `[sftp_panel]` table of `windows.toml` (`bottom_height = 172.0`, points),
  written when the drag ends. A missing table, or a value that is missing, not a number, not
  finite or outside 60 to 4000, is 172, so older files still load. Core:
  `window_layout::SftpPanel { bottom_height }` (`Default` 172) in `WindowLayout.sftp_panel`;
  the app sends the new value with `WindowPlaces::store_sftp_bottom_height` and reads it with
  `sftp_bottom_height` when a window opens. UI: `sftp/bottom_resize.rs`.
- **Parallel limit**: at most `parallel` files or tar streams run at once in a window, taken in
  row order; one row may use all slots (a folder sends several of its files at once). Checking
  runs for one row at a time, outside the slots, and a row's files start only once its batch is
  counted (see "Batches and the summary"). Opening a remote file starts at once, outside the
  limit.
- **Cancel** stops the row's transfers, deletes their part files, removes the row and logs
  "Cancelled <name>". Files of the row that were finished stay.
- **Retry** (row) and **Retry failed** (header) put failed rows back to Waiting; only the row's
  failed and unsent files are sent. On any retry or restart, a destination file with the same
  size and modified time (whole seconds) as its source counts as done without asking.
- **Clear finished** removes Done rows.
- **Errors** per file use the milestone 6 sentences (`errors.rs`); the row's other files go on.
  Each failed file gets the Log line "<path>: <reason>". A row with any failed file fails.
- **Disconnect**: Checking and Running rows become Paused (the 2.5 and 2.5b banners count
  them). After reconnecting, slot sessions open again and paused rows go on; a file that was
  running starts again from its beginning (resume comes later). Stop on 2.5b leaves them paused.
- The queue belongs to its window and is gone when the window closes.

### Batches and the summary (screens 2.1b, 2.1f, 2.1i; approved by the owner on 2026-12-18)

The summary used to count bytes over all rows, and a row's bytes were known only when its
Checking ended while earlier rows already sent: the percent reached 100, dropped when the next
row was counted, and finished rows of earlier uploads stayed in it.

- **Batch**: everything added (uploads, downloads, Retry) since the queue was last idle (every
  row finished: Done or Failed). Work added while some row is not finished, a row the user
  paused included, joins the running batch. Rows of earlier batches stay in the list but not in
  the summary. The current batch is the newest one that still has a row in the queue (Clear
  finished can remove all of a batch). Rows restored from a journal form one batch.
- **Count first, then transfer**: Checking still runs one row at a time, in row order. No file
  of a row starts until no row of the queue that is not finished and not paused by the user is
  waiting for or in its Checking; then the tar choice (`decide_tar`, unchanged: per row, small
  files are never pooled across rows) is made for every counted row, and only then do they start
  (a row that waits for the tar probe holds the start). Rows that started before stay started:
  work added to a running batch is counted while the started rows go on; only the new rows wait
  for their count. A counted row that waits for the rest shows "Waiting". Pause during Checking
  stops it (as before); a row paused by the user while not counted does not hold the others.
  A lost connection stops a Checking row, which is counted again after the reconnect.
- **Counting error**: when the picked folder itself cannot be read, or the destination cannot be
  listed, only that row fails, with the note "can't read folder: <reason>" (no full stop) and
  "Retry"; its files are not in the batch total, and it counts as one in the summary's "failed".
  A folder further down that cannot be read fails its files as before.
- **Percent by file count**: (files finished + parts of running files) / files of the batch.
  Finished files are done, skipped (a file-exists Skip, or not newer) and failed ones, so the
  percent reaches 100. A running file counts the fraction of its bytes (from the part file it
  went on from too); a file stopped by Pause or a lost connection keeps the fraction its part
  file holds. A running tar batch counts its uploaded fraction times its file count. The speed
  stays in bytes per second (all rows of the batch). There is no time left in the summary; rows
  keep theirs.
- **Summary texts** (numbers of 1,000 and more with a comma as the thousands separator):
  - Counting (a row of the batch that is not paused by the user waits for or is in its
    Checking): "Counting files… · 9,352 files found" (counted rows' files plus the files the
    running Checking found so far; "Counting files…" alone while it is 0), a sliding bar (no
    percent), then the speed when something runs ("14.3 MB/s"), or "paused" while disconnected.
  - Running: "2,480 of 12,400 files" (finished files) and "20 % · 12 MB/s" ("20 %" while
    nothing moves). Then, when not zero: " · 20 failed" (failed files and rows that failed
    counting), " · 2 paused" (rows paused by the user; left out while disconnected), " ·
    waiting for your answer" (a row is Asking).
  - Disconnected: "20 % · paused".
  - Done (every row of the batch finished): "12,400 files uploaded" ("downloaded"; "transferred"
    for a batch with both; "1 file uploaded"), then " · 100 skipped" and " · 20 failed" when
    not zero, and "100 %".
  - " · 1 open for editing" ends every text when files are open for editing.
  - Archive, paste and delete job rows stay out of the summary. A queue with no transfer rows
    keeps the row count of before: "1 of 6 done · 1 failed" (screen 2.22).
- **Bars**: while counting, the summary bar and the bar of a counting row slide (a segment of
  30 % of the bar, one pass every 1.6 s, `busy_bar` in `tokens.json`; the mockups draw it at
  mid-way). Rows keep their bars over bytes.
- Core API (`crates/core/src/transfer/queue/`):
  - `QueueRow` gains `in_batch: bool` (a transfer row of the current batch: the summary counts
    only those), `files_skipped`, `files_failed` (`files_done` stays done plus skipped),
    `files_progress: u64` (thousandths of files finished, with the parts of running and stopped
    files) and `files_found: usize` (files the running Checking found so far). A row that
    failed counting has `files_total` 0 and state Failed.
  - `QueueSummary` gains `counting: bool` (draw the sliding bar, no percent); `rate` may be
    empty. An empty `rate` outside counting means "3 paused" alone: the window draws no bar.
  - `Work::Check` gains `found: Arc<AtomicUsize>`, which the window's Checking adds each file it
    finds to (`walk::walk_local_counted`, `walk::walk_remote_counted`).
  - The app draws the sliding bar with `pen::busy_bar` for `QueueSummary.counting` and for
    transfer rows that are Checking.

### Checking, clashes and the file-exists dialog (screen 2.2)

- **Checking**: core walks the source tree (local in `spawn_blocking`, remote with `read_dir`),
  counting files and bytes, and lists each destination folder that already exists (one
  `read_dir` per folder, no stat per file) to find clashes. A source folder that cannot be read
  fails its files with the reason; the rest goes on.
- **Clash kinds**: a file onto a file asks the dialog. A file onto a folder fails: "A folder
  with this name exists." A folder onto a file fails its whole subtree: "A file with this name
  exists." A folder onto a folder merges; its files clash one by one.
- **The dialog**: one at a time, in row order; other rows keep running, and the row's files
  without a clash keep going while it waits. Texts:
  - Title "<name> already exists", subtitle "in <destination folder>".
  - Cards: for an upload "On the server" and "Uploading" ("Uploading (newer)" when the source's
    time is later); for a download "On this PC" and "Downloading" ("Downloading (newer)").
    Each card shows the size and the modified time.
  - Options: "Overwrite", "Overwrite if newer", "Skip", "Keep both (upload as <free name>)" or
    "(download as <free name>)".
  - Checkbox "Do the same for the other <n> files that already exist" ("…the other file that
    already exists" for one); hidden when the row has no other clash left.
  - Buttons "Cancel upload" / "Cancel download" (cancels the whole row like Cancel in the
    queue; Escape too) and "Continue" (the default, Enter).
  - Defaults as the mockup: "Overwrite if newer", checkbox ticked. After an answer the window
    starts the next dialog with the same choice.
- **Overwrite if newer** overwrites when the source's modified time is later in whole seconds;
  otherwise the file is skipped with the Log line "Skipped <name>: not newer than the copy on
  the server" (or "on this PC").
- **Keep both** takes the first free name in the destination: "IMG_1 (1).jpg", "(2)"…, before
  the last extension; ".env (1)" for a name that starts with a dot; "logs (1)" without one.
- **Skip** leaves the file; it counts as done for the row.

### Tar batches (step 4b)

- **Which files**: in an upload row (folder or selected files), after Checking, the files of at
  most 1 MiB each that do not clash are "small". When the row has at least 50 small files and
  the probe found `tar`, they go in tar batches; otherwise every file goes one by one. Files
  over 1 MiB always go one by one (pipelined). Downloads never use tar in this milestone.
- **Batches**: small files are taken in folder order (files of one folder stay together) and cut
  into batches of at most 1000 files or 64 MiB. Each batch takes one slot, like a file, so a
  row's batches and big files run in parallel up to the limit. A batch's archive holds its
  files and the folders they need, plus the row's empty folders in the first batch.
- **One batch**: build the archive, upload it to `<random>.tar` in the server temp folder
  (pipelined, like a file), check its size, then run the unpack command on an exec channel and
  read tar's exit status. Progress counts the file bytes of the archive as they are uploaded; the
  batch's files count as done only when tar exits with 0.
- **Overwrite through tar**: when the file-exists answer for the row is Overwrite, or Overwrite
  if newer, with "Do the same…" ticked, the small clashing files that the answer overwrites go
  in their own batches, unpacked with `tar -xvopf` (no `-k`; `-p` keeps the header mode, and each
  header carries the existing file's permission bits from the Checking listing). These batches
  follow the same 50-file minimum as plain batches. Skip and Keep both answers, files asked one
  at a time, and the file the dialog asked about, stay one by one.
- **Stops**: a batch stopped while its archive uploads (error, Cancel, disconnect) deletes the
  temp archive (or leaves it to the 1-hour clean-up when the server cannot be reached); nothing
  in the destination changed, and Retry or the restart after reconnecting sends the batch again
  as a batch. A Cancel that comes while tar is unpacking waits for tar to finish (closing the
  channel would not stop it on the server). When tar itself fails (exit status not 0, or the
  channel closes while it runs), the destination folders of the batch are listed once, the temp
  archive is deleted, and the row fails with the first line of tar's error output, or "The tar
  batch stopped: <reason>". The clean-up looks only at the files tar named on its `-v` output
  (read in the C locale) and did not refuse ("Cannot open"): of those, a file that is not whole
  is deleted. A file tar never named, or refused because it was already there, is never touched
  and counts as failed. In an overwrite batch a named file counts as whole only when its size and
  time match the source; one that still has the original's size and time is kept and not counted
  as done. Retry sends the rest as batches again (the same-size-and-time rule makes the whole
  files count as done).
- **Folder times**: after all files and batches of a row are done, each folder of the row gets
  its source modified time (`setstat`), deepest first, because later batches change the times
  that earlier ones set.
- Log: after the probe "tar found on the server" or "tar not found on the server: files go one
  by one"; per row "Upload <name> in <b> tar batches (<n> files, <size>)" and "Overwrite <n>
  files of <name> in <b> tar batches (<size>)" ("1 tar batch" for one); per failed batch "Failed
  a tar batch of <name>: <reason>"; when the temp folder cannot be used "Could not use the
  server temp folder ~/.penssh-tmp/: <reason> Tar batches and part files go to the destination
  folders." Row names keep "(…, tar stream)" as in the mockups.
- Step 4's direct stream into tar (archive written into the exec channel) is replaced by the
  steps above; its builder, probe, quoting, exit status handling and clean-up are reused.

### Natural name order and file counts (step 4c)

Both approved by the owner on 2026-12-09.

- **Natural name order** in both panes (`crates/core/src/entry.rs`): folders first, then links,
  then files; names compare case-insensitively character by character in plain text order,
  except that where both names have a run of digits at the same position the runs compare as
  numbers. A digit run against a non-digit character compares as its first digit would, so
  punctuation comes before digits and digits before letters: `2024` before `archive`, `x1`
  before `xa`, `file-1` before `file9`, `IMG_2` before `IMG_10`, `file9` before `file010`
  (equal numbers: fewer leading zeros first, then plain text order as the last tie-break, so the
  order is total and stable). Sort keys are
  computed once per entry (`sort_by_cached_key`), not per comparison. A test sorts 10 000
  entries and checks the time stays well under one frame (a generous bound, so slow CI passes).
  Where M6 wording or code says "sorted by name", it means this order.
- **File counts on folder and tar rows** while Running: "Holiday/ (37 of 128 files)",
  "412 files (37 of 412, tar stream)". A file counts when it is done; files of a tar batch count
  when their batch unpacks. After a stop (Failed, Paused, Cancel of other rows) the count is
  taken again from the files that are done. Done rows keep "(128 files)".
- **Summary**: after the row count add the file count over all rows, "340 of 2,100 files", with
  "+" after the total ("2,100+ files") while any row is still Checking. Numbers of 1,000 and
  more use a comma as the thousands separator, as in the mockups. (Replaced on 2026-12-18 by
  "Batches and the summary": no row count, no "+"; "Counting files…" while a row is counted.)
- Mockups 2.1b and 2.1f show the new row and summary texts.
- Tests: the order cases above (digits, leading zeros, case, folders first), the 10 000-entry
  timing, the row count text in each state, tar batch counting, and the summary with "+".

### One file at a time over SFTP

- The part file opens with `CREATE | EXCLUDE` (an old PenSSH part file of the same name is
  removed first), so nothing is truncated by accident; the real name is touched only by the
  final rename.
- Downloads use the pipelined `File` reads and write to disk without blocking the engine
  thread (`spawn_blocking` or tokio's file).
- Each finished row logs "Done <name> in 54 s (11.3 MB/s)".

### Starting transfers (screens 2.1, 2.6, 2.9)

- **Pane buttons**: the Upload icon button in the local pane head sends the local selection to
  the remote folder; the Download icon button in the remote pane head sends the remote
  selection to the local folder. Each shows its name as a tooltip. Off while not connected
  (tooltip "Not connected.") or with nothing selected in that pane ("Select files in the local
  pane first." / "Select files on the server first."), and before the panes' first listing ("The folders are still loading.").
  The milestone 6 tooltip "Transfers come in the next version" is gone. Files dropped from
  Explorer before the remote folder's first listing show the error banner reason "The server
  folder is still loading."
- **Right-click on rows** (2.6): local rows "Upload to <remote folder>"; remote rows "Download
  to <local folder>" and "Download to…" (the Windows folder picker, starting in the local pane's
  folder). Off with the toolbar's tooltips. A picked folder without a drive letter shows the
  error banner "Could not download to that folder." "Pick a folder on a drive with a letter."
- **Dragging rows** (2.9): pressing selected rows and moving more than 6 points starts a drag;
  over the other pane it shows the drop target "Drop to upload <what> to <folder>" or "Drop to
  download <what> to <folder>"; releasing there starts the transfer; anywhere else, or Escape,
  drops nothing. No drop target while not connected.
- **Files from Explorer**: while files hover the window, the remote pane under the pointer
  (found with `GetCursorPos`, brief "Known egui limits") shows the 2.9 drop target with the
  hovered count; dropping uploads them. The local pane shows no target and ignores drops.
  Dropped while not connected: the error banner "Could not upload <what>." "Not connected."
- **Dragging to Explorer** (step 7, a trial; owner decision 2026-12-10, "way 3"): Windows only
  learns where the user drops; PenSSH still does the download. Dragging selected remote rows
  (files and folders) out of the window starts a Win32 OLE drag (`DoDragDrop`, run by the app
  on the UI thread; the drag cursor shows Copy over Explorer folders and the desktop). As built
  (94f8a5c): the drop is always cancelled, so Explorer copies and starts nothing; the dragged
  marker in PenSSH's own temp folder only gives Explorer its cursor and is deleted when the drag
  ends. On button-up the app notes the window, the Explorer view folder (`IShellWindows`, the
  tab whose view holds the pointer; the user's and public desktop) and the item under the
  pointer (UI Automation, 1 s timeouts); core then decides off the UI thread: the view
  background or a folder item gives that folder; a file, a shown name that a non-folder entry
  also has (hidden extensions), the tree, This PC, a phone or another app give the picker. No
  write pre-check: a folder the user cannot write to fails in the queue with the normal
  permission error. A found folder gets the normal Download command (queue, parallel limit, file-exists
  dialog, times kept, Retry) and the Log line "Download <what> to <folder>". A drop where no
  folder can be found (another app, a zip, a virtual folder such as This PC) opens the
  "Download to…" folder picker instead. Escape or a drop back on PenSSH does nothing. Nothing is
  ever left behind: no stray files in the target folder or in temp. Not connected: no drag out.
  Dropping onto a folder on a drive without a letter shows the existing banner "Could not
  download to that folder." The brief's "Dragging files out to Explorer is not possible" limit
  changes if the trial works.
- Starting a transfer shows the Queue tab and logs "Upload <what> to <folder>" or "Download
  <what> to <folder>".

### Opening files (screens 2.1f, 2.2b)

- **Local file**: Open (Enter, double-click, menu) opens it with its Windows app
  (`ShellExecuteExW`, verb "open"); with no app for the type, the Windows "Open with" dialog
  (`SHOpenWithDialog`). A failure shows the error banner "Could not open <name>." with the
  reason. Nothing goes to the queue.
- **Remote file**: Open downloads it to
  `%LOCALAPPDATA%\penssh\temp\<instance>\<16 random hex>\<name>`, where `<instance>` is the
  running PenSSH's own folder (see Stop)
  (an Editing row shows the download progress), keeps the remote time, then opens the copy like
  a local file. Opening the same remote path again in the window opens the existing copy without
  a new download. The Log says "Opened <path> for editing".
- **Watch**: once a second core reads the copy's size and modified time. When they change and
  then stay the same for 1 s and the file opens for reading, the save is uploaded to the
  original path (part file and rename, its time kept), the status becomes "Saved <hh:mm>" and
  the Log says "Uploaded <path> after a save".
- **Changed on the server (2.2b)**: before each save is uploaded, the remote file's size and
  time are compared with those of this row's last download or upload. When they differ (or the
  file is gone: the card then says "Deleted on the server" and Overwrite creates it again), the
  dialog asks: title "<name> changed on the server", subtitle "in <folder>", the mockup's
  sentence, cards "On the server now" and "Your edited copy", options "Overwrite the server's
  file", "Keep both (upload as <free name>)" (the default) and "Don't upload this save", button
  "Continue" (Enter); Escape is "Don't upload this save". Only an upload to the original path
  updates the remembered size and time, so after Keep both or Don't upload the next save asks
  again.
- Saves made while disconnected wait (status "Paused") and upload after reconnecting.
- Other Editing statuses (picked in step 5): "Opening…" while the copy downloads, "Saving…"
  while a save is checked and uploaded, "Asking…" while 2.2b is open, "Not saved" after a save
  failed or was not uploaded.
- **Stop** ends the watch, removes the row and deletes the temp folder; it is its own core
  command (step 3 sends `CancelRow` for it until step 5 adds that command). Closing the window does
  the same for all its opened files. Several PenSSH processes may run at once, so each one has
  its own folder under `%LOCALAPPDATA%\penssh\temp` (owner decision, 2026-12-10), marked as in
  use for as long as that process runs (for example a lock file it holds open). At start, off
  the UI thread, PenSSH deletes only the folders of PenSSH processes that no longer run (and
  stray entries that are not such folders); it never touches a running instance's folder. A copy
  still locked by its app stays until a later start finds it free.
- Opened copies exist only in that temp folder; the Log has their paths, never their content.

### Closing with work left (screens 2.10, 1.5)

- **SFTP window (2.10)**: closing it (title bar x) while rows are Checking, Waiting, Asking,
  Running or Paused, or files are open for editing, cancels the close (`CancelClose`) and asks
  "Close <title>?". Body: "<r> transfers are running and <w> are waiting. Closing stops them:
  files that were not finished are removed, finished files stay." (a part with 0 left out;
  paused and asking rows count as waiting) and, with opened files, the warning note "<name> is
  open for editing. Saves after the window closes are not uploaded." ("<n> files are open for
  editing." for more than one). Buttons "Close window" (danger) and "Cancel" (the default,
  Escape).
- **Quit (1.5)**: File > Quit or closing the main window while any SFTP window has such work
  asks "Quit PenSSH?" (intro and hint: see M12 "Queue rows") with one line per busy window, "<title>: <n> transfers, <m> files open
  for editing" (a part with 0 left out, singular for 1), the hint "Quitting stops them.
  Unfinished files are removed; finished files stay." and the buttons "Quit" (danger) and
  "Cancel" (the default, Escape).
- Without such work, an SFTP window closes at once as in milestone 6; quitting asks 1.5b while
  SFTP windows are open.
- **Quit with SFTP windows open (1.5b)** (owner, 2026-12-17): File > Quit or closing the main
  window while SFTP windows are open and none has work left asks "Quit PenSSH?" with the intro
  "These SFTP windows are open:", one window title per line, the hint "Quitting closes them."
  and the buttons "Quit" (danger) and "Cancel" (the default, Enter and Escape). With work left
  in any window, 1.5 asks instead. With no SFTP window open, PenSSH quits at once. Terminals are
  not counted: PenSSH does not track them (Windows Terminal hands each tab to its own process),
  and they keep running after PenSSH quits.

### Secrets

Nothing new is secret. Transfers use the window's live connection and never ask for a password
or passphrase themselves (a reconnect asks as in milestone 6). The tar command line holds only
paths. The Log never holds file contents.

### Core API for the UI

What step 2 built for step 3 to draw. Paths are under `crates/core/src/`; line numbers are from
the step 2 commit.

- `SftpSnapshot` (`sftp/mod.rs:203`) gains:
  - `queue: Arc<Vec<QueueRow>>` (`:219`): the rows in queue order, published at most 10 times a
    second while something moves.
  - `queue_summary: Option<QueueSummary>` (`:221`): the header's two texts; None with no rows.
  - `file_exists: Option<FileExistsQuestion>` (`:223`): the open 2.2 question (one at a time).
  - `busy: BusyCounts` (`:225`): the counts for 2.10 and 1.5.
- `QueueRow` (`transfer/queue.rs:71`): `id: RowId`, `icon: RowIcon` (Upload, Download, Edit),
  `name` (e.g. `Holiday/ (128 files)`, `IMG_1.jpg`, `42 files`), `note` (the failure reason,
  shown in red under the name), `state: RowState` (`:32`: Checking, Waiting, Running, Asking,
  Paused, Done, Failed, Editing), `status` (the status column text: "Checking…", "Waiting",
  "37 s", "Asking…", "Paused", "Done", "Failed", "Editing"), `progress: f32` (0 to 1), `size`
  (the total, "5.1 MB" or "612 MB"; empty while checking), `speed` (empty when not running),
  `button: Option<RowButton>` (`:60`: Cancel, Retry, Stop), plus the raw `bytes_done`,
  `bytes_total`, `speed_bytes`.
- `QueueSummary` (`transfer/queue.rs:99`): `counts` ("1 of 5 done · 1 failed"), `progress:
  f32` (0 to 1, the summary bar) and `rate` ("38 % · 14.6 MB/s · about 1 min left", or
  "38 % · paused" while disconnected).
- `BusyCounts` (`transfer/queue.rs:110`): `running`, `waiting` (Checking, Waiting, Asking and
  Paused rows), `editing: Vec<String>` (file names); `any()` and `transfers()`. The 2.5
  banners count the paused rows themselves (`QueueRow.state == RowState::Paused`), since
  `waiting` includes them.
- `FileExistsQuestion` (`transfer/conflict.rs:407`): `serial`, `row`, `direction`, `name`,
  `folder`, the existing and incoming sizes and times, `incoming_newer`, `free_name` (for Keep
  both), `others` (other clashes of the same row still to ask), `suggested: ClashAnswer` (the
  option to select: Overwrite if newer at first, then the last answer given). Text helpers:
  `title()` (`:435`), `existing_label()`, `incoming_label()`, `keep_both_note()`,
  `others_text()` (None when `others` is 0: hide the checkbox), `cancel_label()`.
- `ClashAnswer` (`transfer/conflict.rs:59`): Overwrite, OverwriteIfNewer, Skip, KeepBoth.
- `SftpCommand` (`sftp/mod.rs`) gains:
  - `Upload { paths, to }` (`:348`): local files and folders into a remote folder. 50 or more
    plain files of one folder make one `<n> files` row.
  - `Download { from, names, to }` (`:350`): names of the remote folder into a local folder.
  - `CancelRow { row }` (`:356`): removes a row and stops its work (part files are removed);
    also the dialog's Cancel upload / Cancel download.
  - `RetryRow { row }` (`:358`) and `RetryFailed` (`:360`): check the row again; files already
    there with the same size and time count as done.
  - `ClearFinished` (`:362`): drops Done rows.
  - `AnswerFileExists { serial, answer, same_for_others }` (`:364`): answers the open question;
    a stale serial is ignored.
- Formatting helpers the UI may reuse (`transfer/queue.rs`): `format_size` (`:1583`),
  `format_speed` (`:1609`), `format_time_left` (`:1617`), `summarize` (`:1671`),
  `busy_counts` (`:1743`).
- Settings: `settings::read` (`settings.rs:48`) gives `[transfers] parallel` (1 to 8, default 4)
  and a warning line for the Log when the value is wrong.
- `SftpHandle::fixtures` (`sftp/mod.rs:449`) answers all of the commands above in memory.
  Fixture rows and question for the previews: `fixtures::queue_2_1b(paused)` (`fixtures.rs:496`),
  `fixtures::queue_2_1f()` (`:551`), `fixtures::file_exists_question(direction)` (`:615`).
- Step 4 puts the tar stream where `Queue::next_work` hands out a checked row's files (comment
  "Step 4 (tar stream)" in `transfer/queue.rs`).

### Tests

- Unit tests: Keep both names; clash kinds and the "other <n> files" count; Overwrite if newer
  at equal, older and newer times; the same-size-and-time rule; row states, summary text,
  time-left and speed formatting; the parallel limit with a fake clock and fake transfers;
  Paused and the restart after a fake disconnect; Windows-invalid names; the tar choice (49 and
  50 files, average size at the limit, clashes taken out); tar headers keep times and use `/`;
  the remote command's quoting with a `'` in the path; `settings.toml` (missing, out of range);
  the local walk with a junction and a link in a temporary folder; the edit watch (change, then
  stable for 1 s) on a temporary file; the temp folder clean-up at start.
- UI tests with `egui_kittest`: Upload and Download on and off with their tooltips; the row
  menu lines; a drag from one pane to the other starts a transfer (fixture handle); the Queue
  tab from fixture rows (Cancel, Retry, Retry failed, Clear finished, Stop); the 2.2 dialog for
  an upload and a download (defaults, Escape, the checkbox hidden without other clashes); 2.2b,
  2.10 and 1.5 (Cancel is the default, Escape).
- Design preview: 2.1b, 2.1f, 2.2, 2.2b, 2.10 and 1.5 from fixtures, compared with the mockups
  (`design/render.ps1`).
- Real tests (`--ignored`), only on `cayhost-buondua` in `~/tmp/penssh-test-<random>` (created
  and removed by the test), with a temporary local folder:
  - upload and download of one file and of a folder (with an empty folder and a non-ASCII
    name): sizes and modified times match on both sides;
  - a clash answered with each choice; no part file left after a finished or cancelled upload;
  - a folder of 500 files of 20 KiB goes as a tar stream (the Log line says so) with its times
    kept; `-k` keeps an existing file; the same folder with `parallel = 1` and no tar takes
    longer (asserted);
  - step 4b: a folder of 2500 small files in nested folders goes in 3 or more batches that run
    in parallel, file and folder times kept, nothing left in `~/.penssh-tmp/`; two batches that
    share a folder, and a destination that already has some of the sub-folders, unpack without
    errors; Cancel during a batch upload leaves the destination unchanged and no temp archive;
    Overwrite (do the same) sends the clashing small files as an overwrite batch and keeps their
    permission bits; an entry in `~/.penssh-tmp/` older than 1 hour is removed on connect (the
    test sets its time) and a fresh one is kept;
  - one 64 MiB file up and down: the test prints the speed next to `scp.exe` for the same file,
    for the owner to judge (no assert);
  - open for editing with a fake app (the test writes the temp copy): the save is uploaded, and
    a change made on the server meanwhile brings the 2.2b question.

## Window positions

Not a roadmap milestone: a small feature asked for by the owner on 2026-12-10. PenSSH remembers
where its own windows were (the main window and the SFTP windows) and opens them there again:
position, size and maximized state, also after a crash. A window whose monitor is gone (second
screen unplugged, resolution or scale changed) comes back on a visible part of the screen.
Terminal windows are not placed by PenSSH (see Decisions). No new screen or dialog; the only new
texts are two banners in the shape of screen 1.1c.

Today nothing is saved: `main_viewport` (`crates/app/src/main.rs:60`) gives every window a fixed
inner size, `MAIN_WINDOW_SIZE` 900×600 (`main.rs:21`) for the main window (`main.rs:39`) and
`SFTP_WINDOW_SIZE` 1100×640 (`main.rs:24`) for each SFTP window (`crates/app/src/app.rs:177`),
and Windows picks the position.

### Decisions

- **Our own file, not eframe's persistence.** eframe 0.37 can save the window
  (`NativeOptions::persist_window`, `eframe-0.37.0/src/epi.rs:382`), but only with its
  `persistence` feature (`eframe-0.37.0/Cargo.toml:86`, which adds `ron` and serde to egui;
  PenSSH builds eframe without it, `Cargo.toml:18`), only for the root window (the SFTP
  windows, deferred viewports, are never saved), into its own file
  `%APPDATA%\<app id>\data\app.ron` (`eframe-0.37.0/src/native/file_storage.rs:17`), and it
  clamps to the whole monitor, not the work area without the taskbar
  (`egui-winit-0.37.0/src/window_settings.rs:284`). PenSSH keeps the feature off and sets
  `persist_window: false` in `main.rs` too (as the preview does,
  `crates/app/src/dev/preview.rs:65`), so the two can never fight.
- **File in `%LOCALAPPDATA%\penssh\windows.toml`**, not `%APPDATA%`: positions belong to this
  PC's monitors, and a roaming profile would carry them to a PC with other screens. Same folder
  as the edit copies (`paths::edit_temp_dir`, `crates/core/src/paths.rs:42`). No secrets in it,
  only numbers.
- **Core owns the file and the rules; the app measures.** Core
  (`crates/core/src/window_layout.rs`) reads and writes the file and holds the pure functions on
  rectangles: where a window opens, whether it is visible, the cascade, and when a change is
  worth saving. The app reads egui's `ViewportInfo` and asks Windows for the monitors
  (`crates/app/src/win/monitors.rs`, next to the other Win32 calls of
  `crates/app/src/win/mod.rs:13`), turns both into core's plain types and sends egui
  `ViewportCommand`s.
- **One shared SFTP position**, not one per host or profile: simpler, nothing to clean up when a
  profile goes, and what most file managers do. The `[sftp]` entry holds where the user last
  moved, resized, maximized or closed an SFTP window.
- **Cascade**: an SFTP window opened while another is open is offset 24 px right and down from
  the newest open one, wrapping to the work area's top-left corner when it would stick out.
- **Terminals: PenSSH does not place them.** Reasons:
  - Windows Terminal is not PenSSH's process. `wt.exe` has `--pos x,y` (pixels), `--size c,r`
    (character columns and rows, which depend on the user's font and profile) and `--maximized`,
    but they only apply when Windows Terminal creates a new window. PenSSH cannot learn where the
    user left a terminal window: the window belongs to `WindowsTerminal.exe`, holds tabs of other
    programs, and its title follows the active tab. A fixed `--pos` would override the user's
    own Windows Terminal settings, and with `"firstWindowPreference": "persistedWindowLayout"`
    Windows Terminal already restores its own windows.
  - `wt -w <name>` (a named window: all of PenSSH's tabs go into one window, made when missing)
    would change the brief's "one window per server" (`docs/brief.md:61`); not done (a question
    for the owner). The same effect is one Windows Terminal setting away (below).
  - PowerShell consoles: a position could be passed in `STARTUPINFO` (`dwX`, `dwY`, `dwXSize`,
    `dwYSize` with `STARTF_USEPOSITION | STARTF_USESIZE`, through `CreateProcessW`; the
    `std::process::Command` of `terminal::spawn`, `crates/core/src/terminal.rs:339`, does not
    offer it), but only the classic console host (conhost) obeys it. When the Windows 11
    "Default terminal application" is Windows Terminal, the console opens there and the values
    are ignored, and PenSSH again cannot see where the user moved the window.
  - So the terminal code (`terminal::command`, `terminal.rs:182`) does not change. The user
    guide gets a short "Terminal window position" section with what the user can set instead:
    - Windows Terminal, Settings > Startup: "Launch position" (`initialPosition`, pixels from the
      primary monitor's top-left), "Center on launch", "Launch mode" (default, maximized, full
      screen), "Launch size" (`initialCols`, `initialRows`), "When Terminal starts" > open
      windows from a previous session (`firstWindowPreference: persistedWindowLayout`), and "New
      instance behavior" > attach to the most recently used window
      (`windowingBehavior: useExisting`), which puts each new PenSSH terminal as a tab in the
      last Windows Terminal window.
    - Classic console (when the default terminal application is "Windows Console Host"): the
      window's title bar menu > Defaults > Layout: untick "Let system position window" and set
      the position and size.

### The file (`%LOCALAPPDATA%\penssh\windows.toml`)

- New `paths::local_data_dir()` (`%LOCALAPPDATA%\penssh`, None when `LOCALAPPDATA` is not set)
  and `paths::window_layout_file()`, beside `paths::app_data_dir` (`paths.rs:32`). Without
  `LOCALAPPDATA` nothing is read or written and windows open as with no file.
- Written by PenSSH only, with a header comment, one table per kind of window:

  ```toml
  # Window positions of PenSSH. Written by PenSSH; delete the file to reset them.

  [main]
  x = 312            # outer left edge, physical pixels on the virtual screen
  y = 140            # outer top edge, physical pixels
  outer_width = 1414 # outer size in physical pixels (with the title bar and borders)
  outer_height = 925
  width = 1100.0     # inner (client) size in points, what egui's inner size takes
  height = 700.0
  scale = 1.25       # the monitor's scale when saved (native pixels per point)
  maximized = false

  [sftp]
  # the same keys
  ```

- `x`, `y`, the outer size and the inner size are always the **normal** rectangle: while a
  window is maximized or minimized, the rectangle it had before is kept, so un-maximizing after
  a restart goes back there (as eframe does with `normal_geometry`,
  `egui-winit-0.37.0/src/window_settings.rs:52`).
- Written atomically like `profiles.toml`: a `.tmp` file renamed over the old one
  (`write_replacing`, now `pub` in `crates/core/src/file_write.rs`; it was `pub(crate)` in the
  profiles module). Written off the UI thread: core's
  `LayoutSaver` owns a thread that keeps only the newest layout to write; dropping it writes
  what is still pending and ends the thread (the app drops it after the last frame, so a quit
  never loses the last change).
- **Reading** (once, at start):
  - No file: defaults, no warning.
  - A table or key missing, a value that is not a number (or `maximized` not a boolean), or a
    size or scale that is not positive and finite: that window kind uses defaults, the other
    kind is kept. Sizes below the window's minimum (`MAIN_WINDOW_SIZE`, `SFTP_WINDOW_SIZE`) are
    raised to it.
  - A file that is not TOML or cannot be read: defaults for both, and the Hosts page shows the
    error banner (screen 1.1c, `Banner`, `crates/app/src/main_window/mod.rs:116`): bold "Window
    positions could not be read." then "<path>: <reason> PenSSH uses the default positions and
    writes a new file when a window moves." Never a crash.
  - Unknown tables and keys are ignored (a newer PenSSH may add some).
- **Writing fails** (disk full, folder not writable): the same banner once per run: bold "Window
  positions could not be saved." then "<path>: <reason>". Later failures in the same run stay
  quiet; each change tries again.

### Where a window opens

Core's `place(saved, monitors, min_size, default_size) -> Placement` is a pure function. Inputs,
in physical pixels: each monitor's work area (the monitor without the taskbar), its scale, and
which one is the primary. Output: the outer top-left in pixels, the inner size in points, and
maximized.

- **No saved entry**: the default size, centred in the primary monitor's work area, not
  maximized. (Today Windows chooses; centring is the new default.)
- **Saved entry**: the saved outer rectangle, its pixel size scaled by `target monitor's scale /
  saved scale` (the inner size in points stays). The target monitor is the one whose work area
  overlaps the saved rectangle most. It is **kept as saved** when both hold:
  - at least half of its area lies in the monitors' work areas (summed over the monitors, which
    never overlap), and
  - the middle of its title bar (the point `x + outer_width / 2`, `y + 16 × scale`) lies in a
    work area, so it can be grabbed and moved.

  A window across two monitors passes this. Otherwise it is **moved**: to the monitor whose work
  area overlaps it most, or the primary monitor when none does; then, if wider or taller than
  that work area, shrunk to it (never below the minimum size; a minimum larger than the work
  area leaves the window at the work area's top-left corner); then moved the least distance that
  puts it fully inside the work area.
- Windows 10 and 11 draw invisible 7 to 8 px resize borders around a window, so a window snapped
  against a screen edge has an outer rectangle a little outside the work area. The rules above
  tolerate that; only a window that fails them is moved fully inside.
- **Maximized** stays maximized, on the monitor the placed normal rectangle is on.
- The monitors are read each time a window opens (a screen may be unplugged while PenSSH runs):
  `EnumDisplayMonitors`, `GetMonitorInfoW` (`rcWork`, `MONITORINFOF_PRIMARY`) and
  `GetDpiForMonitor` (`MDT_EFFECTIVE_DPI` / 96), in `win/monitors.rs`; the app's `windows-sys`
  features gain `Win32_UI_HiDpi` (`Win32_Graphics_Gdi` is there already,
  `crates/app/Cargo.toml:20`). No monitor list (the calls failed): the saved position is used as
  it is.

### Main window

- Screens: all of 1.x, unchanged.
- `main()` (`crates/app/src/main.rs:29`) reads the file and the monitors **before** the window
  exists, so the main window opens in the right place without a jump. Before reading the
  monitors it makes the process per-monitor DPI aware (`SetProcessDpiAwarenessContext` with
  `DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2`, the same call winit makes later in
  `become_dpi_aware`, `winit-0.30.13/src/platform_impl/windows/dpi.rs:20`, whose second call then
  fails harmlessly); without it Windows reports scaled, wrong monitor coordinates. The design
  preview (`dev/preview.rs`) and UI tests never read or write the file.
- The builder gets `with_position(x / scale, y / scale)` and `with_inner_size(width, height)`
  (`with_min_inner_size` stays the default size). Never `with_maximized` together with a
  position: winit's `set_outer_position` clears a maximized state
  (`winit-0.30.13/src/platform_impl/windows/window.rs:187`).
- winit turns the builder's position (logical, `egui-winit-0.37.0/src/lib.rs:2354`) into pixels
  with the scale of the monitor it creates the window on, which can differ from the saved
  monitor's. So on the first frame the app compares the window's outer top-left
  (`ViewportInfo::outer_rect.min × native_pixels_per_point`) with the placement; when they
  differ by more than 2 px it sends `ViewportCommand::OuterPosition(placement /
  native_pixels_per_point)` (egui-winit turns it back into the same pixels, `lib.rs:2014`). Then,
  when the placement is maximized, `ViewportCommand::Maximized(true)`. A move between monitors of
  different scale makes Windows rescale the window; the size in points stays.
- Saved: see "When a layout is saved". The main window's entry is saved when it changes and on
  close, also when the close goes through the 1.5 dialog (`PensshApp::quit_now`, `app.rs:165`).

### SFTP windows

- Screens: all of 2.x, unchanged.
- Each SFTP window is a deferred egui viewport (`SftpViewport`, `sftp_viewport.rs:52`), so it
  repaints on its own: a spinner or a mouse move in one window does not redraw the main window
  or the other SFTP windows (an immediate viewport repaints its parent and every sibling). The
  window lives in a shared cell that its viewport draws (`draw_window`, `sftp_viewport.rs:229`);
  actions, layouts to save and the close go back to the app over a channel, read in the main
  window's next frame (`follow_sftp_events`, `app.rs:343`). Core wakes only that window.
- egui gives a minimized or covered window no frames of its own. Every frame of the main window
  (also while it is minimized, in `App::logic`) follows such a window from its viewport info
  (`follow_undrawn`, `sftp_viewport.rs:165`): its layout and minimized state, and a close from
  the taskbar. With nothing left to do it closes; with work left it is shown again and asks
  first (screen 2.10), and its taskbar button flashes until it comes to the front (Windows may
  keep it behind the window in front; `FLASHW_TRAY | FLASHW_TIMERNOFG`, once per close). The Quit check (screen 1.5) takes each window's newest state from core
  first.
- `PensshApp::open_sftp` (`app.rs:183`) works out the placement when the window opens and keeps
  the builder in its `SftpViewport`; `show_sftp_windows` (`app.rs:360`) passes that same builder
  every frame of the main window instead of building a new one (`SftpViewport::show`,
  `sftp_viewport.rs:140`). egui closes a viewport left out of a frame of the main window, so
  every open window is passed every frame. egui only turns builder
  fields that changed between frames into commands (`ViewportBuilder::patch`, position at
  `egui-0.37.0/src/viewport.rs:764`), so a fixed builder never pulls a moved window back.
- Placement: the `[sftp]` entry through `place`, then the cascade:
  - When another SFTP window is open and neither maximized nor minimized, the new one opens at
    the newest such window's outer top-left plus 24 px × that window's scale, right and down,
    with the saved size. If its outer rectangle would then pass the right or bottom edge of that
    monitor's work area, it goes to the work area's top-left corner instead.
  - When the saved entry is maximized, the new window opens maximized; no cascade.
- First frame: the same position check and maximize as the main window, inside the viewport's
  callback.
- Saved: when the user moved, resized, maximized or restored that window (after it settles),
  and on close **only if** the user changed it since it opened. A cascaded window that was never
  touched does not overwrite the entry, so cascades do not drift from one run to the next. The
  close is the one that goes through (`allow_close`, `sftp_viewport.rs:255`); quitting the app
  (which clears all SFTP windows, `app.rs:337`) counts as closing each one.

### When a layout is saved

Core's `WindowTracker`, one per open window, is fed each frame by the app with a plain sample:
outer rectangle in pixels (None while minimized), inner size in points, scale, maximized, and
the time. Moves and resizes make egui draw a frame (egui-winit repaints on `Moved` and
`Resized`, `egui-winit-0.37.0/src/lib.rs:581`), so the samples are current.

- It keeps the last normal rectangle: updated from samples that are neither maximized nor
  minimized; a maximized sample keeps the earlier one and sets maximized.
- A change is a different normal rectangle (more than 1 px), a different inner size (more than
  0.5 points) or a different maximized state than the last saved or opened layout. Minimizing is
  not a change.
- Saved when the layout has not changed for 1 s after a change (the app asks for a repaint after
  1 s while a change is pending, so the save happens without user input), and at once on close.
  Dragging a window writes once when it stops, not every frame.
- The first frame's own corrections (position check, maximize) count as the opened layout, not
  as a change.

### Core API (as built in step 1, `penssh_core::window_layout`)

Plain types: `Rect { x, y, width, height }` (i32 pixels), `Size { width, height }` (f32 points),
`Monitor { work_area: Rect, scale: f32, primary: bool }`, `WindowKind { Main, Sftp }`,
`SavedWindow { x, y, outer_width, outer_height, width, height, scale, maximized }` (one entry),
`WindowMinimums { main: Size, sftp: Size }`, `WindowLayout { main, sftp: Option<SavedWindow> }`
(`get(kind)`, `set(kind, window)`, `to_toml()`, `from_toml(text, &minimums)`).

- `read_layout(path: Option<&Path>, &WindowMinimums) -> LayoutRead { layout, error }`. `error` is
  `"<path>: <reason>."` (the reason always ends with a full stop); the app shows it in the banner
  "Window positions could not be read." and adds "PenSSH uses the default positions and writes a
  new file when a window moves." Minimums are raised on reading; the outer size grows by the same
  amount (times the saved scale).
- `place(saved: Option<&SavedWindow>, &[Monitor], minimum: Size, default_size: Size) -> Placement`
  with `Placement { position: Option<(i32, i32)>, outer_size: (i32, i32), inner_size: Size,
  scale, maximized }` (`to_saved()` gives the entry for a tracker). `scale` is the scale of the
  monitor the window is placed on, so the builder's position is `position / scale`. `position` is
  None only with no saved entry and no monitor list (Windows chooses). With no saved entry the
  outer size is `default_size * scale` (the frame is not known yet).
- `cascade(&Placement, newest_outer: &Rect, newest_scale, &[Monitor]) -> Placement`; a maximized
  placement is returned unchanged.
- `WindowTracker::new(opened: SavedWindow)` (from `Placement::to_saved`, or from the first sample
  when the position was unknown) settles by itself: `observe(&WindowSample)` ignores samples
  until one has its outer top-left within 2 px of `opened` (for a maximized `opened`: a maximized
  sample), or until the 10th frame; that sample counts as the opened layout, so the first
  frame's own corrections (OuterPosition after a monitor of another scale, Maximized) are not a
  change. The app calls `observe` every frame from the first; there is no `set_opened`.
  `WindowTracker::settled(opened)` skips the settling (for a layout already measured).
  `take_due(now) -> Option<SavedWindow>`,
  `time_until_due(now) -> Option<Duration>` (for `request_repaint_after`),
  `take_on_close() -> Option<SavedWindow>` (None for a window the user did not change).
  `WindowSample { outer: Option<Rect> (None = minimized), inner: Size, scale, maximized,
  at: Instant }`. The tracker returns the entry of its window; the app puts it into its
  `WindowLayout` with `set(kind, ..)` and hands the whole layout to the saver.
- `LayoutSaver::new(path)`, `save(WindowLayout)`, `take_error() -> Option<String>`
  (`"<path>: <reason>"`, given once per run), dropped after the last frame.
- `paths::local_data_dir()`, `paths::window_layout_file()`; `write_replacing` now lives in
  `penssh_core::file_write`.
- `scale_pixels(value, factor) -> i32` (rounded, held in the `i32` range) is public since step 2:
  the app uses it to turn egui's points into pixels.

### The app (as built in step 2)

- `crates/app/src/window_layout.rs`: `LayoutStart::read()` (DPI awareness, file, monitors, main
  placement, called in `main()`), `placed_builder`, `sample_from_info`, `PlacedWindow` (one per
  open window: placement, first-frame commands, tracker) and `WindowPlaces` (the layout and the
  saver; `WindowPlaces::fixed()` for the fixture app reads no monitors and writes nothing).
- egui's zoom factor (Ctrl+plus) is undone when measuring and placing: samples and placements
  stay in unzoomed points and real pixels.
- A window position banner never replaces another error in the Hosts page's single banner: it
  waits until that banner is closed.
- The saver is also dropped in `eframe::App::on_exit`, so the last change is written even if
  eframe keeps the app alive longer.

### Tests

- Unit tests in core (`window_layout.rs`), no real monitors or windows:
  - the file: written and read back; missing file; a broken file; a wrong key in `[sftp]` keeps
    `[main]`; sizes below the minimum are raised; unknown keys are ignored; the header line.
  - `place` with fixed monitor lists: no entry (centred on the primary); a window on a second
    monitor that is now gone (moved to the primary); half off the right edge (kept) and three
    quarters off (moved); title bar above the top edge (moved); spanning two monitors (kept); a
    window bigger than the work area (shrunk); a minimum bigger than the work area (top-left);
    scale 1.0 saved and 1.5 now (pixel size scaled); a taskbar on the left (work area x > 0);
    monitors left of and above the primary (negative coordinates); the 7 px invisible border at
    an edge (kept); maximized kept with a moved normal rectangle; an empty monitor list.
  - the cascade: +24 px at scale 1 and +36 px at 1.5; wrapping at the right and at the bottom
    edge.
  - `WindowTracker` with a fake clock: a drag of many samples saves once, 1 s after the last;
    maximize keeps the normal rectangle; minimize is not a change; close saves at once; an
    untouched cascaded window saves nothing on close.
  - `LayoutSaver` in a temporary folder: the newest of several quick layouts is written; drop
    writes a pending one; a failed write is reported once.
- App: unit tests for turning a `ViewportInfo` into a sample (scale; minimized gives no
  rectangle). UI tests and the preview are unchanged; the fixture app has no layout file (a test
  checks that `PensshApp::with_fixtures` saves nothing).
- No real-server tests: nothing here talks to a server.
- Manual check by the owner (listed in step 2's report): move and resize the main window and two
  SFTP windows, maximize one, quit, start again; kill PenSSH in Task Manager after a move and
  start again; with a second monitor of another scale, leave a window there, unplug the
  monitor, start again.

## Host list column widths

Not a roadmap milestone: a small feature asked for by the owner on 2026-12-16. On the Hosts page
the user can drag the borders between the columns of the host lists to make a column wider or
narrower, and a cut name or address shows in full in a tooltip. The widths are remembered.

Today the columns are fixed (`host_columns`, `crates/app/src/main_window/hosts/host_card.rs:316`):
Name 136, Login 124 and the actions 204 points wide, with gaps of 10; "User and host" takes the
rest. The Profiles card and the "From ~/.ssh/config" card both use it.

### Decisions

- **Two handles**: the border between Name and "User and host", and the border between "User
  and host" and Login. The actions column stays fixed. "User and host" still takes the rest, so
  the first handle sets the Name width and the second the Login width (dragging it left makes
  Login wider).
- **One set of widths for both cards**: dragging a handle in either card moves the same border
  in the other card in the same frame, so their columns always line up.
- **Double-click on a handle does nothing** (owner, 2026-12-16): no fit to the content.
- **Double-click on a host row does nothing** (owner, 2026-12-17): it no longer opens SFTP; a
  click selects a profile row as before, and the row buttons open SFTP or a terminal.
- **Saved in `windows.toml`** (`%LOCALAPPDATA%\penssh\windows.toml`, see "Window positions"),
  not `settings.toml`: the widths are layout of this PC like the window positions, and that file
  already has a reader that ignores unknown tables, an atomic writer off the UI thread and the
  banners for a file that cannot be read or saved.
- **Tooltip only when cut**: hovering a Name or "User and host" cell whose text is cut (drawn
  shorter than it is) shows the whole text in a tooltip. A text that fits shows nothing.

### Behaviour (screen 1.1i)

- A handle is the column border in the column-head row of a card (the row with "Name", "User
  and host", "Login"), 8 points wide, centred in the 10-point gap between the two columns. Only
  the head row has it; the rows themselves do not.
- Hovering a handle: the pointer becomes the column-resize cursor (`CursorIcon::ResizeColumn`)
  and a 2-point vertical line in `primary` is drawn on the border over the head row of **both**
  cards. While dragging, the line stays and the columns of both cards follow the pointer.
- Limits: Name and Login are at least 80 points; "User and host" is at least 120 points at the
  card's current width. A drag stops at these limits (the border does not follow the pointer
  further). With the default 900-point window the defaults fit.
- A card narrower than the stored widths allow (the window made smaller after a drag): the
  stored widths are kept, but the columns are drawn narrower: Login first, then Name, each down
  to 80, so "User and host" keeps 120 for as long as it can; below that "User and host" shrinks.
  Making the window wider again gives back the stored widths.
- What follows the widths: the Name text is cut at its column (as today, `columns.1 - columns.0
  - 34`), the address at its column, and the Login chip at the Login column's width (its
  maximum width is that width, not a fixed 128).
- A card with no rows (only the empty state, or a search with no match) has no head row and no
  handles; its widths still change with the other card.
- Search, selection, clicks, double-clicks and right-clicks on rows do not change.
- Tooltips: the egui tooltip on the hover of the cell (the text area of the Name or "User and
  host" column in that row), with the whole name or address in the normal tooltip style. Hovering
  the cell must not stop the row's click, double-click or right-click.

### The file

`windows.toml` gets one more table, written with the others:

```toml
[hosts]
name_width = 136.0   # Name column, points
login_width = 124.0  # Login column, points
```

- Saved once when a drag ends (the button is let go), not every frame, through the same
  `LayoutSaver` as the window positions (the whole layout is handed to it). A drag that did not
  change a width saves nothing.
- Reading: no table, or a key missing, not a number, not finite or below 80: that key's default
  (136 or 124). Above 2000: 2000. No banner for these (the other tables are kept as today). A
  file that cannot be read at all gives the existing "Window positions could not be read."
  banner, and the defaults.
- An older PenSSH ignores the `[hosts]` table and, when it writes the file, drops it; the
  defaults come back then. Acceptable.
- The fixture app, the design preview and UI tests never write the file (as today).

### Core API (`penssh_core::window_layout`)

- `HostColumns { name_width: f32, login_width: f32 }` with `Default` (136, 124), and the
  constants `HOST_COLUMN_MIN_WIDTH` (80.0) and `HOST_COLUMN_MAX_WIDTH` (2000.0).
- `WindowLayout` gains `hosts: HostColumns`; `to_toml()` writes the `[hosts]` table and
  `from_toml` reads it with the rules above.

### Tests

- Core: `[hosts]` written and read back; missing table and missing, wrong, non-finite, too small
  and too large values; a broken `[hosts]` keeps `[main]` and `[sftp]`.
- App (UI tests with the fixture app): dragging the Name handle of the Profiles card moves the
  border in both cards; dragging the Login handle left widens Login; a drag stops at the limits;
  a narrow window draws narrower columns but keeps the stored widths; a double-click on a handle
  changes nothing; a drag hands one layout to save when it ends (the fixture app records it
  instead of writing); a cut name shows its tooltip and a short name does not; a click on a cut
  name still selects the row.

## Milestone 8: release

After this milestone a tagged commit turns into a draft GitHub Release with a portable zip that a
user can download, unpack and run, with every licence notice the brief asks for, and every push
is checked on Windows by CI. Nothing about SSH, SFTP or the UI changes, except the About
dialog's two links, which start to work. Left for later: an installer (if the owner wants one),
code signing (decided 2026-12-09: none), automatic updates, winget or Scoop manifests.

The tooling was written on 2026-12-09 (commit 79ecf08) but never run: `.github/workflows/ci.yml`,
`.github/workflows/release.yml`, `about.toml`, `about.hbs`, `scripts/package.ps1` and the
checklist `docs/release.md`. This milestone checks it, fixes what is wrong, and runs everything
that can run without GitHub. Creating the GitHub repository, adding the remote and pushing stay
with the owner (`docs/release.md`, step 1).

### Decisions

- **Owner decisions, 2026-12-10**: the first version is `0.1.0`; `CHANGELOG.md` is hand-written and
  its section for a version becomes the release notes; the GitHub repository is **not created
  yet** and the owner is not releasing now, so nothing in this milestone may need a remote to be
  checked (everything is checked locally: `cargo about generate`, `scripts\package.ps1`,
  `scripts\check-package.ps1 -Launch`); third-party actions are pinned by commit SHA; no
  `--version` switch.
- **Exception to the `CLAUDE.md` cargo rule**: the workflows call cargo directly (see "CI calls
  cargo directly" below). Scripts run on the owner's PC still use `scripts\build.ps1` or call
  `scripts\clean-target.ps1`.
- **`about.toml` is passed with `-c about.toml`**: cargo-about looks for it next to the manifest
  given by `--manifest-path` (`crates/app/`), not in the repo root. The install needs
  `--features cli` (cargo-about 0.9.3): `cargo install cargo-about --locked --features cli`.
- **Portable zip only** for the first release (owner decision 2026-12-10: no installer for now). PenSSH keeps its data in
  `%APPDATA%\penssh` and `%LOCALAPPDATA%\penssh` and needs no registry entries, services or
  admin rights, so unpacking anywhere and running is enough; removing it is deleting the folder.
  An installer can come later without changing the app.
- **One version number, from Cargo**: `version` in `[workspace.package]` of the root
  `Cargo.toml` (`Cargo.toml:6`, now `0.1.0`). It reaches:
  - the About dialog through `env!("CARGO_PKG_VERSION")` (`crates/app/src/main_window/mod.rs:830`);
  - the exe's Properties > Details (FileVersion, ProductVersion), which winresource fills from
    `CARGO_PKG_VERSION` by itself (`winresource-0.1.34/lib.rs:186`, `:190`);
    `crates/app/build.rs:16` sets only the icon, the names and the copyright;
  - the zip's name (`scripts/package.ps1`) and the tag, which must be `v` plus that version
    (checked in `release.yml`).
  No `--version` switch: a release build is a GUI program without a console
  (`crates/app/src/main.rs:6`), so it could print nothing visible.
- **Changelog in `CHANGELOG.md`**, written by hand for users, one section per version, newest
  first. The draft's release notes come from that section, not from GitHub's generated list of
  commits.
- **No code signing** (decided 2026-12-09). The README says how to get past SmartScreen.
- **CI calls cargo directly**, not `scripts/build.ps1`: a runner starts empty every time, so
  `scripts/clean-target.ps1` has nothing to clean. The `CLAUDE.md` rule (scripts that run cargo
  call the cleanup) is for scripts run on the owner's PC; `docs/release.md` names workflows as
  the exception.
- **Release zips are built by CI only.** A zip built locally is for the dry run and is never
  uploaded by hand.
- **Third-party notices are a file next to the exe**, `THIRD-PARTY-NOTICES.html`, made by
  cargo-about when packaging, not compiled into the exe (the build would then need cargo-about
  and network access).

### What the zip holds

> **Replaced by Milestone 17** ("What the zip holds (replaces M8's list)"): the zip now holds
> only the three programs and the licence files, flat. The list below is the 0.1.0 zip.

`dist\penssh-<version>-windows-x64.zip`, with one top folder of the same name (as
`Compress-Archive -Path <folder>` makes it, `scripts/package.ps1:65`):

```
penssh-0.1.0-windows-x64\
  penssh.exe                     release build, x86_64-pc-windows-msvc, no design-preview
  README.md
  CHANGELOG.md
  LICENSE                        penssh's MIT licence
  LICENSES\e-sh-MIT.txt          e-sh's licence word for word (docs/brief.md, Licence and credit)
  LICENSES\Noto-fonts-OFL.txt    copy of crates\app\assets\fonts\OFL.txt (the fonts in the exe)
  THIRD-PARTY-NOTICES.html       every crate compiled into penssh.exe, with its licence text
  docs\guide\                    the user guide (*.md and images\), so README's links work
```

- Next to the zip: `<zip name>.sha256` with one line `<lowercase hex>  <zip name>`
  (`scripts/package.ps1:67`), the format `sha256sum -c` reads.
- The Noto fonts are compiled into the exe (`crates/app/src/ui/fonts.rs:38`, `:43`, `:48`) and
  the SIL OFL 1.1 asks that its text goes with them. cargo-about does not see them (not a
  crate), and today `scripts/package.ps1:63` copies only `LICENSES\`, which lacks the OFL.
- `docs\guide\` is about 1 MB. README.md links to `docs/guide/*.md` relatively; the same paths
  in the zip keep the links working.
- Never in the zip: anything from `%APPDATA%`, `%LOCALAPPDATA%`, `~/.ssh` or `dist\`; debug
  symbols (the release profile strips them, `Cargo.toml:109`).

### Third-party notices (cargo-about)

- Installed with `cargo install cargo-about --locked` on the owner's PC and by
  `taiki-e/install-action` in `release.yml`. Checked against cargo-about's source on GitHub
  (`src/cargo-about/generate.rs`, `src/licenses/config.rs`, 2026-12-10): `generate` takes the
  template as a positional argument and has `--fail` (non-zero exit when a crate's licence cannot
  be read or clarified), `--locked`, `-o/--output-file`, `-m/--manifest-path`, `--workspace`
  and `--target`; `about.toml` keys are `accepted`, `targets`, `ignore-build-dependencies`,
  `ignore-dev-dependencies`, `private`, and one table per crate for clarifications. So the
  command at `scripts/package.ps1:57` is right, with one change: it gets
  `--manifest-path crates/app/Cargo.toml`, so the notices list exactly what `penssh.exe` is
  built from (the root `Cargo.toml` is a virtual workspace manifest).
- `about.toml`:
  - adds `private = { ignore = true }`: PenSSH's own crates (`publish = false`) are not third
    party (as `[licenses.private]` in `deny.toml`);
  - `accepted` stays equal to `licenses.allow` in `deny.toml` (`about.toml:2` says so);
  - when `--fail` stops on a crate (a licence file it cannot match, for example ring 0.17.14,
    `Apache-2.0 AND ISC` with three licence files), add a `[<crate>.clarify]` table with the
    expression and the file with its checksum, and a comment saying why. Never widen
    `accepted` to get past it.
- `about.hbs`:
  - the intro names all three extra files: `LICENSE`, `LICENSES/e-sh-MIT.txt` and
    `LICENSES/Noto-fonts-OFL.txt` (`about.hbs:15` names only the first two);
  - anchors are unique: one licence id can appear several times (one entry per distinct text),
    so `id="{{id}}"` (`about.hbs:27`) repeats; only the first entry of each kind
    (`first_of_kind`) gets the id the overview links to;
  - the heading says the PenSSH version: the template has a `@VERSION@` marker that
    `package.ps1` replaces after generating.

### CI (`.github/workflows/ci.yml`)

- Triggers: `push` to branches only (`branches: ["**"]`, so a tag push does not run it twice),
  `pull_request`, and `workflow_call` (so `release.yml` runs it first).
  `concurrency: ci-${{ github.ref }}`, `cancel-in-progress: true`.
- Job `check`, `windows-latest`:
  - `actions/checkout`.
  - Toolchain: `rustup toolchain install` without an argument, which installs the active
    toolchain, the one `rust-toolchain.toml` pins with its targets and components (rustup 1.29.3
    help: "Install or update the given toolchains, or by default the active toolchain"); then
    `rustc --version` for the log. This replaces `rustup show active-toolchain` (`ci.yml:24`,
    `release.yml:24`), which current rustup no longer uses to install anything.
  - `Swatinem/rust-cache`.
  - `cargo fmt --all --check`; `cargo clippy --workspace --all-targets --all-features --locked
    -- -D warnings`; `cargo test --workspace --all-features --locked`.
  - The `#[ignore]` real-server tests never run in CI; CI knows no server, key or password.
  - A test that fails only on the runner (no interactive desktop, Credential Manager or pipe
    names behaving differently) is fixed to run there, or, if it truly needs the owner's PC,
    marked `#[ignore = "<reason>"]` like the real-server tests. Only the first CI run shows
    which, if any.
- Job `deny`, **`ubuntu-latest`**: `EmbarkStudios/cargo-deny-action` is a Docker action
  (`runs.using: docker` in its `action.yml`), and Docker actions do not run on Windows runners,
  so `ci.yml:38` (`windows-latest`) cannot work. `deny.toml` filters the graph to
  `x86_64-pc-windows-msvc` (`deny.toml:6`), so the result is the same on Linux. Arguments as
  now: `check`, with the action's default `--all-features` (`deny.toml:7` agrees).
- `permissions: contents: read` (already there), no secrets.
- Action versions: GitHub's own (`actions/checkout`) by major tag; third-party ones
  (`Swatinem/rust-cache`, `EmbarkStudios/cargo-deny-action`, `taiki-e/install-action`) by full
  commit SHA with the version in a comment (`@<sha> # v2.x.y`), because the release job has
  write access (owner decision 2026-12-10).

### Release (`.github/workflows/release.yml`)

- Trigger: a pushed tag `v*`. `concurrency: release`, never cancelled.
- Job `ci`: `uses: ./.github/workflows/ci.yml`.
- Job `build`, `windows-latest`, `needs: ci`, `permissions: contents: read`; checkout with
  `persist-credentials: false`, because the job runs third-party build scripts. It outputs the
  version.
  1. Checkout, toolchain and cache as in CI; cargo-about through `taiki-e/install-action`.
  2. The tag must be `v` + the Cargo version, else "Tag <tag> does not match Cargo.toml version
     <version>" (as at `release.yml:35`).
  3. `./scripts/release-notes.ps1 -Version <version> -Output dist/release-notes.md` (fails
     before the long build when the changelog is not ready).
  4. `cargo build --release --locked -p penssh --target x86_64-pc-windows-msvc` (as at
     `release.yml:42`).
  5. `./scripts/package.ps1`, then `./scripts/check-package.ps1`.
  6. `actions/upload-artifact` uploads the artifact `release`: the zip, the `.sha256` file and
     `dist/release-notes.md` (fails when a file is missing).
- Job `publish`, `ubuntu-latest`, `needs: build`, `permissions: contents: write`: downloads the
  artifact `release`, then runs only `gh release create <tag> <zip> <zip>.sha256 --draft --title
  "PenSSH <version>" --notes-file release/release-notes.md`. No checkout, no repository code.
  Only `GITHUB_TOKEN`; the write permission exists only in this job.
- The owner reads the draft, downloads and runs the zip, and publishes by hand.
- Pushing the same tag again fails at `gh release create` (the draft exists); the owner deletes
  the draft and the tag first. Not worked around.

### Changelog and release notes

- `CHANGELOG.md` at the root, `# Changelog`, then one `## <version> - <YYYY-MM-DD>` section per
  release, newest first. While a version is in work its heading is `## <version> - unreleased`;
  the date goes in when tagging. Written for users (what they can do), not commit titles. The
  0.1.0 section says "First release." and lists what milestones 4 to 7 built, in the README's
  words.
- New `scripts/release-notes.ps1 -Version <v> [-Output <file>]`: prints, or writes, the lines
  between `## <v> - ` and the next `## `, without the heading. Errors (exit code 1, one line on
  stderr): "CHANGELOG.md has no section for <v>", "The section for <v> is still marked
  unreleased", "The section for <v> is empty". It runs no cargo.

### Package scripts

- `scripts/package.ps1` (exists) changes: the cargo-about manifest path and `@VERSION@`
  above; copies `CHANGELOG.md`, `docs\guide\` (as `docs\guide\`) and
  `crates\app\assets\fonts\OFL.txt` (as `LICENSES\Noto-fonts-OFL.txt`); fails with
  "penssh.exe is older than the sources. Build it again: scripts\build.ps1" when the exe is
  older than `Cargo.lock` or the newest file under `crates\` (a stale exe is the likely dry-run
  mistake). It runs cargo (`cargo about`), so it calls `scripts\clean-target.ps1` at its end,
  per `CLAUDE.md`.
- New `scripts/check-package.ps1 [-Zip <path>] [-Launch]`, the smoke test, run locally and in
  `release.yml`. Default zip: the one `package.ps1` makes for the Cargo version. Unpacks into a
  new folder under `target\tmp\`, deleted at the end, and checks:
  - the file list is exactly the one in "What the zip holds" (nothing missing, nothing extra;
    the list of M17 now);
  - the `.sha256` file matches the zip;
  - `penssh.exe`'s `VersionInfo.FileVersion` starts with the Cargo version;
  - `THIRD-PARTY-NOTICES.html` names `eframe`, `egui`, `russh`, `tokio` and `ring`, does not
    name `penssh-core` or `egui_kittest` (a dev-dependency), contains no `{{` or `@VERSION@`,
    and contains the version;
  - `LICENSES\e-sh-MIT.txt` contains "Copyright (c) 2026 Nexetry", and
    `LICENSES\Noto-fonts-OFL.txt` contains "SIL Open Font License";
  - `-Launch` (local only, never in CI): starts the unpacked `penssh.exe`, waits 5 s, checks the
    process still runs and its main window title is "PenSSH", then closes it with
    `CloseMainWindow()` and waits for it to exit. It warns first when another `penssh.exe` runs
    (the agent pipe is per user, so the test copy shows "agent not running"; not a failure).
  Each failed check prints `FAIL: <what>`; the script ends with `OK` (exit 0) or exit code 1.
  It runs no cargo.

### About dialog links (screens 1.4, 1.4b)

`about_dialog` (`crates/app/src/main_window/mod.rs:812`) draws "Third-party licences" and
"github.com/pencodio/penssh" as plain coloured text (`mod.rs:851`, `:854`); screen 1.4
shows them as links. They become links:

- Both: pointing-hand cursor and underline on hover; one click acts once.
- "Third-party licences": looks for `THIRD-PARTY-NOTICES.html` in the folder of the running exe
  (`std::env::current_exe()`). Found: opens it with its Windows app through
  `penssh_core::local::open_with_app` (`crates/core/src/local.rs:476`). Missing: a warning note
  under the links (screen 1.4b): "THIRD-PARTY-NOTICES.html is not next to penssh.exe. It comes
  in the release zip." (A `cargo run` build, or an exe copied alone.)
- "github.com/pencodio/penssh": opens `https://github.com/pencodio/penssh` in the
  default browser through a new core function `penssh_core::local::open_url(url)`
  (`ShellExecuteExW`, verb "open", `SEE_MASK_FLAG_NO_UI`); it accepts only `https://` URLs.
  The app passes only this fixed URL.
- Both calls block (`open_with_app`'s doc says so) and run on a short-lived thread, never on the
  UI thread. A failure shows the same warning note with "Could not open <file or URL>:
  <reason>".
- The note goes when the dialog closes. Escape and Close behave as now.
- Preview: screen `1.4b` (About with the missing-file note) next to `"1.4"` (`mod.rs:420`).

### README and docs

- README gets a "Download" section first: the zip from the GitHub Releases page, optional
  SHA-256 check (`Get-FileHash <zip>`), unpack anywhere, run `penssh.exe`. SmartScreen: PenSSH
  is not signed, so Windows may say "Windows protected your PC"; choose "More info", then "Run
  anyway". Requirements: Windows 10 or 11 x64; OpenSSH Client for terminals (link to the guide
  page). Where PenSSH keeps its data (`%APPDATA%\penssh`, `%LOCALAPPDATA%\penssh`, passwords in
  Credential Manager as `penssh/<id>`) and how to remove it. The "Status: under development"
  line goes; "Build" uses `scripts\build.ps1`.
- `docs/release.md` is rewritten to match: the local dry run first, then the GitHub steps, then
  "next release" (bump `Cargo.toml`, build so `Cargo.lock` follows, add the changelog section,
  commit, tag).

### Secrets

Nothing here handles secrets. CI and the release use only `GITHUB_TOKEN`; no repository secrets
are created. `check-package.ps1`'s exact file list keeps anything of the owner's (`%APPDATA%`,
`~/.ssh`, Credential Manager) out of the zip.

### Tests

- Unit (core): `open_url` rejects a non-`https://` URL without calling Windows.
- UI tests (`crates/app/src/ui_tests.rs`, next to `the_help_menu_opens_about`, `:1207`): the
  links are found by label; clicking "Third-party licences" in the fixture app shows the 1.4b
  note when the file is missing; Close removes it. Opening is a fake in the fixture app (like
  the terminal launches the UI tests record, `ui_tests.rs:1335`), so no test starts a browser.
- Preview: `design/render.ps1 1.4b` against the mockup.
- Scripts, run locally: `release-notes.ps1` on temporary changelogs with a good, a missing, an
  unreleased and an empty section; `package.ps1` then `check-package.ps1 -Launch` on a fresh
  release build.
- CI is checked by the owner after the first push: both jobs green.
- No real-server tests: nothing here talks to a server.

## Milestone 9: resume, permissions and places

The last "Later" items of the brief, as the owner set them on 2026-12-10 (resume and pause were
added back that day, after Bitvise). After this milestone queue rows can be paused and resumed;
an upload or download cut off by a dropped network, a lost server or a closed or crashed PenSSH
goes on from the byte where it stopped, and unfinished rows come back when PenSSH starts again;
the remote pane shows each entry's permissions and owner and can change permissions (one item,
several, or a whole folder tree); each host remembers the last local and remote folder and keeps
a list of bookmarked folders. Left out: changing owner or group (chown), Windows
permissions in the local pane, a Settings page, Bitvise's preset overwrite rules and file
filters (not wanted by the owner), resuming inside a tar batch (a batch is sent again whole),
and one SSH connection shared by the SFTP windows of a host (dropped, see "Status").

### Status

Built: pause and resume, the queue journal, the Permissions and Owner columns, the Permissions
dialog and chmod, last folders and bookmarks. User docs (step 8) done, checked against the code
again 2026-12-14.

**Shared connection dropped** (owner, 2026-12-12). Step 7, "One connection for the windows of a
host", paused on 2026-12-10, will not be built: each SFTP window keeps its own SSH connection,
as M6 and M7 built it. Its section, Decisions, Secrets and Tests are taken out of this
milestone. User docs: `docs/guide/transfers.md`,
`docs/guide/permissions.md`, `docs/guide/places.md`.

### Decisions

The owner did not answer the planner's questions; the points marked "recommended, owner may
override" follow the planner's recommendation.

- **Owner names come from the listing's long names.** SFTP v3 sends only numbers (uid, gid) in
  the attributes; the names are only in each entry's `longname` (`ls -l` text). russh-sftp
  4.0's `SftpSession::read_dir` drops `longname` (`russh-sftp-4.0.0/src/client/session.rs:193`)
  and never fills `FileAttributes::user` / `group` (`protocol/file_attrs.rs:418`, `:424`). So
  the remote pane lists through a `RawSftpSession` (`opendir`, `readdir`, `close`, plus
  `readlink` and `stat` for links) on an SFTP channel of its own, the **listing session**,
  opened right after the window's first session (`ssh/connect.rs:415`). If the server refuses
  that channel, listings use the first session through `SftpSession::read_dir` as today and the
  Owner column shows uid numbers (recommended, owner may override: the other way is uid numbers
  only. This moves listings off the first session, which M7 "One SFTP channel per parallel
  slot" kept them on).
- **The Owner column shows the owner only**; the group is in the tooltip and the Permissions
  dialog (recommended, owner may override: the other way is "owner:group" in the column).
- **chmod goes over SFTP** (`setstat` with only the permissions flag), never through an exec
  channel, so it works on SFTP-only servers (internal-sftp, chroot). A tree is changed with up
  to 64 requests in flight, so latency does not multiply by the number of items (recommended,
  owner may override: the other way is `chmod -R` over an exec channel).
- **Places file**: last folders and bookmarks live in `%APPDATA%\penssh\places.toml` (folders
  only, no secrets), next to `profiles.toml` (`paths.rs:32`, `:67`). Core owns it
  (`crates/core/src/places.rs`); the app makes one `Places` store at start and passes it to
  every window, like the agent's keys (`app.rs:133`).
- **Start folders**: the last folder wins over the profile's Remote folder (recommended, owner
  may override). The profile folder (`task.rs:922`) is used when there is no last folder or it
  cannot be opened.
- **Local side too**: the local pane gets the last local folder per host and its own
  bookmarks, shared by all hosts (local folders are the same whichever server is open)
  (recommended, owner may override).
- **Resume keeps part files** instead of deleting them, except on Cancel and Discard, and
  checks them before going on (see "Pause, resume and interrupted transfers"). A **journal** in
  `%LOCALAPPDATA%\penssh\queue\` keeps unfinished rows across a restart or crash.
- **Restored rows wait**: after a restart they come back paused in the host's SFTP window and
  start only on Resume or Resume all; a note on the Hosts page names the hosts (recommended,
  owner may override: the other ways are starting them by themselves, or no note in the main
  window).
- **A part file is trusted only when it still matches**: the source has the size and modified
  time the journal recorded, the part is not longer than the source, and its last 1 MiB (or
  all of it when shorter) is byte for byte the same as the source at the same place
  (recommended, owner may override: size and time alone are cheaper but miss a part file
  changed by something else). Anything else starts the file again from its beginning.
- **Code layout**: `crates/core/src/places.rs`, `crates/core/src/sftp/permissions.rs`
  (mode text, masks, the chmod walk), `crates/core/src/transfer/journal.rs` (the queue
  journal). In the app, `crates/app/src/sftp/permissions_dialog.rs` (screens 2.12, 2.12b), so
  `window.rs` stops growing.

These change earlier milestones (owner's request of 2026-12-10, or follow from it):
- M7 "Never a half file under the real name": "A part file is deleted when its transfer fails
  or is cancelled" becomes "deleted when it is cancelled or discarded, or found not to match".
  The part file names stay; a half file is still never under the real name.
- M7 "Disconnect": "a file that was running starts again from its beginning (resume comes
  later)" becomes "goes on from where it stopped".
- M7 "The queue belongs to its window and is gone when the window closes" and "Closing with
  work left" (2.10, 1.5): closing or quitting pauses the rows and keeps them in the journal;
  the texts change as in the rebuilt mockups 2.10 and 1.5.
- M7 "The server temp folder": entries older than 1 hour are removed; for part files
  (`*.penssh-part`) the age becomes 7 days, so a part can be resumed after a weekend.
  Tar archives keep 1 hour (`TEMP_MAX_AGE`, `transfer/tar_stream.rs:48`).

### Pause, resume and interrupted transfers (screens 2.1g, 2.1h, 1.1h, 2.10, 1.5)

What happens today (M7): a lost connection stops the jobs (`Transfers::disconnected`,
`sftp/transfers.rs:424`) and Checking and Running rows become Paused; each stopped job deletes
its part file (`transfer/pipelined.rs:230`, `:269`), so after reconnecting a running file starts
again from byte 0. Closing the window stops every job and removes the local part files
(`sftp/task.rs:214`); the queue is gone. The server temp folder drops entries older than 1 hour
(`transfer/tar_stream.rs:48`). There is no pause by the user.

**Pause and resume by the user**

- Row buttons (2.1g), two small icon buttons in the action column: Checking, Waiting, Asking
  and Running rows get **Pause** (pause icon) and **Cancel** (x); Paused rows get **Resume**
  (play icon) and Cancel; Failed rows keep Retry, Done rows nothing, Editing rows Stop. The
  tooltips are "Pause", "Resume", "Cancel". `RowButton` (`transfer/queue.rs:61`) becomes the
  row's list of buttons.
- Header: **Pause all** (pause icon) while any row can be paused; otherwise **Resume all**
  (play icon) while any row is paused. Retry failed and Clear finished stay.
- Pausing a row stops its running files and keeps their part files; its slots go to the next
  rows. A tar batch that is uploading stops and its archive is deleted (the batch is sent again
  whole); a batch that is unpacking finishes first. A Checking row stops walking and checks
  again on Resume. An Asking row's question closes and comes back on Resume.
- Resume puts the row back to Waiting at its place in the queue.
- Status "Paused"; the summary adds " · <n> paused" after the failed count; while nothing runs
  the speed is left out (2.1g; the summary has no time left since 2026-12-18).
- A row the user paused stays paused after a reconnect; rows paused by a lost connection go on
  by themselves as in M7. The Log says "Paused <name>" and "Resumed <name>".

**Going on from where a file stopped** (Resume, a reconnect, Retry, or a restored row)

- Upload: the part file on the server (`.<name>.penssh-part` in the destination folder, or the
  `<random>.penssh-part` in `~/.penssh-tmp/` that the row recorded). Download: the local
  `<name>.penssh-part`. Part files are kept when a file stops for any reason but Cancel,
  Discard or a mismatch.
- **The check before going on**: the source still has the size and modified time recorded when
  the file started; the part file is not longer than the source; and the last 1 MiB of the part
  (all of it when shorter) equals the source at the same offset, read from both sides. Then the
  part is opened for writing without truncating (upload: `WRITE` only; download: the local file
  for writing at the end) and the rest is sent from that offset with the M7 pipelining. Times,
  permission copy and the final rename are as in M7.
- A check that fails deletes the part file, logs "<name>: the part sent before does not match
  any more; sending it again from the beginning." and starts at byte 0. A part file that is
  gone starts at byte 0 without a Log line.
- While it runs, the row note says "resumed at <size>" (2.1g); progress counts the bytes already
  there as done, the speed and time left count only new bytes. The Log line of the finished
  row adds "(resumed at <size>)".
- **File-exists answers** given for a row are kept with it (also in the journal), so a resumed
  file does not ask again. When the destination changed since the answer (its size or time
  differs from the one Checking saw) the dialog asks again.
- **Tar batches** are never resumed in the middle: a stopped batch is built and sent again
  whole; its files that are already in place count as done by the M7 same-size-and-time rule.
- A source that is gone fails the file with the M6 sentence ("No such file or folder").

**Closing, quitting and crashes**

- Closing an SFTP window or quitting with unfinished rows pauses them instead of cancelling
  them: jobs stop, part files stay (local ones too), the journal is written. The 2.10 body
  becomes "<r> transfers are running and <w> are waiting. Closing pauses them: the next time
  you open <title> you can resume them where they stopped." and the 1.5 hint "Quitting pauses
  transfers, which can be resumed the next time you open the host." (final text: see M12 "Queue rows"). Buttons,
  defaults and the note about opened files stay. Opened files (Editing) are not kept: their
  copies are deleted as in M7.
- After a crash or a killed PenSSH the journal is as last written and the part files are where
  they were.

**The journal** (`crates/core/src/transfer/journal.rs`)

- One file per SFTP window with unfinished rows, in `%LOCALAPPDATA%\penssh\queue\`, named with
  the PenSSH instance of M7's temp folder (the same "still running" lock) and a window number.
  It holds a version, the host key (as `places.toml`: `profile/<id>` or `config/<name>`), the
  window title and, per unfinished row: what the user picked (direction, sources, destination
  folder, the row kind), whether the user paused it, the file-exists answers given, and per
  started file the source and destination paths, the part file path, the source size and
  modified time and the bytes known to be written. Files that are done are not listed (the
  same-size-and-time rule finds them). The format is the coder's (TOML or JSON), versioned.
- Written off the UI thread with `file_write::write_replacing` (`file_write.rs:11`): when a row
  is added, paused, resumed, finished or cancelled, when the connection drops, when the window
  closes, and every 2 s at most while bytes move. Deleted when the window has no unfinished
  rows left.
- **At start**, off the UI thread (with the temp folder clean-up), PenSSH reads the journals of
  instances that no longer run. Unreadable ones are renamed `*.broken` and logged nowhere else.
  If any are left, the Hosts page shows the info banner of 1.1h: "Transfers did not finish
  last time: web-01 (3), storage (1)." with one button "Open <title>" per host (at most 3; more
  hosts end the sentence with "and <n> more") and an x that hides it until the next start.
- **When the host's SFTP window opens** (from the banner or as usual) it takes every left-over
  journal of its host key: the rows come back **Paused** with the note "interrupted", plus
  ", <size> on the server" or ", <size> on this PC" when a part file was recorded (2.1h). They
  are not counted until resumed: no size, no file count and an empty bar. While every row of
  the batch is paused like this, the summary is only "3 paused", with no bar and no percent
  (approved by the owner on 2026-12-18). The window shows the info banner "<n> transfers to
  <title> did not finish last time. They go on from where they stopped." with **Discard** and **Resume all** (primary). Nothing starts by itself.
  Resume all (also in the Queue header) resumes them once connected. The banner closes on
  either button or when no restored row is left.
- **Discard** asks first in the shape of 2.7: "Discard <n> unfinished transfers?", "Their
  half-sent parts are deleted. Finished files stay.", buttons "Discard" (danger) and "Cancel"
  (the default, Escape). It removes the rows, deletes local part files at once and remote ones
  when connected (or leaves them to the 7-day clean-up), and deletes the journal.
- Another running PenSSH never takes a journal of an instance that still runs. Deleting a
  profile deletes its journals and their local part files. A config host that is gone keeps
  its journal; its banner button opens a window that fails as for any missing host (2.1d).

**Server temp folder**: part files there (`*.penssh-part`) are removed after 7 days without a
change, tar archives still after 1 hour. Part files in destination folders are only removed by
Cancel, Discard or a mismatch.

### Permissions and Owner columns (screen 2.11)

- The remote pane gets two columns after Modified: **Permissions** and **Owner**. The local pane
  keeps Name, Size and Modified. Remote widths (mockup 2.11): Name the rest, Size 72, Modified
  116, Permissions 72, Owner 64, gap 10 (today both panes use 84 and 124,
  `pane_view.rs:548`). At the 1100-point minimum the remote Name column keeps about 140 points.
- **Permissions** text: nine characters as `ls -l` shows them after the type letter: `rwxr-xr-x`;
  set user ID shows `s` (or `S` without owner execute) in the owner's execute place, set group
  ID the same in the group's, sticky `t` / `T` in the others'. Drawn in the mono font, 12 px,
  muted colour. Empty when the server sent no permissions. A link shows its own
  bits (usually `rwxrwxrwx`), not its target's.
- **Owner**: the owner's name from the long name; the uid number when the long name could not be
  read; empty when neither is known. Elided with `…` when too wide.
- **Tooltip** over either cell: "Owner deploy (1000) · group www-data (33) · 0644" (names
  left out when unknown: "Owner 1000 · group 33 · 0644").
- **Long name parsing** (OpenSSH writes `-rw-r--r--    1 deploy   www-data   612 Nov 30 10:02
  .env`): split on runs of spaces; when field 1 is 10 characters starting with one of `-dlcbps`
  and field 2 is a number, fields 3 and 4 are owner and group. Anything else (other servers,
  short lines) gives no names. Names longer than 32 characters are not trusted.
- `Entry` (`entry.rs:18`) gains `owner: Option<String>`, `group: Option<String>`, `uid:
  Option<u32>`, `gid: Option<u32>`; `permissions` (`entry.rs:34`, filled at `sftp/remote.rs:51`)
  stays the bits `& 0o7777`. Local entries leave them None.
- **Sorting**: a click on Permissions sorts by the mode number, on Owner by the shown text in
  natural order; folders stay first and the name breaks ties, as for the other columns
  (`entry.rs:106`). `SortColumn` (`entry.rs:80`) gains `Permissions` and `Owner`.
- The fixture listing (`fixtures.rs:76`) gets the permissions and owners of mockup 2.11, so the
  previews of every SFTP screen show the columns. In `design/build-screens.js` the `rights` and
  `bookmarks` options of `sftpWindow` become the default for all SFTP screens in the step that
  draws them, and the screens are built again.
- 10 500 entries still list and scroll without stutter: the long name is parsed once in core,
  the texts (permission text, owner) are made once per listing, not per frame.

### Changing permissions (screens 2.11, 2.12, 2.12b, 2.12c)

- **Where**: the remote row menu (2.6d today, `window.rs:1410`) gets "Permissions…" (lock icon)
  after Rename (mockup 2.11). Off while not connected (like Rename), and while a permissions
  change of this window runs (tooltip "A permissions change is running."). Not in the local
  menu, not in the toolbar; no key.
- **Dialog** (2.12 for one item, 2.12b for several):
  - Title "Permissions of <name>" or "Permissions of <n> items"; subtitle "in <folder>"; lock
    icon on the blue badge; width 440 (460 with the folder part).
  - A grid with the columns Read, Write, Execute and the rows Owner, Group, Others. The Owner
    and Group labels add the name (muted) when all selected items have the same one.
  - A line of three boxes: "Set user ID", "Set group ID", "Sticky".
  - **Octal** field (mono, 120 wide): the mode as 4 digits ("0644"); hint "Same as chmod
    0644". Typing 3 or 4 digits 0–7 sets every box; other text shows the red hint "Type 3 or 4
    digits from 0 to 7." and turns Change off. Clicking a box rewrites the field.
  - **Mixed bits** (several items that differ): the box shows a dash and the field is empty
    with the placeholder "mixed" and the hint "Boxes with a dash stay as they are on each item."
    A click on a dash box makes it ticked, then empty, then a dash again. A full octal typed in
    the field removes all dashes.
  - **Folders**: when the selection has a folder (not a link to one), a part below a line:
    checkbox "Also change everything inside <name>" ("inside the <n> folders" for more),
    unticked by default. When ticked, a segmented control "Files and folders" (default) /
    "Only files" / "Only folders" and the hint "Links are not changed or followed." The choice
    applies to the selected items too: "Only files" leaves a selected folder itself unchanged.
  - Buttons Cancel and **Change** (default, Enter). Escape is Cancel. Change with nothing to
    change closes the dialog and sends nothing.
- **What Change does**: the boxes give a set mask and a clear mask (dash boxes are in neither).
  Each item gets `(old & !clear) | set`, bits `0o7777` only. An item whose bits would not change
  gets no request. A request is `setstat` with only the permissions field set (no size, times or
  owner). Selected links are skipped with the Log line "Skipped the link <name>: the
  permissions of links are not changed." (`setstat` on a link changes its target). The
  recursive walk reads folders one at a time with `read_dir` (as Delete does,
  `sftp/remote.rs:95`), never enters links, skips them silently, and keeps up to 64 `setstat`
  requests in flight on the window's first session.
- **Folder order** (as built, 264df59): a folder whose new owner bits keep `r-x` is changed
  first and read after the server answers (so a recursive 0755 repairs a tree left at 0644); any
  other folder is read with its old bits and changed at the end, deepest level first. The rule
  uses the owner bits only, because only the owner (or root) can chmod. A folder that can be
  neither read nor changed counts once in the banner. Long names are trusted only when the size,
  month, day and time fields sit where `ls -l` puts them; otherwise the row shows uid and gid. A
  broken listing channel is reopened once, then the first session lists.
- **While it runs**: the remote pane footer shows the small spinner (`PaneSnapshot::busy`,
  `sftp/mod.rs:174`) and, for more than one item, "Changing permissions… <done> of <n> items",
  with "+" after <n> while folders are still being read (2.12c). The pane stays usable;
  transfers go on. The listing is read again at the end, keeping the selection by name.
- **Log**: "Changed the permissions of <name> to rw-r--r--." for one item; "Changed the
  permissions of <n> items in <folder>." for more.
- **Errors**: each failed item logs "<path>: <reason>" (M6 sentences, `errors.rs:88`) and the
  rest goes on. At the end the error banner (2.1e): "Could not change the permissions of
  <name>." or "Could not change the permissions of <f> of <n> items.", reason the first
  failure's sentence. A lost connection stops the change with the reason "Connection lost."
  (no restart after reconnecting). Closing the window stops it; it is not a transfer, so 2.10
  does not count it.

### Last folders and bookmarks (screen 2.13)

- **Host key** in `places.toml`: `profile/<profile id>` or `config/<config host name>`, from
  `HostRef` (`ssh/plan.rs:20`). A window that could not make a plan has no key and remembers
  nothing.
- **File** (`%APPDATA%\penssh\places.toml`):

  ```toml
  # Written by PenSSH: folders only.
  [local]
  bookmarks = ['D:\Photos\2026']

  [hosts."profile/3f2a9c1e"]
  last_remote = "/var/www/shop"
  last_local = 'D:\Photos\2026'
  bookmarks = ["/var/www/shop", "/var/log/nginx"]
  ```

  Written off the UI thread with `file_write::write_replacing` (`file_write.rs:11`). Each write
  reads the file again and changes only the entry it is about (one host, or `[local]`), so
  several PenSSH processes do not undo each other's changes, except two writes of the same entry
  at the same moment (the later one wins).
- **Start folders** of a window (`task.rs:175` today: local home, remote profile folder or login
  folder):
  - Remote: the host's `last_remote` if it lists; otherwise the M6 order (profile Remote folder,
    then the login folder). A last folder that fails logs "Could not open the last folder
    <path>: <reason>" and falls back without the error banner.
  - Local: the host's `last_local` if it lists, otherwise the Windows user folder.
  - After a reconnect the window opens the folder it showed before, as in M6.
  - While a pane that has not listed yet tries its start folders, its address bar shows the
    folder being tried (`PaneSnapshot::opening`), the next one when a try fails, never "/". The
    bar stays usable: a clicked part or a typed path wins over the start folders (request
    numbers). No mockup shows this state; the bar keeps its normal style.
  - While the window connects (before the start listing), the remote bar already shows the
    host's `last_remote`, or the profile's start folder when it is a full path. A start folder
    under the home folder (`~/...`) shows only once connected.
- **When last folders are saved**: when the window closes (also when PenSSH quits), from the
  folders the panes show then. A window whose remote pane never listed leaves `last_remote` as
  it was. Two windows of one host: the one closed last wins. After a crash the last folders of
  that run are lost (accepted).
- **Bookmarks button** (bookmark icon, `assets/icons/bookmark.svg`, path in
  `design/build-screens.js`) after Up in both panes; tooltip "Bookmarks". It opens a menu under
  the button (2.13, width 320):
  - The bookmarks in the order they were added; folder icon; the pane's current folder has the
    check mark instead. Long paths are elided in the middle; the tooltip shows the full path.
    A click opens the folder like a typed path (Back returns; an error keeps the folder and
    shows the banner, the bookmark stays).
  - With no bookmarks, a muted line "No bookmarks yet."
  - A separator, then "Bookmark this folder" or, when the current folder is one, "Remove this
    bookmark", with the shortcut "Ctrl+D".
  - The remote button is off while not connected (tooltip "Not connected.").
- **Ctrl+D** in the file list adds or removes the active pane's folder (`window.rs:1275` holds
  the keys). Log "Bookmarked <path>" / "Removed the bookmark <path>".
- **Limits**: 50 bookmarks per list; at 50 "Bookmark this folder" is off with the tooltip "50
  bookmarks at most. Remove one first." Paths over 4096 characters are not saved.
- **Sharing in one process**: windows of the same host see a bookmark change the next time
  their menu opens (one `Places` store in core). Remote bookmarks of a host are shared by its
  windows; local bookmarks by all windows.
- **Deleting a profile** removes its `places.toml` entry (`main_window/hosts.rs:135`, next to
  Forget password). Config hosts that disappear from `~/.ssh/config` keep their entry.
- **File errors**: a file that cannot be read or parsed logs "Bookmarks and last folders could
  not be read: <reason>" in each window that opens, works without them, and is never written
  over in that run (so the user can fix it). A failed write shows the error banner "Could not
  save the bookmark." or, for last folders, only the Log line "Could not save the last
  folders: <reason>".
- **As built (step 6)**, where the points above left it open:
  - Core API: `penssh_core::places::Places` (`open(path)` reads on a thread of its own,
    `in_memory(data)` for fixtures and tests; `bookmarks(list)` reads memory without waiting;
    `last_folders`, `add_bookmark`, `remove_bookmark`, `save_last_folders`, `forget_host` block
    and run off the UI thread). `ssh::Settings` carries the store; `SftpHandle::bookmarks(local)`
    gives a pane's list; `SftpCommand::Bookmark { local, path, add }` changes it.
  - Two PenSSH processes take turns through a lock file next to the places file
    (`places.toml.lock`, `File::lock`), so a write never meets another one half way. A window
    reads its host's entry from the file again when it opens, so a folder another PenSSH saved
    since is used. A change that is not saved (full list, long path, broken file, failed write)
    leaves memory unchanged too.
  - While the file is broken, a bookmark change shows the banner "Could not save the
    bookmark." with the reason "Bookmarks and last folders could not be read: <reason>". Ctrl+D
    with 50 bookmarks shows the same banner with "50 bookmarks at most. Remove one first.", a path
    over 4096 characters with "The path is longer than 4096 characters.".
  - Icons of the last line: bookmark for "Bookmark this folder", x for "Remove this bookmark"
    (mockup 2.13). The line is off while the pane has not listed yet.
  - A list taller than the window scrolls; the separator and the last line always show.
  - A local last folder that does not open logs the same line as a remote one ("Could not open
    the last folder <path>: <reason>").
  - A window that could not make a plan keeps the local bookmarks (shared by all hosts) but no
    last folders; its remote button is off as for any window that is not connected.

### Path suggestions (screen 2.14)

Approved by the owner on 2026-12-12, after milestone 11 step 5. Both address bars complete
folder names while a path is typed, like `ls <prefix><Tab>` in bash.

- **What is offered**: the folders (and links the listing already knows point to folders) of the
  folder typed so far, whose names start with the last part of the text (after the last `\` or
  `/` locally, the last `/` remotely). No files. Local matching ignores letter case; remote
  matching does not. Names starting with `.` are offered only when the typed part starts with
  `.`. The list is sorted by name, ignoring case.
- **Typed text**: read as a typed path is when Enter is pressed (`completion::resolve_typed`):
  a drive (`D:\`) or `/` starts at the root, `..` goes up, anything else starts from the
  pane's folder. `~` alone or followed by a separator is the home folder: the Windows user
  folder locally, the login folder remotely (unknown until connected: then nothing is
  offered). Enter on such a text opens that folder too. A local text that is only a drive
  (`D:`) offers nothing.
- **Tab**: one match: the text becomes the folder and the separator (`\` locally, or `/` when
  the user typed `/`; `/` remotely), and the list shows that folder's folders. Several
  matches: the text grows to their longest common start (the case of the first match), the
  list opens, and each further Tab puts the next match in the box and chooses it (Shift+Tab the
  one before), round and round. No match: nothing. Tab never moves the keyboard focus out of
  the box. A Tab pressed before the folder's names arrived is done when they arrive, if the
  text did not change.
- **The list** (2.14): under the address bar, as wide as it, menu look, a folder icon and the
  name in the mono font; at most `suggestion_rows` (10, `design/tokens.json`) lines, then it
  scrolls. It opens by itself whenever the text changes and there are matches, and closes when
  there are none. Up and Down choose a line (Down opens a closed list) and put its folder in the
  box in place of the part being typed, no separator added, cursor at the end (changed by the
  owner on 2026-12-12); the list keeps the same lines while the arrows move. Arrows and Tab share
  one chosen line: Tab after an arrow goes on to the next line. Typing after that works on the
  text in the box: a separator lists the chosen folder's folders, letters filter again. Enter
  opens what is in the box; a click on a line opens it. Escape closes the list and keeps the
  text; a second Escape ends editing as before. A click elsewhere ends editing as before, a click
  inside the list (scroll track, margin) keeps editing.
- **Keyboard into and out of the bar** (owner, 2026-12-12): Ctrl+L edits the active pane's
  bar with all its text selected (again while it is edited). While the text is still what it
  was when editing started (nothing typed, no line chosen), Tab and Shift+Tab leave the bar and
  give the keyboard to that pane's list (its cursor shows); once something was typed or chosen,
  Tab completes or walks the matches as above. An Escape that ends editing also gives the
  keyboard to the pane's list. The bar has no tooltip, so Ctrl+L is not shown there.
- **While a folder loads** (owner, 2026-12-12): a folder asked for (Enter on a typed path or a
  chosen line, a bar part, a bookmark, a row, Back, Up) shows in the bar at once and stays
  there until its listing arrives; when it does not open, the bar shows the pane's folder again
  and the banner says why (`PaneSnapshot::failed_lists` counts those failures; a load that
  ends without a listing, as when the connection drops, does the same).
- **Tab between the lists**: with the keyboard in a pane's list (no text box focused), Tab
  switches to the other pane's list and no button takes the keyboard. Each pane keeps its own
  cursor row and selection while its folder stays the same; a refresh keeps them by name.
- **Which pane has the keyboard** (owner, 2026-12-12, screen 2.15): the pane with the keyboard
  draws its selected rows with the blue fill (`primary_tint`, names in `primary_dark`) and its
  cursor row with a 1px `primary` outline; the other pane keeps its selection and cursor but
  draws them grey (`selection_inactive` fill, `selection_inactive_ink` names, a 1px
  `cursor_inactive` outline).
- **Filter box keys** (owner, 2026-12-12): Ctrl+F gives the active pane's filter box the
  keyboard with all its text selected; its tooltip says "Filter by name (Ctrl+F)" (the
  placeholder stays "Filter", as in the mockups). Tab in the filter box gives the keyboard to
  that pane's list and the filter stays applied: the cursor stays on its row when the filtered
  list still has it, else it goes to the first row. Escape in the filter box clears the filter
  and gives the keyboard to the list, the cursor back on the row it was on before filtering
  (each pane remembers that row by name while its folder stays the same).
- **Reading folders** (core): the bar sends `SftpCommand::ListFolders { local, folder }` the
  first time the text needs a folder; the answer is added to `PaneSnapshot::folder_names`
  (`FolderNames { serial, folder, names }`, the newest 16 kept; `names` None when the folder
  cannot be read). Local folders are read on a blocking thread (network drives); remote
  folders through the listing session, outside the listing gate. It does not change the pane's
  folder, history, loading state or banner. A folder that cannot be read logs "Could not read
  <path> for suggestions: <reason>" and offers nothing; while not connected there is no
  remote answer and no Log line, and the bar asks again once the window is connected. `PaneSnapshot::home` gives the home folder for `~`.
- **Cache** (app): the names of each folder are kept while the box is open (local folders
  ignoring letter case) and forgotten when editing ends, so typing on in the same folder does not read it again. Answers for a folder
  the text no longer names are kept but not shown.

### Secrets

The places file and the queue journals hold folder and file paths, sizes, times and byte counts
only, never file contents or secrets. Nothing new goes to files, logs, the Log tab, command
lines or environment variables; permissions changes send only paths and mode bits.

### Tests

- Unit (core): long name parsing (OpenSSH lines, a name with spaces after the date, a short or
  odd line, a 40-character name); the permission text for `0o644`, `0o4755`, `0o2750`,
  `0o1777`, `0o4644` (`S`) and None; set/clear masks with dash bits over several modes; octal
  text (3 and 4 digits, `8`, empty); the recursive filter (files only, folders only) and link
  skipping on a fake tree; `places.toml` read, write, the per-entry merge with two writers, the
  50 limit, a broken file not written over, a deleted profile's entry removed; start folder
  order (last, profile, login) with a failing last folder.
- Unit (resume): row states and buttons for Pause, Resume, Pause all and Resume all; a user
  pause survives a fake reconnect, a lost-connection pause does not; the part check (same tail,
  a changed byte in the tail, a part longer than the source, a changed source time, a missing
  part) on temporary files and the fake session; the resume offset and progress counting; a
  kept file-exists answer, and the question again when the destination changed; the journal:
  write, read, version, a broken file, the 2 s throttle with a fake clock, adoption only of
  journals of instances that no longer run, deletion when the queue empties and on profile
  delete; the temp clean-up ages (part 7 days, archive 1 hour).
- UI tests (`egui_kittest`, `crates/app/src/ui_tests.rs`): Permissions and Owner only in the
  remote pane, with the tooltip; sorting by both; "Permissions…" only on remote rows and off
  while disconnected; 2.12 and 2.12b (defaults, Enter, Escape, the octal field and the boxes
  follow each other, the dash cycle, the folder part only with a folder, Change sends the
  masks); the footer text of 2.12c; the Bookmarks menu (add, remove, open, empty line, the 50
  limit, off while not connected) and Ctrl+D; the Pause, Resume and Cancel row buttons and
  their tooltips, Pause all / Resume all; the 2.1h banner (Resume all, Discard with its
  confirmation, Cancel is the default); the 1.1h banner (one button per host, "and <n> more",
  the x); the new 2.10 and 1.5 texts.
- Preview: 1.1h, 2.1g, 2.1h, 2.10, 1.5, 2.11, 2.12, 2.12b, 2.12c and 2.13 from fixtures, compared with the mockups
  (`design/render.ps1`), and the other SFTP screens again with the new columns.
- Real tests (`--ignored`), only on `cayhost-buondua` in `~/tmp/penssh-test-<random>` (created
  and removed by the test):
  - the listing shows the login user as owner of the files the test made, and their modes;
  - chmod of one file to `0640`, read back with `stat`; a recursive "Only files" change on a
    tree of 300 files with a link to a folder outside the tree: every file changed, folders and
    the link's target unchanged;
  - resume: a 64 MiB upload and a 64 MiB download stopped half way by closing the destination
    handle go on after the reconnect from the part's size (Log "resumed at"), and the result
    matches the source byte for byte with its time kept; the same after the handle is dropped
    and a new one adopts the journal (a restart); a part file changed on the server before the
    resume makes the file start again from byte 0; Pause and Resume of a running upload; Cancel
    of a paused row leaves no part file.

## Milestone 10: keys made simple

The owner's complaint of 2026-12-10: the profile dialog has Login with Key / Password / Agent
and a typed key path with Browse…, the Keys page has its own list with Unlock key…, and nothing
shows how the two relate. Terminals and SFTP windows also treat a locked key differently: an
SFTP window asks in PenSSH (M6 "Login"), a terminal lets `ssh.exe` ask in the console. The
owner wants: "create a profile, import a key, and it just works." A first plan with a central
keychain was rejected the same day (keys are meaningless strings to users; choosing one when
making a profile is hard). This is the owner-approved model.

After this milestone each profile owns its key: Login with is Key or Password, and Key shows
the profile's key file with Import key… or Change…. PenSSH keeps only the path. There is no
Keys page and no sidebar: the main window is the hosts list at full width, Settings is a small
dialog behind a gear button, and a status bar at the bottom shows the unlocked keys with Lock
all. The built-in agent stays, out of sight: the first time a terminal or SFTP window uses a
locked key, PenSSH asks for the passphrase once, keeps the key in memory until the lock timer
runs out, and terminals reach it through the agent, so `ssh.exe` never asks. Left out:
generating keys, copying a public key to a server, a "Rotate key" helper, settings
other than the two in the dialog.

This is a milestone of its own, not a step of milestone 9: it touches the main window, the
agent and the terminal arguments, not the SFTP windows or transfers of M9, so the two can be
built side by side and this one can ship first.

### Decisions

Every point below was approved by the owner on 2026-12-10.

- **Each profile owns its key** (owner, 2026-12-10). Login with is Key or Password; the Agent
  choice goes. Only the path is stored, in `key_file` as today (`Profile::key_file`,
  `crates/core/src/profiles/mod.rs:47`); the key is never copied.
- **No Keys page, no sidebar** (owner, 2026-12-10). The pages Hosts / Keys / Settings
  (`Page`, `crates/app/src/main_window/mod.rs:39`; `sidebar`, `mod.rs:682`) and
  `crates/app/src/main_window/keys.rs` (the Keys page) go. The View menu's page items go with
  them (`mod.rs:648`-`:661`). The passphrase dialog design stays (screens 1.6, 1.6b).
- **The agent stays, hidden.** Its pipe, its key list in memory and the lock timer stay as in
  M5. Keys are added to it when they are first used, not by the user.
- **One unlock per key file.** Several profiles with the same key share one unlocked key: the
  agent finds unlocked keys by SHA256 fingerprint (as SFTP login already does,
  `crates/core/src/ssh/auth.rs:53`-`:78`).
- **Terminals ask in PenSSH.** Before a terminal starts for a profile whose key is locked,
  PenSSH unlocks it (saved passphrase, or the dialog of screen 1.6). Cancel opens no terminal
  (owner, 2026-12-10).
- **A public key file for ssh.exe** (owner, 2026-12-10; this changes the brief's "the app never
  copies, converts or writes key files" for public keys only, see "Brief changes"). The
  terminal gets `-i <public key file> -o IdentitiesOnly=yes`, so `ssh.exe` signs with the key
  in the agent and only that key. This also makes `.ppk` keys and encrypted PEM keys without a
  `.pub` work in terminals: `ssh.exe` cannot read their public part (`KeyFileInfo::public`,
  `crates/core/src/agent/keys.rs:23`), and today such a profile fails in a terminal
  (`ssh_args_for_profile` passes the private file, `crates/core/src/terminal.rs:122`-`:128`).
- **Config hosts stay as today**: `ssh <name>` with `-o IdentityAgent=<pipe>`
  (`ssh_args_for_config_host`, `terminal.rs:152`); ssh reads their IdentityFile itself, and SFTP
  windows use their IdentityFiles as M6 says. One exception (owner, 2026-12-28): when
  `~/.ssh/config` includes PenSSH's generated config (M11) and the host has the alias of a key
  profile, ssh reads that profile's block too, with its public key file. PenSSH then unlocks the
  profile's key first, as for the profile; with a locked key ssh would print `Load key
  "….pub": invalid format`. Cancel opens no terminal; a key file that is gone or unreadable
  opens it anyway, as the host's own IdentityFile may still log in.
- **Lock timer** (owner, 2026-12-10): 15 minutes, 1 hour (the default, as today), 4 hours or
  "Until PenSSH closes" (today "Never", `LockAfter::label`, `crates/core/src/agent/list.rs:43`;
  only the label changes, the stored value stays `never`). Closing PenSSH always wipes every key.
  When a terminal starts with a key that would lock within 60 seconds, that key's lock timer
  starts again from now for a full lock period, so ssh can still sign (cd013d5).
- **Settings is a dialog** (owner, 2026-12-10), opened by a gear button next to the search box
  and by File › Settings…. It holds the lock time and the default terminal (today the first
  terminal found on `PATH`, `terminal::default_terminal`, `terminal.rs:60`; M4 said "a Settings
  page to choose it comes later").
- **Where the two settings are saved**: `%APPDATA%\penssh\settings.toml` becomes a file PenSSH
  writes, with `[keys] lock_after` and `[terminal] default` next to the existing `[transfers]
  parallel` (today PenSSH only reads it, `crates/core/src/settings.rs:1`-`:10`). Saving keeps
  the other values but not comments (owner, 2026-12-10).
- **`keys.toml` is no longer needed.** At the first start of the new version its `lock_after`
  is copied to `settings.toml` (when `settings.toml` has none) and its `[[key]]` paths are used
  once by the migration below; the file is then left as it is (never written or deleted), so an
  older PenSSH still reads it.
- **Status bar**: hidden while no key is unlocked and the agent runs (owner, 2026-12-10).
- **One-line profile dialog subtitle and the default terminal in Settings** (owner,
  2026-12-10).
- **Open ~/.ssh/config** (owner, 2026-12-10): a button on the config hosts' card and File › Open
  SSH config… open the file in the user's editor. PenSSH still never writes or creates it and
  keeps reading it again when it changes (M4).

Brief changes (the owner approved the model on 2026-12-10; the caller updates the brief):
- "Private keys: the app never copies, converts or writes key files" gets: "except the public
  key, written to `%LOCALAPPDATA%\penssh\public\` for `ssh.exe`".
- "Keys screen: list loaded keys (fingerprint, comment), Unlock, Lock, Remove" and "'Unlock key'
  reads the key file" become: "no Keys screen; a key is unlocked the first time a profile uses
  it; the status bar shows the unlocked keys and Lock all".
- The brief's planned screens list (1.3 keys) and "Main window: … a 'Keys' screen" change the
  same way.

These change earlier milestones:
- M4 "Profile store": `login` is `key` or `password`; `agent` is still read and migrated (see
  "Migration"). Missing `login` means `key` (today `agent`, `profiles/mod.rs:22`-`:24`).
- M4 "Edit profile and New profile": Login with Key / Password / Agent and "Key file" with
  Browse… become Login with Key / Password and the Key field below. "Choose a key file."
  becomes "Import the key file this server accepts." New profiles start with Key and no file.
- M4 "Import": a config host without IdentityFile gives Key with no file (today Agent,
  `profiles/mod.rs:289`-`:293`).
- M4 "Terminals": the arguments for Key change as in "Terminals".
- M5 "Keys page", "Agent card" and the screens 1.3, 1.3b, 1.3c, 1.3d go; "Key list" keeps only
  the migration use; the agent card becomes the status bar.

### Main window (screens 1.1 to 1.1h, 1.7b)

- No sidebar: the menu bar, then the Hosts page at the full width of the window, then the
  status bar. Everything else on the Hosts page stays as M4 and later milestones say.
- **Toolbar**: New profile on the left; the search box and then a "Settings" button with the
  gear icon on the right (owner, 2026-12-17: the text sets it apart from the small gear of each
  profile row; it was a 32 × 32 icon button). It opens the Settings dialog (1.7).
- **Profile row gear** (owner, 2026-12-17): the Edit profile button of a profile row shows a
  small gear (14) in place of the three dots.
- **File menu**: New profile, Open SSH config…, Settings…, a separator, Quit (today New
  profile, separator, Quit, `mod.rs:643`-`:647`). The View menu goes (it only switched pages,
  `mod.rs:648`-`:661`); the menu bar is File and Help.
- **Open ~/.ssh/config** (screen 1.1): a small button with the file icon at the right of the
  "From ~/.ssh/config" card's header (drawn today by `host_card`, `hosts.rs:690`, with the
  title at `hosts.rs:431`), always shown, also while searching; File › Open SSH config… does
  the same.
  - It opens `%USERPROFILE%\.ssh\config` with core's `open_with_app`
    (`crates/core/src/local.rs:476`), off the UI thread: the app Windows has for the file,
    else the Windows "Open with" dialog (the file has no extension, so Windows usually asks
    until the user ticks "Always use this app"). A cancelled "Open with" is no error.
  - When the file does not exist (the card shows "No ~/.ssh/config file.", `hosts.rs:418`),
    the button and the menu item are off, with the tooltip "There is no ~/.ssh/config file.
    PenSSH never creates or writes it." Nothing is created.
  - When opening fails, the error banner (1.1c): "Could not open ~/.ssh/config." with the
    reason from `open_with_app`.
  - After the user saves the file in the editor, the hosts list changes by itself (M4 "Read
    again by itself"); there is no Reload button.
- **Status bar**, 28 px, white, a line on top, 12 px text, at the bottom of the window:
  - keys unlocked: green dot, "1 key unlocked" / "N keys unlocked", muted "· the first locks in
    M min" (minutes rounded up as in M5; left out with "Until PenSSH closes"), and a
    small Lock all button (lock icon) that wipes every key at once, as M5's Lock all;
  - agent not running (screen 1.7b): red dot, bold red "Agent not running." and, muted, the
    reason and "terminals ask for passphrases" (the reason is the pipe error, as on the old
    1.3d, or "Both agent pipes stopped working: <error>" when both pipes stopped while
    PenSSH ran; one stopped pipe shows in the error banner instead, see "The pipe");
  - otherwise the bar is hidden and the cards use its space.
- The Login column chips: a key profile shows its file name (as today); a key profile with no
  file shows a yellow chip with the warning icon, "No key" (screen 1.1); Password as today.
  The "Agent" chip (`hosts.rs:1330`) goes.

### Profile dialog (screens 1.2, 1.2b, 1.2d, 1.2e, 1.2f)

Drawn today by `MainWindow::profile_dialog` (`crates/app/src/main_window/hosts.rs:890`).

- The subtitle becomes one line, "Saved in %APPDATA%\penssh\profiles.toml, with no passwords."
  (today two lines, `hosts.rs:906`), so the dialog fits 600 px with the key's extra lines.
- **Login with**: two segments, Key and Password (today three, `hosts.rs:982`-`:1003`,
  `login_index` `:1297`).
- **Key** (Login with Key; replaces "Key file" with Browse…, `hosts.rs:1005`-`:1032`):
  - **No key yet** (screen 1.2e): a white box, dashed border, key icon, muted "No key yet", and
    a small primary button "Import key…" (import icon) at the right. Hint under it: "The private
    key file this server accepts. PenSSH keeps only its path."
  - **Key set** (screens 1.2, 1.2f): a white box, line border: key icon; the file name in bold,
    the type chip ("ED25519", "RSA 4096 · PPK v3", as M5) and the state chip (green "Unlocked"
    or grey "Locked"); under it the path in mono 12 px muted; a "Change…" button at the right.
  - **Under the box**, each on its own line: the warnings of M5 in the warning style ("No
    passphrase: anyone who copies this file can log in", "Other Windows accounts can read this
    file"); then, when its passphrase is saved in Credential Manager, a green lock icon,
    "Passphrase saved in Windows Credential Manager" and a small Forget button, which deletes
    `penssh/key/<fingerprint>` at once (as Forget for passwords, M6). Several profiles with the
    same key share that saved passphrase.
  - The type, state, warnings and saved passphrase are read by core off the UI thread when the
    dialog opens and when the key changes; until then only the name and path show.
- **Import key… / Change…** open the Windows file picker titled "Choose the key file" in
  `~/.ssh` (all files). The file is checked at once, in core and off the UI thread, with M5's
  reading (`read_key_text`, `inspect`, `crates/core/src/agent/keys.rs:72`, `:93`). Refused
  files keep the old value and show a red line under the box:
  - a public key (`inspect` says "Not a private key file", `keys.rs:130`, and the name ends in
    `.pub` or the text starts with `ssh-`, `ecdsa-` or `sk-`): "<name> is a public key. Choose
    the private key file next to it (the one without .pub).";
  - anything else `inspect` refuses: "<name> is not a private key file PenSSH can read.";
  - a file that cannot be read: "<name> could not be read: <reason>."
  A good file is taken: the box shows it; the path is kept in the `~/…` form when it is under
  the user folder (as Browse… does today, `hosts.rs:1175`). Nothing is copied.
- Switching Login with to Password and back keeps the chosen key until Save; Save with Password
  stores no key (as today, `profiles/mod.rs:258`).
- **Save**, field checks (M4 `validate`, `profiles/mod.rs:227`-`:234`): Key with no file:
  "Import the key file this server accepts." on the box with a red border (screen 1.2b); a file
  that is gone: "No file at <path>." with "Change…".

### Migration of profiles.toml

Read every time the file is read (`ProfileStore::read`, `crates/core/src/profiles/store.rs:138`),
so a file written by an older PenSSH is handled too. Only profiles with `login = "agent"`
change; each becomes `login = "key"` with a `key_file` chosen like this, first match wins:

1. its own `key_file`, when not empty (a hand-edited file);
2. the first IdentityFile of the `~/.ssh/config` host whose name equals the profile's host,
   or whose HostName equals it (one match only; with several matches this step is skipped);
3. the only key of `keys.toml` (`[[key]]`), when it lists exactly one;
4. the only one of `~/.ssh/id_ed25519`, `~/.ssh/id_ecdsa`, `~/.ssh/id_rsa` that exists, when
   exactly one does;
5. otherwise an empty `key_file`: the row shows "No key", and Terminal or SFTP on it opens Edit
   profile with the Key box marked and "Import the key file this server accepts." instead of
   connecting.

Lossless: before the first rewrite, the file as it was is copied to
`%APPDATA%\penssh\profiles.toml.before-keys` (once; never overwritten when it exists), and the
migrated profiles are saved at once (temporary file, then rename, as M4), so the file and the
app agree. A file that cannot be read is never migrated or written (M4). The Hosts page shows
no message about the migration.

### Using a key (screens 1.6, 1.6b)

The agent holds unlocked keys as in M5 (memory only, lock timer, Lock all, wiped on close). A
key is unlocked the first time something needs it:

- **SFTP windows**: as M6 "Login" (`auth.rs:82`-`:101`): an unlocked key with the same
  fingerprint is used; otherwise the saved passphrase, otherwise the 2.4-style prompt in that
  window; the key is then handed to the agent (`AgentCommand::AddUnlocked`,
  `crates/core/src/agent/mod.rs:190`), so terminals and other windows use it too. Unchanged,
  except that the agent no longer writes the path to `keys.toml`.
- **Terminals of a key profile**, while the agent runs (`AgentSnapshot::serving_pipe`,
  `agent/mod.rs:156`), before anything starts:
  1. no key file: Edit profile opens as in "Migration" step 5; no terminal;
  2. the file is gone or cannot be read: error banner (1.1c) "Could not open a terminal for
     <profile>." with "<path>: <reason>. Choose another key in Edit profile.";
  3. a key with the same fingerprint is unlocked: the terminal opens at once;
  4. the key has no passphrase, or its saved passphrase works: it is unlocked without a
     dialog, then the terminal opens;
  5. otherwise the main window comes to the front with the passphrase dialog (screen 1.6):
     title "Unlock <file name>", the path and type under it, the line "<profile> logs in with
     this key. PenSSH asks once; until the key locks, terminals and SFTP windows of every
     profile with this key log in without asking.", Passphrase, "Remember in Windows Credential
     Manager" (off) with the hint "Then PenSSH unlocks it without asking. Forget it in Edit
     profile.", and the buttons Cancel and "Unlock and open terminal" (primary, terminal icon).
     A wrong passphrase empties and marks the field with "Wrong passphrase. Try again." (1.6b).
     Unlock unlocks into the agent (Remember saves `penssh/key/<fingerprint>` only after it
     worked, as M5), then opens the terminal. Cancel or Escape opens no terminal.
  The same steps run for Open terminal in an SFTP window (`terminal_for`, `hosts.rs:226`). The
  dialog is the one the main window already shows for agent prompts (`mod.rs:519`-`:522`,
  drawn in `keys.rs:443`, which moves to a new `main_window/unlock.rs` when `keys.rs` goes).
- **Terminal arguments** (key profile, agent running): `-o IdentityAgent=<pipe> [-p <port>]
  -i <public key file> -o IdentitiesOnly=yes [-J <jump>] [<user>@]<host>`. When the agent does
  not run: as today, `-i <private key file> -o IdentitiesOnly=yes` (`terminal.rs:122`-`:128`),
  and `ssh.exe` asks in the console. Password profiles and config hosts do not change.

### Public key files

- Folder `%LOCALAPPDATA%\penssh\public\`, made when first needed. One file per key,
  `<fingerprint>.pub`, where `<fingerprint>` is the base64 part of the SHA256 fingerprint with
  `+` → `-`, `/` → `_` and no `=`.
- Content: one line in OpenSSH form, `<algorithm> <base64> <key file name>`, from the public
  key the agent holds, written (temporary file, then rename) each time a terminal needs it.
- Only public keys are written there. The folder is never cleaned up (the files are tiny and
  not secret); deleting it does no harm.

### Settings dialog (screen 1.7)

- Opened by the gear button or File › Settings…; title "Settings" with the settings icon,
  460 px wide; Cancel (also Escape) and Save.
- **Lock unlocked keys after**: a drop-down with 15 minutes, 1 hour (default), 4 hours, Until
  PenSSH closes (`LockAfter`, `list.rs:19`); hint "PenSSH asks for a key's passphrase the first time a terminal or SFTP
  window uses it, then keeps the key in memory for this long. Closing PenSSH always locks every
  key." A new time applies as M5 says (each key locks that long after it was unlocked).
- **Default terminal**: a drop-down of the terminal kinds (`TerminalKind::ALL`, as in the
  profile dialog); hint "For ~/.ssh/config hosts and profiles that do not choose a terminal."
  With no saved choice it shows the one found today (`terminal.rs:60`). A saved kind that is
  not installed stays chosen; opening a terminal then gives the M4 error banner.
- Under them, the grey note: "Unlocked keys stay in PenSSH's memory only. Terminals reach them
  through the pipe <pipe name>, open to your Windows account only."
- Save writes `settings.toml` (temporary file, then rename) and applies at once; a write error
  shows in red above the buttons and keeps the dialog open. The SFTP windows' parallel limit
  is still read as M7 says.

### Secrets

As in M5 and M6: passphrases only in Credential Manager (`penssh/key/<fingerprint>`,
`secrets::key_target`, `crates/core/src/secrets.rs:67`), decrypted keys only in PenSSH's
memory. The public key files and `profiles.toml.before-keys` hold no secrets. No passphrase,
private key or password goes on a command line, into a file, the Log tab or the environment;
the passphrase field is wiped when the dialog closes.

### Tests

- Unit (core): migration (each of the five steps, several matches skipped, the backup written
  once and never overwritten, a broken file untouched, `password` and `key` profiles unchanged,
  missing `login` read as `key`); the key checks (a `.pub`, a text file, an unreadable file);
  the dialog's key info (type, warnings, saved passphrase) for the test keys of
  `crates/core/src/agent/test_keys/`; terminal arguments (agent running → public file, agent
  down → private file, password, config host); one unlock serves two profiles with the same
  file; the public file name and line for an ED25519 and an RSA key; `settings.toml` read and
  written with the three values, and `lock_after` taken from `keys.toml` once.
- UI (`egui_kittest`, fixtures): no sidebar; the gear and File › Settings… open 1.7; the status
  bar's three states and Lock all; Login with has two segments; Import key… with a fixture file
  shows it; a public key file is refused with its message; Save with no key marks the box;
  Terminal on a locked fixture key shows 1.6 and launches nothing; Cancel launches nothing;
  Unlock launches a command with `IdentityAgent` and the public file; Terminal on a "No key"
  profile opens Edit profile; Open ~/.ssh/config and File › Open SSH config… ask core to open
  the file (fixtures record the request, nothing starts) and are off with their tooltip when
  the file is missing; previews of 1.1, 1.1b, 1.2, 1.2b, 1.2d, 1.2e, 1.2f, 1.6, 1.6b,
  1.7 and 1.7b against the mockups.
- Real (`--ignored`, `cayhost-buondua` only, nothing changes on the server): a test agent on a
  test pipe unlocks `~/.ssh/servers_rsa`, its public file is written to a temp folder, and `ssh
  -F none -o BatchMode=yes -o IdentityAgent=<pipe> -i <public file> -o IdentitiesOnly=yes
  <user>@<host> true` succeeds with the user and host of `cayhost-buondua` from
  `~/.ssh/config` (`BatchMode` proves ssh never asks). Not run while another agent runs real
  tests.

### Steps

One after another (they share `hosts.rs`, `mod.rs` and the agent):
1. Core (penssh-coder): migration with the backup, Login default and checks, the key-file
   check and the dialog's key info, the agent finding keys by fingerprint and no longer writing
   `keys.toml`, `settings.toml` read and written.
2. Terminals (penssh-coder): unlock before a terminal (1.6, 1.6b), public key files, the new
   ssh arguments, the "No key" and missing-file cases, the real test.
3. UI (penssh-coder-sonnet, then a review): main window without sidebar (toolbar gear, File
   menu, status bar, Open ~/.ssh/config), the profile dialog's Key field, the Settings dialog,
   removing the Keys page, previews and UI tests.
4. Docs (penssh-docs): user guide and the brief changes listed above.

## Milestone 11: Other programs use the profiles

The owner's goal of 2026-12-10: PenSSH profiles cover every SSH login. The owner, and normal
users on other PCs (who usually have no `~/.ssh/config` and no loose key files), should not have
to care about any other config. Any AI coding agent on the PC (Claude Code, Codex, Gemini CLI)
should be able to reuse the profiles to connect, learning how from PenSSH itself, without
instruction files written for each AI.

**Key store dropped** (owner, 2026-12-12). The milestone first planned a store of private keys
copied into PenSSH and encrypted with DPAPI (Import, Export, a `key` field in profiles, step 6).
It is not built. Profiles keep the path of their private key file, as M10 says
(`Profile::key_file`, `crates/core/src/profiles/mod.rs:48`), with the passphrase optionally in
Credential Manager. Reasons: everything works with key files already; a DPAPI copy is lost when
the Windows account or the PC changes; and it only protects against other Windows accounts and a
stolen disk, not against programs of the same user.

After this milestone:
- **Plain ssh reaches every profile.** PenSSH writes `%LOCALAPPDATA%\penssh\ssh_config` with one
  Host block per profile. One click (after a confirmation) adds an `Include` of it to
  `~/.ssh/config`, so `ssh web-01`, `scp` and `sftp` work wherever the ssh of Windows
  (OpenSSH for Windows) runs: cmd, PowerShell, Windows Terminal. Git Bash and MSYS2 run their
  own ssh, which cannot use PenSSH's agent pipe; there, and for AI agents, `penssh ssh` is the
  way.
- **A command line, `penssh`**, the long-term way in for AI tools (owner, 2026-12-10):
  `--help` (built from the code's own command list, so an AI can learn the tool from it),
  `--version`, `list`, `status`, `request` and `ssh`, with stable `--json`. `penssh request`
  lets an AI ask the user for access before it connects. `penssh ssh` works without the
  Include and also logs in to password profiles, through `penssh-askpass`. `penssh scp` comes
  later.
- **Host keys are confirmed in PenSSH.** An unknown or changed host key met by `penssh ssh` or
  by plain ssh through the generated config is shown in PenSSH's own host key dialog, never as
  a question in the terminal.
- **Programs ask first.** The first time a program outside PenSSH wants a profile's key or
  password, PenSSH names the program and the profile and asks: Deny, Allow once, Allow for 1
  hour or Allow until PenSSH closes. A locked key asks for its passphrase in the same prompt.
  Every grant, denial and use is listed in a Program access log.

Left out (owner, 2026-12-10): an editor for `~/.ssh/config`, key tools (generate, convert, copy
to a server), instruction files for each AI, an MCP server. The "Open ~/.ssh/config" button of
M10 stays. M9 step 7 (shared connection) was dropped (owner, 2026-12-12). Terminals of password profiles still let
`ssh.exe` ask in the console (see Decisions).

### Decisions

Points marked "owner, 2026-12-10" were agreed with the owner when the milestone was scoped.
Points marked "recommended" were the planner's recommendations; the owner approved all of them
on 2026-12-10 (see "Agreed with the owner"). Points marked "open" came from the review of
2026-12-10 and are listed under "Questions for the owner"; the spec follows the recommendation
until the owner answers.

- **Keys stay where they are** (owner, 2026-12-12, see above): a profile names its private key
  file, as M10 says; PenSSH never copies, moves or deletes it. The Decisions of 2026-12-10 about
  a key store (keys copied into `%APPDATA%\penssh\keys\` with DPAPI, a `key` field naming a
  stored key, unused stored keys kept) are withdrawn.
- **The generated ssh config** (owner, 2026-12-10) is `%LOCALAPPDATA%\penssh\ssh_config`
  (`paths::local_data_dir`, `paths.rs:41`), written by core on a thread of its own, atomically
  (temporary file, then rename, `file_write::write_replacing`, `crates/core/src/file_write.rs:11`),
  at start and after every change of the profiles.
- **Add to ~/.ssh/config** (owner, 2026-12-10; this changes the brief's "never write that file"
  and M10's "PenSSH still never writes or creates it"): after a confirmation that shows the exact
  lines, PenSSH puts two lines at the top of `~/.ssh/config` (a comment and the `Include`) and
  changes nothing else; it creates the file when it is missing. At the top, so a PenSSH profile
  wins over a `~/.ssh/config` host with the same name (recommended).
- **The command is `penssh`, a console program of its own** (owner, 2026-12-10, for the
  name; recommended, for the layout). The app `penssh.exe` is a GUI program in release builds
  (`#![windows_subsystem = "windows"]`, `crates/app/src/main.rs:6`): `cmd.exe` does not wait
  for it and PowerShell loses its exit code, so an AI would see no output. So a new crate
  `crates/cli` builds two console programs, `penssh-cli.exe` and `penssh-askpass.exe`; the
  package ships them as `cli\penssh.exe` and `cli\penssh-askpass.exe` next to the app, and Add
  to PATH adds that `cli` folder. (**Replaced by M17**: the zip is flat, and Add to PATH copies
  the programs into `%LOCALAPPDATA%\penssh\cli`; the name and the reasons stay.) Typing `penssh` anywhere then runs the command line; `penssh`
  with no arguments prints the help, `penssh open` starts the app. (Cargo cannot build two
  programs named `penssh` in one workspace, so the name changes only in the package; tests run
  `penssh-cli.exe` from `target`.)
- **JSON is stable**: every `--json` output is one object with `"format": 1` first; later
  versions only add fields, and a change that breaks readers raises `format`.
- **`penssh ssh` builds the ssh arguments itself** (recommended), the way a terminal does
  (`terminal::ssh_args_for_profile`, `crates/core/src/terminal.rs:115`), instead of
  `ssh -F <generated config>`: `-F` would drop the user's `~/.ssh/config`, so `Host *` defaults
  and ProxyJump hops named there would stop working. It works without the Include all the same.
- **Only the ssh of Windows** (recommended, open) (OpenSSH for Windows) can use PenSSH's agent pipe and run
  `penssh host-key`. Git's ssh in Git Bash (what Claude Code uses on Windows) and MSYS2's ssh
  cannot reach a `\\.\pipe\` agent, so plain `ssh web-01` through the Include fails there.
  `penssh ssh` therefore always runs `<System32>\OpenSSH\ssh.exe` by its full path (the folder
  from `terminal::system_directory`, `crates/core/src/terminal.rs:304`), never the first
  `ssh.exe` on PATH (`terminal::find_ssh` looks at PATH first, `terminal.rs:268`-`:287`). The
  help, Settings and the guide tell AI agents to use `penssh ssh`.
- **Key profiles log in with keys only** when other programs use them: the generated config and
  `penssh ssh` set `PreferredAuthentications publickey` for key profiles, and `penssh ssh`
  adds `BatchMode=yes`, so a Deny, a timeout or a locked key ends the login at once instead of
  falling back to a password or passphrase question that would hang an AI's command. (Today's
  terminal arguments restrict nothing for key profiles, `terminal.rs:126`-`:135`; terminals
  stay as they are.)
- **PenSSH's security options come first and cannot be overridden** (recommended, open). OpenSSH keeps the first
  value it gets for an option, so `penssh ssh` puts its own options before the caller's, and
  refuses caller options that would change who is trusted or how ssh logs in (see `penssh ssh`).
- **`penssh request <host>`** (recommended, open) lets an AI ask for access before it connects: it
  raises the same prompt a connection would (access, unlock, password), waits for the user and
  connects to nothing. `penssh status <host>` only tells; `request` asks.
- **`penssh ssh` starts PenSSH when it is not running** (recommended): minimized, then it
  waits up to 15 s for the control pipe.
- **Two agent pipes** (recommended). The pipe of today, `\\.\pipe\penssh-agent-<user>`
  (`agent::pipe::pipe_name`, `crates/core/src/agent/pipe.rs:14`), becomes the pipe for other
  programs: it is named in the generated config and every signature on it is checked (see
  "Access control"). Terminals that PenSSH opens get a second pipe,
  `\\.\pipe\penssh-agent-<user>-<16 random hex digits>`, made new at each start and never
  written to a file: the user just clicked Terminal, so it does not ask. (With one pipe every
  Windows Terminal tab would ask: `wt.exe` hands the tab to the Windows Terminal process, so
  PenSSH cannot tell its own `ssh.exe` from one the user or an AI started there.)
- **Access control is a guard, not a wall** (owner, 2026-12-10). The program's name, signer
  and parent chain help the user recognise it; they are not a security boundary. A hostile
  program running as the same Windows user can fake them or read PenSSH's memory; the spec
  and the guide say so plainly.
- **Password profiles: `penssh-askpass`** (owner, 2026-12-10) answers ssh's password prompt
  from Credential Manager (`penssh/<profile id>`, `ssh::plan::profile_password_target`,
  `crates/core/src/ssh/plan.rs:106`) through PenSSH's control pipe. Only `penssh ssh` sets
  it up (`SSH_ASKPASS` is an environment variable; plain `ssh` reading the config cannot get
  it). Terminals of password profiles do not change in this milestone: `ssh.exe` asks in the
  console, as M4 says (recommended).
- **Host keys of other programs are confirmed in PenSSH** (owner, 2026-12-10). The generated
  config and `penssh ssh` give ssh a `KnownHostsCommand` that asks the running PenSSH; an
  unknown or changed key opens PenSSH's host key dialog (screens 1.11, 1.11b, drawn like 2.3
  and 2.3b) in the main window. `penssh ssh` also passes `-o StrictHostKeyChecking=yes`, so ssh
  itself never asks in the terminal and an AI cannot answer "yes" (see "Host keys of other
  programs").
- **A grant is for (program path, profile)** (owner, 2026-12-10), with Allow once, Allow for
  1 hour and Allow until PenSSH closes; a request that gets no answer within 60 s fails. For a
  profile whose user is `root`, Allow once is the primary button (owner, 2026-12-10, like
  2.3b's safe default); otherwise Allow for 1 hour.
  Grants live in
  memory only, end when PenSSH closes, and Lock all ends them too (recommended).
- **The Program access log** is a dialog (screen 1.9), opened from the status bar and File ›
  Program access…, kept in memory (the last 500 lines) (recommended; the main window has no Log
  tab).

### Brief and earlier milestones

The owner agreed to these changes on 2026-12-10; docs/brief.md was updated with them when this
section was written. The changes for the key store (the brief's "Private keys", M4's
"Profile store" and M10's "Only the path is stored") were withdrawn with it on 2026-12-12:
those texts stay as M10 left them.
- Brief, main window: "the hosts of `~/.ssh/config` (…; read and import only, never write that
  file)" gets "except the two lines Add to ~/.ssh/config puts at its top after the user
  confirms".
- Brief, built-in agent: "Terminals get `-o IdentityAgent=<pipe>` … No change to
  `~/.ssh/config`" becomes: terminals get a pipe of their own; other programs reach the agent
  through `\\.\pipe\penssh-agent-<user>` and the generated ssh config, and are asked first.
- Brief, project structure: "A third crate `crates/askpass`" becomes "`crates/cli`, with the
  `penssh` command (`cli\penssh.exe`) and `penssh-askpass.exe`".
- Brief, libraries: the `windows` crate (WinRT toasts, "Telling the user") joins windows-sys;
  its version is read from the cargo registry and it passes `cargo deny check`.
- M10 "Open ~/.ssh/config": the tooltip for a missing file becomes "There is no ~/.ssh/config
  file." (today with "PenSSH never creates or writes it.",
  `crates/app/src/main_window/config_open.rs:13`).
- M10 "Terminal arguments": `IdentityAgent` names the terminal pipe.
- M10 "Settings dialog": the grey note changes, a section "Other programs" is added, the dialog
  is 560 px wide, and the lock time hint becomes "PenSSH asks for a key's passphrase the first
  time a terminal, SFTP window or other program uses it, then keeps the key in memory for this
  long. Closing PenSSH always locks every key." (today "…the first time a terminal or SFTP
  window uses it…", `crates/app/src/main_window/settings.rs:227`).
- M10 screen 1.6: the reason line becomes "<profile> logs in with this key. PenSSH asks once;
  until the key locks, terminals, SFTP windows and allowed programs of every profile with this
  key log in without asking." (`crates/app/src/main_window/unlock.rs:111`-`:112`).
- M10 "Status bar": it also shows while a program is allowed or a request waits (see "Status
  bar" below), and it gets the Activity button.
- M10 "Profile dialog": the profile form's rows are 10 px apart (12 today) so the dialog fits
  600 px with the new Name hint.

### The key store (dropped)

Dropped (owner, 2026-12-12): the key store, Import into PenSSH, Import keys (screen 1.1i), the
passphrase prompt for importing a PEM key (1.6c), Export (1.10) and deleting a stored key with
its profile (1.2h) are not built. The key box, its hint, Change… and Delete profile stay as M10
draws them (`crates/app/src/main_window/key_field.rs`; the hint "The private key file this
server accepts. PenSSH keeps only its path.", `key_field.rs:516`).

### Name hint (screens 1.2, 1.2b, 1.2e, 1.2f)

On the Name label's line of the profile dialog, at the right, muted 12 px, "Other programs: ssh
<alias>" with the alias in mono (see "Host names"), updated as the name is typed; left out while
the name is empty. The profile form's rows are 10 px apart so the dialog still fits 600 px (see
"Brief and earlier milestones").

### Host names

Every profile has an **alias** for ssh, made from its name (not stored):
- lower-case; ASCII letters, digits, `.`, `_` and `-` are kept; any other character becomes `-`;
  runs of `-` become one; `-` and `.` are trimmed at both ends; an empty result is `profile`;
- when an earlier profile (in `profiles.toml` order) has the same alias, `-2`, `-3`… is added.
Examples: "web-01" → `web-01`, "Shop staging" → `shop-staging`, "DB (backup)" → `db-backup`.
Renaming a profile changes its alias. Names are unique already (`profiles::validate`,
`profiles/mod.rs:205`); ssh lower-cases the host it is given, so aliases are lower-case too.

### The generated ssh config

`%LOCALAPPDATA%\penssh\ssh_config`, written as "Decisions" says, only when its text changes,
with an ACL for the current user, SYSTEM and Administrators (OpenSSH for Windows refuses config
files, included ones too, that others can write). Paths are written with `/`, in the `~/…` form
when under the user folder (`paths::contract_tilde`, `paths.rs:111`), quoted, with `%` doubled
(ssh expands `%` in IdentityFile). Text:

```
# Managed by PenSSH. Do not edit: PenSSH writes this file again when profiles change.
# Run "penssh --help" to learn more.

Host web-01
  HostName web-01.example.com
  User deploy
  IdentityFile "~/AppData/Local/penssh/public/q3Vt-R0hN6l1y….pub"
  IdentitiesOnly yes
  IdentityAgent "\\\\.\\pipe\\penssh-agent-dev"
  PreferredAuthentications publickey
  UserKnownHostsFile "~/.ssh/known_hosts"
  KnownHostsCommand "C:/Users/dev/Apps/PenSSH/cli/penssh.exe" host-key %I %H %p %t %K

Host shop-staging
  HostName staging.shop.example.com
  Port 2222
  …
  ProxyJump bastion

Host db-backup
  HostName 10.0.4.17
  User backup
  PreferredAuthentications password,keyboard-interactive
  UserKnownHostsFile "~/.ssh/known_hosts"
  KnownHostsCommand "C:/Users/dev/Apps/PenSSH/cli/penssh.exe" host-key %I %H %p %t %K
```

- `KnownHostsCommand` names the `penssh` command next to the running app by its full path
  (with `/`, never the `~` form; PenSSH unzipped to `C:\Users\dev\Apps\PenSSH` in the examples);
  every block has it (see "Host keys of other programs"). It is left out until step 3 and with
  an ssh older than 8.5.
- Key profiles get `PreferredAuthentications publickey` (see Decisions).
- `Port` only when not 22, `User` only when set, `ProxyJump` only when set (as the terminal
  arguments, `terminal.rs:122`-`:145`).
- Key profiles: `IdentityFile` is the key's public file (M10); for a key file whose public part
  is unknown (encrypted PEM without `.pub`), the private file. `IdentityAgent` is
  the pipe for other programs, escaped as on the command line (`pipe::identity_agent_value`,
  `pipe.rs:43`).
- Password profiles: the options of the terminal's arguments (`terminal.rs:137`-`:140`), no
  IdentityFile.
- A key profile without a key: only the comment "# <name> has no key yet."
- A profile whose host, user or ProxyJump fails the profile dialog's checks (`profiles.toml`
  edited by hand), or whose key file path has a `"` or a control character: only the comment
  "# <name> cannot be used by other programs: its host, user, ProxyJump or key file has
  characters ssh does not accept." (step 1). `%` in `HostName` is doubled and `\` in `User`
  is written `\\`, so ssh reads them back as they are (checked with `ssh -G`).
- Profiles in `profiles.toml` order. Nothing else goes in the file.
- A write that fails shows the error banner (1.1c) once per reason: "Could not write the ssh
  config for other programs." with the path and reason. Profiles still work in PenSSH.

### Add to ~/.ssh/config (screens 1.7, 1.7c, 1.7d)

- In Settings, "Other programs" (see "Settings dialog"). Set up means `~/.ssh/config`
  (`paths::ssh_config_file`, `paths.rs:25`) has an `Include` line whose path is the generated
  config (any spelling of the same path; checked when Settings opens).
- The button "Add to ~/.ssh/config…" opens the confirmation (screen 1.7d, over Settings), title
  "Add PenSSH's hosts to ~/.ssh/config?" (settings icon), 500 px:
  - "PenSSH adds these two lines at the top of C:\Users\dev\.ssh\config and changes nothing
    else:" (with no file: "PenSSH creates C:\Users\dev\.ssh\config with these two lines:");
  - a code block with exactly the lines:
    ```
    # PenSSH profiles. Run "penssh --help" to learn more.
    Include "~/AppData/Local/penssh/ssh_config"
    ```
  - the hint "Then the ssh, scp and sftp of Windows know every PenSSH profile by its name (cmd,
    PowerShell, Windows Terminal). Git Bash runs its own ssh, which cannot use PenSSH: use
    penssh ssh there. A profile wins over a host of the same name further down. Delete the two
    lines to undo.";
  - buttons Cancel and Add (primary).
- Add, in core off the UI thread: reads the file; when the Include is there already, nothing is
  written. Else the two lines, each ending with the file's own line end (`\r\n` when the file
  uses it, else `\n`), go before its first byte (after a UTF-8 BOM if there is one), and the
  file is written in place (not renamed), so its ACL stays. A missing file (and a missing
  `~/.ssh` folder) is created with an ACL for the current user, SYSTEM and Administrators. The
  hosts list reads the file again by itself (M4); PenSSH does not follow its own Include there,
  so no host shows twice.
- Errors show in red above the dialog's buttons: "~/.ssh/config could not be changed:
  <reason>." The dialog stays open.

### penssh and penssh-askpass

Two console programs from `crates/cli` (`penssh`, built as `penssh-cli.exe`, uses
`penssh-core` for profiles, aliases and ssh arguments; `penssh-askpass` uses `penssh-core`
for the control pipe and its one audited pipe-owner check, owner, 2026-12-11). They read the same files as PenSSH
and talk to it through the **control pipe** `\\.\pipe\penssh-control-<user>`: made by PenSSH at
start with the agent pipe's security (current user only, remote clients refused, first
instance, `AgentPipe::create` and `create_instance`, `pipe.rs:60`-`:101`), one request and one
answer per connection, length-prefixed JSON, at most 64 KiB, 5 s to answer except while a prompt
waits for the user.

**Control pipe messages** (step 1, `crates/core/src/other_programs/control.rs`). Each message
is a 4-byte little-endian length, then that many bytes of JSON. A request has a `"request"`
field, an answer an `"answer"` field; both are `serde` enums (`ControlRequest`,
`ControlAnswer`), so later steps add variants and fields. `control::ask` and `ask_blocking` (for
`crates/cli`, which has no runtime of its own) open the pipe, retry while it is busy and return
`ControlError::NotRunning` when no PenSSH has it. PenSSH makes its pipes owned by the current
user (`O:<SID>` in their security descriptor, also when it runs elevated), and `ask` refuses a
pipe with another owner (`ControlError::NotOwnPipe`), so a program of another Windows account
that took the name first is never trusted. When PenSSH cannot create the control pipe, the
error banner (1.1c) says "Other programs cannot reach PenSSH." with the reason. The pipe name comes from
`pipe_names::control_pipe()` (with the test suffix). A request that does not arrive within 5 s,
or whose length is over 64 KiB, is closed without an answer; JSON that cannot be read gets
`{"answer":"bad_request","message":…}`.
- `{"request":"status"}` → `{"answer":"status","version","pid","keys":[{"name","fingerprint",
  "locks_in_minutes"}],"ssh_config"}`: the unlocked keys, each once; `ssh_config` is the
  generated config's full path. Steps 3 and 4 add `allowed` and `included`; `ssh_version`
  (`{"major","minor"}`, or null until PenSSH has run `ssh -V`) is the version of the ssh of
  Windows that the config writer found.
- `{"request":"ping"}` → `{"answer":"pong","pid","ssh_version"}`: whether PenSSH runs, without
  reading any file (`status` reads `~/.ssh/config` for `included`). `penssh open` and
  `penssh ssh` ask it before they start PenSSH, and `penssh ssh` takes the ssh version from it;
  it runs `ssh -V` itself only when PenSSH is not running or has not checked yet.
- `{"request":"profile","host"}` → `{"answer":"profile","id","name","host","hostname","port",
  "user","login","proxy_jump","has_key"}` (`host` is the alias, `login` `"key"` or
  `"password"`, `has_key` false for a key profile without a key), or
  `{"answer":"no_profile","host"}`. The host is matched as `penssh ssh` matches it
  (`alias::find_profile`).
- `{"request":"access","host"}` (`penssh request`): `no_profile`, or, until step 3 adds the
  prompts, `{"answer":"not_supported","message":"This PenSSH cannot answer this request yet."}`.
- `{"request":"host_key","reason","host","port","key_type","key"}` (`penssh host-key`) →
  `{"answer":"host_key","result":"known"}` when `~/.ssh/known_hosts` has the key for that host
  and port, else `"not_trusted"` (the answer of Cancel); step 3 opens 1.11 and 1.11b instead
  and adds the `known_hosts` line to print. A key that cannot be read gets `bad_request`.
- `{"request":"open"}` (`penssh open`, step 2) → `{"answer":"opened"}`: the main window is
  shown, restored and focused (`OtherPrograms::take_front_request`, handled in the app's
  `logic`, which also runs while the window is minimized). `penssh open` first asks `ping`
  and calls `AllowSetForegroundWindow` with its `pid`, so Windows lets PenSSH come to the
  front. `penssh ssh` starts PenSSH as `penssh.exe --minimized`
  (`other_programs::MINIMIZED_ARGUMENT`): the app opens without taking the focus and
  minimizes itself after its first frame, unless a `penssh open` came first.
- Step 3 adds the messages of `penssh ssh` (the started `ssh.exe`, waiting for a prompt, what
  happened to it); step 4 the password request of askpass.
- Other core helpers of step 1 for `crates/cli`: `pipe_names` (every pipe name with the test
  suffix: `agent_pipe_for`, `control_pipe`, `terminal_pipe_for`), `other_programs::alias`
  (`aliases`, `find_profile`), `other_programs::system_ssh` (`find` for
  `<System32>\OpenSSH\ssh.exe`, `version_of` for `ssh -V`) and
  `other_programs::generated_config_file`.
- `crates/cli` (step 2), for the later steps: `commands::COMMANDS` is the command list the help
  is built from; `status`, `request` and `host-key` are in it already (`later.rs`) and exit 2
  with "\"penssh <command>\" is not available in this version of penssh yet." until their
  step. Every command gets a `Context` with `Places` (files, pipes, the System32 ssh, the app)
  and a `System` (control pipe, starting the app, running ssh, `AllowSetForegroundWindow`),
  so tests use fakes. `running::ensure_running` starts and waits for PenSSH (exit 3) under the
  per-user start mutex (`pipe_names::start_mutex`, `Local\penssh-start-<user>`), so parallel
  commands start one PenSSH; a `--minimized` PenSSH ends at once when the control pipe is
  taken (`control::pipe_taken`). Only one PenSSH runs: a PenSSH started without
  `--minimized` while another has the control pipe asks it `ping`, calls
  `AllowSetForegroundWindow` with its `pid`, asks `open` and ends when the answer is `opened`
  (`front_running_penssh` in `crates/app/src/main.rs`); without that answer (no PenSSH, an
  older one, another program on the name) it starts as before. A starting `penssh.exe` holds the
  launch mutex (`core::launch`, `Local\penssh-launch-<user>`) from before this check until its
  control pipe answers, so two started at once make one window; it never takes the start mutex,
  which the program that starts it holds. `penssh open` needs the answer `opened`;
  `ssh_args::parse` splits and checks the caller's words, `ssh_args::build` puts PenSSH's
  options first (step 3 adds `KnownHostsCommand` there) and a `--` before the remote command,
  because ssh also reads options after the destination. `profiles::store::read_profiles`
  (`crates/core/src/profiles/store.rs`) reads `profiles.toml` without ever writing it, and
  `terminal::ssh_options_for_profile` and `ssh_destination` are `ssh_args_for_profile` in
  two parts.

**`penssh --help`** (also `help`, and no arguments) prints the text below. It is built from
the command list in `crates/cli` (each command's usage line and description live next to its
code), so a new command shows up in the help by itself; a unit test compares the output with
this text. Like all `penssh` output it is ASCII.

```
penssh: use PenSSH profiles from the command line.

PenSSH (penssh.exe) keeps SSH profiles, keys and passwords for this Windows user. Other
programs connect through it: keys never leave PenSSH, and PenSSH asks the user before a
program uses a profile for the first time.

Commands:
  penssh list [--json]
      The profiles: host name for ssh, login (key or password), user@host:port.
  penssh status [<host>] [--json]
      Whether PenSSH runs, which keys are unlocked, which programs are allowed.
      With a host: whether this program can use it now, or what the user must do.
      It never asks the user.
  penssh request <host> [--json]
      Asks the user in PenSSH to allow this program to use the host (and to unlock
      its key, or type its password, when needed). Waits up to 60 s for the answer.
      Connects to nothing.
  penssh ssh [ssh options...] <host> [command...]
      Runs the ssh of Windows for a profile, like ssh: options before the host,
      the remote command after it. Works for key and password profiles, also when
      ~/.ssh/config does not include PenSSH's hosts. Starts PenSSH when needed.
  penssh open
      Starts the PenSSH app, or brings it to the front.
  penssh --version
      The version: "penssh 0.2.0".

Used by ssh, not by people:
  penssh host-key <reason> <host> <port> [<type> <key>]

For AI agents and scripts:
  Use "penssh ssh", not plain ssh: Git Bash and other Unix-like shells run their
  own ssh, which cannot use PenSSH.
  1. Run "penssh status <host>". Exit 0: connect with "penssh ssh <host> ...".
  2. Exit 12: run "penssh request <host>" and tell the user in the chat to
     confirm in PenSSH. Exit 0: connect. Exit 11: the user has not answered yet;
     ask them, then run "penssh request <host>" again.
  3. Exit 3: PenSSH is not running; run "penssh open" or ask the user to start it.
  4. Exit 8, 9 or 11 from "penssh ssh": tell the user what the message says and
     wait for them. Do not retry in a loop.
  5. Exit 10: the host key was not trusted. Ask the user to check it in PenSSH.
  An exit code is PenSSH's only when the last line on stderr starts with
  "penssh: ". Otherwise it is the remote command's (or ssh's 255).

Plain ssh, scp and sftp:
  When ~/.ssh/config includes PenSSH's hosts (PenSSH: Settings, Other programs),
  "ssh <host>", "scp file <host>:path" and "sftp <host>" work for key profiles
  with the ssh of Windows (cmd, PowerShell, Windows Terminal), not in Git Bash.
  The hosts are in <path of the generated ssh config>.

When ssh waits:
  The first time a program uses a profile, PenSSH shows a prompt, flashes its
  taskbar button and shows a Windows notification; "penssh ssh" prints
  "Waiting for approval in PenSSH..." and ssh waits up to 60 s. A locked key asks
  for its passphrase in that prompt. The prompt stays open 10 more minutes, so an
  answer given late still counts for the next try. An unknown or changed host key
  is shown in PenSSH for the user to check; it is never accepted in the terminal.

JSON:
  --json prints one object that starts with "format": 1. Fields are only added
  later; a change that breaks readers raises "format".

Exit codes (each comes with a "penssh: " line on stderr):
  0  done; for "ssh", the exit code is ssh's (the remote command's, or 255)
  2  wrong arguments, or an ssh option PenSSH sets itself
  3  PenSSH is not running (status, request), or could not be started (ssh)
  4  no profile with that name
  5  the ssh of Windows not found (install the OpenSSH Client of Windows)
  6  the profile cannot log in (no key, or its key cannot be read)
  7  profiles.toml cannot be read
  8  ssh, request: the key is still locked; the user has to unlock it in PenSSH
  9  ssh, request: the user denied this program access to the profile
 10  ssh: the host key was not trusted in PenSSH
 11  ssh, request: the user has not answered the prompt yet
 12  status <host>: the user must approve or unlock in PenSSH first
```

**`penssh list [--json]`** reads `profiles.toml` and the public part of each key file
(`list::profile_json`, `crates/cli/src/list.rs:104`); PenSSH need not run.
Text: a header `HOST  LOGIN  ADDRESS  KEY` and one line per profile (alias, `key` or
`password`, the address as `Profile::address` writes it, `profiles/mod.rs:70`, the key's name
or `none`). JSON: `{"format": 1, "profiles": [...]}`, each profile an object with `host`
(alias), `name`, `hostname`, `port`, `user`, `login`, `proxy_jump`, `key` (`null`, or `name`,
`type`, `fingerprint`). No secrets and no paths of private key files. (A `stored` field, planned
for the key store and always false today, `list.rs:53`, is dropped with it, owner, 2026-12-12.)

**`penssh status [--json]`** asks the control pipe. Text, for example:

```
PenSSH 0.2.0 is running (process 4812).
Keys unlocked: servers_ed25519 (locks in 47 min).
Programs allowed: claude.exe for web-01 until 13:41.
ssh config: ~/AppData/Local/penssh/ssh_config (included in ~/.ssh/config)
```

A key that never locks shows "(no time limit)"; a program allowed once shows "for its next
connection", and one allowed until PenSSH closes "until PenSSH closes".

When PenSSH does not answer: "penssh: PenSSH is not running. Run "penssh open" or ask the user
to start it." and exit 3. JSON: `format`, `running`, `version`, `pid`, `keys` (`name`,
`fingerprint`, `locks_in_minutes` or `null`), `allowed` (`program`, `profile`, `until` or
`null`, `once`: true for a program allowed once), `ssh_config`, `included`.

**`penssh status <host> [--json]`** answers for one profile and for the program that runs the
command (found as "Access control" finds it, from the `penssh` process up). Text:
- "web-01: ready." (exit 0): allowed, and the key is unlocked or opens without typing (or a
  password is saved);
- otherwise one line per need, then the advice, and exit 12, for example:
  ```
  web-01: claude.exe is not allowed yet.
  web-01: key servers_ed25519 is locked.
  penssh: Run "penssh request web-01" and ask the user to confirm in PenSSH.
  ```
  The need lines are "<host>: <program> is not allowed yet.", "<host>: key <key name> is
  locked." and "<host>: no saved password; the user types it in PenSSH.".
It never opens a prompt. JSON: `format`, `running`, `host`, `ready` (true or false), `needs` (a
list of `"approval"`, `"unlock"`, `"password"`).

**`penssh request <host> [--json]`** (recommended, open) asks the control pipe to open, for the
program that runs it (found as for `status <host>`) and that profile, exactly the prompt a
connection would open: 1.8 when not allowed, 1.8b when not allowed and the key is locked, 1.8d
when allowed and locked, 1.8c or 1.8f for a password profile without a saved password, with
the same toast and taskbar flash. When nothing is needed it returns at once.
- It prints "penssh: Waiting for approval in PenSSH..." to stderr when a prompt opens, then
  waits up to 60 s, like a connection.
- Allow once here covers the next connection of that program and profile within 10 minutes.
  A password typed in 1.8c or 1.8f is kept in PenSSH's memory for that next connection only
  (or saved, when Remember is ticked); it never goes to `penssh request`.
- Results: "penssh: web-01 is ready. Connect with "penssh ssh web-01"." to stderr, exit 0;
  denied (9), not answered yet (11: the card stays 10 minutes, as "Waiting" says), key still
  locked (8), PenSSH not running (3), with the messages of "What `penssh ssh` says". `penssh
  request` never starts PenSSH: it is a question for the user, who must be there.
- JSON (stdout): `format`, `host`, `ready`, `result` (`"ready"`, `"denied"`, `"no_answer"`,
  `"locked"`).

**`penssh ssh [ssh options…] <host> [command…]`**
- The syntax is ssh's own, so AI agents need nothing new: options before the host (the option
  letters that take a value, `BbcDEeFIiJLlmOoPpQRSWw`, take the next word; `--` ends the
  options), the first word that is not an option is the host, and every word after it, `--`
  included, is the remote command, passed on untouched. The host is matched to a profile's
  alias, then its name, ignoring case. Errors go to stderr, starting with `penssh: `, with the
  exit codes of `--help`:
  - no host: "penssh: name a host. Run "penssh list" to see them." (2);
  - unknown host: "penssh: no profile called <host>. Run "penssh list" to see them." (4);
  - a key profile without a key, or a key that cannot be read: "penssh: <profile> cannot
    log in: <reason>. Fix it in PenSSH (Edit profile)." (6);
  - an option PenSSH sets itself (below): "penssh: <option> is set by PenSSH for this profile
    and cannot be given." (2).
- **Refused options**, because they would change who is trusted or how ssh logs in: `-F`,
  `-i`, `-A`, `-J`, `-o ProxyJump`, and `-o` (also `-oKey=value` and `-o "Key value"`, any case)
  with `StrictHostKeyChecking`, `KnownHostsCommand`, `UserKnownHostsFile`,
  `GlobalKnownHostsFile`, `CheckHostIP`, `UpdateHostKeys`, `IdentityAgent`, `IdentityFile`,
  `IdentitiesOnly`, `CertificateFile`, `PreferredAuthentications`, `PubkeyAuthentication`,
  `PasswordAuthentication`, `KbdInteractiveAuthentication`, `BatchMode`,
  `NumberOfPasswordPrompts`, `ForwardAgent`, `PKCS11Provider`, `SecurityKeyProvider`,
  `ProxyCommand`, `ProxyUseFdpass`; also `-l`, `-p` and `-o` with `User`, `Port` or `HostName`,
  which the profile sets. Everything else (`-L`, `-R`, `-D`, `-v`, `-t`, `-T`, `-N`, other `-o`)
  goes through.
- When the control pipe does not answer it starts `penssh.exe` from the folder above `cli`,
  minimized, prints "penssh: starting PenSSH..." to stderr and waits up to 15 s for the pipe;
  then "penssh: PenSSH could not be started. Ask the user to start it." (3).
- It runs `<System32>\OpenSSH\ssh.exe` by its full path (see Decisions; missing: "penssh: the
  ssh of Windows was not found. Install the OpenSSH Client of Windows (Settings, System,
  Optional features)." and exit 5) with, in this order: PenSSH's options (`-o
  StrictHostKeyChecking=yes`, `-o CheckHostIP=no` (so ssh never adds an IP line to
  `known_hosts` itself), `-o KnownHostsCommand=…` as in the generated config, from step
  3; for key profiles `-o PreferredAuthentications=publickey` and `-o BatchMode=yes`), then the
  profile's arguments as `ssh_args_for_profile` builds them with the pipe for other programs and
  the key's public file (for today's path keys, their M10 public file), then the caller's
  options, then the host and the command. OpenSSH keeps the first value of each option, so the
  caller cannot change PenSSH's. Password profiles also get, in ssh's environment only:
  `SSH_ASKPASS=<folder>\penssh-askpass.exe`, `SSH_ASKPASS_REQUIRE=force` and
  `PENSSH_PROFILE=<profile id>` (none of them secret). Standard input, output and error are
  ssh's; the exit code is ssh's, except as "What `penssh ssh` says".

**`penssh open`** starts `penssh.exe` from the folder above `cli` (or its own folder in a
build from source), or, when the control pipe answers, asks the app to come to the front.

**`penssh scp`** is planned for later (owner, 2026-12-10); until then the help points to plain
`scp` through the Include.

**`penssh-askpass <prompt>`**, run by ssh only:
- Refuses every prompt that is not a password prompt (the text, trimmed, must end in
  "password:", ignoring case), so host key questions and passphrase prompts fail at once:
  stderr "penssh-askpass: PenSSH answers only password prompts.", exit 1.
- Asks the control pipe for the password of `PENSSH_PROFILE`, waits for the answer (the user
  may be asked, see "Access control"), writes the password and a line end to standard output,
  wipes its buffer and exits 0. Otherwise exit 1 with "penssh-askpass: PenSSH is not
  running.", "penssh-askpass: access denied in PenSSH." or "penssh-askpass: no password for
  <profile>.".
- The password passes only through the control pipe and ssh's standard output pipe of the
  helper: never an argument, a variable or a file.

### Add to PATH (screens 1.7, 1.7c, 1.7e)

> **Folder replaced by M17**: the folder is now the copy in `%LOCALAPPDATA%\penssh\cli`, and
> "no `cli` folder next to `penssh.exe`" below is now the row's `NotAvailable` states. The
> editing, record and `WM_SETTINGCHANGE` rules of this section stay.

- "Other programs" in Settings shows whether the `cli` folder next to the running
  `penssh.exe` (the folder of the `penssh` command) is in the user's `Path`
  (`HKCU\Environment`). In a build from source there is no `cli` folder: the row says "Not
  available in this build" and has no button (screen 1.7f).
- "Add to PATH…" opens the confirmation (screen 1.7e, over Settings), title "Add the penssh
  command to PATH?":
  "PenSSH adds this folder to your user PATH (HKCU\Environment):", the folder in a code block,
  the hint "Terminals and programs started after this find the penssh command. Nothing else
  changes.",
  buttons Cancel and "Add to PATH" (primary). Add appends `;<folder>`, keeping the value and its
  registry type (`REG_EXPAND_SZ` when missing), then broadcasts `WM_SETTINGCHANGE` with
  "Environment".
- When the folder is on PATH the row offers "Remove from PATH", which takes out exactly that
  entry, without a confirmation.
- Errors in red above the dialog's buttons: "PATH could not be changed: <reason>."

### Access control (screens 1.8, 1.8b, 1.8c, 1.8d, 1.8e, 1.8f, 1.8g, 1.9)

The prompt's shape was agreed with the owner on 2026-12-10.

**Not a security boundary.** The program's name, path, signer and parent chain are there so the
user recognises who is asking. They are not proof: a program running as the same Windows user
can start `ssh.exe` through another program, copy a signed program's name, or read PenSSH's
memory. The prompt stops programs from using a profile without the user knowing; it does not
stop a hostile program of the same user. The guide says this in these words.
Further limits of the same kind (step 4):
- A saved password can be read by any program of the same user straight from Credential
  Manager (`penssh/<profile id>`); access control guards typed passwords and the prompt, not
  the saved ones.
- The folder of the portable zip can be written by the user, so a program of the same user
  could replace `cli\penssh-askpass.exe` (or the `penssh` command) with its own.
- A `penssh` command from another copy or version folder is not PenSSH's own by path, so its
  ssh gets no note: no exit 8 to 11 messages, no "Waiting for approval" line, and its password
  profiles get no password.

**Who asks.** For a connection on the pipe for other programs, or a request on the control pipe
(askpass, `penssh ssh`), PenSSH takes the client's process id (`GetNamedPipeClientProcessId`,
feature `Win32_System_Pipes`) and walks its parents (Toolhelp snapshot,
`Win32_System_Diagnostics_ToolHelp`; at most 16 steps; a parent id whose process started after
its child is a reused id and ends the walk; a parent that no longer runs ends the walk and is
shown as "(ended)" alone: Windows keeps no name for an ended process). The **program** is the first process up the chain that is not
one of `ssh.exe`, `scp.exe`, `sftp.exe`, the `penssh` command, `penssh-askpass.exe`,
`cmd.exe`, `powershell.exe`, `pwsh.exe`, `bash.exe`, `sh.exe`, `zsh.exe`, `git.exe`,
`conhost.exe`, `OpenConsole.exe`; when the walk ends first, the last process found. It is known
by its full image path (`QueryFullProcessImageNameW`), ignoring case. Its Authenticode signer
(`WinVerifyTrust`, then the signer certificate's name; feature `Win32_Security_WinTrust`) is
read off the UI thread and kept per path while PenSSH runs; an unsigned or badly signed file
shows "Not signed". A chain that reaches the process of this running app is PenSSH's own and
never asks.

**Which profile.** A grant is for (program path, profile). The profile of a request is:
1. for `penssh ssh` and askpass: the profile it names (`penssh ssh` tells the control pipe the
   id of the `ssh.exe` it started and the profile, right after starting it; a request from that
   `ssh.exe` waits up to 1 s for this message);
2. for plain ssh: the host argument of the `ssh.exe` command line (read with
   `NtQueryInformationProcess`, `Wdk_System_Threading`, and ssh's option letters), matched to a
   profile's alias;
3. else the only profile that uses the requested key. When several do and neither 1 nor 2
   tells which, the Profile row lists them ("web-01 or shop-staging · deploy@…") and the grant
   covers each of them.

**The prompt: one Access requests dialog** (screens 1.8, 1.8b, 1.8c, 1.8e; owner, 2026-12-10).
Every waiting request of another program is a **card** in one dialog in the main window, in the
order the requests came (oldest on top). Two AI sessions connecting to two profiles at once
give two cards; nothing is answered for both at once (there is no "Allow all").
- The dialog comes to the front (restored and focused as for 1.6, M10); when Windows keeps it
  behind another window, or PenSSH is minimized, its taskbar button also flashes until no card
  is left (`FlashWindowEx` with `FLASHW_ALL | FLASHW_TIMERNOFG`). Shield icon, 600 px wide, as
  tall as its cards need up to the window's height; more cards scroll.
- Title: with one card "Allow access to <profile> (<user>)", for example "Allow access to
  web-01 (deploy)" (screen 1.8); with more "Access requests" and the subtitle "<N> requests
  are waiting. Answer each one; nothing here answers for the others." (screen 1.8e).
- Each card (with two or more cards its first line is the card's own title "Allow access to
  <profile> (<user>)" in bold) has a grey box with rows, label left (muted, 12 px), value
  right (mono for paths):
  - **Program**: the exe name in bold, its full path under it, then the signer ("Signed by
    Anthropic, PBC") or, in the warning colour, "Not signed";
  - **Process**: "PID <id> · started <HH:MM:SS>" of the program's process, and under it, muted
    and elided to one line, that process's own command line (`NtQueryInformationProcess` with
    `ProcessCommandLineInformation`, `Wdk_System_Threading`; left out when Windows refuses).
    This is what tells two sessions apart: two `claude.exe` processes have different ids and
    start times, often different command lines;
  - **Started by**: the chain from the pipe client up, "ssh.exe ← bash.exe ← claude.exe", ending
    in "(ended)" for a parent that no longer runs ("ssh.exe ← bash.exe ← (ended)");
  - **Command**: the remote command, only when the request came through `penssh ssh` (PenSSH
    knows it from the CLI);
  - **Profile**: "<name> · <user@host:port>" (as `Profile::address`, `profiles/mod.rs:70`); for
    the user `root` a warning icon and "logs in as root" in the warning colour.
  - Then, for a key: "It wants to log in with the key <key name>." For a password (askpass):
    "It wants the password of this profile."
  - A passphrase or password field when its key is locked or no password is saved (see below).
  - Its own buttons: Deny on the left; "Allow once", "Allow for 1 hour" and "Allow until
    PenSSH closes" on the right. The primary one is "Allow for 1 hour", or "Allow once" when the
    profile's user is `root`. No button takes Enter by itself.
- **Escape and the close button hide the dialog without answering** (recommended, open; a card scrolled out of
  view may never have been seen, so nothing is denied for it). The cards keep waiting and time
  out as below; the status bar shows "<N> access request(s) waiting" with Open (screen 1.8g),
  and a new card, the toast or Open shows the dialog again. Only a card's Deny denies.
- Under the subtitle, muted, once, when two or more cards come from the same program path:
  "Two requests come from <program>. If you cannot tell which session one is, deny it and ask
  the program to try again." (screen 1.8e). The footer of the dialog with two or more cards says,
  muted, "Escape hides this dialog; the requests keep waiting."
- **Telling sessions apart has a limit.** PenSSH shows the process id, start time and command
  line because they are cheap and reliable to read. It does not read another process's working
  folder (that needs reading its memory, which breaks between Windows and program versions).
  Two conversations inside one process, or two processes started the same way at nearly the
  same time, cannot be told apart reliably; the dialog (line above) and the guide say so.
- **Grants are per (program path, profile).** Allowing profile A never covers profile B, even
  for the same `claude.exe`. Allow once answers that card's requests and remembers nothing;
  Allow for 1 hour lasts an hour from the click; Allow until PenSSH closes until PenSSH quits.
  Lock all (status bar) wipes the keys and ends every grant.
- **Requests that share a card**: a new request for the same (program path, profile) while a
  card waits joins that card ("2 requests" chip next to the title) and gets the same answer.
  A request for another profile, or from another program, gets its own card.
- **One unlock serves every request on that key**: when a passphrase typed in one card unlocks
  a key, every other card waiting on the same key loses its passphrase field and keeps only
  its access buttons (or, when that program is allowed already, is answered at once).
- **Waiting** (recommended): each request waits at most **60 s** for the user, counted from
  its own arrival. That is under sshd's default LoginGraceTime (120 s) with room for the key
  exchange and jump hosts, and under the 2-minute default command limit of AI coding tools, so
  the tool sees the message below instead of being killed. The request then fails
  (`SSH_AGENT_FAILURE`, or askpass exit 1), but its card stays, with the grey note "The program
  stopped waiting. Your answer counts for its next try." (screen 1.8g), for 10 more minutes; the
  same goes for 1.8d, the password prompt and the host key dialogs. Allow then makes the
  grant (Allow once covers the next request of that program and profile within those 10
  minutes), and a typed passphrase unlocks the key. After the 10 minutes the card goes as "no
  answer". More than 16 waiting requests are refused at once. A card's Deny also refuses the
  same (program, profile) for 60 s without a card, so a program that retries cannot flood the
  screen; hiding the dialog never does.

**Keys on the pipe for other programs.**
- The key list answers with the public keys of every profile's key, locked or not (from the
  key file's public part), each once. The terminal pipe answers as
  today (`server::respond`, `crates/core/src/agent/server.rs:108`): unlocked keys only.
- A sign request finds its key and profile, then (owner, 2026-12-10):
  - **not allowed yet, key unlocked**, or a key without a passphrase, or a locked key whose
    saved passphrase works (it unlocks silently): the prompt of screen 1.8;
  - **not allowed yet and the key locked** with no saved passphrase that works: one combined
    prompt (screen 1.8b): the same box, the line "It wants to log in with the key <key name>,
    which is locked.", then M10's Passphrase field, "Remember in Windows
    Credential Manager" and its hint, above the same buttons. The Allow buttons unlock first
    (wrong: the field is emptied and marked "Wrong passphrase. Try again.", the prompt stays)
    and are off while the field is empty. Never two dialogs in a row;
  - **allowed already and the key locked**: only the unlock prompt (screen 1.8d), drawn like
    1.6: title "Unlock <key name>", under it the key file's path and type, as 1.6, the line "<program> wants to use this key for
    <profile>.", Passphrase, Remember, buttons Cancel and Unlock. Escape is Cancel;
  - **allowed and unlocked**: signs at once.
- A request that ends without a signature (Deny, Cancel, no answer, a key that stayed locked)
  gets `SSH_AGENT_FAILURE`; plain ssh then fails its login as it would with any agent.

**Passwords through penssh-askpass** (screen 1.8c): the same prompt for (program, profile),
with "It wants the password of this profile.":
- with a saved password (Credential Manager, `penssh/<profile id>`): only the buttons;
- without one: a Password field and "Remember in Windows Credential Manager" (off) with the
  hint "Saved at once: PenSSH cannot see whether the login works. Forget it in Edit profile.";
  the Allow buttons are off while the field is empty;
- allowed already and no saved password: the 1.8d shape (screen 1.8f) with a lock icon, title
  "Password for <profile>", the line "<program> wants to log in to <user@host>.", Password,
  Remember (off) and its hint as above, Cancel and "Log in" (primary).
A second request from the same `ssh.exe` process means the server refused the password: the
password prompt opens again (even with a grant) with the red line "The server did not accept
the password. Type it again." under its first line (screen 1.8f); Remember then replaces the
saved one.

**What `penssh ssh` says.** While its `ssh.exe` runs, `penssh ssh` keeps a request open on the
control pipe that returns when PenSSH opens a prompt for that `ssh.exe`; it then prints
"penssh: Waiting for approval in PenSSH..." to stderr at once (AI tools often show output only
when the command ends, so PenSSH also tells the user itself, see "Telling the user"). After
`ssh.exe` ends with 255, it asks what happened to that `ssh.exe`'s requests and, instead of
255, prints and returns:
- no answer to the access prompt yet: "penssh: PenSSH is waiting for the user to approve
  access to <profile>. Ask the user to confirm in PenSSH, then retry." (11);
- the key stayed locked (no answer, or Cancel, in 1.8b or 1.8d): "penssh: PenSSH is waiting
  for the user to unlock key <key name>. Ask the user to unlock it in PenSSH, then retry." (8);
- denied: "penssh: The user denied <program> access to <profile> in PenSSH. Ask the user
  before trying again." (9);
- the host key was not trusted (see "Host keys of other programs"): "penssh: The host key of
  <host> was not trusted in PenSSH. Ask the user to check it in PenSSH, then retry." (10);
- PenSSH not running and not started: exit 3, as above.
Otherwise ssh's own exit code and messages stand. Every exit of PenSSH's own (2 to 12) ends
with a line on stderr that starts with `penssh: `; without one, the code is the remote
command's or ssh's (a remote command may exit with 8 too). All `penssh` output is ASCII
("..." not "…"), so any console code page shows it.

**Telling the user** (owner, 2026-12-10). When a prompt opens for another program, PenSSH:
- brings the main window to the front and flashes its taskbar button (see "The prompt");
- shows a **Windows toast** with the default sound: title "PenSSH", text "<program> wants to
  log in to <profile> (<user>) — confirm in PenSSH" (for a host key: "<program> is connecting
  to <host>, whose host key PenSSH does not know — check it in PenSSH").

The toast (owner, 2026-12-10, with the planner's recommendation for its content):
- **Only opens the dialog.** It has no Allow or Deny buttons and never a passphrase or password
  field: it shows too little to judge by, and secrets are typed only in PenSSH's own window.
  Clicking it brings the main window and its prompt to the front. It holds no secret: program
  name, profile name and user name only.
- **One toast for the dialog.** The first card shows the toast above. Every toast has the same
  tag and group (`access`, `penssh`), so a later one replaces it: while two or more cards wait
  the text becomes "<N> access requests waiting — confirm in PenSSH", shown again (with sound)
  only when a new card arrives, not for requests that join a card. When the last card goes,
  the toast is taken out of the notification centre.
- **How it is sent.** PenSSH is a portable, unpackaged exe, so Windows needs an app id for it:
  `PenSSH.PenSSH`. Before the first toast of a run PenSSH writes (or corrects)
  `HKCU\Software\Classes\AppUserModelId\PenSSH.PenSSH` with `DisplayName` = `PenSSH` and
  `IconUri` = `%LOCALAPPDATA%\penssh\penssh-64.png` (the window icon of
  `crates/app/assets/penssh-64.png`, `crates/app/src/main.rs:28`, written there when missing
  or different). The toast goes through WinRT `ToastNotificationManager::CreateToastNotifier`
  with that id (the `windows` crate with `UI_Notifications` and `Data_Xml_Dom`; a new
  dependency, its version read from the cargo registry, listed in `deny.toml`'s checks). The
  click comes through the toast's `Activated` event while PenSSH runs; no COM activator and no
  Start menu shortcut are needed. A click after PenSSH closed does nothing.
- **Removed**: the key and the icon file are left when PenSSH closes (two values, no secrets;
  Windows lists PenSSH in Settings › System › Notifications by them, where the user can turn it
  off). The guide shows the one `reg delete` line that removes the key; the next run writes it
  again only when a toast is needed.
- **Turned off or hidden**: when the user turned notifications off for PenSSH or for Windows,
  or Focus Assist / Do not disturb is on, Windows hides the toast (`ToastNotifier.Setting`
  tells PenSSH, which then shows none). Nothing else changes: the prompt still comes to the
  front, the taskbar button still flashes, and `penssh ssh` still prints its waiting line. A
  failure to register or show the toast is never shown as an error; it goes to the Program
  access log once per run ("Windows notifications are off for PenSSH").
- No mockup: Windows draws the toast.

**Program access log** (screen 1.9): File › Program access… and the status bar's Activity
button open a 760 px dialog, title "Program access", subtitle "Since PenSSH started. Nothing
here is saved.", with a list, newest first: `HH:MM:SS`, program, profile, what ("key
servers_ed25519", "password", "host key of web-01.example.com:22"), and the result. Every grant, denial and use goes
there: "allowed once", "allowed for 1 hour", "allowed until PenSSH closes", "used, allowed until
13:41", "denied", "denied, asked 12 s ago", "no answer", "key locked", "unlocked", "trusted",
"replaced", "cancelled". Buttons Clear and Close. Memory only, the last 500 lines; never a
passphrase or a password.

**Status bar** (M10, `draw_status_bar`, `crates/app/src/main_window/mod.rs:1097`): after the
keys part, muted "· 1 program allowed" / "· <N> programs allowed", and a small Activity button.
While requests wait and the dialog is hidden: "1 access request waiting" / "<N> access requests
waiting" in the warning text colour and a small Open button (screen 1.8g). While a grant is
active or a request waits and no key is unlocked, the bar shows with a green dot and "No key
unlocked".

### Host keys of other programs (screens 1.11, 1.11b)

- ssh runs `penssh host-key <reason> <host> <port> [<type> <base64 key>]` (`KnownHostsCommand`
  with the tokens `%I %H %p %t %K`) for each host it meets, jump hosts included. ssh calls it
  twice: first with the reason `ORDER` and no key (`%t` and `%K` are empty, so the command gets
  three arguments), to learn which key types to prefer; `penssh host-key` then prints nothing
  and exits 0 at once, without asking PenSSH. Any other call without a type and key does the
  same. With a key (`HOSTNAME` or `ADDRESS`) the command asks the control pipe; PenSSH checks
  the key against `~/.ssh/known_hosts` (`host_keys::check`,
  `crates/core/src/ssh/host_keys.rs:30`):
  - it matches: nothing is printed (ssh found it in the file already), exit 0;
  - unknown: the main window comes to the front with screen 1.11: 2.3's dialog word for word
    (title, texts, the ticked box "Save it in ~/.ssh/known_hosts (also used by ssh.exe)",
    Cancel and "Trust and connect"; `crates/app/src/sftp/window.rs`) with, first, the muted line
    "<program> is connecting (ssh.exe ← bash.exe ← claude.exe)."; changed: screen 1.11b, 2.3b
    word for word ("The server's key has changed", "Replace the saved key", Cancel the default)
    with the same first line. Trust and connect prints the `known_hosts` line, so ssh goes on at
    once, and with the box ticked also saves it with `host_keys::learn` (`host_keys.rs:58`);
    Replace the saved key saves it with `host_keys::replace` (`host_keys.rs:71`) and prints it.
  - Cancel, 60 s without an answer, or PenSSH not running: nothing printed, exit 0, and ssh
    stops as `StrictHostKeyChecking` says (`penssh ssh` sets `yes`; plain ssh in a terminal
    asks there as usual when PenSSH is not running). After 60 s the dialog stays 10 more
    minutes with the "stopped waiting" note; a Trust then saves the key (box ticked or not) so
    the next try passes.
  - The same host asked by several ssh processes at once shares one dialog. It goes to the
    Program access log ("host key of web-01.example.com:22": "trusted", "replaced",
    "cancelled").
- These dialogs need no access grant: they write only public data, and the user decides.
- OpenSSH added `KnownHostsCommand` in 8.5. Step 1 checks the `ssh.exe` of Windows (`ssh -V`);
  with an older one the generated config leaves the line out and `penssh ssh` checks the host
  key itself before starting ssh (a connection made by PenSSH, key exchange only, as M6's host
  key check, `crates/core/src/ssh/connect.rs:73`).

### Core API for the access and host key screens (step 3)

Step 3's core part (`crates/core/src/other_programs/access.rs`, `gate.rs`) gives the UI all it
needs; the UI only reads and sends.
- **Read**: `OtherPrograms::access_view() -> AccessView` every frame (cheap, a copy under a
  lock): `cards: Vec<AccessCard>` (oldest first), `host_keys: Vec<HostKeyCard>`, `hidden`,
  `grants: Vec<GrantView>`; helpers `waiting()` (cards + host key dialogs, for the status
  bar), `programs_allowed()` ("· N programs allowed"), `repeated_programs()` (names for "Two
  requests come from <program>."). `OtherPrograms::access_log() -> Vec<LogLine>` for 1.9
  (`time`, `program`, `profile`, `what`, `result`, newest first).
- **AccessCard**: `id`; `kind` (`Access`: screens 1.8, 1.8b; `Unlock`: 1.8d); `title()`;
  `program` (`name`, `path`, `signer: Option<Signer>` — None while it is checked, then
  `Signer::text()` gives "Signed by …" or "Not signed" in the warning colour —, `pid`,
  `started` "12:31:05", `command_line`); `chain` ("ssh.exe ← bash.exe ← claude.exe", ending in
  "(ended)"); `command` (the Command row, `penssh ssh` only); `profiles: Vec<ProfileRef>` (`name`,
  `user`, `address`; several joined with " or "); `key: Option<KeyRef>` (`name`, `file`,
  `fingerprint`, `type_label`, for "It wants to log in with the key <name>" and 1.8d's path and
  type); `needs_passphrase` (1.8b's field; the Allow buttons are
  off while it is empty); `wrong_passphrase` ("Wrong passphrase. Try again.", field emptied);
  `checking` (a passphrase is being checked: buttons off); `requests` (the "N requests" chip
  when above 1); `stopped_waiting` (1.8g's note); `root` (Allow once is primary).
- **HostKeyCard** (1.11, 1.11b): `id`, `host`, `port`, `key_type`, `fingerprint`, `changed`
  (1.11b), `saved_fingerprint` (1.11b's "Saved key" row, as 2.3b; None for an unknown key),
  `program` and `chain` (the first line "<program> is connecting (<chain>)."),
  `stopped_waiting`, `requests`. `host` is plain: ssh's `[host]:port` form is taken apart
  first, and hosts that are not plain names or addresses (`*`, `,`, `@`, spaces, line ends)
  are refused before any dialog.
- **Send** `OtherPrograms::send_access(AccessCommand)`: `Allow { card, scope: Once | Hour |
  UntilClose, passphrase: Option<Secret>, remember }` (a card with a field passes the typed
  passphrase; core unlocks first), `Deny { card }`, `Unlock { card, passphrase, remember }` and
  `CancelUnlock { card }` (1.8d; Escape is Cancel), `TrustHostKey { card, save }` (the box;
  Replace the saved key is the same command on a changed key), `CancelHostKey { card }`, `Hide`
  (Escape or close on the Access requests dialog: answers nothing), `Show` (the status bar's
  Open), `EndGrants` (sent with Lock all, done in `main_window`), `ClearLog` (1.9's Clear).
  Answers come back in the next `access_view()`; the UI keeps the typed passphrase only until
  it sends it.
- **Show the dialog** when `waiting() > 0` and `!hidden`. A new card un-hides it and asks the
  main window to the front through the same request as `penssh open`
  (`follow_front_request`, which also flashes the taskbar button).
- **Fixtures**: `OtherPrograms::fixed_access(view, log)` shows a fixed state for previews and
  UI tests; `access_sent()` lists the commands it got.
- Words the spec left open, chosen in step 3: the log results "too many requests waiting"
  (more than 16) and "trusted, not saved: <reason>" (a host key trusted whose line could not be
  written); `penssh request`'s busy line "PenSSH has too many requests waiting. Ask the user to
  answer them in PenSSH, then retry." (exit 11).
- With an ssh older than 8.5, `penssh ssh` sends `check_host_key` first: PenSSH reads the
  profile's host key by a key exchange (`ssh::server_key::read`) and shows the same dialogs. A
  key trusted without saving goes to a temporary file that only that ssh reads
  (`UserKnownHostsFile` with ssh's two default files first; every `penssh ssh` also sets
  `CheckHostIP=no`, so an older ssh adds no address line); Cancel ends with exit 10 before ssh
  starts, too many requests waiting with exit 11 and the busy line of `penssh request`. ProxyJump profiles and hosts that cannot be reached are not checked (ssh says what it
  finds; owner, 2026-12-11: accepted, as `StrictHostKeyChecking=yes` still refuses an unknown
  key).

### Core API for the password screens (step 4)

Step 4's core part adds passwords (`access.rs`, `gate.rs`); the UI draws 1.8c and 1.8f from it.
- **AccessCard** gets `needs_password` (1.8c: an `Access` card with the Password field and
  Remember with its hint; the Allow buttons are off while the field is empty) and
  `password_rejected` (the red line of 1.8f). A new `kind`, `CardKind::Password`, is screen
  1.8f; its `title()` is "Password for <profile>". A password card has `key: None`; 1.8c with
  a saved password is a plain 1.8 card with "It wants the password of this profile.".
- **Send**: `Allow { …, password: Option<Secret>, remember }` (1.8c passes the typed password;
  `remember` saves it in Credential Manager at once, replacing a saved one), `LogIn { card,
  password: Secret, remember }` (1.8f's "Log in"; an empty password is ignored) and
  `CancelPassword { card }` (1.8f's Cancel and Escape). Key cards send `password: None`.
- The text fields use step 3's layout-independent ids, and the UI wipes the typed password
  once it is sent, as for passphrases.
- `GrantView` gets `once` (an Allow once of `penssh request` waiting for the next connection).
- Words the spec left open, chosen in step 4: log results "password typed" (1.8f), "no
  password", "cancelled" and "password not saved: <reason>"; `penssh ssh` and `penssh request`
  say, exit 11, "PenSSH is waiting for the user to type the password of <profile>. Ask the user
  to type it in PenSSH, then retry."; `penssh ssh` without `penssh-askpass.exe` next to it,
  exit 6, "penssh-askpass.exe was not found next to the penssh command, so password profiles
  cannot log in. Download PenSSH again."; askpass without `PENSSH_PROFILE`: "penssh-askpass:
  PENSSH_PROFILE is not set: ssh was not started by "penssh ssh"."; `penssh status` says
  "none" for no keys or grants, "(no time limit)", "until PenSSH closes", "for its next
  connection", "(not included in ~/.ssh/config)" and "ssh config: none (LOCALAPPDATA is not
  set)".
- A password goes only to PenSSH's own `penssh-askpass.exe` (next to the `penssh` command)
  whose parent is the ssh of Windows that `penssh ssh` started and named this profile for (its
  parent is PenSSH's own `penssh` command; the note is waited for as for keys). Each is checked
  by its full image path (canonical, ignoring case), not its name, and the note names the ssh
  by id and start time. `ssh_started` is believed only from PenSSH's own `penssh` command about
  its own child, the ssh of Windows; copies of PenSSH's programs elsewhere get nothing. A jump host's `ssh -W`, an ssh a program runs itself and a program that
  asks the pipe itself get "access denied in PenSSH." and the log result "refused, not asked by
  penssh ssh"; no card opens. The card shows the Command row `penssh ssh` told.
- askpass also refuses the prompts of a password change (the prompt holds "new password" or
  "old password", ignoring case), so a saved password never becomes a new one.
- `penssh ssh` with an ssh older than 8.4 (no `SSH_ASKPASS_REQUIRE`) refuses password profiles,
  exit 6: "the ssh of Windows is older than 8.4, so it cannot ask PenSSH for passwords. Update
  the OpenSSH Client of Windows (Settings, System, Optional features), or give this profile a
  key."; key profiles are not affected.
- A profile without a ProxyJump also gets `-o ProxyCommand=none` after `PermitLocalCommand=no` (below), so a ProxyCommand
  of `~/.ssh/config` (also under `Match`) cannot run the helper with ssh's environment.
  `Match exec` commands cannot be turned off by an option (only `-F` would drop the user's
  config); they need the user's own config written by a program of the same user.
- Every `penssh ssh` run gets `-o PermitLocalCommand=no` after `CheckHostIP=no` (a LocalCommand
  of `~/.ssh/config` could otherwise run the helper with ssh's environment), and the caller
  options `PermitLocalCommand` and `LocalCommand` are refused like the others.
- After a password request of an `ssh.exe` failed (Deny, no answer, Cancel), its later requests
  fail the same way at once, so ssh's further prompts never wait again (owner, 2026-12-11: accepted). A new `penssh ssh` note for a
  process id forgets what became of the requests of an earlier process with that id. Lock all also wipes the
  passwords kept for the next connection. `penssh request` and `penssh status <host>` look at
  an Allow once without using it up.

### Core API for Settings (step 5)

Step 5's core part (`crates/core/src/other_programs/include.rs`, `user_path.rs`,
`settings_rows.rs`) does the checks and edits on a thread of its own, one at a time; the UI only
reads and sends.
- **Read**: `OtherPrograms::settings_rows() -> RowsView` every frame (a copy under a lock):
  - `include: IncludeRow`: `Checking`, `NotSetUp { file_exists }` (`file_exists` picks 1.7d's
    "PenSSH adds these two lines at the top of …" or "PenSSH creates … with these two lines:"),
    `SetUp`, or `Unavailable` (no user folder or `LOCALAPPDATA`: the row shows "Not set up"
    and no button). A `~/.ssh/config` that cannot be read counts as `NotSetUp`; Add then
    shows why.
  - `path: PathRow`: `Checking`, `NotOnPath`, `OnPath`, `NotAvailable` (no `cli\penssh.exe`
    next to `penssh.exe`: 1.7f). A `Path` value that cannot be read counts as `NotOnPath`.
  - `old_path_folders: Vec<PathBuf>`: the folders of a PenSSH that moved, still on PATH (see
    "A PenSSH that moved" below); empty when there is none.
  - `busy: Option<RowAction>` (`AddInclude`, `AddToPath`, `RemoveFromPath`,
    `RemoveOldFromPath`): an edit runs;
    its buttons are off meanwhile.
  - `error: Option<RowError>` (`action`, `text`): the red line, "~/.ssh/config could not be
    changed: <reason>." or "PATH could not be changed: <reason>.", until the next command.
    A failed Remove from PATH has no dialog: the UI shows it under the row.
  - `ssh_config_file` (1.7d's full path, `C:\Users\dev\.ssh\config`), `include_lines` (1.7d's
    two lines), `cli_folder` (1.7e's code block).
  - `old_copy_left`: `~/.ssh/config.penssh-old` is left by a change that did not finish
    (found by `Check` and after every edit); the UI shows "~/.ssh/config.penssh-old is left
    from an earlier try; check it, then delete it." in red under the ssh row.
- **Send** `OtherPrograms::send_settings_rows(RowsCommand)`: `Check` (when Settings opens;
  both rows start as `Checking`), `AddInclude` (1.7d's Add), `AddToPath` (1.7e's Add to
  PATH), `RemoveFromPath` (the row's button), `RemoveOldFromPath` ("Remove old folder"),
  `ClearError` (a confirmation opened again or
  cancelled). Every command clears the error. A confirmation closes when its row turns
  `SetUp` or `OnPath` with no error of its own action (`AddInclude`, `AddToPath`).
- **Fixtures**: `OtherPrograms::set_settings_rows(SettingsRows::fixed(view))` shows a fixed
  state; `settings_rows_sent()` lists the commands it got. The app starts the live rows with
  `SettingsRows::start(RowsPlaces::from_environment(), repaint)`.
- **Add to ~/.ssh/config** (`include::add_include`) opens the file for reading and writing
  while other programs may only read it (tried again for half a second while another program
  writes it), puts the two lines first as "Add to ~/.ssh/config" says and writes it in place.
  The user's text stays as it was, but every byte of it moves down by the two lines, so the
  write is guarded: the file is first made as long as the new text (a full disk fails before
  any byte changes), and when writing fails later the old text is written back. Before the
  change the old text is copied to `~/.ssh/config.penssh-old` (ACL for the current user,
  SYSTEM and Administrators) and the copy is deleted afterwards; it stays only when PenSSH is
  killed halfway or the old text could not be written back. A copy left by such an earlier try
  is never overwritten: Add looks for it before reading the file (which may already start
  with the Include after a killed write) and refuses until the user deleted it. A new
  `~/.ssh` gets an inherited ACL for the current user, SYSTEM and Administrators (removed
  again when the ACL cannot be set; a folder that someone else made meanwhile is left as it
  is), a new `config` the same ACL. An `Include` through `*` or `?` (not `[…]`) that matches
  the generated config counts as set up; the match goes one folder name at a time without
  recursion, so a long or tricky pattern cannot hang or crash PenSSH.
- **PATH** (`user_path`): entries are split on `;` outside double quotes; an entry names the
  `cli` folder in any case, with or without a `\` at the end or quotes, and with `%VAR%`
  expanded in a `REG_EXPAND_SZ` value. Add writes nothing when an entry names it already and
  appends without a doubled `;`; Remove takes out every entry that names it and keeps the
  others as written. The value is read again just before the write; when another program
  changed it meanwhile, the edit starts again from the new value (three tries). A user `Path`
  value longer than 32767 characters (the limit of one environment variable) is not written;
  this checks the user value only, and Windows puts the system `Path` in front of it, so a
  shorter user value can still make the whole PATH too long. Each write is followed by `WM_SETTINGCHANGE`
  "Environment" (`SendMessageTimeoutW`, `SMTO_ABORTIFHUNG`, 5 s), sent from a thread of its
  own so the row does not wait for slow windows. Tests use `MemoryEnvironment` and a test key
  `HKCU\Software\penssh-test-<id>\Environment`, never the user's PATH or `~/.ssh/config`.
- Words the spec left open, chosen in step 5 (each the `<reason>` of the red line): "the file
  is read-only", "another program is writing it; try again in a moment", "the file is saved as
  UTF-16, which ssh does not read", "the path of PenSSH's ssh config (<path>) has characters
  ssh reads as a pattern" (`"`, `[`, `]`, `*`, `?`), "the user folder or LOCALAPPDATA is not
  known", "~/.ssh/config.penssh-old is left from an earlier try; check it, then delete it",
  and after a failed write-back "<reason>; its old text is in ~/.ssh/config.penssh-old"; for
  PATH "the Path value in HKCU\Environment is not text" (or "is not valid text"), "it would be
  longer than 32767 characters" and "another program keeps changing it; try again in a
  moment"; other reasons are the system's, in lower case.
- **A PenSSH that moved** (owner, 2026-12-11: remember the folder and offer to remove the old
  entry). When Add to PATH succeeds, PenSSH records this exact `cli` folder in
  `settings.toml` as `[other_programs] path_folders = ["…"]` (plain paths, no secret;
  `settings::read_path_folders`, `save_path_folders`). Only a recorded folder can count as
  old; an entry is never guessed from its name. After every command (Check included) the
  records whose entry is no longer on PATH are taken out (when the PATH can be read), and
  `RowsView::old_path_folders: Vec<PathBuf>` lists the recorded folders still on PATH that
  are not this PenSSH's `cli` folder; they come before it on PATH, so `penssh` may run the
  old copy. A build from source (no `cli` folder, 1.7f) lists none and removes none, so it
  never offers to remove the folder of an installed PenSSH. A copy moved elsewhere is a new folder: its row shows "Not on PATH" (or "On PATH"
  once added), and the old entry stays until it is removed:
  - The UI shows, when `old_path_folders` is not empty, in 1.7e under the hint and also under
    the PATH row of Settings (so the row never says just "On PATH" while `penssh` may run the
    old copy), the warning line of screen 1.7e: warning icon, "PATH still has the folder of a
    moved PenSSH: <folder>" (the folder in mono; several joined with ", "), and at the right
    the small button "Remove old folder", which sends `RowsCommand::RemoveOldFromPath`
    (`RowAction::RemoveOldFromPath` while it runs, its error under the line). Under the PATH
    row of Settings the row's own error (Add to PATH, Remove from PATH, the record below)
    comes first, right under the row, then this line.
  - When Add to PATH put the folder on PATH but its record could not be saved, the error has
    `RowAction::RecordPathFolder` and the text "The folder is on PATH, but PenSSH could not
    note it to offer its removal after a move: <the settings.toml message>"
    (`settings_rows::RECORD_FAILED_START`). The row is `OnPath`, so 1.7e closes (it stays open
    only for an error of its own action), and the error shows under the PATH row.
  - `RemoveOldFromPath` takes exactly the folders of `old_path_folders` out of the user PATH
    in one write, with the same re-read, length check and `WM_SETTINGCHANGE` as Remove from
    PATH, and forgets their records. Remove from PATH of this PenSSH's own entry forgets its
    record too; Add to PATH keeps the older records next to the new one, so the old folder is
    still offered after the new one was added.
  - `settings.toml` is written by the rows' thread here and by the Settings dialog's Save.
    Every read-change-write of the file in one PenSSH holds one lock (`settings::change_file`),
    so neither drops the other's values, and each write goes through a `.tmp` file of its own
    name (`write_replacing_shared`), so two writers never share one.

### Settings dialog (screens 1.7, 1.7c, 1.7f)

M10's dialog (`MainWindow::settings_dialog`, `crates/app/src/main_window/settings.rs:196`),
now 560 px wide (460 today) so it fits 600 px, gets, under Default terminal, a section titled "Other programs" with two rows, each with an
icon, a bold line, a state under it and a button at the right:
- terminal icon, "ssh <host> with the ssh of Windows"; state "Not set up" (muted) or
  "~/.ssh/config includes PenSSH's hosts" (green); button "Add to ~/.ssh/config…", left out
  when set up;
- file icon, "The penssh command on PATH"; state "Not on PATH" (muted) or "On PATH" (green);
  button "Add to PATH…" or "Remove from PATH"; in a build from source "Not available in this
  build" and no button (screen 1.7f);
- the hint "Programs ask before they use a profile's key or password. Run penssh --help in
  a terminal to see the commands."
The grey note becomes "Unlocked keys stay in PenSSH's memory only. Terminals PenSSH opens use a
pipe of their own; other programs use \\.\pipe\penssh-agent-<user>, open to your Windows account
only, and ask first." The two buttons act at once (after their confirmation), not on Save.

### Terminals

- Key profiles (M10 "Using a key") are unchanged, except that `-o IdentityAgent=` names the
  terminal pipe. Config hosts' terminals (`ssh_args_for_config_host`, `terminal.rs:186`) also
  get the terminal pipe.

### SFTP windows

Unchanged: they log in with the key file as M10 says (`LoginPlan::KeyFile`,
`crates/core/src/ssh/plan.rs:31`; `ssh::auth::login`, `crates/core/src/ssh/auth.rs:37`).
SFTP windows never use the pipes, so they never see the access prompts.

### Secrets

- Private keys stay in the user's key files, read as M5 and M10 say; decrypted keys only in
  memory, wiped after use.
- Passwords go from Credential Manager to `penssh-askpass` only through the control pipe
  (current user only) and on to ssh only through the helper's standard output pipe.
  `PENSSH_PROFILE`, `SSH_ASKPASS` and `SSH_ASKPASS_REQUIRE` hold no secret. A password typed
  for `penssh request` stays in PenSSH's memory (wiped after use) until the next connection of
  that program and profile, or 10 minutes; `penssh request` never sees it.
  Accepted (step 4): the write buffer of the tokio/mio named pipe that sends the answer to
  `penssh-askpass` keeps the hex of the password until it is reused or freed; PenSSH's own
  buffers are wiped.
  The checks of program paths stop other programs from posing as PenSSH's; they do not stop a
  program that runs as the same user from injecting code into PenSSH's own processes (the
  `penssh` command, ssh or the helper), which Windows allows within one user.
- The toast holds program, profile and user names only; `PENSSH_TEST_PIPE_SUFFIX` is not a
  secret and works only in debug builds.
- The generated ssh config, the public files, the Include lines, the Program
  access log and `penssh` output hold no secret. Command lines shown in the prompts and the
  log are other programs' own command lines: shown, never written to a file.

### Tests

**Test pipes.** Debug builds only (`cfg(debug_assertions)`), PenSSH, `penssh` and
`penssh-askpass` read `PENSSH_TEST_PIPE_SUFFIX` (letters and digits, at most 16; not a secret)
and add `-<suffix>` to the names of the control pipe and both agent pipes, and to the generated
config's `IdentityAgent`. Release builds ignore it. Real and integration tests set it for the
processes they start, so they never talk to a PenSSH the user runs.

- Unit (core and cli): aliases (the examples, clashes, empty names, non-ASCII names); the
  generated config text for key, password, no-key and ProxyJump profiles (`%` and spaces in paths, the full path of
  `KnownHostsCommand`, `PreferredAuthentications publickey` for keys); the Include edit
  (missing file, empty file, BOM, `\r\n`, already included in another spelling, nothing else
  changes); PATH add and remove on strings; `penssh ssh` arguments (ssh's option letters with
  values, `--` before the host, `--` and options inside the remote command left alone, no
  host, unknown host, each refused option in each spelling: `-oX=y`, `-o X=y`, `-o "X y"`, any
  case) and the order of the built arguments (PenSSH's options first); that it runs the System32
  `ssh.exe` even when another `ssh.exe` is first on PATH; each exit code with its `penssh: `
  line and ASCII-only output; the control pipe's framing limits and the test pipe suffix; the
  askpass prompt filter; the process chain walk on a fake process table (skip list, reused id,
  depth, an ended parent shown as "(ended)" without a name, PenSSH itself); grants per (program
  path, profile): profile A never covers B (once, 1 hour, until close, Lock all ends them, a
  card's Deny holds 60 s, hiding the dialog does not); cards: per-request timeouts, joining,
  one unlock for every card on a key; which profile a request is for (from `penssh ssh`, from
  the ssh command line, from the only profile with the key, several profiles); the combined
  prompt when not allowed and locked, the unlock-only prompt when allowed; the prompt queue, the
  60 s wait and the prompt kept 10 minutes (a late Allow or unlock counts for the next try, for
  access cards, 1.8d, the password prompt and the host key dialogs); the exit codes 8 to 11 of
  `penssh ssh` and its "Waiting for approval" line; `penssh status <host>` in each state (exit
  0 and 12, the advice line); `penssh request <host>` in each state (ready at once, Allow,
  Allow once used by the next connection within 10 minutes, Deny, no answer, still locked, not
  running, never starting PenSSH); one toast per prompt, replaced and removed, none when Windows
  turned them off; the second askpass request from one ssh process; `penssh host-key` with
  `ORDER` and three arguments (nothing printed, PenSSH not asked), and for a known, unknown and
  changed key (the printed line; nothing printed on Cancel); the help text against the spec and
  the `format` of every JSON output.
- UI (`egui_kittest`, fixtures): the Name hint (empty name, typing); the Other programs rows in each state (1.7, 1.7c, 1.7f) and their confirmations over Settings; 1.8,
  1.8b, 1.8c, 1.8d and 1.8f answers send the right commands; Allow once is the primary button
  for root; 1.8e: each card answers only its own requests, a second request for the same profile
  joins its card, one unlock clears the passphrase field of every card on that key, the
  same-program line; Escape hides the dialog and denies nothing, Open in the status bar brings
  it back; "Not signed" and "(ended)"; the "stopped waiting" note (1.8g); the "server did not
  accept" line (1.8f); the status bar's programs and waiting parts and Activity; 1.9 lines;
  1.11 and 1.11b with 2.3's and 2.3b's texts; previews of 1.2, 1.2b, 1.2e, 1.2f, 1.6, 1.7,
  1.7c, 1.7d, 1.7e, 1.7f, 1.8, 1.8b, 1.8c, 1.8d, 1.8e, 1.8f, 1.8g, 1.9, 1.11 and 1.11b against
  the mockups.
- Real (`--ignored`, `cayhost-buondua` only, nothing changes on the server; temp folders for
  every file PenSSH writes, `PENSSH_TEST_PIPE_SUFFIX` set): a generated config in a temp folder; `ssh -G <alias>` through
  a temp config that Includes it shows the right HostName, User, IdentityFile, IdentityAgent and
  PreferredAuthentications; `ssh -F <temp config> -o BatchMode=yes <alias> true` succeeds when a
  test hook answers Allow and fails at once when it answers Deny; with an empty temp
  `known_hosts`, the host-key hook answering Trust lets it connect and writes the line, and
  Cancel stops it; `penssh ssh <alias> true` (with `APPDATA` and `LOCALAPPDATA` pointing at the
  temp folders for that child only) returns 0, `penssh ssh <alias> false` returns 1, and with
  the hook answering Deny it returns 9 without hanging. Password login cannot be tested there
  (key only): askpass is tested against a test control pipe. Not run while another agent runs
  real tests.

### Agreed with the owner

The owner chose the first option of each on 2026-12-10 (the planner's recommendation), and
added: for a root profile, Allow once is the primary button.
1. The `penssh` command: a console `cli\penssh.exe` next to the app (built as
   `penssh-cli.exe`) / the app `penssh.exe` itself with a console attached (no output in `cmd`,
   lost exit codes in PowerShell) / a console `penssh.com` next to `penssh.exe` (cmd and
   PowerShell pick `.com` first; Git Bash may not).
2. Pipes: a pipe of their own for PenSSH's terminals, the old pipe for other programs / one
   pipe, and every Windows Terminal tab asks once an hour.
3. `penssh ssh`: builds the ssh arguments (the user's `~/.ssh/config` still applies) /
   `ssh -F <generated config>` (as first proposed; drops `~/.ssh/config`).
4. `penssh ssh` when PenSSH is closed: start it minimized / exit 3.
5. Terminals of password profiles: unchanged (ssh asks in the console) / log in through
   askpass (the terminal runs `penssh ssh`, and Windows Terminal asks once an hour).
6. Include: two lines (a comment naming `penssh --help`, then `Include`) at the top / only
   the `Include` line / at the bottom (then `~/.ssh/config` hosts win).
7. Unused stored keys: withdrawn with the key store (owner, 2026-12-12).
8. Lock all also ends grants: yes / no (grants end only by time or closing).
9. Wait for the user: 60 s per request, the prompt kept 10 more minutes so a late answer
   counts for the next try / 90 s and the prompt closes (ssh's 120 s LoginGraceTime allows it,
   but many AI tools kill a command after 2 minutes).
10. Several requests: one toast replaced by "<N> access requests waiting" / one toast per card.

### Questions for the owner

Answered 2026-12-10: the owner approved the mockups and the first (recommended) option of every
question, both the ten earlier ones and the four below.

New after the review of 2026-12-10; the spec follows the first option of each.
1. How an AI asks before connecting: `penssh request <host>` (a command of its own; `status`
   stays a pure question) / `penssh ssh --prepare <host>` / no such command (the AI connects and
   the first try fails with 11).
2. Escape on the access dialog: hides it, answers nothing (cards keep waiting, Open in the
   status bar) / denies only the card that has the focus.
3. Caller ssh options: PenSSH's options first and the listed security options refused (exit 2)
   / PenSSH's options first only (a refused option would then be ignored silently by ssh).
4. `penssh ssh` uses only `<System32>\OpenSSH\ssh.exe` / also an `ssh.exe` on PATH when it is
   Windows OpenSSH (harder to tell apart, and Git's comes first in Git Bash).

### Steps

A vertical slice first (owner, 2026-12-10): programs can use today's path-key profiles after
step 2. One after another: they share the agent, the control
pipe, the profiles code and the main window.
1. Core plumbing (penssh-coder): the control pipe in core (status, profile lookup, approval and
   host-key requests as messages, no prompts yet), the test pipe suffix, aliases, the generated
   ssh config (without `KnownHostsCommand` until step 3) and its writer thread, the terminal
   pipe for PenSSH's terminals; the `ssh -V` check of the System32 ssh; the real `ssh -G` test.
2. CLI skeleton (penssh-coder): `crates/cli`, `penssh --help` from the command list,
   `--version`, `list [--json]`, `open`, `ssh [ssh options] <host> [command]` for key profiles
   through the agent (path keys) with the System32 ssh, PenSSH's options first, the refused
   options, `PreferredAuthentications=publickey` and `BatchMode=yes`, starting PenSSH when it is
   not running, exit codes. No `KnownHostsCommand` yet: `StrictHostKeyChecking=yes` alone, so a
   host must already be in `known_hosts` (ssh's own message, exit 255) until step 3.
   `scripts/package.ps1` and `scripts/check-package.ps1` ship and check `cli\penssh.exe` (today
   only `penssh.exe`, `package.ps1:85`, `check-package.ps1:79`).
3. Access control and host keys: core first (penssh-coder: the pipe for other programs with its
   key list and waiting sign requests, the process chain, grants, queue and timeouts, hiding
   without answering, the access log, the profile of a request, the signer check, the taskbar
   flash and the toast (app id, tag, removal, Windows settings), `penssh host-key` with `ORDER`,
   `KnownHostsCommand` added to the config and to `penssh ssh`, `penssh request`, the exit codes
   8 to 11), then the UI (penssh-coder-sonnet, reviewed: 1.8, 1.8b, 1.8d, 1.8e, 1.8g, 1.11,
   1.11b, 1.9, the status bar, the 1.6 and Settings text changes); the real Allow, Deny and Trust
   tests.
4. `status [<host>] [--json]` and `penssh-askpass` (penssh-coder: password requests on the
   control pipe, the second-request rule, `request` for password profiles; then
   penssh-coder-sonnet for 1.8c and 1.8f).
5. Add to ~/.ssh/config and Add to PATH (penssh-coder for the file and registry edits with their
   ACLs and the broadcast; penssh-coder-sonnet for Settings 1.7, 1.7c, 1.7d, 1.7e, 1.7f and the
   tooltip change).
6. Key store: dropped (owner, 2026-12-12). What is left of the step (penssh-coder-sonnet,
   reviewed): the Name hint with the profile form's rows 10 px apart (1.2, 1.2b, 1.2e, 1.2f);
   `stored` taken out of `penssh list --json` (`list.rs:53`); the "Kept by PenSSH" subtitle of
   1.8d for a key without a file and its fixture taken out
   (`crates/app/src/main_window/access/program_dialogs.rs:30`-`:39`,
   `fixtures::unlock_card_web_01`, `crates/core/src/fixtures.rs:1265`), so 1.8d shows the path.
7. Docs (penssh-docs): a guide for other programs and AI agents (`penssh ssh` not plain ssh in
   Git Bash, `status` then `request`, the honest limits of the prompt, the `reg delete` line for
   the toast's app id), the keys guide (keys stay in their files), README and changelog.
   Done 2026-12-14: `docs/guide/other-programs.md`, `docs/guide/keys.md`, README, CHANGELOG.

## Milestone 12: Compress and extract

Asked by the owner on 2026-12-13. After this milestone both panes of the SFTP window can pack
the selected files and folders into a `.zip` or `.tar.gz` and unpack `.zip`, `.tar`, `.tar.gz`
and `.tgz` files. On this PC the work is done in Rust in `crates/core`; on the server PenSSH runs
the server's own `tar`, `gzip`, `zip` and `unzip` over an SSH exec channel, so nothing is
downloaded. Each job is a row of the Queue tab with its progress and Cancel. Extracting never
replaces a file that already exists. Left out: other formats (`.7z`, `.rar`, `.tar.bz2`,
`.tar.xz`, `.zst`), encrypted zip files (reading or making), adding to or listing an existing
archive, a compression level choice, packing on one side and sending to the other in one go,
and extracting on a server whose tools are missing (no fallback through a download).

### Decisions

Points marked "owner, 2026-12-13" were set by the owner: when the milestone was asked for, or
by accepting the planner's recommendation for all of "Questions for the owner" the same day.

- **Both panes** (owner, 2026-12-13). Remote pane: the server's commands over exec, no
  download. Local pane: Rust in core, with the crates `zip` (new), `tar` (already a workspace
  dependency, `Cargo.toml:71`) and `flate2` (already built for russh's `flate2` feature,
  `Cargo.toml:49`; Cargo.lock has flate2 1.1.11 with zlib-rs; core gets it as a direct
  dependency).
- **Formats** (owner, 2026-12-13): make `.zip` and `.tar.gz`; extract `.zip`, `.tar`,
  `.tar.gz` and `.tgz`. The kind comes from the name's ending, letter case ignored.
- **zip crate** (owner, 2026-12-13): `zip` 9.9.0 (read in the registry: MIT, rust-version 1.89) with
  `default-features = false` and the features `deflate-flate2-zlib-rs` (Stored and Deflate,
  reading and writing) and `deflate64` (reading only; Windows Explorer writes Deflate64 for big
  files). No `aes-crypto`, `bzip2`, `zstd`, `lzma`, `xz`, `ppmd`. Its own dependencies
  (`crc32fast`, `indexmap`, `memchr`, `typed-path`, `constant_time_eq`, `zeroize`) and
  `deflate64` must pass `cargo deny check`.
- **Jobs are queue rows** (owner, 2026-12-13): progress, Cancel, Retry, the close and quit questions
  and the Log already work for rows; a footer spinner like the permissions change (2.12c) would
  have no Cancel. Archive rows are a third kind next to transfers and opened files, kept in
  their own plain-state list like `Edits` (`crates/core/src/transfer/edit.rs:313`) and merged
  into the published rows by id (`Transfers::fill`, `crates/core/src/sftp/transfers.rs:598`,
  the edit rows at `:609`). They are never paused, never journaled and never resumed after a
  restart.
- **Extract never replaces a file** (owner, 2026-12-13): an entry whose path already exists is kept
  as it is and counted ("kept 3 files that already existed"). The file-exists dialog (2.2) is
  not used: the server tools cannot ask per file, and listing the archive first would read a
  `.tar.gz` twice. "Extract to…" into a new folder is the way to get a clean copy.
- **One job at a time per side** (owner, 2026-12-13): at most one local and one remote archive job
  run at once in a window; others wait. They run outside the transfer slots (`[transfers]
  parallel`): local jobs use this PC's CPU and disk, remote ones the server's CPU.
- **Never a half archive under its real name**: a new archive is written as
  `.<name>.penssh-part` in its folder (hidden attribute on this PC) and renamed to its name only
  when complete, never over an existing file (like M7 "Never a half file under the real name").
  A local extract writes each file as `<name>.penssh-part` and renames it when it is whole.
- **Server commands run under `sh -c`** with the paths as positional arguments, so the user's
  login shell (bash, zsh, csh, fish) never parses a path; the names of a compress go to the tool
  on standard input, so a big selection never makes the exec request too long.
- **Code layout**: `crates/core/src/archive/` with `mod.rs` (kinds, the jobs' plain state and
  rows), `names.rs` (default names, stems, name and member path checks), `local_zip.rs`,
  `local_tar.rs` and `remote.rs` (probe, commands, output reading, stop). The window's task glue
  goes in `crates/core/src/sftp/transfers/archives.rs`, next to `editing.rs`. In the app, the
  two dialogs go in a new `crates/app/src/sftp/archive_dialogs.rs`, so `window.rs` (841 lines)
  does not grow.

### Brief and earlier milestones

The owner agreed to these on 2026-12-13 (question 8); step 5 writes them into the brief.
- Brief, "What is reused and what is not" (`docs/brief.md:196`-`:198`): `zip` and `flate2`
  leave the list of crates penssh does not need.
- Brief, external programs (`docs/brief.md:199`-`:201`): on the server also `sh`, `gzip`,
  `zip`, `unzip` and `kill`, for compress and extract.
- Brief, libraries (`docs/brief.md:202`-`:204`): `zip` and `flate2` join the list.
- M7 "Closing with work left" with M9's 2.10 and 1.5 texts: they gain the archive part of
  "Queue rows" below.

### Menu lines (screens 2.6, 2.6d, 2.16)

- The row menus (`SftpWindow::open_context_menu`, `crates/app/src/sftp/window/menus.rs:20`) get
  a group after the transfer lines, between two separators:
  - **Compress…** (archive icon), for any selection in either pane.
  - **Extract here** and **Extract to…** (archive icon), only when every selected entry is a
    file (or a link to a file) whose name ends in `.zip`, `.tar`, `.tar.gz` or `.tgz`; otherwise
    the two lines are not shown.
- Off, like Rename, while the pane is not ready (not connected, not listed yet). Remote lines
  are also off, with a tooltip, while the server's tools are unknown or missing:
  - before the probe has answered: "Checking the server's tools…";
  - the server refuses exec channels: "The server does not run commands (SFTP only).";
  - Compress… with neither `tar` and `gzip` nor `zip`: "tar and zip were not found on the
    server.";
  - Extract with a selected `.zip` and no `unzip`: "unzip was not found on the server."; a
    `.tar` and no `tar`: "tar was not found on the server."; a `.tar.gz` or `.tgz` without `tar`
    or `gzip`: "tar and gzip are needed on the server." (the first archive that cannot be
    extracted gives the tooltip).
- No keys (like Permissions…). `MenuAction` (`crates/app/src/sftp/window.rs:140`) gets
  `Compress`, `ExtractHere` and `ExtractTo`.
- A new icon `archive` (`crates/app/assets/icons/archive.svg`, the path in
  `design/build-screens.js`) joins `Icon` (`crates/app/src/ui/icons.rs:10`).

### Compress dialog (screens 2.17, 2.17b)

- Title "Compress <name>" for one entry, otherwise "Compress <n> files", "<n> folders" or
  "<n> items" (the words of `describe`, `crates/app/src/sftp/window.rs:751`); subtitle
  "in <pane folder>"; archive icon on the blue badge; width 440.
- **Archive name**, focused, with the part before the extension selected as in Rename
  (`show_rename`, `crates/app/src/sftp/window/dialogs.rs:87`). The default: one folder
  `<folder>.<ext>`; one file its name without its last extension (`index.php` → `index.zip`,
  `.env` → `.env.zip`); several entries the pane folder's name (`2026.zip`), or `archive` at a
  drive root or `/`. Then made free against the listing with the Keep both rule (`free_name`,
  `crates/core/src/transfer/conflict.rs:144`): `2026 (1).zip`.
- **Format**: a segmented control ".zip" / ".tar.gz". Default `.zip` in the local pane and
  `.tar.gz` in the remote pane. Changing it changes the name's ending when the name ends with
  the other one. Hints: local ".zip": "Windows opens .zip files by itself."; local ".tar.gz":
  "Windows 11 opens .tar.gz files in Explorer."; remote ".zip": ".zip keeps no permissions or
  links."; remote ".tar.gz": ".tar.gz keeps permissions and links.". A format whose tools are
  missing on the server is off and the hint starts with ".zip needs zip on the server, which was
  not found." or ".tar.gz needs tar and gzip on the server, which were not found." (2.17b).
- **Name checks** while typing (red hint under the field, Compress off): the checks of 2.8
  (M6 "File operations"), plus: the name must end in the chosen extension ("The name must end in
  .zip."); a name that is only the extension: "Type a name before .zip." (or .tar.gz);
  "<name> already exists in this folder." (any letter case, from the listing). Remote
  only: a selected name with a line break gives "<name> has a line break in its name, which the
  server's tools cannot take." under the format, Compress off.
- Buttons Cancel and **Compress** (default, Enter). Escape is Cancel. Compress sends
  `SftpCommand::Compress` and shows the Queue tab, like a transfer.

### Extract here and Extract to… (screen 2.18)

- **Extract here** extracts each selected archive into the pane's folder. No dialog.
- **Extract to…** opens 2.18: title "Extract <archive>" or "Extract <n> archives", subtitle
  "in <pane folder>", width 460, field **Into folder** (mono), hint "The folder is made when it
  does not exist. Files that already exist there are kept, never replaced." Buttons Cancel and
  **Extract** (default, Enter); Escape is Cancel.
  - One archive: the field starts as `<pane folder>/<stem>` (`\` in the local pane) with
    `<stem>` selected; the stem is the name without `.zip`, `.tar`, `.tar.gz` or `.tgz`.
  - Several archives: the field starts as the pane folder, each archive goes into
    `<field>/<its stem>`, and the hint adds "Each archive goes into a folder named after it."
  - The text is read like the address bar (`Pane::typed_target`,
    `crates/app/src/sftp/pane/mod.rs:309`: a full path, `~`), and a text without a separator is
    a folder of the pane's folder. Empty, or a path the pane cannot use: red hint "Type a
    folder.", Extract off. A name that is a file in the listing: "<name> is a file.". Other
    problems come from core when the job starts (the row fails with the reason).
- Both send `SftpCommand::Extract` and show the Queue tab.

### Queue rows (screen 2.19)

- Icon archive (`RowIcon::Archive`; `RowIcon` is at `crates/core/src/transfer/queue/types.rs:35`).
  Names: "Compress to <archive> (37 of 128 files)", "(128 files)" when Done; "Extract
  <archive> (37 of 128 files)" when the count is known (a local zip), "(1,204 files)" when it is
  not (a local tar and every remote extract). The note "on the server" marks remote rows; other
  note parts follow after " · ": "kept 3 files that already existed", "skipped 2 entries"
  (unsafe paths and links, see below), and for a Failed row the reason in red.
- States (`RowState`, `types.rs:16`): Checking ("Checking…", a compress walks its sources),
  Waiting, Running, Done, Failed. Status column: the time left (as for transfers) when the end is
  known, otherwise "Compressing…" or "Extracting…".
- Bar: a local compress counts the bytes of the files read; a local extract the bytes of the
  archive read (so a `.tar.gz` has a true bar); a remote compress the sizes (from Checking) of
  the files the tool has named. A remote extract has no known end: its bar is hatched
  (`pen::hatch_with` with the `bar_hatching` token: 2 px `control` stripes on `divider`) while Running. Size column: the sources' total
  (compress) or the archive's size (extract). Speed: local rows and a remote compress; empty
  for a remote extract.
- Buttons (`buttons_for`, `crates/core/src/transfer/queue/view.rs:123`): Cancel while
  Checking, Waiting or Running; Retry when Failed; none when Done. No Pause or Resume: Pause
  all, Resume all and the queue journal leave archive rows alone.
- Summary (`summarize`, `view.rs:358`): archive rows count in "<done> of <n> done" and
  "<n> failed"; their files, bytes and speed stay out of the file count, the bar and the speed.
- `BusyCounts` (`types.rs:118`) gets `archives` (archive rows not Done or Failed). Screen 2.10
  adds "Closing stops <n> compress, extract, copy or move jobs." ("1 compress, extract, copy or
  move job"; copy and move added by the owner, 2026-12-15) after the transfers text (`transfers_text`, `crates/app/src/sftp/transfer_dialogs.rs:486`); 1.5 adds
  the part "<n> archive jobs" to the window's line. A window with only archive jobs asks too.
- Screen 1.5 text (owner, 2026-12-14): the intro is always "Work in these SFTP windows has not
  finished:". The hint has up to two sentences: "Quitting pauses transfers, which can be resumed
  the next time you open the host." when any listed window has transfers, then "Compress and
  extract jobs stop." when any has archive jobs (only that sentence when there are only archive
  jobs; no hint when there are only files open for editing). This replaces the 1.5 text of M7 and
  M9 (lines 772 and 1599).
- Clear finished removes Done archive rows; Retry failed retries Failed ones.

### Local jobs (this PC)

Everything runs in `spawn_blocking` in core, with a stop flag and byte and file counters that the
task reads for the row (published at most 10 times a second, `PUBLISH_EVERY`,
`crates/core/src/sftp/transfers.rs:64`). Buffers have a fixed size (256 KiB), so a big archive
uses no more memory than a small one.

**Compress**
- Checking walks the selection with the transfer walk (`walk_local`,
  `crates/core/src/transfer/walk.rs:105`): a picked link is followed; inside folders, links to
  files are stored as files, and links to folders, junctions and mount points are skipped with
  the walk's Log line (`skipped_line`, `walk.rs:70`). Hidden and system files are included.
- `.zip`: Deflate (default level) for files, Stored for empty ones; names with `/`, UTF-8;
  folders as `name/` entries, empty folders kept; each entry gets the DOS time (local time) and
  the extended timestamp field (UTC seconds) of the source's modified time; ZIP64 where a file
  or the archive passes 4 GiB or 65 535 entries.
- `.tar.gz`: the `tar` crate with GNU long names, modes 0644 and 0755 (`FILE_MODE` and
  `FOLDER_MODE`, `crates/core/src/transfer/tar_stream.rs:73`, `:75`), times kept, paths built
  like the tar batches' (`archive_path`, `tar_stream.rs:367`), through flate2's gzip writer
  (default level).
- Members are the selected names and what is under them, relative to the pane folder. The part
  file is never put in the archive.
- A file that cannot be read stops the job: the part is deleted and the row fails with
  "<path>: <reason>" (M6 sentences, `errors::io_text`, `crates/core/src/errors.rs:42`). Retry
  starts again.
- At the end the part is renamed to the archive name; when that name was taken meanwhile, the
  row fails with "A file with this name exists." (`FILE_EXISTS`, `conflict.rs:14`) and the part
  is deleted.

**Extract**
- A member's path is used only when every part is a plain name: not empty, no `..`, no root, no
  drive (`C:`), no `\\server`; `\` counts as a separator (some Windows tools write it). For zip
  the check starts from `ZipFile::enclosed_name` (zip 9.9.0, `src/read/zipfile.rs:129`) and adds
  the Windows parts. Other members are skipped with the Log line "Skipped <member>: its path
  leaves the destination folder." A name Windows does not allow (`windows_name_problem`,
  `conflict.rs:168`) fails that file with its sentence.
- A member whose path goes through an existing link, junction or mount point under the
  destination is skipped: "Skipped <member>: its folder is a link." (so no archive writes
  outside the destination through a junction).
- Links (tar symlinks and hard links, zip entries with the link mode) are skipped: "Skipped the
  link <member>: links in archives are not made on this PC." Devices and pipes: "Skipped
  <member>: not a file or folder."
- A file whose path exists (any letter case) is kept, not written, and counted; a folder that
  exists is used. A file onto a folder, or a folder onto a file, fails that entry ("A folder
  with this name exists." / "A file with this name exists.", `conflict.rs:12`, `:14`).
- Times: a zip file gets its extended timestamp when it has one, else its DOS time read as local
  time; tar headers carry UTC seconds. The time is set on the part file before the rename.
  Folders get theirs at the end, deepest first (`set_folder_time`,
  `crates/core/src/local.rs:232`). A missing or invalid time leaves the extract time.
- Whole-archive errors fail the row: "<name> is not a valid zip file.", "<name> is not a valid
  .tar.gz file." (a bad gzip or tar header, or a cut file; "<name> is not a valid .tar file." for
  a plain `.tar`), "<name> is encrypted. PenSSH cannot
  extract encrypted zip files." A member with another compression method fails that file:
  "<member> uses a compression method PenSSH cannot read (<method>)." Disk full and other write
  errors fail the file with the M6 sentence; its part is deleted.
- A row with any failed file ends Failed with "<f> of <n> files failed: <first reason>" (the M7
  folder wording); each failure has its Log line "<member>: <reason>".
- Local paths longer than 260 characters work (as M7).

### Remote jobs (on the server)

**Tools probe**
- After each connection, next to the tar probe (`tar_stream::probe`,
  `crates/core/src/transfer/tar_stream.rs:696`, started at
  `crates/core/src/sftp/transfers.rs:299`), one exec runs `sh -c 'for t in tar gzip zip unzip;
  do command -v "$t" >/dev/null 2>&1 && echo "$t"; done; exit 0'` with the 15 s limit
  (`PROBE_TIMEOUT`, `tar_stream.rs:58`). The answer goes to `SftpSnapshot::archive_tools`:
  `Unknown` until then, `NoCommands` when the exec request is refused, otherwise the tools found
  (a timeout counts as none found).
- Log: "Archive tools on the server: tar, gzip, zip, unzip", "Archive tools on the server: tar,
  gzip (zip and unzip not found)", or "The server does not run commands: Compress and Extract
  are off in the remote pane."

**Commands.** Each runs on a new exec channel of the window's connection. `'…'` is `quote`
(`tar_stream.rs:179`). tar runs with `LC_ALL=C` like the tar batches, so its messages are English
and its names escaped, read back with `unescape` (`tar_stream.rs:301`); zip and unzip keep the
server's locale, because unzip writes non-ASCII names as `#U…` in the C locale.
- Every command prints `penssh-pid $$` first and then `exec`s the tool, so the tool runs under
  that process id, which PenSSH reads to stop it.
- Compress `.tar.gz`: `sh -c 'cd -- "$1" && rm -f -- "$2" && echo "penssh-pid $$" && exec env
  LC_ALL=C tar -czvf "$2" -T -' sh '<folder>' '.<archive>.penssh-part'`; the names go on
  standard input, one per line, each as `./<name>` (so a name starting with `-` is not an
  option), then end of input.
- Compress `.zip`: the same with `exec zip -r -y "$2" -@` (`-y` stores links as links, like
  tar).
- Extract `.tar`: `sh -c 'mkdir -p -- "$1" && echo "penssh-pid $$" && exec env LC_ALL=C tar
  -xvokf "$2" -C "$1"' sh '<dest>' '<archive>'`; `.tar.gz` and `.tgz` use `-xzvokf`. `-k` keeps
  existing files and `-o` is as in the tar batches.
- Extract `.zip`: the same shape with `exec unzip -n "$2" -d "$1"` (`-n`: never overwrite,
  never ask); `*`, `?`, `[` and `\` in the archive path are escaped with `\`, because unzip reads
  them as wildcards.
- No option that turns off the tools' own checks is passed: GNU tar and Info-ZIP unzip refuse
  members with `..` and strip a leading `/` by themselves.
- PenSSH never reads or writes the archive's bytes; only the tool on the server does.

**Progress and the end**
- Checking for a remote compress walks the selection over SFTP (`walk_remote`,
  `crates/core/src/transfer/walk/remote.rs:91`) for the file count and sizes.
- Standard output is read line by line: tar `-v` prints each member as it starts it; zip prints
  "adding: <name> (…)"; unzip prints "inflating:", "extracting:", "creating:" and "linking:".
  Names ending in `/` and "creating:" lines are folders and do not count as files.
- tar extract: error lines ending in "Cannot open: File exists" (`NOT_OPENED`,
  `tar_stream.rs:69`) count as kept files; exit 0, or exit 2 when every error line is of that
  kind, is Done. unzip: exit 0 or 1 (warnings) is Done; unzip `-n` skips existing files without
  a line, so a remote zip row has no kept count. tar compress exit 1 ("file changed as we read
  it") is Done with tar's message in the Log. Anything else fails the row with the first error
  line, or "The command stopped: <reason>" (like `stopped_text`, `tar_stream.rs:468`).
- tar notice lines starting "tar: Removing leading" (any quote style) are not error lines
  (owner, 2026-12-14): they go to the Log as warnings, do not count in the exit 2 rule and are
  never a row's reason. "Exiting with failure status" lines are skipped too; with no real error
  line left, the reason is tar's exit status.
- A compress that ended well renames the part over SFTP to the archive name, never over an
  existing file (`remote::rename`, `crates/core/src/sftp/remote.rs:486`); a taken name fails the
  row as on this PC and the part is deleted. A failed compress deletes its part (`rm -f`).

**Cancel, close and lost connection**
- Cancel, and closing the window, run `kill -TERM <pid>` on another exec channel while the
  command has not sent its exit status, then wait up to 2 s for it. A compress then deletes its
  part; an extract deletes the file the tool named last, unless the tool refused it (it was new
  and may be cut). Files extracted before stay. The Log says "Cancelled <row name>".
- A lost connection fails remote archive rows with "Connection lost. The command may still be
  running on the server." The row remembers its part (compress) or the last named file
  (extract); Retry deletes it first, then runs again. Local archive rows go on.

### When a job ends

- Log: "Compress <what> in <folder> to <archive>" at the start and "Done <archive> in 12 s
  (128 files, 612 MB)" at the end; "Extract <archive> to <folder>" and "Done extracting
  <archive> in 4 s (128 files, kept 3)"; "Failed <row name>: <reason>".
- When the pane still shows the folder where the archive was made, it is listed again with the
  new archive selected (as New folder selects its folder, `Listing::select`,
  `crates/core/src/sftp/snapshot.rs:138`). After an extract, the pane is listed again when it
  shows the destination folder or any folder above it (a new folder made by the job may be
  several levels down), keeping the selection by name.

### Core API for the UI

- `SftpCommand` (`crates/core/src/sftp/snapshot.rs:342`) gains
  `Compress { local, folder, names, archive }` (the format from the archive's ending) and
  `Extract { local, folder, names, into: Option<Folder> }` (None: Extract here; with several
  archives each goes into `into/<stem>`). Archive rows answer `CancelRow`, `RetryRow`,
  `RetryFailed` and `ClearFinished`; `PauseRow` and `ResumeRow` ignore them.
- `SftpSnapshot` (`snapshot.rs:226`) gains `archive_tools: ArchiveTools`, with text helpers
  for the tooltips and hints above.
- Pure helpers the dialogs call (`archive::names`): the archive kind of a name, its stem, the
  default archive name, the name checks.
  - As built in step 1: `archive_kind(name) -> Option<ArchiveKind>` (`Zip`, `Tar`, `TarGz`;
    `ArchiveKind::extension()` gives ".zip", ".tar", ".tar.gz"), `stem(name)`,
    `default_archive_name(Selection::{OneFolder(name), OneFile(name), Several},
    pane_folder_name: Option<&str>, format)` (None at a drive root or `/`),
    `free_archive_name(name, taken)` (the number goes before the whole ending:
    `2026 (1).tar.gz`; owner, 2026-12-14), `archive_name_problem(name, format, taken)` (the ending and "already
    exists" checks; the dialog runs the 2.8 checks first), `line_break_problem(names)` (remote
    only) and `member_path(member) -> MemberPath::{Inside(parts), Leaves, NotAllowed(sentence)}`.
- Local jobs (step 1, `crates/core/src/archive/mod.rs`), all blocking, for `spawn_blocking`:
  - `JobProgress` (keep it in an `Arc`): `stop()` for Cancel and a closing window,
    `counts() -> ProgressCounts { bytes_done, bytes_total, files_done, files_total:
    Option<u64> }` for the row (files_total is None for a tar extract).
  - Compress: `check_compress(folder, names) -> Result<CompressPlan, String>` is the row's
    Checking (the plan has the walk's `skipped` Log lines, `files` and `bytes`; Err is the row's
    reason), then `compress(&plan, folder, archive_name, &progress) -> Result<CompressDone,
    JobError>`.
  - Extract: `extract(archive_path, into_folder, &progress) -> Result<ExtractDone, JobError>`,
    one call per archive (the task works out `into/<stem>` for several). `ExtractDone` has
    `written`, `kept`, `skipped` (Log lines) and `failures` (`MemberFailure::log_line()`), and
    `failure_note()` gives "<f> of <n> files failed: <first reason>" for a Failed row.
  - `JobError::Stopped` (Cancel; the part file is gone) or `JobError::Failed(sentence)`.
- `SftpHandle::fixtures` (`crates/core/src/sftp/mod.rs:285`) answers the two commands in memory
  (a row that goes Running, then Done), and `fixtures::queue_2_19()` gives the rows of 2.19.
- As built in step 2:
  - The pane is a `sftp::Side { Local, Remote }` (`Side::is_local()`), not a `local: bool`
    (owner rule for new code; M13 and M14 use it too): `SftpCommand::Compress { side, folder,
    names, archive }` and `SftpCommand::Extract { side, folder, names, into: Option<Folder> }`.
  - `archive::ArchiveTools::{Unknown, NoCommands, Found(ToolSet { tar, gzip, zip, unzip })}`
    (`crates/core/src/archive/tools.rs`); a real window keeps `Unknown` until step 4's probe,
    the fixture window has `Found(ToolSet::all())`. Text helpers: `compress_off_reason()` and
    `extract_off_reason(names)` (the menu tooltips, None when on), `format_off(side, format)`
    and `format_hint(side, chosen)` (2.17, 2.17b); `ToolSet::can_make(format)`.
  - `QueueRow` gains `hatched: bool` (draw the bar hatched: a remote extract while Running);
    `RowIcon::Archive`; `BusyCounts::archives` (and `BusyCounts::any()` counts them).
    `archive::jobs::archive_buttons_for(state)` gives Cancel or Retry; `archive::jobs::ON_THE_SERVER`
    is the note part "on the server".
  - The rows live in `archive::jobs::ArchiveJobs` (plain state, like `Edits`); the task glue
    in `crates/core/src/sftp/transfers/archives.rs` starts what it hands out and asks the task
    to list a pane again (`PaneRefresh`). Until step 4, a remote row fails at once with
    "Compress and extract on the server are not available in this version." (the menu lines
    are off anyway while the tools are `Unknown`).
  - A compress row waits for its side first and then goes Checking (the walk), so the walk
    counts as the side's job.
  - The fixture window's archive row ends Done at the next command it gets (any command but
    Cancel on that row); a compress then adds the archive to the fixture folder and selects
    it, an extract into a new folder of the pane's folder makes that folder. The real-disk
    fake of a window that could not start ignores both commands.

### Secrets

Nothing new is secret. The commands hold folder and file names only; the names of a compress
go on standard input. Encrypted zip files are refused, so no password is asked for, passed to
`unzip` or kept. Archive contents never go to the Log.

### Tests

- Unit (core): archive kinds and stems (`A.TAR.GZ`, `x.tgz`, `x.tar`, `x.zip`; `x.tar.gz.bak`
  is none); default names (one folder, one file, a dot file, several, a root) and free names;
  the server commands with a `'` in a path, a name starting with `-`, a non-ASCII name; reading
  tar, zip and unzip output lines, the pid line, escaped tar names, "File exists" lines and the
  exit status rules; the probe answer and a refused exec; member path checks (`../x`,
  `a/../../b`, `/etc/x`, `C:\x`, `\\srv\x`, `a\..\b`, `CON`, `a:b`); a member through a
  junction in a temporary folder; local round trips in a temporary folder for `.zip` and
  `.tar.gz` (an empty folder, a non-ASCII name, a 0-byte file, times kept both ways, the
  extended timestamp preferred to the DOS time); extracting twice into one folder keeps every
  file and counts them; Cancel of a local compress leaves no part file; a cut `.tar.gz`, a
  `.zip` that is not a zip, an encrypted zip and a bzip2 member (fixture bytes); links skipped;
  row names, notes, buttons and the summary with archive rows; Pause all leaves them alone; the
  busy count.
- UI (`egui_kittest`): the menu lines shown, hidden and off with each tooltip (fixture
  `archive_tools`); 2.17 defaults per pane, a format change rewrites the extension, each name
  error, Enter and Escape; 2.17b's off format; 2.18 defaults for one and several archives,
  Enter sends `Extract` with the folder; 2.19 rows (archive icon, hatched bar, Cancel only,
  Retry); the 2.10 sentence.
- Preview: 2.6, 2.6d, 2.16, 2.17, 2.17b, 2.18 and 2.19 from fixtures, compared with the mockups
  (`design/render.ps1`).
- Real tests (`--ignored`), only on `cayhost-buondua` in `~/tmp/penssh-test-<random>` (created
  and removed by the test); not run while another agent runs real tests:
  - the probe (prints the tools found; no assert on which);
  - compress a folder of 300 small files with a link, a name with `'` and a name starting with
    `-` to `.tar.gz`, and to `.zip` when zip is there: the server's `tar -tzf` / `unzip -Z1`
    list every name, no `.penssh-part` is left, times and the link are kept;
  - extract both into a new folder, then into the same folder again: the second run keeps every
    file (the tar count is checked);
  - Cancel of a compress of a 200 MiB file made with `head -c` from `/dev/urandom`: the process
    is gone (`kill -0` fails) and no part file is left;
  - an archive with a `../escape` member, made by the test and uploaded: nothing appears outside
    the destination.

### Questions for the owner

Answered by the owner on 2026-12-13: the first option of each, as the spec says.
1. Extract and existing files: keep them and count them / ask once per job (Overwrite all or
   Keep all) before it starts / the file-exists dialog per file (local only).
2. Progress: queue rows with Cancel / a footer spinner in the pane like 2.12c (no Cancel).
3. "Extract here": straight into the pane's folder / always into a new `<stem>` folder.
4. Archive jobs at once: one local and one remote / one per window / no limit.
5. Links on the server: stored as links (tar's default, zip `-y`) / followed (`tar -h`, plain
   `zip`).
6. A local file that cannot be read during a compress: the job fails and leaves no archive / the
   archive is made without it and the row shows a warning.
7. zip features: add `deflate64` for reading / Stored and Deflate only.
8. The brief changes in "Brief and earlier milestones": yes / no.

### Steps

One after another: they share the sftp task, the queue code and the fixtures.
1. Local engine (penssh-coder): the `zip` and `flate2` dependencies, `crates/core/src/archive/`
   kinds, names, member path checks, local zip and tar.gz compress and extract with part files,
   times, the stop flag and counters; the unit tests of "Local jobs".
2. Queue and commands (penssh-coder): `SftpCommand::Compress` / `Extract`, archive rows in the
   window's task (`sftp/transfers/archives.rs`), one job per side, Cancel, Retry, the Log
   lines, the pane refresh, `BusyCounts::archives`, `archive_tools` (always `Unknown` in a real
   window until step 4), the fixture handle and `fixtures::queue_2_19()`.
3. UI (penssh-coder-sonnet, reviewed): the archive icon, the menu lines (2.6, 2.6d, 2.16), the
   dialogs 2.17, 2.17b and 2.18 in `archive_dialogs.rs`, the archive rows and hatched bar in
   the Queue tab (2.19), the 2.10 and 1.5 texts, previews and UI tests.
4. Server side (penssh-coder): the tools probe, the commands, output reading, kill, the part
   rename, the remote Checking walk, lost connections and Retry; the real tests.
5. Docs (penssh-docs): a guide page for compress and extract, README, changelog, and the brief
   changes once the owner agrees.

## Milestone 13: Copy, cut and paste

Asked by the owner on 2026-12-13. After this milestone both panes have Cut, Copy and Paste in
their row menus and on Ctrl+X, Ctrl+C and Ctrl+V. A paste in the same pane copies or moves on
the same side: on this PC in Rust in core, on the server with the server's own `cp` and `mv` (or
an SFTP rename), so nothing travels through the PC. A paste in the other pane is the upload or
download of M7, through the queue and the file-exists dialog; a pasted cut then removes its
sources once they arrived. The local pane shares the Windows clipboard: files copied in Explorer
paste into either pane, and files copied in the local pane paste in Explorer. Paste never
replaces a file. Left out: pasting server files into Explorer (it needs a download Explorer waits
for; see Decisions), pasting server files into the window of another server, Undo, and copying
on an SFTP-only server (no exec).

This milestone is built after M12 and reuses its code: the job rows of the archive jobs, the
server tools probe and the `sh -c` command shape (M12 "Remote jobs").

### Decisions

Points marked "owner, 2026-12-13" were set by the owner, who accepted the planner's recommendation
for all of "Questions for the owner" that day.

- **One clipboard per PenSSH** (owner, 2026-12-13): Cut or Copy in any SFTP window replaces what was
  there before; the clipboard is shared by all SFTP windows (the app makes it once and hands it
  to every window, like the places store). It holds either local paths or server items (the
  window's `user@host:port`, the folder and the names), and whether they were cut.
- **The Windows clipboard is the truth for local files** (owner, 2026-12-13): Copy and Cut in the
  local pane put the paths on the Windows clipboard as `CF_HDROP` with "Preferred DropEffect"
  (copy or move), as Explorer does, so Explorer and other apps can paste them. Copy and Cut in
  the remote pane put the server items' full paths as text (`CF_UNICODETEXT`, like Copy path)
  and keep the items in PenSSH's own clipboard. Paste reads the Windows clipboard's sequence
  number (`GetClipboardSequenceNumber`): when another program changed it since PenSSH's last Cut
  or Copy, a `CF_HDROP` there is pasted as local files (a cut when its effect is move), and
  PenSSH's own clipboard is dropped. Text on the clipboard is never pasted as files.
- **Server files are not pasted into Explorer** (owner, 2026-12-13): Explorer would need the files'
  bytes at paste time (virtual files, `CFSTR_FILEDESCRIPTOR` with `IStream`s), so it would wait
  on the network and show its own progress without PenSSH's queue, resume or Cancel. Dragging
  out to Explorer (M7 "Dragging to Explorer") and Download stay the ways out.
- **Paste never replaces** (owner, 2026-12-13): pasting into the folder the items came from makes
  copies under free names (the Keep both rule, `free_name`,
  `crates/core/src/transfer/conflict.rs:144`: `index (1).php`); pasting into another folder where
  some top-level names exist asks once (2.20): Keep both (free names, the default) or Skip
  them. Inside a folder nothing merges, because a clashing folder is pasted whole under a free
  name or skipped. Cross-pane pastes keep M7's file-exists dialog (2.2) unchanged.
- **Same-pane jobs are job rows** (owner, 2026-12-13): copies and moves that take time are Queue rows
  of the kind M12 made for archive jobs, with Cancel and Retry, no Pause, not journaled. Step 1
  renames M12's archive row list to a general job list (archive, copy, move). Moves that are
  one rename are done at once, like Rename, with no row.
- **A cut source is removed only after it arrived**: an item's source is removed only when its
  own copy ended Done with no file failed or skipped. Local sources go to the Recycle Bin
  (`local::recycle`, `crates/core/src/local.rs:402`, as Delete does); server sources are deleted
  for good (`remote::delete`, `crates/core/src/sftp/remote.rs:501`). Anything left gets the Log
  line "<name> was not removed: <why>" and the row note "<name> was not removed".
- **Server copies use the server's tools** (owner, 2026-12-13): `cp -RPp` and `mv` under `sh -c`, in
  M12's command shape. The M12 tools probe also looks for `cp` and `mv`. On a server that runs no
  commands, Paste in the remote pane of server items is off (a fallback through the PC would be
  slow and is left out).
- **Code layout**: core `crates/core/src/paste/` (`mod.rs` the plan of a paste: kinds, free
  names, clashes, the checks; `local.rs` the local copy and move; `remote.rs` the server commands
  and output), with the task glue in `crates/core/src/sftp/transfers/jobs.rs` (M12's
  `archives.rs` renamed in step 1). App: the clipboard state in
  `crates/app/src/sftp/clipboard.rs`, the Win32 clipboard in a new
  `crates/app/src/win/clipboard.rs` (next to `win/drag_out.rs`, whose `CF_HDROP` builder,
  `crates/app/src/win/drag_out.rs:300`, becomes shared and takes many files), and the 2.20
  dialog in a new `crates/app/src/sftp/paste_dialog.rs`.

### Menu lines and keys (screens 2.6, 2.6b, 2.6d)

- The row menus (`SftpWindow::open_context_menu`, `crates/app/src/sftp/window/menus.rs:20`) get
  a group after the transfer lines: **Cut** (cut icon, "Ctrl+X"), **Copy** (copy icon,
  "Ctrl+C"), **Paste** (paste icon, "Ctrl+V"). Copy path keeps its place and loses its icon.
  The empty-space menu (2.6b) gets **Paste** after New folder. M12's archive menu (2.16) gets the
  same group in the same place.
- Keys in the lists (`handle_keys`, `crates/app/src/sftp/window/pane_actions.rs:95`; only when no
  text box has the keyboard, so Ctrl+C in the address bar or filter still copies text): Ctrl+X,
  Ctrl+C, Ctrl+V on the active pane. New icons `cut` and `paste` (paths in
  `design/build-screens.js`) and `ArrowRight` (`arrowRight.svg` exists) join `Icon`
  (`crates/app/src/ui/icons.rs:10`).
- Cut and Copy are off with nothing selected and, in the remote pane, while not ready (the
  tooltips of Rename). They never touch the server.
- **Paste** pastes into the folder the pane shows. Off, with a tooltip, when:
  - nothing is on either clipboard: "Nothing to paste.";
  - the pane is not ready (as Rename);
  - server items from another server: "These files are on <host>. Open them there, or download
    them first." (`<host>` as the window title shows it);
  - server items into a remote pane whose server runs no commands, or has no `cp` (copy) or
    `mv` (cut, after a failed rename): "The server does not run commands (SFTP only)." /
    "cp was not found on the server.";
  - a folder pasted into itself or a folder under it: "A folder cannot be pasted into itself.";
  - a cut pasted into the folder it came from: nothing happens (no tooltip; the cut stays).
  Server items pasted in a window of the same `user@host:port` work like a same-pane paste.
- **Cut rows** are drawn faded (the name and icon at half opacity, 2.21) in the pane they came
  from while they wait for a paste; the fading goes when the clipboard changes, the paste ends,
  or the window that cut them closes.
- **The clipboard in the status bar** (owner, 2026-12-15; 2.21, 2.21b): while something waits
  for a paste, the left end of the SFTP window's status bar shows the cut or copy icon (14 px,
  muted), "<n> item(s) cut" or "<n> item(s) copied", then "on this PC" or "on the server", and an
  × button (tooltip "Clear the clipboard"). Local items copied or cut in Explorer show the same
  way ("on this PC"; read when the window gets the focus and when the clipboard sequence number
  changes). × empties PenSSH's clipboard, and the Windows clipboard too when it still holds
  what PenSSH put there; cut rows lose their fading. With nothing to paste the part is hidden.
  Copied rows get no mark.

### What a paste does

| Copied from | Pasted into | Copy | Cut |
|---|---|---|---|
| local pane, or Explorer | local pane | local copy job | rename on the same drive, else local copy job, then Recycle Bin |
| local pane, or Explorer | remote pane | M7 Upload | M7 Upload, then Recycle Bin |
| remote pane | remote pane, same server | server copy job | SFTP rename, else server move job |
| remote pane | local pane | M7 Download | M7 Download, then delete on the server |

- **Cross pane**: the paste sends `SftpCommand::Upload` (`crates/core/src/sftp/snapshot.rs:397`)
  or `Download` (`:399`) of the clipboard's items into the pane's folder, exactly like the
  Upload and Download buttons (Log, Queue tab, file-exists dialog, times kept, resume). The
  source folder is the one the items were cut or copied in, even if the pane moved on since. A
  cut adds `remove_sources: true`: when a row ends Done with no failed or skipped file, its
  sources are removed as in Decisions, and the row note says "moved: removed from this PC when
  done" / "moved: removed from the server when done" while it runs. A row that was resumed
  after a restart (M9 journal) keeps the flag.
- **Clashes in the same pane**: in the folder the items came from, copies take free names, no
  question. In another folder, the clashing top-level names (from the listing, letter case
  ignored on this PC, exact on the server) bring 2.20 once: title "<n> items already exist"
  ("<name> already exists" for one), subtitle "in <folder>", the names (at most 5, then "and
  <n> more"), options "Keep both (paste them as <free names>)" (default) and "Skip them (paste
  the other <n> items only)" (hidden when all clash: then the option reads "Skip them" and
  Paste with it does nothing), the hint "Paste never replaces a file or folder. To replace them,
  delete them first.", buttons Cancel and **Paste** (default, Enter); Escape is Cancel. Core
  checks again when the job starts: a name taken meanwhile gets the next free name.
- After a paste of a cut that was sent (even if some items later fail), the clipboard is
  emptied (as in Explorer); after a paste of a copy it stays, for pasting again.

### Local copy and move (this PC)

- **Move on one drive**: each item is renamed into the folder (`local::rename`,
  `crates/core/src/local.rs:172`, `MoveFileExW` without replace), the panes list again, and the
  Log says "Moved <what> to <folder>". No row. An item whose rename fails with
  `ERROR_NOT_SAME_DEVICE` goes into a move job; other errors show the error banner "Could not
  move <name>." with the reason, as M6 operations do.
- **Copy job** (and a move between drives): Checking walks the items (`walk_local`,
  `crates/core/src/transfer/walk.rs:105`, same link rules as uploads). Each file is copied with
  `CopyFileExW` to `<name>.penssh-part` (hidden) next to its target, with its progress callback
  feeding the row and returning cancel when the stop flag is set, then renamed to its name;
  `CopyFileExW` keeps the modified time and attributes. Folders are made, and get their times at
  the end, deepest first (`set_folder_time`, `local.rs:232`). It runs in `spawn_blocking`.
- A file that fails (read, write, disk full) fails with its M6 sentence and the row goes on;
  the part is deleted. The row ends "<f> of <n> files failed: <first reason>". A move job
  removes each top-level source only when everything under it copied.
- Rows: copy icon "Copy <what> to <folder> (37 of 128 files)", arrow icon "Move <what> to
  <folder> (…)"; bar, size, speed and time left from bytes, as transfers. Cancel stops the copy,
  deletes the part being written and leaves the files already copied (Log "Cancelled <row>").

### Server copy and move

- **Move**: each item is renamed into the folder over SFTP (`remote::rename`,
  `crates/core/src/sftp/remote.rs:486`, never over an existing name). No row. When a rename fails
  with the generic SFTP failure (most often another file system) and `mv` is there, the rest go
  to a move job; other errors show the error banner "Could not move <name>.".
- **Copy and move jobs** run one script on an exec channel, in M12's shape (`penssh-pid $$`
  first, paths never parsed by the login shell):
  `sh -c 'echo "penssh-pid $$"; while IFS= read -r s && IFS= read -r d; do if [ -e "$d" ] || [ -L
  "$d" ]; then echo "penssh-exists $d"; elif cp -RPp -- "$s" "$d"; then echo "penssh-done $d";
  else echo "penssh-failed $d"; fi; done'` (with `mv -- "$s" "$d"` for a move), the source and
  target paths on standard input, two lines per item. `-P` copies links as links; `-p` keeps
  modes and times (and owners only when root). Names with a line break are refused before the
  job: "<name> has a line break in its name, which the server's tools cannot take."
- Progress: Checking walks the items over SFTP (`walk_remote`,
  `crates/core/src/transfer/walk/remote.rs:91`) for the size column; the bar and the name count
  top-level items ("Copy 3 items to /var/www/backup (1 of 3 items)"), status "Copying…" or
  "Moving…"; no speed. The note "on the server".
- A `penssh-failed` item takes the first line `cp` or `mv` wrote to standard error as its reason;
  a `penssh-exists` item (taken meanwhile) fails with "A file with this name exists." The row
  ends Failed when any item failed.
- Cancel and closing the window send `kill -TERM <pid>` as M12 does. So that the running `cp`
  or `mv` stops too, the script runs it in the background and waits for it, with a trap that
  passes the signal on (`trap 'kill "$c" 2>/dev/null; exit 143' TERM`, then `cp … & c=$!; wait
  "$c"`); the coder writes the final script from this shape. A lost connection fails the row
  with M12's sentence.
- What stays on the server (owner, 2026-12-15):
  - A move's target is never removed, on Cancel or Retry: `mv` across file systems may already
    be deleting the source, so the target may be the only full copy.
  - A copy item that failed keeps its half copy; the row is Failed with the reason. A copy's
    half copy is removed only on Cancel (the item being copied, by the trap once `cp` ended;
    `rm -rf -- "$d"`, only a target the script created this run) or on Retry (the item being
    copied when the connection broke, and the items that failed), and only after the old
    process has really ended.
  - The server does not stop a command whose connection broke, so the script of a try that
    broke may still run. PenSSH sends the next item's paths only after the last item ended, so
    that script does at most the item it is on. Before a Retry removes anything, PenSSH stops
    that script over a new exec (`kill -TERM <pid>`, `kill -KILL` after 5 s) and waits until it
    ended; a process id whose command line is not a PenSSH script is left alone. If its end
    cannot be confirmed, the row stays Failed with "The earlier try may still be running on the
    server. Try again later."
  - Each try puts a random word in its script (`: penssh-try-<token>;`); the stop command touches
    only the process whose command line holds that word, never itself, and finds its children
    with `ps -eo pid=,ppid=` or `/proc/*/status` (no `pkill`). Without either, the row stays
    Failed with the sentence above.
  - A copy makes its target first (a folder with `mkdir`, then `cp -RPp -- "$s/." "$d"`; a file
    created with `set -C`), so only a target this script made can count as a half copy; a name
    another program made in between counts as "exists", and links are never removed.
  - On Retry, a move item whose target exists and whose source is gone counts as done.
- Log after the tools check, only when `cp` or `mv` is missing: "Copy tools on the server: cp
  (mv not found)", "Copy tools on the server: none (cp and mv not found)".
- Limit: another program may create the same name between the script's exists check and `cp`
  or `mv`. `cp -n` and `mv -n` are not used: what they do when they skip (exit status, message)
  differs between servers, so a skipped item could count as done. For a copy the target is made
  first, so that moment is short; for a move, a file made in that moment can be overwritten and
  a folder made in that moment gets the item inside it. PenSSH removes nothing in that case.

### Windows clipboard

- Written by the app's UI thread with OLE (`OleSetClipboard` with a data object like the one of
  `win/drag_out.rs:374`, then `OleFlushClipboard` so the data stays after PenSSH closes):
  `CF_HDROP` of the local items' full paths (long paths kept) and "Preferred DropEffect" (1 copy,
  2 move). Remote Cut or Copy writes the paths as text only.
- Read on Paste and when a menu opens (to set Paste on or off): `CF_HDROP` paths and the
  "Preferred DropEffect". An Explorer cut pasted in PenSSH is moved by PenSSH itself (rename, or
  copy or upload and then the Recycle Bin), and PenSSH then empties the Windows clipboard, so
  the cut cannot be pasted twice.
- Paths only, never file contents. If the clipboard cannot be opened (another program holds it),
  Cut and Copy still fill PenSSH's own clipboard and the Log says "Could not use the Windows
  clipboard: <reason>".

### When the clipboard ends

- Server items are dropped when their window closes (not on a reconnect; the paths are checked
  again when pasted, and missing ones fail with the M6 sentence). Local items stay on the Windows
  clipboard after PenSSH closes.
- A paste of a cut empties both clipboards; Cut or Copy elsewhere, or another program's copy,
  replaces them.

### Core API for the UI

- `SftpCommand` gains `Paste { side: Side, to: Folder, items: PasteItems, cut: bool, clash:
  ClashChoice }` for same-pane pastes (`Side` from M12 step 2; `PasteItems` is local paths or
  server folder and names; `ClashChoice` is KeepBoth or Skip; core makes the free names), and
  `Upload` / `Download` gain `remove_sources: bool`. Job rows answer `CancelRow`, `RetryRow`, `RetryFailed`,
  `ClearFinished`.
- `SftpSnapshot::archive_tools` (M12) also tells whether `cp` and `mv` were found; its helpers
  give the Paste tooltips.
- Pure helpers in `paste::` for the dialog: the clashing names, the free names, the "into itself"
  check. `SftpHandle::fixtures` (`crates/core/src/sftp/mod.rs:285`) answers `Paste` in memory, and
  `fixtures::queue_2_21()` gives the rows of 2.21.
- Built in step 2 (`crates/core/src/paste/mod.rs`):
  - `PasteItems::{Local(Vec<PathBuf>), Remote { folder, names }}` with `side()`, `names()`,
    `is_empty()`; `ClashChoice::{KeepBoth (default), Skip}`.
  - `paste_command(into: Side, to: Folder, items, cut, clash) -> SftpCommand`: the command a
    paste becomes (the table above); the UI sends what it returns. Core also takes a `Paste`
    whose items belong to the other pane and turns it into the Upload or Download.
  - `clashing_names(side, names, existing) -> Vec<String>` (2.20's names; letter case ignored
    on this PC), `free_names(side, names, existing) -> Vec<(name, pasted as)>` (2.20's "paste
    them as …"), `pasted_into_itself(&items, &to) -> bool`, `comes_from(&items, &to) -> bool`
    (all items are in `to`: a copy takes free names without 2.20, a cut does nothing),
    `same_folder(side, a, b)`, and `INTO_ITSELF` ("A folder cannot be pasted into itself.").
  - Core applies Keep both or Skip to the names that exist when it gets the `Paste`; a name
    taken after that, before the job starts, gets the next free name whatever the choice.
  - Until step 5, a `Paste` of server items into the remote pane only logs "Pasting on the server
    is not available yet." (the fixture window already answers it in memory).
- Built in step 3 (app, internal clipboard only), for step 4 to plug the Windows side into:
  - `crates/app/src/sftp/clipboard.rs`: `Clipboard` (`Arc<Mutex<..>>`, made once by `PensshApp`
    and given to each window with `SftpWindow::share_clipboard`), `ClipContent { items, cut,
    origin }` with `Origin { window: Option<u64>, server, host }` (`window: None` is for items
    another program copied: no window fades them), `Clipboard::set`, `clear`, `read`,
    `content`, `summary`, and `ClipboardLink` (drops a window's server items when the window
    closes). `paste_blocker(&PasteCheck)` gives the Paste tooltips.
  - Step 4 adds: the write of `CF_HDROP` and text next to `Clipboard::set` in
    `SftpWindow::cut_or_copy` (`window/clip.rs`); a read of the Windows clipboard (sequence
    number rule) before `paste_blocker` and `paste` that replaces the content with
    `Clipboard::set` (`origin.window: None`); and clearing the Windows clipboard in
    `Clipboard::clear` callers (`clear_clipboard`, the paste of a cut).
  - Ctrl+X, Ctrl+C and Ctrl+V arrive from winit as `Event::Cut`, `Copy` and `Paste(text)`, not
    as key events, and `Paste` only when the Windows clipboard holds text (an image gives
    `Event::PasteImage`, files give nothing) (`clipboard_keys`,
    `window/clip.rs`, reads both). Files copied in Explorer have no text, so step 4 must turn
    `egui_winit`'s `clipboard_shortcuts` off or read the Ctrl+V key itself for Explorer's files.
  - `cp` and `mv` in `ArchiveTools` (step 5) give the "cp was not found" tooltips; until then
    Paste of server items is off only for `NoCommands`.

### Secrets

Nothing new is secret. The clipboards hold paths and names only; server commands get paths on
standard input. Nothing new goes to files, logs, command lines or environment variables.

### Tests

- Unit (core): the table above (which command a paste becomes); free names in the source folder
  and clash lists (letter case on this PC); "into itself" with `a` and `a/b`, and `ab` (not
  inside `a`); the server script with `'`, a leading `-` and non-ASCII names, its output lines and
  exit rules; the line-break refusal; local copy in a temporary folder (times kept, a folder with
  an empty folder, a junction skipped, Cancel leaves no part, disk errors fail the file); a move
  on one drive is a rename; `remove_sources` removes only when the row is Done without skipped or
  failed files (fake queue).
- App unit: `CF_HDROP` built for 1 and 3 paths and read back; the sequence number rule (own copy
  versus another program's copy).
- UI (`egui_kittest`): the menu lines and tooltips in each case of "Paste off"; Ctrl+X, Ctrl+C,
  Ctrl+V on the active pane, not while the filter has the keyboard; faded cut rows and their
  end; 2.20 (defaults, the one-name title, Skip hidden when all clash, Enter, Escape); the job
  rows of 2.21.
- Preview: 2.6, 2.6b, 2.6d, 2.16, 2.20, 2.21, 2.21b from fixtures, compared with the mockups.
- Manual (the owner): copy in Explorer and paste in each pane; copy and cut in the local pane and
  paste in Explorer. Also (step 4): Ctrl+V in a pane with only files on the clipboard, and
  Ctrl+C / Ctrl+V still copying and pasting text in the address bar and filter; files copied in
  Explorer show in the status bar when the SFTP window gets the focus; an Explorer cut pasted in
  the local pane is moved and Explorer's cut look ends (its clipboard emptied); a PenSSH cut
  pasted in Explorer; × empties the Windows clipboard after PenSSH's own Copy but not after
  Explorer's; files copied in PenSSH still paste in Explorer after PenSSH closed.
- Real tests (`--ignored`), only on `cayhost-buondua` in `~/tmp/penssh-test-<random>`:
  copy of a folder of 300 files with a link, a `'` name and a `-x` name into a sub folder and
  into the same folder (free names), times, modes and the link kept; a move across folders as one
  rename; Cancel of a copy of a 200 MiB file leaves no target and no `cp` process; a cut pasted
  into the local pane (download) removes the server files only after Done, and a cut whose
  download had a skipped file keeps its source. Not run while another agent runs real tests.

### Questions for the owner

Answered by the owner on 2026-12-13: the first option of each, as the spec says.
1. Windows clipboard: shared for local files both ways / PenSSH's own clipboard only.
2. Server files pasted into Explorer: not in this milestone / virtual files (Explorer waits
   for the download, no queue).
3. Paste where names exist (same pane): ask once, Keep both or Skip / always free names, no
   question / the file-exists dialog per file.
4. Same folder copies: `index (1).php` (M7's Keep both) / `index - Copy.php` (Explorer's).
5. Local sources of a moved paste: Recycle Bin / deleted for good.
6. Server items into a window of another server: off / download to a temp folder, then upload.
7. SFTP-only servers: Paste of server items off / copy through the PC (download and upload).
8. Cut rows: faded / no mark.

### Steps

One after another: they share the job rows, the sftp task and the SFTP window.
1. Job rows (penssh-coder-sonnet, reviewed; move-only first): M12's archive row list becomes a
   general job list (`sftp/transfers/jobs.rs`), with no behaviour change; then the copy and move
   kinds and icons in the rows. About 1.5 h.
2. Local engine (penssh-coder): `paste::` plan, free names, clash lists, local copy job with
   `CopyFileExW`, moves by rename, `SftpCommand::Paste`, `remove_sources` on Upload and Download
   with the removal after Done, fixtures. About 4 h.
3. Clipboard and UI (penssh-coder-sonnet, reviewed): the shared clipboard, menus and keys
   (2.6, 2.6b, 2.6d, 2.16), faded cut rows, the clipboard in the status bar (2.21, 2.21b), 2.20,
   the Paste tooltips, previews and UI tests,
   with internal clipboard only. About 3 h plus review.
4. Windows clipboard (penssh-coder): `win/clipboard.rs`, the shared `CF_HDROP` builder,
   sequence numbers, Preferred and Performed DropEffect; manual check with Explorer. About 2.5 h.
5. Server side (penssh-coder): `cp` and `mv` in the M12 probe, the rename-first move, the script,
   kill of the process group, lost connections and Retry; the real tests. About 3.5 h.
6. Docs (penssh-docs): a guide page, README, changelog. About 1 h.

## Milestone 14: Open terminal per pane

Asked by the owner on 2026-12-13. Today the SFTP toolbar has one "Open terminal" button that
opens `ssh` for the window's profile or config host in its home folder (M6 "File operations",
`SftpWindow::toolbar`, `crates/app/src/sftp/window/panels.rs:62`, the button at `:80`-`:87`,
`SftpAction::OpenTerminal`, `crates/app/src/sftp/window.rs:98`, handled at
`crates/app/src/app.rs:347` by `MainWindow::terminal_for`,
`crates/app/src/main_window/hosts/profile_actions.rs:416`). After this milestone that button is
gone and the toolbar keeps only the connection status. Each pane gets a terminal button: the
remote pane's opens an SSH terminal that starts in the folder the pane shows; the local pane's
opens the default Windows terminal in its folder. The row menus get "Open in terminal" for a
folder row or the pane's folder. The Hosts page's terminal buttons do not change.

This milestone does not need M12 or M13 and can be built before them: it touches the same menu
code (`menus.rs`) only by adding one line after Open, and the mockups already show where that
line goes next to the lines M12 and M13 add.

### Decisions

Points marked "owner, 2026-12-13" come from the owner: the request, or the planner's recommendation
for all of "Questions for the owner", accepted the same day.

- **Toolbar** (owner, 2026-12-13): the window's Open terminal button goes; the status stays at
  the right, and the toolbar keeps its height (2.1), so the panes do not move.
- **Status bar instead of the toolbar** (owner, 2026-12-14, after milestone 14): the toolbar goes.
  The connection status (dot, text and address, as `SftpWindow::status` draws it today) sits at
  the right of a 28 px status bar at the bottom of the window, below the bottom panel: white,
  1 px line on top, 12 px padding at the sides, like the main window's status bar. Banners stay
  above the panes. The panes gain 25 px. Every SFTP screen (2.1 to 2.21) is drawn this way.
  The status is not put in the Queue/Log tab row, which has no room while transfers run.
- **Starting folder on the server** (owner, 2026-12-13): `ssh -t … <destination> "<command>"` with the
  command `cd '<folder>'; exec $SHELL -l`. The server's login shell runs it. It has no double
  quote, no `--` and no `&&`, and the folder's quoting keeps `\` outside single quotes ("Remote
  terminal"), so it means the same in sh, bash, zsh, ksh, fish and csh/tcsh and
  survives Windows PowerShell 5.1, which loses `"` inside arguments it passes to programs. When
  `cd` fails (the folder was deleted, no permission), the shell prints its own error and the
  login shell starts in the home folder, as today. `-l` makes it a login shell, so it reads the
  same profile files as a plain login.
- **Local terminal** (owner, 2026-12-13): the default terminal of Settings (M10 "Settings dialog"),
  not the profile's terminal, since the local folder belongs to no server.
- **Errors** (owner, 2026-12-13): a terminal that cannot start shows the main window's error banner,
  as the toolbar button does today; the SFTP window's Log gets the line "Could not open a
  terminal: <reason>" as well, so the user who looks at the SFTP window sees it.
- **No key** (owner, 2026-12-13), like Permissions… and Compress…: the button and the menu line are
  enough.

### Brief and earlier milestones

These follow from the owner's request.
- Brief, prototype screens (`docs/brief.md:59`-`:61`): "toolbar (Open terminal and the
  connection status)" becomes "toolbar (the connection status)", and the panes' buttons add
  "Open terminal here".
- M6 "File operations" (`docs/spec.md:404`): "**Open terminal** (toolbar) opens a terminal for
  the same profile or config host as the Hosts page does (milestone 4), not in the current
  folder." is replaced by this milestone.
- M10 "Using a key" (`docs/spec.md:2161`): "The same steps run for Open terminal in an SFTP
  window" now means the remote pane's terminal button and menu line.

### Pane buttons (screens 2.1, 2.1d, and every SFTP screen)

- A terminal icon button after Refresh in each pane's tools (`Icon::Terminal`), 28 × 28 like
  the others.
- Local: tooltip "Open <terminal> in this folder" (`TerminalKind::label`,
  `crates/core/src/terminal.rs:36`: "Open Windows Terminal in this folder"). Off before the
  pane's first listing: "The folder is still loading."
- Remote: tooltip "Open an SSH terminal in this folder". Off before the remote pane's first
  listing ("The server folder is still loading."), and in a window without a target ("This
  window has no server to open a terminal for."; the fixture window, `SftpWindow::target`, `crates/app/src/sftp/window.rs:208`, as today's button
  at `panels.rs:83`). On while disconnected or reconnecting once a folder was shown: the
  terminal makes its own connection with `ssh.exe` and uses the last folder the pane showed.
- The folder is the one the pane shows (`Pane::path_text`,
  `crates/app/src/sftp/pane/mod.rs:631`), not a folder typed in the address
  bar and not yet opened.

### Row menu line (screens 2.6, 2.6b, 2.6d)

- **Open in terminal** (terminal icon) right after Open in the row menus of both panes, and
  after Paste in the empty-space menu (`SftpWindow::open_context_menu`,
  `crates/app/src/sftp/window/menus.rs:20`; `MenuAction`, `crates/app/src/sftp/window.rs:140`,
  gets `OpenInTerminal`). The archive menu of M12 (2.16) gets it in the same place.
- The folder: the right-clicked row when it is a folder or a link to a folder (the remote path
  `<pane folder>/<name>`, as Open would list it; a link is opened by its own path, the server
  follows it); otherwise (a file row, several rows, empty space) the pane's folder.
- Off with the same rules and tooltips as the pane's button.

### Remote terminal

- The flow of today's button (`terminal_for`, `profile_actions.rs:416`): a profile goes through
  `profile_terminal` (`profile_actions.rs:299`; a key profile without a key file opens Edit
  profile; a locked key asks for its passphrase in the main window, 1.6, then opens the
  terminal), a config host through `config_terminal` (`:403`). The folder now travels with the
  request: `SftpAction::OpenTerminal { target, folder }`, `terminal_for(target, folder)`, and the
  waiting unlock requests (`MainWindow::terminal_requests`,
  `crates/app/src/main_window/mod.rs:234`, today `(id, profile id)`) also keep the folder, so the
  terminal opened after the passphrase starts in it.
- Arguments: a profile's options as today (`ssh_options_for_profile`, `terminal.rs:135`:
  IdentityAgent, port, key, ProxyJump), then `-t`, the destination (`ssh_destination`, `:173`),
  then the command as one argument. A config host: `-o IdentityAgent=…` (as
  `ssh_args_for_config_host`, `:186`), `-t`, the host name, the command. ProxyJump, ports and
  everything else in `~/.ssh/config` apply as before, since ssh reads them.
- The command: `cd '<folder>'; exec $SHELL -l`, the folder quoted for any login shell with
  `login_shell_quote` (`terminal.rs`, its own, not `tar_stream::quote`, which runs under
  `sh -c` only): `'` becomes `'\''` and `\` becomes `'\\'`, so no backslash stays inside single
  quotes. fish reads `\'` and `\\` inside single quotes as escapes; with `tar_stream::quote` a
  folder `/tmp/x\'; rm -rf ~; #` would run `rm -rf ~` under fish, and a folder ending in `\`
  would leave the quote open. The terminal layer adds its own escaping as today: `\;` for
  Windows Terminal (`wt_escape`, `terminal.rs:422`) and a PowerShell single-quoted string for
  pwsh and powershell (`powershell_quote`, `:430`), so `$SHELL` is never expanded on this PC.
  `powershell_quote` doubles `'` and also the typographic quotes U+2018, U+2019, U+201A and
  U+201B, which PowerShell reads as single quotes too (else a folder `/srv/x’; calc; ’` would
  run `calc` on this PC). Non-ASCII folder names pass as UTF-8 (Windows OpenSSH sends its
  arguments as UTF-8).
- The home folder: when the pane shows the login folder (`PaneSnapshot::home`,
  `crates/core/src/sftp/snapshot.rs:162`), no command is added, so the terminal is exactly
  today's.
- Known limits, in the user guide: a host whose `~/.ssh/config` block has `RemoteCommand` makes
  ssh refuse a command ("Cannot execute command-line and remote command."), shown in the
  terminal; a folder whose name has `!` may fail under csh/tcsh (history expansion), and the
  shell then starts in the home folder; an SFTP-only server (internal-sftp, a chroot) closes the
  terminal with its own message, as today; a chrooted SFTP path may not exist for the shell;
  a folder whose name has `"` reaches the server changed, because Windows Terminal and Windows
  PowerShell 5.1 rebuild the command line without escaping it (nothing extra runs: `cd` fails
  and the shell starts in the home folder); a folder whose name has a line break fails under
  csh/tcsh ("Unmatched '"), and the shell starts in the home folder.
- Title: the profile or host name, as today.

### Local terminal

- `terminal::local_command(kind, title, folder)` (new in `crates/core/src/terminal.rs`):
  - Windows Terminal: `wt.exe new-tab -d <folder> --title <title>` (each argument through
    `wt_escape`); the tab runs Windows Terminal's default profile.
  - pwsh and powershell: `-NoLogo -NoExit -Command "$Host.UI.RawUI.WindowTitle = '<title>';
    Set-Location -LiteralPath '<folder>'"`, both values through `powershell_quote`, started with
    `spawn` (`terminal.rs:373`). `-LiteralPath` keeps `[`, `]` and `*` plain; it also takes paths
    over 260 characters.
- Title: the folder's last name (`2026`; `D:` for a drive root). No `ssh.exe` look-up.
- A folder deleted meanwhile: Windows Terminal shows its own error and opens in its default
  folder; PowerShell prints the error and stays in its start folder.
- `TerminalError::NotFound` (`terminal.rs:406`) says "Pick another terminal in Settings." for a
  local terminal (today's text names Edit profile).

### Core API (built in step 1, for step 2)

All in `crates/core/src/terminal.rs`:
- `remote_command(folder: &Folder, login_folder: Option<&Folder>) -> Option<String>`: the
  command `cd '<folder>'; exec $SHELL -l`, or None when `folder` is the login folder
  (`PaneSnapshot::home` of the remote pane); an unknown login folder (None) gives the command.
- `ssh_args_for_profile(profile, home, agent_pipe, identity_file, remote_command: Option<&str>)`
  and `ssh_args_for_config_host(name, agent_pipe, remote_command: Option<&str>)`: with a
  command they end in `-t <destination> <command>`; with None they are today's arguments (the
  Hosts page passes None).
- `local_command(kind, title, folder: &Folder) -> TerminalCommand` and
  `local_title(folder: &Folder) -> String` (the last name, or "D:" for a drive root). Start it
  with `spawn`; no `ssh.exe` look-up.
- `TerminalCommand` has `side: Side` (`Remote` from `command`, `Local` from `local_command`),
  and `TerminalError::NotFound` has `side`, which picks "Edit profile" or "Settings" in its text.
- `SftpCommand::AddLog { level, text }` (`crates/core/src/sftp/snapshot.rs`, added in step 2):
  adds one line to the SFTP window's Log tab. The app uses it only for the terminal Log lines
  ("Log" below), since the Log belongs to core. The text must never carry a secret.

### Log

The SFTP window's Log gets "Opened a terminal in <folder>" (remote: "Opened an SSH terminal in
<folder>") when the command was handed to Windows, or "Could not open a terminal: <reason>".

### Secrets

Nothing new is secret. The command lines hold the folder path, as they already hold the host,
user, key file path and pipe name; passwords and passphrases stay where M10 and M11 put them.

### Tests

- Unit (core): the remote command for `/var/www/shop`, a folder with a space, with `'`, with
  `;` (Windows Terminal escape), with non-ASCII; the full argument lists for a key profile with
  a port and ProxyJump, a password profile and a config host, for each terminal kind; no command
  for the login folder; `local_command` for each kind with `D:\`, a path with `'` and `[`, and a
  path over 260 characters.
- UI (`egui_kittest`): no Open terminal in the toolbar; each pane's button with its tooltip, off
  before the first listing; the menu line's folder (folder row, file row, several rows, empty
  space) in the action sent; the remote button on while disconnected after a listing.
- Preview: 2.1, 2.1d, 2.5, 2.6, 2.6b, 2.6d compared with the mockups.
- Real (`--ignored`, `cayhost-buondua`, `~/tmp/penssh-test-<random>`): the built command with
  `exec $SHELL -l` replaced by `pwd`, run by `ssh.exe` with the built arguments (no terminal),
  for folders named `a'b c` and with a non-ASCII name: `pwd` prints the folder; and a deleted
  folder: the shell's error, then the home folder. The owner checks a real terminal by hand in
  Windows Terminal, pwsh and Windows PowerShell.

### Questions for the owner

Answered by the owner on 2026-12-13: the first option of each, as the spec says.
1. Server command: `cd '<folder>'; exec $SHELL -l` (works in any login shell) / wrap in
   `sh -c` (needs `"`, which Windows PowerShell 5.1 can lose).
2. Local terminal: the Settings default / the window's profile terminal.
3. Remote button while disconnected: on, with the last folder shown / off.
4. Errors: main window banner plus a Log line in the SFTP window / an error banner in the SFTP
   window.
5. A key: none / Ctrl+T for the active pane.
6. The toolbar: keep it, with only the status / remove it and show the status in the window
   title or the footer (moves the panes up 52 px; more mockup changes).

### Steps

One after another (they share `terminal.rs` and the SFTP window).
1. Core (penssh-coder): the remote command and quoting in `terminal.rs`, `-t` and the command in
   the profile and config host arguments, `local_command`, the NotFound text; unit tests and the
   real `pwd` test. About 1.5 h.
2. App (penssh-coder-sonnet, reviewed): remove the toolbar button, the two pane buttons, the menu
   lines, `SftpAction::OpenTerminal { target, folder }` and `OpenLocalTerminal`, the folder kept
   in `terminal_requests`, the Log lines; previews and UI tests. About 2 h plus review.
3. Docs (penssh-docs): the guide's terminal part and its limits, README, changelog, the brief
   line. About 0.5 h.

## Milestone 15: Panes follow changes on their own

Asked by the owner on 2026-12-14; spec approved the same day; built 2026-12-15. Today a pane lists its folder again only on F5 or Refresh
(`SftpWindow::refresh`, `crates/app/src/sftp/window/pane_actions.rs:218`), after its own New
folder, Rename and Delete (`Core::operation`, `crates/core/src/sftp/task/operations.rs:83`), after
a permissions change (`Core::chmod_done`, `crates/core/src/sftp/task/chmod.rs:115`) and after an
archive job (`Core::refresh_after_jobs`, `crates/core/src/sftp/task/archives.rs:79`). A file that
Explorer, another program or a finished download puts in the local folder, and the files of a
finished upload in the remote folder, show only after F5.

After this milestone:
- the local pane lists its folder again on its own shortly after anything in it changes. Core
  watches the one folder the pane shows with Windows' change notifications; nothing polls;
- the remote pane lists its folder again when an upload into it ends: once per queue row, and
  once for several rows that end close together;
- these automatic listings are quiet: the old rows stay on screen and usable until the new
  listing replaces them in place. No "Loading…" cover, no spinner, no scroll jump; the selection
  and the cursor stay on their names.

Left for later: other changes on the server (another program, another window) are not noticed;
an opened file's saves (Editing rows) do not refresh the remote pane.

The milestone needs no other milestone and adds no screen: it changes no drawing, only when
the rows change, and adds Log lines (screen 2.1c shows the Log tab).

### Decisions

Points marked "owner, 2026-12-14" come from the owner's request and their answers that day;
points marked "planner" were proposed by the planner and approved by the owner on 2026-12-14
("Questions for the owner").

- **How** (planner): a small watcher of our own in core on `FindFirstChangeNotificationW` /
  `FindNextChangeNotification` (windows-sys 0.61, already in the tree; the features
  `Win32_Storage_FileSystem` and `Win32_System_Threading` are already on in
  `crates/core/Cargo.toml`), not the `notify` crate. PenSSH only needs "something in this
  folder changed", then lists the folder. `notify` 9.0.0 (CC0-1.0, allowed by `deny.toml`) would
  add `notify`, `notify-types` and `xxhash-rust` and a thread of its own anyway, to parse
  `ReadDirectoryChangesW` records PenSSH would throw away, and it solves neither the deleted
  folder nor the USB drive below.
- **What is watched** (owner, 2026-12-14): only the folder the local pane shows, not its
  subfolders, plus the folder names in its parent (to notice the shown folder being deleted,
  renamed or moved to the Recycle Bin). A drive root has no parent watch. The watch moves when
  the pane shows another folder and ends when the window closes. Before the pane's first
  listing there is no watch. The local pane always shows a folder once listed (the drive list
  is a menu, `MenuAction::Drive`, `crates/app/src/sftp/window/menus.rs:345`), so no drive list
  view needs a case of its own.
- **Remote pane after uploads** (owner, 2026-12-14): in scope. One listing when an upload row
  ends (a whole folder upload is one row, so it refreshes once at its end, not per file), and
  one listing for several rows that end close together, at the same pace as the watch.
- **Quiet listings** (owner, 2026-12-14): the watch's listings and the after-upload listings do
  not mark the pane as loading, so the app shows no cover; they are dropped when the user opens
  another folder meanwhile; a failed one shows no banner, only a Log line, and leaves the old
  rows.
- **Pace** (owner request, planner's numbers): the first listing 200 ms after a change or a row
  end (a save that writes a temp file and renames it, or rows that end together, give one
  listing), then at most one listing every 500 ms per pane while changes go on; the last change
  is always listed.
- **Removable and USB drives are not watched** (planner): an open folder handle makes Windows'
  "Safely remove" say the drive is in use. Removable and CD drives, and any drive whose bus is
  USB, SD or MMC (a USB hard disk shows as a fixed disk), keep F5; a download row that ends into
  the shown folder still refreshes the pane there (as an upload does for the remote pane).
- **A folder that is gone** (planner): the local pane opens the nearest folder above it that
  still exists, like Explorer, with a Log line.
- **A watch that cannot start** (owner, 2026-12-14): F5 as today, and one Log line per drive per
  window. No banner.

### Quiet listings (screens 2.1, 2.1c)

What "quiet" means for the user, for every automatic listing of this milestone (and for the
others the owner moves here, "Questions for the owner", 3). Exception (owner, 2026-12-15): the
listings after an operation (New folder, Rename, Delete, permissions, the refresh after jobs)
only lose the "Loading…" cover; they stay `ListKind::Refresh`, select and scroll to the name
they changed, and are not held, as today.
- The old rows stay on screen and usable (select, open, drag, menus, keys) until the new listing
  arrives; then it replaces them in place. The pane never gets the "Loading…" cover
  (`loading_cover::cover`, `crates/app/src/sftp/loading_cover.rs:14`, which the window shows
  for a pane whose `PaneSnapshot::loading` lasted over 0.2 s, `SftpWindow::sync`,
  `crates/app/src/sftp/window.rs:529`), the footer spinner does not run, and no button or menu
  line is turned off.
- The selection and the cursor stay on their names, as F5 keeps them (`Pane::apply`,
  `crates/app/src/sftp/pane/mod.rs:222`); rows that are gone leave the selection. The list does
  not scroll: F5 makes `SftpWindow::sync` set `scroll_to_cursor` after every listing
  (`window.rs:514`); a quiet listing does not.
- The filter, the sort order, the Back history and the address bar do not change.
- A quiet listing waits in the window and is applied in the first frame where none of these
  holds: a mouse button is down over that pane's list (a press, a rubber band, a drag of rows
  that has not left the window), a row menu of that pane is open (`SftpWindow::menu`,
  `window.rs:250`), or a drag from that pane runs (`SftpWindow::drag`, `:260`). A newer listing
  replaces a waiting one. Open dialogs (Rename, Delete, Compress, Permissions) do not hold it:
  they keep the names they were opened with, as they do today.
- It is dropped when the user asks for another listing of the pane meanwhile (opens a folder,
  Back, Up, F5): every listing has a request number and only the pane's newest is shown
  (`Core::request`, `crates/core/src/sftp/task.rs:450`).
- When it fails, the old rows stay; no banner, no address bar change (it does not raise
  `failed_lists`, today's failure handling in `Core::finished`, `task.rs:527`-`:528`), and a Log
  line (below). A local folder that is gone is the exception ("The window's task", `Gone`).

### What the user sees

- Local pane: a file or folder made, deleted, renamed, written to or given other attributes in
  its folder by any program (Explorer, an editor, a build, a download of this or another PenSSH
  window, an archive job, a Paste of M13) shows within about half a second. Sizes and Modified
  times of files being written change at the same pace. Hidden part files of downloads
  (`.<name>.penssh-part`) show while they are written only when hidden files are shown, as with
  F5 today.
- Remote pane: when an upload row ends (Done or Failed, some files may have arrived) or is
  cancelled after it started, and the remote pane shows the row's destination folder or a
  folder inside it, the pane lists its folder about 200 ms later. A whole folder upload lists
  once at the end of its row. Rows that end within 200 ms of the first give one listing, and listings
  are at least 500 ms apart. Not while
  disconnected: the pane lists its folder after reconnecting as today.
- Local pane on a drive that is not watched (USB, or the watch did not start): a download row
  that ends into its folder or a folder inside it lists it the same way.

### Log (screen 2.1c)

Only these lines:
- Info: the watch cannot start, or stops (access denied, a network server that refuses change
  notices, a network drive that went away): `Changes in <folder> are not followed: <reason>
  Press F5 to refresh.` Once per drive per window: other folders of that drive try again but do
  not log again.
- Info: a removable, CD or USB drive, the first time the pane shows a folder of it: `Changes on
  <D:> are not followed, so Windows can remove the drive safely. Press F5 to refresh.`
- Info: the shown local folder is gone: `<folder> is no longer there; showing <other folder>.`
- Warning: a quiet listing failed: `Could not refresh <folder>: <reason>` Once per folder until
  a listing of it works again.

`<reason>` is the error sentence, with its final period, as listings give it today (local:
`errors::io_text`, `crates/core/src/errors.rs:42`, through `local::list`,
`crates/core/src/local.rs:109`-`:110`; remote: the lister's reason, `remote_list`,
`crates/core/src/sftp/task/listing.rs:323`). No line for a watch that starts, moves or ends, nor
for a quiet listing that works.

### The watcher (`crates/core/src/folder_watch.rs`, new)

Win32 and a thread; it knows nothing of SFTP.
- `FolderWatch::start(folder: PathBuf, report: impl Fn(WatchReport) + Send + 'static) ->
  FolderWatch`. It returns at once; the handles are opened on the watch's own thread (opening a
  network folder can take seconds and must not hold up the window's task). Dropping the
  `FolderWatch` sets its stop event; the thread closes its handles and ends within a few
  milliseconds; drop does not wait for it.
- `WatchReport::Changed`, `WatchReport::Gone` (the folder no longer opens),
  `WatchReport::NotFollowed(reason)` (it could not start, or stopped). After `Gone` or
  `NotFollowed` the thread has closed its handles and ends.
- Wherever a step below reports `Gone`, it reports `NotFollowed` instead when the folder's drive
  root (`C:\`, `\\server\share\`) does not open either: a network drive that went away keeps the
  pane where it is and gives the "not followed" Log line, it does not jump to a folder above
  (owner, 2026-12-15).
- The thread: `std::thread::Builder`, named `penssh-folder-watch`, stack 64 KiB. It opens
  `FindFirstChangeNotificationW(folder, FALSE, FILE_NAME | DIR_NAME | ATTRIBUTES | SIZE |
  LAST_WRITE)`, unless the folder is a drive root `FindFirstChangeNotificationW(parent, FALSE,
  DIR_NAME)`, and a manual-reset stop event (`CreateEventW`), and waits on all of them with
  `WaitForMultipleObjects`, no timeout. Last access and security changes are not watched
  (listing a folder must not wake its own watch).
- On a change of the folder: re-arm it first (`FindNextChangeNotification`), then check that
  the folder still opens (`std::fs::metadata`); if not, close the handles at once and report
  `Gone` (a folder deleted for good stays "delete pending", and visible in Explorer, until the
  last handle on it closes; that must not be PenSSH's). Else wait 200 ms (on the stop event
  only), report `Changed`, then wait 300 ms more before waiting for changes again. Changes in
  those 500 ms signal the re-armed handle, so they are listed next time.
- On a change of the parent: re-arm it, and report `Gone` (handles closed first) only when the
  folder no longer opens; a sibling folder being made or renamed reports nothing.
- A failed wait or re-arm: close the handles; `Gone` when the folder no longer opens, else
  `NotFollowed` with the error.
- `followable(drive: &str) -> Result<(), Unfollowed>` (same file), asked before a watch starts:
  `Unfollowed::Removable` for `GetDriveTypeW` removable (2) or CD (5) (the values
  `local::drive_label` uses, `crates/core/src/local.rs:31`-`:36`, `:95`), and for a volume whose
  `IOCTL_STORAGE_QUERY_PROPERTY` (`StorageDeviceProperty`) bus type is `BusTypeUsb`,
  `BusTypeSd` or `BusTypeMmc`. The volume is opened as `\\.\D:` with no access rights (no
  administrator needed); when the query fails the drive counts as followable. New windows-sys
  features for core: `Win32_System_IO` and `Win32_System_Ioctl`.
- Network drives are watched: SMB servers send change notices. A server that refuses gives
  `NotFollowed`; one that accepts and never sends changes is not noticed (F5 still works; a
  known limit for the user guide).

### Rows that end (`crates/core/src/transfer/queue/`)

- `Queue::end_row` (`crates/core/src/transfer/queue/finish.rs:16`) runs once per row when all
  its work is over (Done or Failed). It also notes the row's direction and destination folder
  (`RowRequest::destination`, `crates/core/src/transfer/queue/types.rs:165`) in a list the
  window's task takes, as it takes the Log lines (`Queue::take_logs`,
  `crates/core/src/transfer/queue/mod.rs:291`). `Queue::cancel` (`mod.rs:504`) notes it too
  when the row had started sending.
- `Transfers` turns them into `PaneRefresh` entries (`crates/core/src/sftp/transfers/jobs.rs`)
  marked quiet: an upload for the remote pane; a download for the local pane, used only when
  the local pane has no running watch (a watched folder already sees the files arrive).
- `Core::refresh_after_jobs` (`crates/core/src/sftp/task/archives.rs:79`) checks them as today
  (the shown folder is the destination or inside it, `listing_after`, `:111`), but a quiet one
  does not list at once: it asks the pane's quiet listing below, with its pace.

### The window's task (`crates/core/src/sftp/task/watching.rs`, new)

- `Core` (`crates/core/src/sftp/task.rs:128`) gets the running watch (its serial, the folder,
  the `FolderWatch`), the drives already logged, and per pane: when a quiet listing is due, when
  the last one started, and whether one runs. Watch reports reach the task as
  `Done::Watch { serial, report }` through the `done` channel (`Done`, `task.rs:60`; the
  unbounded tokio sender works from a plain thread). A report of an older serial is dropped.
- Start or move: when a local listing is shown (`Core::show_listing`,
  `crates/core/src/sftp/task/listing.rs:232`) and its folder is not the watched one (letter case
  ignored, as `same_folder`, `crates/core/src/sftp/task/archives.rs:125`), the old watch is
  dropped and a new one starts if `followable` allows (`followable` runs on a blocking thread,
  since it opens the volume). A listing of the same folder keeps the watch. A folder that fails
  to open leaves the pane, and the watch, on the folder shown before.
- Asking a quiet listing (a watch `Changed`, or a quiet `PaneRefresh`): a watch `Changed` is
  due at once (the watch thread already waited 200 ms), a quiet `PaneRefresh` 200 ms after the
  first ask; either is due no sooner than 500 ms after the pane's last quiet listing started; more
  asks before it is due change nothing. The watch thread keeps its own pace too, so the local
  pane's first listing comes about 200 ms after the change. `Core::tick` (`task.rs:614`, every
  100 ms, `PUBLISH_EVERY`, `crates/core/src/sftp/transfers.rs:68`) starts a due listing.
- A due listing waits while any listing of the pane runs (a request of the pane not yet
  answered: one the user asked for, the listing after an operation, another quiet one) and
  starts when that ends. Today's `loading` flag cannot tell this once quiet listings leave it
  unset, so the task keeps the pane's newest answered request number and compares it with
  `latest_local` / `latest_remote` (`task.rs:144`-`:145`).
- A quiet listing: the pane's shown folder, listed with a request number of its own (so any
  newer listing of the pane wins) but without `start_request` (`listing.rs:518`), so
  `PaneSnapshot::loading` stays false; local through `local_list` (`listing.rs:332`), remote
  through the listing gate (`ListGate`, `listing.rs:269`, so it waits for a running New folder,
  Rename or Delete) and only while connected. It is handed over with `ListKind::Changed`. A
  failure gives the "Could not refresh" line, or `Gone` for a local folder that no longer
  exists.
- `Gone`: on a blocking thread, the nearest folder above that opens, else the Windows user
  folder (`paths::home_dir`, `crates/core/src/paths.rs:9`); then a normal listing of it with
  `ListKind::Back` (the gone folder is not added to the Back history) and the Log line. If the
  user opened another folder meanwhile, nothing happens.
- `NotFollowed`: the Log line once per drive; the watch is dropped. Showing another folder tries
  again.
- The window closes: `Core::close` (`crates/core/src/sftp/task/connection.rs:17`) drops the
  watch first, so no listing starts while the window closes.

### Core API

- `ListKind::Changed` (`ListKind`, `crates/core/src/sftp/snapshot.rs:136`): "The same folder
  again, listed on its own (the folder changed on disk, or an upload into it ended): like
  Refresh, but the view does not scroll to the cursor and the window may hold it while the user
  presses, drags or has a menu open."
- App changes for it: `Pane::apply` treats `Changed` as `Refresh` (`pane/mod.rs:227`, the
  address-bar request is kept); `SftpWindow::sync` does not set `scroll_to_cursor` for it
  (`window.rs:514`) and holds it as said in "Quiet listings". The cover needs no change: it
  follows `loading`, which quiet listings do not set. `crates/app/src/sftp/window.rs` is at the
  size guide (about 790 lines before its test module at `:788`): move the listing part of `sync`
  into `window/sync.rs` first, in a move-only commit.

### Cost

Per open SFTP window whose local folder is on a watched drive: one thread (64 KiB stack),
blocked in `WaitForMultipleObjects` while nothing changes, so no CPU and no polling; three
kernel handles (the folder, its parent, the stop event). Moving to another folder ends that
thread and starts a new one (well under a millisecond). While the folder keeps changing, at most
two listings a second of that one folder, on a blocking thread as F5's; a folder of 10 500
entries costs what one F5 costs today, each time. The remote pane: one listing per ended upload
row, at most two a second, over the listing session the pane already uses. A window on a USB
drive, or with no folder listed yet, has no watch.

### Secrets

Nothing new is secret. The Log lines hold folder paths, as the Log already does.

### Tests

- Unit (core, `folder_watch.rs`, a temporary folder on the system drive, no server):
  - a new file, a deleted file, a rename and a file appended to each report `Changed` within
    1 s;
  - 300 files made as fast as possible give at most `elapsed / 500 ms + 2` reports, and the
    last report comes after the last file (a listing then shows all 300);
  - deleting the watched folder for good (`remove_dir_all`) reports `Gone`, and within 1 s the
    parent no longer lists it and a new folder of the same name can be made (the delete
    pending check);
  - renaming the watched folder, and moving it into another folder, report `Gone`; making or
    renaming a sibling folder reports nothing;
  - a folder that does not exist reports `NotFollowed`; dropping the watch ends its thread (the
    folder can then be deleted at once) and no report comes after the drop.
- Unit (core, the queue): `end_row` notes an upload row once, with its destination, for Done
  and for Failed; a folder upload of 50 files notes once; a cancelled row notes only after it
  started sending.
- Unit (core, the task, with the fake server): a quiet listing does not set `loading` and does
  not raise `failed_lists`; it waits while another listing of the pane runs and starts after;
  it is dropped when the user opened another folder meanwhile; three upload rows ending within
  100 ms give one remote listing, a fourth 300 ms later a second one no sooner than 500 ms after
  the first; a remote quiet listing waits behind a running Rename; a failed one logs once per
  folder and keeps the listing; a download row refreshes the local pane only without a watch;
  `Gone` opens the nearest folder that exists with `ListKind::Back` and the Log line; the watch
  moves with the shown folder and not on a failed open; the "not followed" line once per drive;
  `followable` for a drive letter that does not exist.
- UI (`egui_kittest`): a `Changed` listing keeps selection and cursor by name, does not scroll,
  and never shows the cover; it waits while the pointer is down over that pane's list and while
  its row menu is open, and is applied after; a newer one replaces a waiting one.
- Real (`--ignored`, `cayhost-buondua`, `~/tmp/penssh-test-<random>`): upload a folder of 60
  small files (tar batches) and two single files into the folder the remote pane shows; the
  pane gets exactly one `Changed` listing at the end of the folder's row, then at most one per
  single-file row (rows end one at a time, so usually two), the last one with all entries, and
  `loading` never becomes true for them.
- By hand (owner): Explorer copies into the shown local folder, a download into it, the shown
  folder moved to the Recycle Bin, a USB stick (no watch, "Safely remove" works), a mapped
  network drive, a folder upload into the remote pane.

### Questions for the owner

All answered on 2026-12-14: the remote pane after an upload (in scope, its own step) and quiet
automatic listings (see Decisions); questions 1 to 5 below as recommended (our own watcher, USB
drives not watched, the operations' listings quiet and F5 as today, no highlight, 200 and
500 ms). Also accepted: a folder that is still uploading in another row shows up as soon as any
quiet listing of its parent runs, with only the files sent so far; the listing at the end of its
row shows it whole. Nothing marks or hides such a folder.
1. Watcher: our own on `FindFirstChangeNotificationW` (no new crate, about 200 lines) / the
   `notify` crate (three new crates, still needs the delete and USB handling). Recommended: our
   own.
2. USB and removable drives: not watched, F5 there (a download into them still refreshes) /
   watched, and the watch let go when Windows asks to remove the drive (a hidden message window
   per watch thread with `RegisterDeviceNotificationW`; about one more hour, Opus) / watched,
   and "Safely remove" may say the drive is in use while a window shows it. Recommended: not
   watched.
3. Other listings of the same folder, quiet too, keeping the cover only for opening another
   folder (Open, Back, Up, a bookmark, a typed path, the start and reconnect listings):
   - the listings after the pane's own New folder, Rename, Delete, a permissions change and an
     archive job: quiet. Their own errors still show the banner as today; the footer spinner
     of Delete and permissions changes (`PaneSnapshot::busy`) stays, since it tells the
     operation runs. Recommended: yes. Cost: about 1 h in step 2 (Opus): `Core::operation`,
     `chmod_done` and `refresh_after_jobs` take the quiet path; a remote operation's listing
     must still wait for the operation (it already runs after it in the same task).
   - F5 and Refresh: recommended to stay as today (the cover after 0.2 s): the user asked and a
     slow server should show that something happens; on a fast folder the cover never shows
     anyway. Making it quiet too costs about 15 minutes more.
   Options: both quiet / operations quiet, F5 as today / neither.
   Recommended: operations quiet, F5 as today.
4. A short highlight on rows that are new after a quiet listing (a tint that fades over about
   1 s): recommended against for now. A new row lands where the sort puts it, often outside the
   visible rows, so the highlight is seen only sometimes; it needs a mockup state, a token in
   `design/tokens.json`, the names of the old listing kept in the pane, and repaints during the
   fade. About 1.5 h with the mockup. Options: no / yes.
5. Pace: 200 ms to the first listing, then at most one per 500 ms / 300 ms and 300 ms (faster,
   up to three listings a second). Recommended: 200 and 500.

### Steps

One after another (steps 1 to 3 share the task; step 3 uses the test server).
1. Watcher (penssh-coder, Opus): `folder_watch.rs` (thread, handles, pace, delete pending
   check, `followable`), the windows-sys features; its unit tests. About 1.5 h.
2. Quiet listings and the local watch in the task (penssh-coder, Opus): `watching.rs`,
   `ListKind::Changed`, the per-pane pace and the answered-request tracking, `Gone`, the Log
   lines; the operations' listings quiet too (question 3); task unit tests. About 3 h.
3. Remote after uploads (penssh-coder, Opus): the row-end notes in the queue, quiet
   `PaneRefresh`, downloads for an unwatched local pane; queue and task unit tests and the real
   folder upload test on `cayhost-buondua`. About 1.5 h.
4. App (penssh-coder-sonnet, reviewed): the move-only split of `SftpWindow::sync`, then
   `Changed` in `Pane::apply` and `sync` (no scroll; held while pressing, a menu or a drag); UI
   tests. About 1 h plus review.
5. Docs (penssh-docs): the user guide (panes follow changes; USB drives and quiet network
   servers need F5), changelog. About 0.3 h.

## Milestone 16: Fast delete on the server

Asked by the owner on 2026-12-15. Today a delete in the remote pane walks the tree and sends one
`remove_file` or `remove_dir` at a time, each awaited (`remote::delete`,
`crates/core/src/sftp/remote.rs:543`), so it takes about entries × round trip: 10 000 files at
50 ms is about 8 minutes. It runs as a pane operation (`Operation::Delete`,
`crates/core/src/sftp/task/operations.rs:140`, run at `:155`-`:160`) with only the footer
spinner (`PaneSnapshot::busy`, `crates/core/src/sftp/snapshot.rs:177`): no progress, no Cancel.

After this milestone:
- a delete in the remote pane runs the server's own `rm -rf` in one script on an exec channel
  (M13's job shape), so a big folder goes in about the time `rm` needs on the server;
- on a server without commands or without `rm`, it uses SFTP with many requests in flight
  (listings of sibling folders together, up to 64 removes waiting at once), same result;
- a delete that holds a folder, or more than 100 items, is a Queue row (screen 2.22) with the
  items deleted so far, Cancel, and no Retry;
- the safety rules below hold in core for every delete on the server, also the two other
  places that delete server files (the sources of a pasted cut, the half copies of a paste).

Left for later: local deletes (they go to the Recycle Bin, unchanged); deletes in a window of
another server; an Undo.

Needs M12 and M13 (the job rows, the tools probe, `archive::remote::run`), and adds screens 2.7b
and 2.22.

### Decisions

Points marked "owner, 2026-12-15" come from the owner's request that day; points marked
"planner" are proposals listed again under "Questions for the owner".

- **One confirmation** (owner, 2026-12-15): the Delete dialog (2.7, 2.7b) stays the only
  question. It gets one line for folders (below). No second confirmation, no typed name.
- **rm first, SFTP when there is no rm** (owner, 2026-12-15): the M12 tools probe also looks for
  `rm` and `find` and for two `rm` options; a server that runs commands and has `rm` deletes
  with it; any other deletes over SFTP, pipelined.
- **Paths never on the command line** (planner): the script is fixed text; the paths go on
  standard input, one line each, as M13's paste does (`paste::remote::script`,
  `crates/core/src/paste/remote.rs:59`). So no path is ever parsed by the login shell, whatever
  the shell (sh, bash, zsh, fish, csh, PowerShell), and quoting cannot be got wrong. This goes
  further than the `rm -rf -- '<quoted path>'` of the request; the script has its own checks of
  each path line as a second guard.
- **A Queue row, no Retry** (owner, 2026-12-15): a delete job has Cancel while it waits or runs
  and no button when it ended. A failed or cut-off job shows Failed with the reason (and the item,
  where known), and the pane lists its folder again so the user sees what is left; to finish, the
  user deletes again from the pane. A delete is safe to repeat: what is gone counts as done.
- **Cancel** (owner, 2026-12-15): stops the delete at once. What was deleted stays deleted; the
  Cancel tooltip and the row say so. No question before Cancel.
- **One engine for every delete on the server** (planner): the pane's Delete, the sources of a
  pasted cut after a download (`Transfers::remove_arrived_sources`,
  `crates/core/src/sftp/transfers/removing.rs:20`, its `delete_all` at `:93`) and the half copies
  a paste on the server clears (`clear_earlier`, `crates/core/src/sftp/transfers/jobs/pasting.rs:324`,
  the delete at `:336`) all call the new `delete::remote` engine, so the safety rules and the
  speed hold for all three. `remote::delete` (`remote.rs:543`) goes.
- **Small deletes stay quick** (planner): a remote Delete of only files and links (no folder), at
  most 100 of them, runs as today's pane operation (footer spinner, no row), with the SFTP
  removes in flight together. Anything with a folder, or over 100 items, is a job row.
- **Stay on one file system** (planner): when the server's `rm` takes `--one-file-system` (GNU),
  it is used, so a disk mounted inside a deleted folder is not emptied; the delete of that
  folder then fails with `rm`'s message. Other `rm`s, and SFTP, cannot tell mounts apart.
- **Top-level folders are refused** (planner): a folder directly under `/` (`/usr`, `/home`,
  `/var`) is never deleted, besides `/` and the home folder the owner named.
- **Names with a line break** (planner): never go to the script; such a top-level item is deleted
  over SFTP within the same job. (Names inside a deleted folder never reach the script anyway.)
- **Code layout**: core `crates/core/src/delete/` (`mod.rs` the targets, the safety rules and the
  row texts; `script.rs` the rm script and its output; `sftp.rs` the pipelined SFTP delete), the
  task glue in a new `crates/core/src/sftp/transfers/jobs/deleting.rs` (`jobs.rs` is at 688
  lines), the row in `crates/core/src/jobs/row.rs`. App: `window/dialogs.rs` (2.7b) and
  `queue_view.rs` (2.22).

### Delete dialog (screens 2.7, 2.7b)

`SftpWindow::show_delete` (`crates/app/src/sftp/window/dialogs.rs:20`) and `delete_dialog`
(`:218`) stay as they are, with one change for the remote pane:
- When any selected entry is a folder (`EntryKind::Folder`, `crates/core/src/entry.rs:9`; a link
  to a folder does not count, it is deleted as a link), the dialog shows, between the names and
  the note, "Folders are deleted with everything in them." in `error_text`, 12 px (2.7b).
- The title ("Delete 3 items?"), the intro ("These items are deleted from the server:"), the names
  (at most 5, then "and <n> more"), the note ("From <folder>. Remote files cannot be restored
  after deleting."), Delete (danger) and Cancel (default; Enter and Escape cancel) do not change.
- The local pane's dialog (2.7) does not change.

### Safety rules (core, `delete::check_targets`)

Checked in core for each top-level item before anything is deleted, for every caller of the
engine. If any item breaks a rule, nothing is deleted: a pane Delete shows the error banner (2.1e)
with today's title ("Could not delete <name>." / "Could not delete <n> items.",
`operations.rs:54`-`:55`) and the first reason, and the Log gets "Did not delete <path>:
<reason>" per refused item. No row is made.
1. The name is not empty, not `.` or `..`, and has no `/` and no NUL: "<name> is not a name
   PenSSH can delete."
2. The folder is an absolute path (starts with `/`); the full path (`Folder::path_of`,
   `crates/core/src/sftp/snapshot.rs:119`) is not `/` and does not end with `/` (a trailing `/`
   would make `rm` follow a link): "PenSSH does not delete the server's root folder."
3. The path is not the login folder (`PaneSnapshot::home`, `snapshot.rs:186`, set from the
   server's `canonicalize(".")`, `crates/core/src/ssh/connect.rs:227`, at
   `crates/core/src/sftp/task/connection.rs:149`-`:150`) and does not hold it: "<name> is your
   home folder on the server. PenSSH does not delete it." / "<name> holds your home folder on the
   server. PenSSH does not delete it." Without a known home folder: "Not connected."
4. An item directly under `/`: "<name> is a top-level item of the server. PenSSH does not
   delete it." (question 3). This covers every item right under `/`, files and links included
   (`check_targets` does not know the kinds, and a link such as `/bin` matters as much as a
   folder).
5. The same checks 2 to 4 on the real path: each top-level item that is not known to be a link
   is resolved with SFTP `realpath` (`canonicalize`, several in flight), so `/data/me`, where
   `/data` is a link to `/home`, is caught as the home folder. Only an item whose `lstat` says it
   is a link is not resolved: only the link is deleted. An item of unknown kind (a server that
   sends no permissions, so russh-sftp's `is_dir` is false for a folder) is resolved too, so the
   rule fails closed; the real path of a file is as harmless to ask for. A `realpath` that fails
   refuses that item with its SFTP sentence.
6. Only names from the pane's own folder: every target is `<pane folder>/<name>`, so nothing above
   the pane's folder can be named (rules 1 and 2 make sure).

Links are deleted as links, never followed: `rm -rf -- /a/link` removes the link only (no trailing
`/`), and `rm` never follows links inside the tree it deletes (it works on the tree as stored,
like `lstat`); the SFTP path uses `lstat` (`symlink_metadata`) and `remove_file` for a link.

### Tools probe

- `TOOLS_COMMAND` (`crates/core/src/archive/remote.rs:42`) also looks for `rm` and `find`, and
  tries the two options without any path, so nothing is ever touched: `rm -fv >/dev/null 2>&1
  && echo rm-v; rm -f --one-file-system >/dev/null 2>&1 && echo rm-one-fs`. `rm -f` with no
  operand ends well (GNU, BusyBox, BSD); a path such as `/dev/null/penssh-probe` would not do,
  as BusyBox and BSD `rm -f` report its "Not a directory". An `rm` that does not know an option
  exits with an error, so the word is not printed. The real
  test checks this on `cayhost-buondua`.
- `ToolSet` (`crates/core/src/archive/tools.rs:34`) gains `rm`, `find`, `rm_verbose` and
  `rm_one_fs`; `ToolSet::all()` (`:49`) sets them for the fixture window.
- Log, only when something is missing: "Delete on the server uses SFTP (rm was not found)." The
  missing `find` or options get no line (the row then shows less, see below).
- A delete job that starts before the probe answered waits in Checking until it did (at most the
  probe's 15 s).

### The rm script (`delete/script.rs`)

Runs with `archive::remote::run` (`crates/core/src/archive/remote/command.rs:90`) on a new exec
channel of the window's connection, the command `sh -c '<script>'` (`tar_stream::quote`). Its
shape (the coder writes the final text from it, as in M13):

```sh
echo "penssh-pid $$"; : penssh-try-TOKEN;
stop() { trap - TERM; kill -TERM 0 2>/dev/null; exit 143; }; trap stop TERM;
while IFS= read -r p; do
  case "$p" in /*) ;; *) echo penssh-TOKEN refused; continue;; esac;
  case "$p" in /|*/|*/.|*/..|*/./*|*/../*|*//*) echo penssh-TOKEN refused; continue;; esac;
  case "$HOME/" in "$p"/*) echo penssh-TOKEN refused; continue;; esac;
  echo penssh-TOKEN start;
  (LC_ALL=C rm -rfv --one-file-system -- "$p" 2>&1; echo "penssh-TOKEN end $?") & wait;
done
```

- `TOKEN` is the try's random word (`profiles::new_id`, `crates/core/src/profiles/mod.rs:364`).
  Only whole lines `penssh-TOKEN …` are markers, so a file named to look like a marker inside a
  deleted tree cannot fake one.
- `-v` only when `rm_verbose`, `--one-file-system` only when `rm_one_fs`.
- Known limit: the checks run on the path as it is when PenSSH checks it. A folder above an item
  that another user owns (`/tmp/evil`) can be swapped for a link between the check and `rm`
  (`/tmp/evil` → `/home`, so `/tmp/evil/me` is the home folder by then); `rm` follows links in the
  folders above its operand, and `--one-file-system` does not stop that. Deleting in folders
  other users can change is as risky with any SFTP client; PenSSH does not guard against it.
- The script text has no `'`, no `\`, no `!` and no line break (a unit test checks it), so
  `quote` gives one plain single-quoted word that every login shell reads the same way (fish
  reads `\` in single quotes, csh may expand `!`; M14 "Remote terminal").
- `rm` runs in the background and the script waits, so `kill -TERM <pid>` (Cancel, a closing
  window; `run` sends it, `command.rs`) reaches the trap at once; the trap stops the whole
  process group of the exec (`kill 0`; sshd makes each exec its own session), so `rm` stops too.
- PenSSH sends the next path only after the last item's `end` line (as M13's
  `CommandOutput::take_input`), then the end of input.
- Output, one line at a time (64 KiB line limit as M13): `penssh-TOKEN start`, `… end <status>`
  (0 is done), `… refused`; a line starting `removed ` (GNU and BusyBox `-v`; also `removed
  directory `) counts one deleted entry; any other line is an error line of the item that runs.
  An item's reason is its first error line: `rm: cannot remove '<path>': <reason>` is shown as
  "<path under the pane's folder>: <reason>"; any other line without its `rm: `.
- A `refused` item is a bug guard (core checked it already): the row fails with "<name> is not a
  name PenSSH can delete." and the Log gets an Error line.

**Checking (the total).** With `find` on the server, before the script, one exec counts what the
items hold: `sh -c 'while IFS= read -r p; do find "$p" -xdev; done 2>/dev/null | wc -l'` (`-xdev`
only with `rm_one_fs`), paths on standard input, all at once. Its number is the total (the items
themselves included, which `rm -v` names too). Cancel stops it like the script. Without `find`
there is no total.

### The SFTP delete (`delete/sftp.rs`)

For servers without commands or `rm`, and for top-level names with a line break:
- Each top-level item: `lstat`; a file, a link or another kind is one `remove_file`; a folder is
  listed, its files and links removed, its folders listed in turn, and each folder removed
  (`remove_dir`) as soon as it is listed and everything in it is gone, deepest first.
- In flight together (`InFlight`, `crates/core/src/sftp/in_flight.rs:15`): up to
  `REMOTE_REQUESTS` (16, `:11`) listings and up to 64 removes on the window's main SFTP session
  (russh-sftp 4.0.0's `remove_file`, `remove_dir`, `read_dir` and `canonicalize` take `&self`,
  `src/client/session.rs:137`-`:261`, so they overlap). Memory: the folders not yet removed and
  the entries of the listings in flight; a tree of a million entries needs no list of them all.
- An answer "no such file" counts as gone. Another error is noted (path and sentence) and that
  entry is skipped; its folders above then fail with "not empty", which is not noted again. The
  rest goes on, like `rm -rf`. At the end the first noted error is the reason.
- `RemoteFs` (`crates/core/src/sftp/remote.rs:30`) gains `lstat`, `remove_file`, `remove_folder`
  and `real_path`, so `FakeFs` (`crates/core/src/sftp/fake_fs.rs:209`) can test it without a
  server.
- Cancel: no new request goes out; the ones in flight are awaited (at most about one round trip).

### The quick delete (no row)

A remote Delete of only files and links, at most 100, stays `Operation::Delete` (footer spinner,
`operations.rs:64`), with the safety rules and the SFTP removes in flight together
(`delete::sftp`, no rm). Its errors show the banner as today. The kinds come from the pane's
listing in core (`PaneSnapshot::listing`, `snapshot.rs:169`).

### Queue rows (screen 2.22)

- `JobRequest::Delete { folder, names, what }` (`JobRequest`, `crates/core/src/jobs/mod.rs:35`);
  `what` is the selection's text (`selection_text`, `crates/core/src/sftp/transfers/jobs.rs:676`:
  "logs/", "3 items"). It runs on the remote side, one remote job at a time with the others
  (archive and paste jobs), waiting while not connected. The Queue tab is shown when it is added.
- Icon trash (`RowIcon::Delete`, new; `RowIcon`, `crates/core/src/transfer/queue/types.rs:35`;
  `is_job` counts it, `:53`). Note "on the server", " · over SFTP" when SFTP deletes it.
- Name "Delete <what> in <folder>" with:
  - Checking, Waiting: nothing more; status "Checking…" / "Waiting".
  - Running with a total and a count: " (4,210 of 10,312 items)"; bar from the two.
  - Running with a count and no total (SFTP, or no `find`): " (1,980 items deleted)"; hatched bar.
  - Running without a count (`rm` without `-v`): " (1 of 3 items)" for several top-level items,
    nothing for one; hatched bar. Status "Deleting…" in every Running case. No size, no speed.
  - Done: " (10,312 items)" (the count; without one, the top-level items: " (3 items)").
- Failed: status "Failed", bar keeps its fill in red, the note adds the reason: one item failed:
  "uploads/2026/a.jpg: Permission denied"; several: "2 of 3 items failed: <first reason>". The
  count stays in the name. No button.
- Cancelled (new end, `RowState::Cancelled`): status "Cancelled" (muted), bar keeps its fill in
  `control` grey, note "stopped after 3,870 items; what was deleted stays deleted" ("stopped;
  what was deleted stays deleted" without a count). No button. Clear finished removes it like
  Done and Failed rows; it does not count as failed in the summary. Other job rows keep today's
  Cancel (the row goes, `JobList::cancel`, `jobs/mod.rs:510`).
- Buttons (`job_buttons_for`, `crates/core/src/jobs/row.rs:326`): Cancel while Checking, Waiting
  or Running; none when Done, Failed or Cancelled (a delete row never gets Retry, so Retry
  failed leaves it alone). The app shows the Cancel tooltip "Stop deleting. What was already
  deleted stays deleted." for delete rows (`button_label`, `crates/app/src/sftp/queue_view.rs:269`,
  by `RowIcon`).
- `BusyCounts::archives` (`types.rs:144`) counts delete rows too; screen 2.10 says "Closing stops
  <n> compress, extract, copy, move or delete jobs." (`archives_text`,
  `crates/app/src/sftp/transfer_dialogs.rs:520`) and 1.5's hint "Compress, extract, copy, move and
  delete jobs stop." (`ARCHIVES_HINT`, `crates/app/src/main_window/quit.rs:42`). Closing stops a
  delete like Cancel.

### When a job ends

- Log: at the start today's line "Delete: <paths>" (`operations.rs:63`); "Done deleting <what>
  in <folder> in 12 s (10,312 items)"; "Failed Delete <what> in <folder>: <reason>" and one Error
  line "<path>: <reason>" per failed item (at most 20, then "… and <n> more errors"); "Cancelled
  Delete <what> in <folder> after 3,870 items. What was deleted stays deleted."
- After Done, Failed and Cancelled, the remote pane lists its folder again when it shows the
  job's folder (a `PaneRefresh`, not quiet, as other jobs: no cover, the selection kept by name).
  When the pane shows a folder inside a deleted item, it opens the job's folder instead
  (`ListKind::Back`, so the gone folder is not in the Back history).

### When the connection drops

- The server does not stop a command when the connection goes; what `rm` does then depends on
  it: with `-v` it writes a line per deleted entry, so it is ended by SIGPIPE at its next line
  once sshd has closed the channel (soon after sshd notices the drop; with `ClientAliveInterval`
  off that can take until TCP gives up); without `-v` it writes nothing and may delete the whole
  item. The script itself stops at its next `echo` and starts no other item (it has no more
  input).
- The row ends Failed: "Connection lost after 4,210 items. rm may still be running on the
  server; delete again to finish." (with SFTP: "Connection lost after 4,210 items."; the
  requests in flight die with the session). After the reconnect the pane lists its folder as it
  does today, so the user sees what is left.
- A delete started again while an old `rm` still runs may report a "No such file" or "not empty"
  line for entries the other one removed at the same moment; deleting again once more finishes.
  PenSSH does not look for the old `rm` (no Retry, so M13's stop of an earlier try is not used).

### Other callers

- Sources of a pasted cut (download, `removing.rs:93`): the engine without a row (counts
  ignored), rm or SFTP as the tools allow, the safety rules per source (its folder is the one it
  was cut in). A refusal or failure is the row's "<name> was not removed" note, as today.
- Half copies on a paste's Retry (`pasting.rs:336`): the engine, rm or SFTP; errors ignored as
  today. These are targets the paste made itself, inside the destination folder.

### Core API for the UI

- `SftpCommand::Delete` (`crates/core/src/sftp/snapshot.rs:397`) does not change; core decides
  quick delete or job.
- `crates/core/src/delete/mod.rs`: `check_targets(folder: &Folder, names: &[String], home:
  Option<&Folder>) -> Result<Vec<String>, Vec<(String, String)>>` (the paths, or each refused name
  with its sentence; the `realpath` part is async, `check_real_paths`), `DELETE_TOOLTIP` ("Stop
  deleting. What was already deleted stays deleted."), `FOLDERS_LINE` ("Folders are deleted with
  everything in them."), `needs_job(entries) -> bool` (a folder, or over 100 items).
- `delete::remote::delete(server, paths, tools, progress) -> Result<DeleteDone, JobError>`: rm
  or SFTP per the tools; `DeleteDone { deleted: Option<u64>, failures: Vec<(String, String)> }`.
- Built in step 1 (the shapes step 2 uses):
  - `delete::check_real_paths(sftp: &impl RemoteFs, paths: &[String], home: Option<&Folder>)
    -> Vec<(String, String)>` (async; each refused name with its sentence, empty when all may
    go; an item that is gone passes). `delete::not_a_name(name)`, `ROOT_FOLDER`,
    `NOT_CONNECTED`, `QUICK_LIMIT` (100), `connection_lost(deleted: Option<u64>, rm: bool)`
    ("Connection lost after 4,210 items. rm may still be running on the server; delete again
    to finish."; without a count "Connection lost." and the same second sentence; over SFTP
    only the first sentence).
  - `delete::remote::delete(server: &archive::remote::Server, paths: &[String], tools:
    ArchiveTools, progress: &JobProgress)`. A failure's reason is "<path under the item's
    folder>: <reason>" ("uploads/2026/a.jpg: Permission denied"); a path the script refused
    gets `not_a_name`. With rm, a lost connection is `JobError::Failed(connection_lost(count,
    true))`; the server not running the script is "The command stopped: …".
  - `delete::sftp::delete(sftp: &impl RemoteFs, paths, progress) -> Result<DeleteDone,
    JobError>`: the SFTP engine alone (the quick delete; `deleted` is always Some).
  - `JobProgress` (`crates/core/src/jobs/progress.rs`) of a delete: `counts().files_done` the
    entries deleted, `counts().files_total` the total from `find` (None without one),
    `items_done()` the top-level items that ended, `delete_way() -> Option<DeleteWay>` (None in
    Checking; `DeleteWay::Rm { counted }`, `counted` false for `rm` without `-v`; or
    `DeleteWay::Sftp`, for the note " · over SFTP").
  - `archive::remote::delete_tools_line(tools) -> Option<String>`: "Delete on the server uses
    SFTP (rm was not found)." (already written to the Log after the probe).
- `QueueRow` needs no new field: `RowIcon::Delete` and `RowState::Cancelled` say it.
- `SftpHandle::fixtures` (`crates/core/src/sftp/mod.rs:286`) answers a remote Delete of a folder
  with a row that runs, then ends Done at the next command and removes the names from the
  fixture listing; `fixtures::queue_2_22()` (next to `queue_2_21`,
  `crates/core/src/fixtures/queue.rs:501`) gives the rows of 2.22.
- Built in step 2:
  - `JobRequest::Delete { folder, names, what }` and `JobRequest::is_delete()`;
    `JobList::deleted(row, &DeleteDone, now)` ends a delete row Done or Failed; `JobList::cancel`
    keeps a delete row as Cancelled (its Log line and last counts come when its task ended).
    Clear finished removes Done and Cancelled rows and Failed delete rows (they have no Retry);
    Retry and Retry failed leave delete rows alone.
  - `RowIcon::Delete` (`is_job`), `RowState::Cancelled` (no buttons; `BusyCounts::archives` and
    the summary's "failed" leave it out; it counts in the summary's "n of m done" as a row that
    is not done, as 2.22 shows "1 of 6 done").
  - The quick-or-job choice is core's (`sftp/task/operations.rs`): a remote Delete whose names
    the pane's listing does not know counts as a job (its kinds are not known). The app needs
    `delete::needs_job` with the listing's entries only to pick the Queue tab.
  - `delete::check_paths(paths, home)`: the rules 1 to 4 for full paths, each in its own folder
    (cut sources, half copies). `delete::remote::delete_paths(server, paths, progress) ->
    Result<(), String>`: the engine without a row, after `check_paths` and `check_real_paths`
    (`checked_delete` holds those checks, tested on `FakeFs`).
    `delete::check_named_path(path, name)`: rule 1 where the listed name is known: a cut source
    of a one-item Download row (`SourceRemoval::name`) and a paste target (a target whose name
    is not plain is never noted as a half copy).
  - `archive::remote::Server` gains `home: Option<Folder>` and `tools: ArchiveTools`; a delete job
    whose tools were Unknown when it started runs the probe itself (it stays Checking).
  - `ssh::connect::Live::home` is `Option<String>`: None when `realpath .` failed. Then
    `snapshot.remote.home` and `Server.home` are None and every delete on the server is refused
    with "Not connected."; the remote pane's start folder still falls back to `/`.
  - Log: a refused item is a Warning line "Did not delete <path>: <reason>" (also when a job's
    start re-check refuses); a failed item's line names its path once
    (`delete::failure_line`: "/srv/www/uploads/2026/a.jpg: Permission denied"): an Error line
    for a job, a Warning line for a quick delete.

### Secrets

Nothing new is secret. Paths go on standard input, never on a command line; the Log holds paths,
as it does today.

### Tests

- Unit (core, `delete::`): every safety rule with its sentence: empty, `.`, `..`, `a/b`, NUL, the
  root, a path ending in `/`, the home folder, a folder above it, a top-level item, a link
  whose name is the home folder's (deleted as a link: allowed), a real path that is home through
  a link (`FakeFs`), nothing deleted when one item is refused; `needs_job`.
- Unit (core, the script): no `'`, `\`, `!` or line break in its text, for both option sets; the
  options only when the probe found them; reading output: markers with and without the token,
  a fake marker line from a hostile name, `removed` lines counted, the first error line as the
  reason with the path made relative, `end 0` / `end 1`, `refused`, a cut line; the probe answer
  with and without `rm`, `find`, `rm-v`, `rm-one-fs`; the Log line.
- Unit (core, SFTP delete on `FakeFs`): a tree of 2 000 entries in 40 folders is gone and the
  count is 2 040; at most 64 removes and 16 listings were in flight at once and more than one
  was; a link to a folder outside the tree is removed and the folder it points to keeps its
  files; "no such file" counts as gone; a remove that fails is noted once and the rest is
  deleted; Cancel sends no new request.
- Unit (core, the rows and the task): names, statuses, hatched and bar for each case above;
  Failed and Cancelled notes; no Retry button, Retry failed skips delete rows; Clear finished
  removes Cancelled rows; the quick delete for files only and a job for a folder or 101 files; a
  lost connection fails the row with its sentence; the pane opens the job's folder when it
  showed a folder inside the deleted item; the cut-source removal and the half-copy removal go
  through the engine and its rules.
- UI (`egui_kittest`): the folder line shows only when a real folder is selected (not a link to
  one, not in the local pane); Cancel on a delete row sends `CancelRow` and its tooltip; a Failed
  or Cancelled delete row has no button.
- Preview: 2.7b and 2.22 from fixtures, compared with the mockups.
- Real (`--ignored`), only on `cayhost-buondua` in `~/tmp/penssh-test-<random>`, not while another
  agent runs real tests:
  - the probe finds `rm`, `find`, `rm-v` (and says what `rm-one-fs` gave) and removed nothing;
  - a folder of 10 000 small files in 100 folders, made on the server with a script: deleted with
    rm, the count reaching the total; and the same tree deleted over SFTP (the engine forced to
    SFTP), with the time of each in the test output;
  - hostile names, with rm and over SFTP: `a'b`, `-rf`, `x; rm -rf ~`, `$(touch pwned)`,
    `` `id` ``, `a\`, `x\'; touch pwned; #`, `’; touch pwned; ’`, `*`, `--`, a name with a line
    break (SFTP), a non-ASCII name; each item and only it is gone, no `pwned` file anywhere in the
    test folder or home;
  - a link to a folder outside the test tree: after the delete, the link is gone and the folder
    it pointed to keeps its files;
  - Cancel of a delete of 10 000 files: the row ends Cancelled with a count, no `rm` process of
    the try's token is left (`ps`), part of the tree is left;
  - a delete of a file the user may not remove (a file in a folder made read-only): Failed with
    the item's path and "Permission denied", the rest deleted;
  - the safety rules against the real home folder: a Delete of `..`-built names and of the home
    folder through a link is refused and nothing is deleted.
- By hand (owner): delete a big folder in the remote pane and watch the row; Cancel it; close the
  window while one runs; pull the network cable while one runs and look at what is left.

### Questions for the owner

All seven answered as recommended (owner, 2026-12-15); `rm -rf` is kept (not `rm -r`).

1. Small deletes: files and links only, at most 100, stay a quick operation without a row /
   every remote delete is a row. Recommended: the quick operation (a row for one file is noise).
2. A cancelled delete row: stays as "Cancelled" with what was deleted, until Clear finished / goes
   at once like other job rows (the Log keeps the line). Recommended: stays, so the user sees the
   folder is half deleted.
3. Folders directly under `/`: refused / allowed. Recommended: refused (one confirmation only, and
   an SFTP client has no reason to delete `/var`).
4. `--one-file-system` where `rm` takes it: yes / no. Recommended: yes (a mounted disk inside a
   deleted folder is not emptied; the delete then fails on that folder with `rm`'s message).
5. Top-level names with a line break: deleted over SFTP in the same job / refused. Recommended:
   over SFTP (no shell sees them; refusing leaves the user no way to delete them).
6. The other two callers (cut sources, paste half copies) use the new engine: yes / no.
   Recommended: yes (same safety rules everywhere; a cut folder of 10 000 files would otherwise
   take minutes after its download).
7. The total from `find` before the delete (one more pass over the tree on the server, usually
   well under the time `rm` takes): yes / no total, hatched bar with the count. Recommended: yes.

### Steps

One after another: they share `jobs/`, the task and the test server.
1. Engine (penssh-coder, Opus): `crates/core/src/delete/` (safety rules, the script and its output,
   the SFTP delete), `RemoteFs` and `FakeFs` additions, the probe additions in
   `archive/remote.rs` and `archive/tools.rs`; unit tests. About 3.5 h.
2. Jobs and callers (penssh-coder, Opus): `JobRequest::Delete`, `RowIcon::Delete`,
   `RowState::Cancelled`, the row texts, `sftp/transfers/jobs/deleting.rs`, quick delete versus job
   in `operations.rs`, the pane refresh and the open of the job's folder, the lost connection, the
   two other callers on the engine (and `remote::delete` removed), `BusyCounts`, fixtures
   (`queue_2_22`); task unit tests; the real tests on `cayhost-buondua`. About 4 h.
3. App (penssh-coder, Sonnet): the folder line in the Delete dialog (2.7b), the trash row icon,
   the Cancelled state's colours, the Cancel tooltip, the 2.10 and 1.5 texts; previews 2.7b and
   2.22; UI tests. About 1.5 h plus review.
4. Docs (penssh-docs): the user guide (delete on the server, what Cancel and a lost connection
   leave, the refused folders), changelog. About 0.5 h.

## Milestone 17: The penssh command lives in PenSSH's data

Asked by the owner on 2026-12-15: package and put the command on PATH the way PenDevo does
(`E:\pendevo`, `crates/core/src/pendevo_command.rs`). Today the zip ships the command as
`cli\penssh.exe` next to the app (`scripts/package.ps1:108`-`:112`), Add to PATH puts that
`cli` folder on the user PATH (`user_path::cli_folder`,
`crates/core/src/other_programs/user_path.rs:58`), and the command finds the app as the
`penssh.exe` in the folder above `cli` (`app_exe_for`, `crates/cli/src/context.rs:85`). The zip
also holds README.md, CHANGELOG.md and `docs\guide\` (`scripts/package.ps1:114`-`:119`).

After this milestone:
- the zip holds only the three programs, flat, and the licence files;
- Add to PATH copies `penssh-cli.exe` as `penssh.exe`, and `penssh-askpass.exe` beside it, into
  `%LOCALAPPDATA%\penssh\cli\`, and puts that folder (never the app folder) on the user PATH, so
  the app `penssh.exe` and the command `penssh.exe` never meet on PATH;
- a small note next to the copy names the app, so `penssh open` and `penssh ssh` can start it;
- PenSSH makes the copy again at each start when it differs from the files next to the app;
- a PenSSH 0.1.0 `cli` folder that PenSSH put on PATH is swapped for the new folder at the first
  start.

Nothing about SSH, SFTP, the agent, access control or the generated ssh config changes for the
user. Left for later: an installer, an updater (planned in Milestone 19), winget or Scoop.

Needs M8 (packaging) and M11 (the command, Add to PATH). Changes screens 1.7e and 1.7f and adds
1.7g.

### Decisions

Points marked "owner, 2026-12-15" come from the owner's request; points marked "planner" are
proposals listed again under "Questions for the owner". After approval this milestone replaces
M8 "What the zip holds" (the file list), the `cli\` layout in M11's "The command is `penssh`, a
console program of its own" (the name and the reasons stay) and the folder of M11's "Add to
PATH". M11's other PATH rules (editing, records, `WM_SETTINGCHANGE`, errors) stay.

- **The zip** (owner, 2026-12-15): programs and licence files only, flat in one top folder.
  README, the changelog and the guide are read on GitHub. The licence files stay: MIT (PenSSH's
  own and e-sh's) asks that the notice goes with every copy, the SIL OFL asks that its text goes
  with the fonts in the exe, and the About dialog opens `THIRD-PARTY-NOTICES.html` next to
  `penssh.exe` (screen 1.4b covers it missing).
- **The copy folder is `%LOCALAPPDATA%\penssh\cli`** (planner): next to the generated ssh config
  (`paths::local_data_dir`, `crates/core/src/paths.rs:41`), local not roaming (programs must not
  roam to other PCs), and named `cli`, so the process walk, which takes a `penssh.exe` in a
  folder named `cli` for the command (`process::is_penssh_command`,
  `crates/core/src/other_programs/process.rs:101`), needs no change. It holds `penssh.exe` (the
  copy of `penssh-cli.exe`), `penssh-askpass.exe` and `penssh-app.txt`. Its ACL is inherited
  from `%LOCALAPPDATA%\penssh`.
- **The note `penssh-app.txt`** (planner, as PenDevo's `pendevo-app.txt`): one line, the full
  path of the app's `penssh.exe`, UTF-8 without BOM, then a line end. A path only, never a
  secret. Written atomically (`file_write::write_replacing`,
  `crates/core/src/file_write.rs:11`).
- **The last PenSSH started owns the command** (planner): user data is shared by every PenSSH
  folder of the user, so each start of a release PenSSH whose copy folder is on PATH makes the
  copy and the note match itself. A moved PenSSH needs no new PATH entry any more.
- **Debug builds never copy** (planner): a debug `penssh.exe` (`cfg!(debug_assertions)`, as for
  the test pipe suffix, `crates/core/src/pipe_names.rs:41`) shows the row as "Not available in
  this build" (1.7f) and checks, copies and changes nothing, so `cargo run` never replaces the
  user's command. A release build from source (`target\release`, `target\dist`) has
  `penssh-cli.exe` and `penssh-askpass.exe` next to `penssh.exe` and works like the zip.
- **`KnownHostsCommand` of the generated config names `<app folder>\penssh-cli.exe`** (planner):
  `penssh_command` (`crates/core/src/other_programs/mod.rs:138`) looks only for that file (not
  `cli\penssh.exe` any more), so plain `ssh` through the Include works without the command on
  PATH, and a leftover 0.1.0 `cli` folder is never named.
- **Migration from 0.1.0 is automatic** (planner): see "First start after 0.1.0".
- **No split of `user_path.rs` first**: it is 844 lines, of which 637 are code before its tests
  (`crates/core/src/other_programs/user_path.rs:638`), under the guide of about 800, and its
  tests (206 lines) are under the 300 that would move them to `tests.rs`. This milestone takes
  `cli_folder` out and adds one function. The new copy code goes in a file of its own.

### What the zip holds (replaces M8's list)

`dist\penssh-<version>-windows-x64.zip`, one top folder of the same name:

```
penssh-<version>-windows-x64\
  penssh.exe                     the app (GUI), dist build, no design-preview
  penssh-cli.exe                 the penssh command (console); Add to PATH copies it as penssh.exe
  penssh-askpass.exe             ssh's askpass helper for password profiles (console)
  LICENSE                        penssh's MIT licence
  LICENSES\e-sh-MIT.txt          e-sh's licence word for word
  LICENSES\Noto-fonts-OFL.txt    copy of crates\app\assets\fonts\OFL.txt
  THIRD-PARTY-NOTICES.html       every crate compiled into the programs, with its licence text
```

The `.sha256` file, the notices (cargo-about on `crates/app/Cargo.toml`, whose crates include
everything `penssh-cli` and `penssh-askpass` use) and "never in the zip" stay as M8 says.
Running `penssh-cli.exe` from the zip folder works too: it finds `penssh.exe` next to itself.

### Settings › Other programs, the PATH row (screens 1.7, 1.7c, 1.7f, 1.7g)

The row's look stays (file icon, "The penssh command on PATH", state, button at the right). Its
states (`PathRow`, `crates/core/src/other_programs/settings_rows.rs:35`):
- `Checking`: "Checking…", no button (as today).
- `NotOnPath`: the copy folder is not on the user PATH. "Not on PATH" (muted), "Add to PATH…".
- `OnPath`: the copy folder is on the user PATH. "On PATH" (green), "Remove from PATH". Also
  when the files next to the app are missing (then with the command line below).
- `NotAvailable(reason)`, muted, no button:
  - `DebugBuild`: "Not available in this build" (1.7f);
  - `Missing(file)`: "<file> is missing next to penssh.exe" (`penssh-cli.exe` first, then
    `penssh-askpass.exe`), when the copy folder is not on PATH;
  - `NoDataFolder`: "Not available: LOCALAPPDATA is not set".

Under the row, in this order: the row's red error (as M11), then the amber **command line**
(`RowsView::command_problem`; warning icon 12 px and text `#7A5200`, as the old-folder line but
without a button; screen 1.7g), then the old-folder line (M11). Texts of the command line:
- "<file> is missing next to penssh.exe, so the copy on PATH is old." (on PATH, a source file
  missing; the copy stays as it is);
- "The copy on PATH could not be updated: <reason>." (on PATH, the copy failed);
- "The penssh command could not be moved to PenSSH's data folder: <reason>." (the migration
  failed; the old-folder line shows under it).

`command_problem` is set by the start work and by every Check, and cleared when the next of them
finds nothing wrong. Unlike `RowsView::error` it is not cleared by other commands.

### Add the penssh command to PATH? (screen 1.7e)

Same dialog, title and buttons as M11 (`path_dialog`,
`crates/app/src/main_window/settings_programs.rs:504`). Texts:
- "PenSSH copies the penssh command into this folder and adds the folder to your user PATH
  (HKCU\Environment):"
- the code box: the copy folder, `C:\Users\dev\AppData\Local\penssh\cli` in fixtures
  (`RowsView::copy_folder`, today `cli_folder`, `settings_rows.rs:93`);
- the hint: "Terminals and programs started after this find the penssh command. PenSSH updates
  the copy each time it starts. Nothing else changes."
- the old-folder line (M11, `old_folder_line`, `settings_programs.rs:260`) now says "PATH still
  has the folder of an older PenSSH: <folder>", with "Remove old folder" as before.

Add to PATH (`RowsCommand::AddToPath`), on the rows' thread:
1. make the copy ("Making the copy" below); on failure the red line "PATH could not be changed:
   the penssh command could not be copied: <reason>." and PATH is not touched;
2. add the copy folder to the user PATH (`user_path::add_folder`, `user_path.rs:260`); on failure
   the copy is removed again (best effort) and the error is M11's;
3. record the copy folder in `settings.toml` (`record_folder`, `settings_rows.rs:420`) as M11
   does.

Remove from PATH (`RowsCommand::RemoveFromPath`, no confirmation): takes the copy folder out of
PATH (`user_path::remove_folder`, `user_path.rs:316`), then removes the copy ("Making the copy",
`remove`), and forgets the record. A copy that can be neither removed nor renamed gives "PATH
was changed, but the copy could not be removed: <reason>." under the row
(`RowAction::RemoveFromPath`); the PATH entry is gone all the same.

### Making the copy (core, new `crates/core/src/other_programs/command_copy.rs`)

Names: `COPY_FOLDER` `cli`, `SOURCE_COMMAND` `penssh-cli.exe`, `COPY_COMMAND` `penssh.exe`,
`ASKPASS` `penssh-askpass.exe`, `APP_NOTE` `penssh-app.txt`. The sources are the two files next
to the running `penssh.exe`.

`install(sources, folder, app_exe)`:
1. Create the folder when missing. Remove leftover `*.old` and `*.new` files in it (best effort:
   one still in use stays).
2. For each pair, askpass first, then the command: the copy is **current** when size and modified
   time equal the source's; when only the times differ the bytes are compared, and when they
   match the copy gets the source's time (best effort) and counts as current. So an unchanged
   start reads four file entries and no file.
3. Each pair that is not current is copied to `<name>.new` first. Then the old file is moved out
   of the way: removed, or, when that fails (a running `penssh ssh`, or ssh running the askpass
   helper), renamed to `<name>.old` (then `<name>.1.old` up to `<name>.99.old`); Windows allows
   renaming a running exe. Then `<name>.new` is renamed to `<name>`. If that rename fails the
   `.old` is renamed back and the step fails. Between the two renames `penssh` is missing for a
   moment; a terminal that starts it in that moment gets Windows' "not recognized" and can try
   again.
4. Write the note when its text differs (`write_replacing`).
5. Return `Unchanged`, `Copied` or `ReplacedInUse`, or the reason, in lower case, of the first
   failure (the system's text, or "<file> is missing next to penssh.exe").

`remove(folder)`: moves the two exes out of the way as above, deletes the note, the `.old` and
`.new` files it can, then the folder when it is empty. An `.old` left by a running copy goes at a
later start.

`read_app_note(command_exe) -> AppNote` (also used by the command): `Found(path)` when the note
next to `command_exe` has a first line that is an absolute path whose file name is `penssh.exe`
(any case), that is not `command_exe` itself (compared as `gate::is_same_program` compares,
`crates/core/src/other_programs/gate/processes.rs:164`) and that exists; `Gone(path)` when such a
path does not exist; `NoNote` otherwise (missing, unreadable, empty, relative, another file
name, itself).

### At each start (the rows' thread)

`SettingsRows::start` (`settings_rows.rs:245`) today checks nothing until Settings sends Check.
It now does the **start work** first, then waits for commands. Check (when Settings opens) does
step 2 again. A debug build does none of it.
1. Migration, below.
2. When the copy folder is on the user PATH: `install`. When a source file is missing, nothing is
   copied and `command_problem` says so; on failure `command_problem` says why. When the folder
   is not on PATH nothing is created or copied: only the `.old` and `.new` files left in the
   copy folder (a copy that ran during Remove from PATH) are deleted, and the folder with them
   when it ends up empty (`command_copy::clean_leftovers`).
3. The row states, the old folders and `old_copy_left`, as after Check today.
The work reads the PATH value once or twice and four file entries; it never waits on the UI.

### First start after 0.1.0 (migration)

0.1.0 recorded the `cli` folder it put on PATH in `settings.toml`
(`[other_programs] path_folders`, `settings::read_path_folders`,
`crates/core/src/settings.rs:350`). At start, when the recorded folders still on PATH
(`recorded_on_path`, `settings_rows.rs:440`) include any other than the copy folder, and both
source files are there:
1. `install` the copy; on failure stop here, with the migration text in `command_problem`; the
   old entries stay and the old-folder line offers "Remove old folder".
2. One PATH write (new `user_path::replace_folders(environment, add, remove)`, with the same
   re-read, three tries, length check and `WM_SETTINGCHANGE` as `change_path`,
   `user_path.rs:279`): the old folders out, the copy folder appended when it is not there. On
   failure the copy is removed again (best effort) when the copy folder was not on PATH before
   (a copy already on PATH stays), and `command_problem` has the migration text.
3. The records become exactly the copy folder; a record that cannot be saved gives
   `RECORD_FAILED_START` (`settings_rows.rs:62`) and the message in `command_problem`.

Only recorded folders count, never one guessed from its name (M11). The old `cli` folder's files
are left as they are; the guide says the folder can be deleted. Terminals that were already open
keep their old PATH until they are opened again.

### How the command finds the app (`crates/cli`)

`Places::from_environment` (`crates/cli/src/context.rs:56`) keeps `command_exe` (its own path)
and `askpass_exe` (next to itself); `app_exe` comes from a new lookup that replaces `app_exe_for`
(`context.rs:85`):
- own file name `penssh-cli.exe` (any case): `penssh.exe` in the same folder (the zip folder, or
  `target\<profile>`);
- any other name (the copy, `penssh.exe`): the note, `command_copy::read_app_note`. It never
  takes the `penssh.exe` next to itself, which is itself.

`Places::app_exe` becomes `AppLookup`: `Found(path)`, `Gone(path)`, `NoNote`. Only starting
PenSSH needs it (`running::ensure_running`, `crates/cli/src/running.rs:65`, which reads it at
`:83`; used by `penssh open` and by `penssh ssh` when PenSSH does not run); a running PenSSH is
reached through its pipe as before. When it is not `Found`, "starting PenSSH..." is not printed and the command ends with
exit 3 (as `NOT_STARTED`, `running.rs:17`) and:
- `Gone`: "penssh: PenSSH was not found at <path>. Ask the user to start PenSSH; it updates the
  penssh command."
- `NoNote`: "penssh: this penssh command does not know where PenSSH is. Ask the user to start
  PenSSH; it updates the penssh command."

`NO_ASKPASS` (`crates/cli/src/ssh.rs:87`) becomes "penssh-askpass.exe was not found next to the
penssh command, so password profiles cannot log in. Ask the user to start PenSSH; it updates the
penssh command." Everything else, `KnownHostsCommand` from `command_exe` (`ssh.rs:171`)
included, is unchanged. The `crates/cli/Cargo.toml` descriptions and comments and the comment at
`crates/cli/src/main.rs:1`-`:4` name `penssh-cli.exe` and the copy instead of `cli\penssh.exe`.

### Core API for the UI

Written in step 1 (`crates/core/src/other_programs/settings_rows.rs`, `command_copy.rs`):
- `PathRow::NotAvailable(PathUnavailable)` with `PathUnavailable::{DebugBuild, Missing(&'static
  str), NoDataFolder}`; `Missing` holds `command_copy::SOURCE_COMMAND` or `ASKPASS`.
- `RowsView::copy_folder: Option<PathBuf>` (was `cli_folder`) and
  `RowsView::command_problem: Option<String>`, the whole amber sentence.
- `RowsPlaces::command: Option<CommandPlaces>` (`app_exe`, `copy_folder: Option<PathBuf>`); None
  is a debug build. `CommandPlaces::from_environment()`.
- Texts as constants: `COPY_FAILED_START`, `REMOVE_COPY_FAILED_START`, `UPDATE_FAILED_START`,
  `MIGRATION_FAILED_START`, `source_missing_text(file)`; the red error of a failed Remove keeps
  `RowAction::RemoveFromPath`.
- For the command (step 2): `command_copy::read_app_note(command_exe) -> AppNote`
  (`Found(PathBuf)`, `Gone(PathBuf)`, `NoNote`), `command_copy::SOURCE_COMMAND`.

### PenSSH's own programs (access control)

`TrustedPrograms` (`crates/core/src/other_programs/gate/processes.rs:129`) holds one command and
one askpass today (`TrustedPrograms::new`, `:145`, given `penssh_command` at `mod.rs:240`). It
becomes lists: the commands `<app folder>\penssh-cli.exe` and `<copy folder>\penssh.exe`, the
helpers `penssh-askpass.exe` next to each. `penssh_ssh_of` and `watch_ssh`
(`crates/core/src/other_programs/gate/watch.rs:25`, `:166`) accept a starter from the command
list and an askpass from the helper list. `OtherProgramsSetup` (`mod.rs:44`) gets the copy
folder. A copy renamed to `.old` while its ssh ran is no longer recognised; that ssh already told
PenSSH about itself when it started.

### Package and check scripts

- `scripts/package.ps1`: copies `penssh.exe`, `penssh-cli.exe` and `penssh-askpass.exe` flat,
  `LICENSE`, `LICENSES\` with the OFL copy, and the notices; no `cli\`, README, changelog or
  `docs\guide\`. The checks that the three exes exist and are newer than the sources stay. Its
  comment block says so.
- `scripts/check-package.ps1`: the expected list is exactly the seven files above (no
  `docs\guide` walk). Smoke tests: `penssh-cli.exe --version` prints `penssh <version>` (exit 0);
  `penssh-askpass.exe` refuses the host key question as today; FileVersion, checksum, notices and
  licence texts as today. `-Launch` starts `penssh.exe` with `APPDATA` and `LOCALAPPDATA` set to
  new folders inside its work folder (a `ProcessStartInfo` with its own environment), so the
  start work never sees the user's records, copy or PATH entry and changes nothing of theirs.
- `.github/workflows/release.yml`: no change (it builds `-p penssh -p penssh-cli` and runs both
  scripts).

### Secrets

None of this handles a secret. The note and `settings.toml` hold paths only; nothing new goes on
a command line or in a variable. The limits of M11 ("Not a security boundary") still hold: a
program of the same user can replace the copy or edit the note, as it could replace
`cli\penssh.exe` before.

### Tests

Core unit tests (temp folders, `MemoryEnvironment` and a test `settings.toml`, never the user's
PATH or `%LOCALAPPDATA%`):
- `command_copy::install` into an empty folder: both copies equal their sources, the note names
  the app, `Copied`; again: nothing written (times unchanged), `Unchanged`.
- Same size, other time, same bytes: `Unchanged`, the copy gets the source's time. Same size,
  other bytes: copied again.
- A copy in use (a copy of `%SystemRoot%\System32\cmd.exe` placed as `penssh.exe` and kept
  running with an open stdin, ended by the test): renamed to `penssh.exe.old`, the new copy in
  place, `ReplacedInUse`; the next `install` after the process ended removes the `.old`.
- A missing source: the reason names it; nothing in the folder changes.
- `remove`: copy, helper, note and folder gone; a running copy is renamed and the folder stays.
- `read_app_note`: found; no note; empty; relative path; another file name; the note naming the
  copy itself (`NoNote`); a missing app (`Gone`).
- `user_path::replace_folders`: removes the old entries and appends the new one in one write,
  keeps the others as written; when the new one is already there it only removes.
- Rows (`settings_rows/tests.rs`): Add to PATH copies, adds and records; Add when the copy folder
  cannot be made (a file in its place) fails with the copy text and PATH unchanged; Remove from
  PATH removes entry, files and record; start work with the folder on PATH and an outdated copy
  refreshes it; with a source missing gives `OnPath` and the missing text; with the folder not on
  PATH creates nothing; migration of a recorded `D:\Old\PenSSH\cli` swaps it for the copy folder
  in one write and leaves `old_path_folders` empty; a failed PATH write in the migration leaves
  the old entry, removes the copy and sets the migration text; places of a debug build (no
  command places) give `NotAvailable(DebugBuild)` and write nothing.
- `penssh_command` finds only `penssh-cli.exe` next to the app (a folder with only
  `cli\penssh.exe` gives None).
- `TrustedPrograms`: an askpass and a starter from the copy folder fit; the same names in another
  folder do not.

CLI tests:
- Lookup: `penssh-cli.exe` gives its sibling; `penssh.exe` with a note gives the note's app;
  without a note `NoNote`; a note naming a missing file `Gone`.
- `penssh open` and `penssh ssh` with `Gone` and `NoNote`: exit 3, the texts above, no
  "starting PenSSH..." and no start (`test_support`).
- `crates/cli/tests/cli.rs:251` (today a fake `package\cli`): the real `penssh-cli.exe` copied as
  `penssh.exe` into `<test folder>\local\penssh\cli` with a note naming a missing `penssh.exe`;
  `penssh ssh db` ends with exit 3 and the `Gone` text. `test_support.rs:281`-`:299` fake the copy
  folder instead of `cli`.

UI tests (fixed rows): `NotAvailable(Missing)` and `NotAvailable(DebugBuild)` have no button;
1.7g's state has Remove from PATH, which sends `RemoveFromPath`.

Preview: 1.7e, 1.7f and 1.7g from fixtures (`MainWindow::show_settings_screen`,
`crates/app/src/main_window/settings.rs:388`), compared with the mockups.

Packaging: `scripts/package.ps1` and `scripts/check-package.ps1 -Launch` on a dist build pass.

No real-server tests: nothing here talks to a server.

By hand (owner): with a 0.1.0 zip whose `cli` folder is on PATH, unpack the new zip elsewhere
and start it: Settings says On PATH, a new terminal's `penssh --version` gives the new version,
`where penssh` names `%LOCALAPPDATA%\penssh\cli\penssh.exe`; close PenSSH and run `penssh open`;
keep a `penssh ssh` session open, start a newer build and see the copy replaced and the `.old`
gone after the next start.

### Questions for the owner

The owner chose the recommended option of all six on 2026-12-15.

1. Copy folder: `%LOCALAPPDATA%\penssh\cli` / `%LOCALAPPDATA%\penssh\bin` (then
   `is_penssh_command` must learn the path) / `%LOCALAPPDATA%\Programs\penssh`. Recommended: the
   first.
2. How the copy finds the app: a note next to the copy (PenDevo's way) / a value in
   `HKCU\Software\penssh` / no lookup (the command only talks to a running PenSSH and never
   starts it). Recommended: the note.
3. 0.1.0 users: swap the recorded `cli` entry for the new folder at the first start, without a
   question / show Not on PATH with the old-folder line and let them add it again. Recommended:
   the swap (they already chose to have `penssh` on PATH, and the old folder would run an old
   command or none).
4. Two PenSSH folders of one user: the last one started owns the command / only the one that
   added it (another folder does not rewrite the note). Recommended: the last one started.
5. A release build from source: works like the zip / "Not available" as today. Recommended: like
   the zip (debug builds stay "Not available").
6. Licence files in the zip: keep them / drop them. Recommended: keep (MIT and the OFL require
   it; About opens the notices).

### Steps

One after another: steps 1 to 4 share the build and the `crates/cli` tests.
1. Core (penssh-coder, Opus): `command_copy.rs`, `user_path::replace_folders` with `cli_folder`
   taken out, the `RowsPlaces`, `RowsView` and `PathRow` changes, Add and Remove with the copy,
   the start work and migration in `settings_rows.rs`, `penssh_command`, the `TrustedPrograms`
   lists and the copy folder in `OtherProgramsSetup`; the core tests above. About 3.5 h.
2. Command (penssh-coder, Opus): the app lookup through the note, `AppLookup` in `Places`, the
   exit 3 texts, `NO_ASKPASS`, Cargo descriptions and comments, `test_support` and `cli.rs`; the
   CLI tests. About 1.5 h.
3. Settings UI (penssh-coder, Sonnet): `path_state` for the new states, 1.7e texts and folder,
   the old-folder text, the amber command line (1.7g), fixtures for 1.7e, 1.7f and 1.7g, previews
   and UI tests. About 1.5 h.
4. Package (penssh-coder, Sonnet): `scripts/package.ps1`, `scripts/check-package.ps1` with the
   isolated `-Launch`; the dry run of `docs/release.md`. About 1 h.
5. Docs (penssh-docs): README (Install: what the zip holds, the guide on GitHub, upgrading,
   `%LOCALAPPDATA%\penssh\cli` in the data list, Remove from PATH before deleting the folder),
   `docs/guide/other-programs.md` ("The penssh command on PATH", "Password profiles", the limits
   line), `docs/release.md` (the zip), CHANGELOG (the next version's section), and the brief's
   "shipped as `cli\penssh.exe`" line. About 1 h.

## Milestone 18: One terminal setting

Owner, 2026-12-16: a profile no longer chooses its terminal; every terminal PenSSH opens uses the
default terminal of Settings. Why: profiles saved the default of the day as their own choice
(New profile, Import, Save in Edit profile), so changing Settings did nothing for them, and the
terminals differ little for `ssh` (on Windows 11 all of them show inside Windows Terminal; only
what is left after `ssh` exits differs).

### Behaviour

- Edit profile and New profile (screens 1.2, 1.2b, 1.2c) lose the Terminal drop-down; Remote
  folder takes the whole row.
- Terminal on a profile or a config host, and both terminal buttons of the SFTP window, use the
  Settings default (`MainWindow::default_terminal`).
- Settings, Default terminal: the hint becomes "Every terminal PenSSH opens uses it."
- `TerminalError::NotFound` says "Pick another terminal in Settings." for every terminal; its
  `side` and `TerminalCommand::side` go if nothing else needs them.
- `profiles.toml`: `terminal` is no longer read or written. An old file that has it still loads
  (unknown fields are ignored, M4); the field goes at the next save. The example in M4 loses the
  line.
- Import from `~/.ssh/config` sets no terminal.

### Core

- `Profile::terminal`, `ProfileFields::terminal` go; `ProfileFields::new_profile()` and
  `profiles::import(host, id, others)` lose their terminal parameter. Fixtures and test profiles
  follow.

### Tests

- An old `profiles.toml` with `terminal = "pwsh"` loads, and a save writes no `terminal`.
- Terminal on a profile opens the Settings default; changing Settings changes the next terminal of
  an existing profile.
- The profile dialog has no Terminal field (UI test by label).
- The not-found error text names Settings for a profile terminal.

### Steps

1. Code (penssh-coder, Sonnet): core, app, fixtures, previews and tests above. About 30-40 min.
2. Docs (main): README and `docs/guide/` lines that name the profile's terminal; CHANGELOG.

## Right-click menu of a profile row (owner, 2026-12-17)

Screen 1.1j. Right-click anywhere on a row of the Profiles card of the Hosts page, its buttons
included, selects the row and opens a menu at the pointer (the SFTP panes' menu look, 220 wide).
The rows of the "From ~/.ssh/config" card get no menu (owner decision). A right-click while
a dialog is open does nothing; a right-click on another row while the menu is open moves it.

### Lines

In this order, with a separator after each group (Open, Edit and Duplicate, Move, Copy, Delete):

1. **Open terminal**: as the row's Terminal button (`profile_terminal`; a key profile without a
   key file opens Edit profile instead).
2. **Open SFTP**: as the row's SFTP button (`profile_sftp`, shared with the button; the same
   key-less rule). Since 0.5.1 a double-click on a row opens nothing, so this is the second way in.
3. **Edit…**: as the row's Edit button.
4. **Duplicate**: opens the New profile dialog (not Edit profile: nothing exists yet) filled with
   a copy of the profile: every field the same, the name `<name> copy`, or `<name> copy (2)`,
   `(3)` when taken (`ProfileFields::duplicate_of`, which uses `profiles::unique_name`). Nothing
   is saved until Save, so Cancel leaves no copy. A saved password or key passphrase is not
   copied (secrets stay with the original); the key file path is.
5. **Move up** / **Move down**, their own group after Duplicate (owner, 2026-12-17, instead of drag
   and drop): move the profile one place in the saved order of `profiles.toml`, which is the order
   the Profiles card shows, and save at once (`ProfileStore::move_profile(id, offset)`, the
   store's atomic write; a failed write leaves the order as it was and shows the banner "The
   profile was not moved."). The moved row stays selected. Move up is off on the first profile,
   Move down on the last. While the host search has text both are off, with the tooltip "Clear the
   search to move profiles: it shows only some of them.", because the list shown is filtered.
   The generated ssh config is written again by the usual change check (aliases of equal names
   follow file order). No icons.
6. **Copy ssh command**: puts `ssh <alias>` on the clipboard, where the alias is the Host name
   of the profile's block in the generated ssh config (M11, "Host names"), from
   `other_programs::generated_config::config_alias`. The generated config is always written
   (there is no switch), so the line is on unless the profile has no block: a key profile without
   a key file and a profile whose host, user, ProxyJump or key file ssh would not read safely
   (the same check `config_text` makes, the key file path with a quote or control character
   included).
   Then the line is shown off with the tooltip from `config_alias`'s error text ("Not in
   PenSSH's ssh config: ..."). It copies nothing when a click arrives for such a profile.
7. **Copy address**: puts the row's address text on the clipboard: `user@host`, `host` without a
   user, with `:port` only when the port is not 22 (`Profile::address`, the text of the row).
8. **Delete…**, after a separator, red with the trash icon: opens the Delete profile
   confirmation of screen 1.2c (Cancel is the default). Without Edit profile under it, Cancel
   (and Escape) closes the dialog (`ProfileDialog::delete_only`); Delete removes the profile as
   it does from Edit profile.

Icons: terminal, folder, copy (Duplicate), trash. Edit…, Copy ssh command and Copy address have no
icon.

### Core API for the UI

- `generated_config::config_alias(profiles, id) -> Result<String, &'static str>`: the alias, or the
  tooltip text (`NOT_IN_CONFIG_NO_KEY`, `NOT_IN_CONFIG_UNSAFE`) when the config has no block for
  the profile.
- `ProfileFields::duplicate_of(profile, others) -> ProfileFields`.
- `ProfileStore::move_profile(id, offset: isize) -> Result<bool, StoreError>`: Ok(true) when the
  order changed and was saved, Ok(false) at an end or for an unknown id.

### Tests

- Core: `move_profile` (up, down, at the ends, unknown id, saved order read back, failed write
  keeps the order); `config_alias` for the examples of "Host names" (clash suffix) and the two reasons;
  `duplicate_of` with a taken name.
- UI (`ui_tests/profile_menu.rs`): the right-click opens the lines in order and selects the row;
  a right-click on a button opens it too; the config card has none; each line does its thing
  (terminal request, SFTP action, Edit profile, New profile with the copy and nothing saved, the
  two clipboard texts, Delete… asks and Cancel closes it, Delete removes); Copy ssh command is
  off for a profile without a key.

## Milestone 19: PenSSH updates itself

Asked by the owner on 2026-12-23: PenSSH downloads the new release zip, checks it, replaces its
own files and restarts; no code signing, the check is against GitHub's release metadata; it looks
for updates every day.

After this milestone:
- PenSSH asks GitHub once a day whether a newer release exists and shows a banner when one does;
  Help > Check for updates… asks at once;
- Download gets the zip, checks its size and SHA-256 and keeps it in memory;
- Restart now replaces the files next to `penssh.exe`, starts the new version and watches it. If
  the new version does not start, the old files go back and the old version starts again.

Left out: release channels, delta updates, a background service, an installer, opening the SFTP
windows again after the restart. The first version with the updater must be installed by hand
(README, upgrade): the versions before it cannot update themselves.

**Trust limit**: whoever can publish or change a release in `pencodio/penssh` on GitHub decides
what every updating PenSSH runs; the SHA-256 check only catches a damaged, cut or swapped download.

Needs M8 (packaging) and M17 (the flat zip, the copy of the command). Learned from PenDevo's
updater: the swap by renaming, the watch by the old version, the release rules. Not taken: its
manifest file (GitHub gives size and digest), its list of things to start again, its launch
counting. Adds screens 1.1k to 1.1n, 1.5c, 1.5d and 1.12 to 1.12e.

### Decisions

- **Two clicks, Download then Restart now**: a download can take minutes, and PenSSH must not
  close by itself while the user works.
- **WinHTTP through `windows-sys`** (already used, 0.61; add the features `Win32_Networking` and
  `Win32_Networking_WinHttp`), not `ureq`. WinHTTP adds no crate and no licence, uses Windows'
  certificate store and TLS updates, and follows the system proxy including PAC and automatic
  detection. `ureq` 3.5.2 would need less `unsafe`, but brings rustls and its root certificates,
  and reads only a fixed proxy (`ProxyServer`) from the registry. All WinHTTP calls sit in one
  file.
- **SHA-256 with `sha2` 0.11**, already in `Cargo.lock` through russh; it becomes a direct
  dependency of `penssh-core`.
- **The zip stays in memory** (about 10 MB) until the restart. No file waits on disk between the
  check and the install, and nothing has to be cleaned up.
- **The old version watches the new one.** It needs nothing new from later releases: the control
  pipe's `Status` answer already has the version and process id
  (`crates/core/src/other_programs/control/messages.rs:118`).
- **The daily check has a switch**, in the Updates dialog and not in Settings: the Settings
  dialog already fills the smallest window (screen 1.7).
- **Not available** in a debug build (`cfg!(debug_assertions)`, as
  `CommandPlaces::from_environment`, `crates/core/src/other_programs/settings_rows.rs:208`), and
  in a PenSSH without `THIRD-PARTY-NOTICES.html` next to it: only the zip has that file, so a
  release build from source never replaces itself.

### The check (core, new `crates/core/src/update/`)

One thread of its own, "penssh-update", does every check, download and install; the UI sends
commands and reads a snapshot. PenSSH does not wait for it when it quits, except during an
install.

When: a check is due when the daily check is on, the last good check is 24 hours old or more (or
there is none), and the last try is at least 1 hour old. The thread looks 10 s after the start and
then at least once an hour, by the clock on the wall, so a PC that slept is handled. A saved time
in the future counts as "never". Check for updates… and Check now ignore these times.

Request: `GET https://api.github.com/repos/pencodio/penssh/releases/latest` with
`Accept: application/vnd.github+json` and `User-Agent: PenSSH`, no cookies, no token. GitHub sees
the PC's internet address, as with any web request; PenSSH sends no version, user, machine or
profile data.

The answer is used only when all of this holds:
- `draft` and `prerelease` are false; `tag_name` is `v` and three plain numbers;
- the version is higher than the running one, compared number by number (0.10.0 is higher than
  0.9.0). The same or a lower version means "nothing newer"; PenSSH never goes back to a lower one;
- exactly one asset is named `penssh-<version>-windows-x64.zip`, its `browser_download_url` is
  exactly `https://github.com/pencodio/penssh/releases/download/v<version>/<name>`, its `size` is
  1 byte to 64 MiB, and its `digest` is `sha256:` and 64 hex digits. **No digest means no
  install.**

State: `%LOCALAPPDATA%\penssh\update\check.json`, written with `file_write::write_replacing`
(`crates/core/src/file_write.rs:11`): `last_ok`, `last_try` (Unix seconds), `newest` (the version
last found, so the banner shows at start without a request) and `hidden` (the version whose banner
the user closed). A file that is missing or cannot be read means "never checked". The switch is
`[updates] daily_check` in `settings.toml`, default true, saved with
`settings::save_daily_check`, like `save_path_folders`, not through `SettingsChange`. A
`settings.toml` that is there but cannot be read counts as switched off, so PenSSH never contacts
GitHub for a user who may have switched the check off.

A daily check that fails stays quiet and is tried again after an hour. A check the user asked for
shows the reason (1.12e, title "Could not check for updates."):
- no connection: "GitHub could not be reached: <reason>. Check the internet connection and try
  again."
- HTTP 403 or 429: "GitHub limits how often this internet address may ask. Try again in an hour."
- another status: "GitHub answered with HTTP <status>. Try again later."
- an unusable answer: "GitHub's answer could not be read."
- a newer release that breaks a rule above: "PenSSH <version> is out, but it cannot be installed
  from here: <reason>." with Release page. No digest gives the reason "GitHub gives no SHA-256 for
  its zip".

### HTTP rules (`update/http.rs`)

- HTTPS only, TLS 1.2 or newer, certificate errors are never ignored.
- WinHTTP's own redirects are off; PenSSH follows them itself. The API request follows none. The
  download starts at `github.com` and follows at most 3, each to an `https` address on
  `github.com` or a host that ends in `.githubusercontent.com` (today
  `release-assets.githubusercontent.com`). Anything else ends with "The download was sent to an
  unexpected address."
- System proxy: `WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY`. A proxy that asks for a password fails with
  the HTTP status.
- Limits: the API answer 1 MiB; the download exactly the asset's `size`, stopped at the first
  byte too many. Timeouts: 10 s to resolve, connect and send, 30 s without data.
- Cancel is looked at between reads. The dialog reacts at once, and the thread drops the
  connection at the next read or timeout.

### Download and verify

Download (1.12b) asks GitHub again first, so size and digest are current. If a newer version
came out meanwhile, that one is downloaded and named. Then: the zip into memory, its size, its
SHA-256, and a full read of the zip (names, sizes, CRC).

The zip must hold these seven files in its one top folder `penssh-<version>-windows-x64/`, each
once: `penssh.exe`, `penssh-cli.exe`, `penssh-askpass.exe`, `LICENSE`, `LICENSES/e-sh-MIT.txt`,
`LICENSES/Noto-fonts-OFL.txt`, `THIRD-PARTY-NOTICES.html`. PenSSH looks these names up and never
builds a path from a name in the zip. Other entries are ignored. The seven files together may
unpack to 256 MiB at most, counted while reading.

Errors (1.12e, title "PenSSH <version> was not installed."):
- "The download does not match the SHA-256 that GitHub gives for it, so it was thrown away."
- "The download was cut off." / "The download is larger than GitHub says."
- "The zip has no <name>." / "The zip cannot be read: <reason>." / "The zip unpacks to too much
  data."

### Replacing the files (`update/swap.rs`)

Restart now does this on the update thread, while PenSSH still runs, so a failure closes nothing:
1. Checks: the exe is named `penssh.exe`; this PenSSH answers on its own control pipe
   (`ask_blocking`, `crates/core/src/other_programs/control.rs:612`) with its own process id, since
   without that the new version could not be watched; a probe file can be made in the folder.
2. Each new file is written next to the old one as `<name>.new` and flushed to disk.
3. An `<name>.old` or `<name>.bad` left by an earlier update is deleted. If one is still in use, the
   update stops.
4. `%LOCALAPPDATA%\penssh\update\pending.json` is written: `from`, `to`, `app_dir`, `watcher_pid`
   (this process) and `failed` (none yet).
5. Per file, `<name>` is renamed to `<name>.old` and `<name>.new` to `<name>`. Windows allows this
   for a running exe, so a running `penssh-cli.exe` or `penssh-askpass.exe` is no obstacle and
   keeps running from its `.old` file. **`penssh.exe` goes last**, so a new `penssh.exe` means
   everything is in place. A rename refused because the file is open (error 5, 32 or 33, an
   antivirus for example) is tried 5 times, 100 ms apart.

When any step fails, the files already moved go back, the `.new` files and `pending.json` are
deleted, and PenSSH runs on:
- "PenSSH cannot write to its own folder, <folder>: <reason>. Move the folder to a place you can
  write to, or unpack the new version by hand." PenSSH never asks for administrator rights.
- "<name>.old (or .bad) from an earlier update is still in use. Close the terminals that
  use penssh and try again."
- "PenSSH runs as <file name>, not as penssh.exe, so it cannot replace itself."
- "PenSSH's control pipe does not answer. Quit PenSSH, start it again and try again."
- "Could not replace <name>: <reason>."
- "The update of the PenSSH in <folder> is not finished. Start that PenSSH once, then try again."
  There is one `pending.json` for all folders: a note for another folder that still has a
  `penssh.exe` or `penssh.exe.old` is not written over, unless it only waits for the clean-up.
- "<path of pending.json> cannot be read: <reason>. Delete that file, then try again." Only a
  missing note means that no update is under way.
- "An earlier update is not undone yet. Could not put <name> back: <reason>. Rename <name>.old to
  <name> by hand." When `from` of the note is the running version, its files go back before the
  `.old` files are deleted, and the update is refused when one cannot.
- "Another PenSSH is still working on these files. Try again in a minute."
- "The files are already replaced. Quit PenSSH and start it again."

While the files are replaced (about a second) closing the main window is ignored, and so is opening an
SFTP window, until PenSSH has closed: the restart would close it without asking. `penssh open` and the
control pipe open no SFTP window; `Open` only brings the main window to the front and is answered
`opened` as always.

The copy of the command in `%LOCALAPPDATA%\penssh\cli` needs nothing here: the new version makes
it again at its start (`command_copy::install`,
`crates/core/src/other_programs/command_copy.rs:112`), and after an undo the old version does.

### Restart and watch (`update/restart.rs`)

After the replacement the app closes as `quit_now` does (`crates/app/src/app.rs:378`): layouts
saved, transfers paused, copies of edited files removed. `on_exit` stops the engine and then wipes
the unlocked keys and the kept passwords and ends the grants, all by name and not by what is
dropped when: this process lives on for the watch. `main()` then does the rest
after `eframe::run_native` returned (`crates/app/src/main.rs:79`), when the engine and its pipes
are gone:
0. Take the per-user start mutex (`pipe_names::start_mutex`, at most 20 s; without it the update
   goes on) and hold it until the watch and the undo are over. A `penssh ssh` or `penssh open` in
   the gap then waits for this start and makes no second one.
1. Wait until the control pipe is free (at most 10 s): a new PenSSH that finds the pipe answering
   only brings the old one to the front and ends (`front_running_penssh`, `main.rs:95`).
2. Start the new `penssh.exe` on its own (the flags of `start_app`, `crates/cli/src/main.rs:56`;
   that code moves to core and both use it).
3. Ask the control pipe for `Status` every 250 ms. The new version **has started** when `version`
   is `to`, and the same process id still answers 3 s later. Who started it does not matter: a
   `penssh open` may have been quicker.
4. It **has not started** when Windows cannot start it, when the started process ended and no
   PenSSH answers within 10 s after that, or when 120 s pass (an antivirus may read a new exe
   slowly).

The started process may also end with exit code 0 while a PenSSH of another version answers: it found
that one running and only brought it to the front. That is no failed start: the watch ends, the new
files stay, and the next start of the new version says that it was updated and cleans up. Another
exit code, or 0 with nobody answering, is a failure as above.

Started: the old process ends. Not started: the old process ends the process it started, writes
the reason to `failed` in `pending.json`, puts every `.old` file back (`penssh.exe` first; a new
file that cannot be deleted is renamed to `<name>.bad`), starts `penssh.exe` again and ends.
Reasons: "PenSSH <to> ended with exit code <code>.", "PenSSH <to> did not finish starting in 120
seconds.", "Windows could not start PenSSH <to>: <reason>."

When the new `penssh.exe` cannot be moved away, the undo stops there and all seven files stay new:
the two versions are never mixed. If that version starts later after all, it counts as updated.
The same holds when `penssh.exe.old` is gone: "penssh.exe.old is missing, so the old files were not
put back. Unpack a release by hand."
Replacing, undoing, repairing at a start and cleaning up hold one named mutex, because the old and
the new PenSSH are two processes: `Global\penssh-update-<user>`, with the test pipe suffix. Each
waits at most 30 s. When the time is up nothing is touched and the note stays: the replacement and
the undo say so, a start looks again the next time. A mutex left by a process that died is taken
over, because the files and the note say what is left to do.

The undo starts only after the process that was started has ended. If it cannot be ended within
10 s, no file goes back. When a file could not go back, the old process has no window left, so it
shows the reason and the sentences in a Windows message box before it ends. It starts `penssh.exe`
again before that, unless that is still the new one: it would fail again, and while it runs the
user cannot rename the files by hand.

### At each start (power loss, clean-up)

After the check for a running PenSSH and before the window, PenSSH reads `pending.json`. Without
one, or when `app_dir` is another folder, nothing happens. Otherwise:
- **own version is `to`**: updated. Banner 1.1m. A thread waits until `watcher_pid` has ended
  (`ProcessExit`, `crates/core/src/other_programs/process_exit.rs:27`), then deletes the `.old`,
  `.new` and `.bad` files of the seven names, and last `pending.json`. A file still in use keeps
  `pending.json` for the next start, marked so that the banner does not show again. The `.old`
  files stay until the watch ended, because an undo needs them. This holds only while the undo has
  not taken the new `penssh.exe` away: a new version that waited for the mutex during the undo finds
  its own file as `penssh.exe.bad`. It then shows and changes nothing, and the note stays for the next
  start of the old version. After an undo that stopped with the new `penssh.exe` in place, it is
  updated.
- **own version is `from`, with `failed`**: undone. `.old` files that are still there go back.
  Banner 1.1n; `hidden` becomes `to`; the same clean-up.
- **own version is `from`, without `failed`**: the PC went off during the replacement. The `.old`
  files go back, then the clean-up. Banner like 1.1n: "The update to PenSSH <to> was interrupted.
  PenSSH <from> is still installed."
- **another version**: the user unpacked one by hand. Only the clean-up.

Two rare cases need the user, and the guide says how to fix them. If the power fails in the moment
between the two renames of `penssh.exe` (or of an undo while the new version still runs), there is
only `penssh.exe.old`: rename it back. If it
fails after the replacement and the new version also cannot start, no old process is left to undo
it: unpack a release by hand.

### Restart safety

Nothing is downloaded, replaced or restarted without a click. Restart now with SFTP windows open
asks first, with the counts of the quit dialogs (`PensshApp::ask_before_quitting`,
`crates/app/src/app.rs:350`): 1.5c with work left, 1.5d without. With none open, the click is
enough. Cancel keeps the download.

What the restart does to:
- **transfers**: as Quit: they pause, and the note 1.1h offers them after the restart. Compress,
  extract, copy, move and delete jobs stop;
- **files open for editing**: as Quit: counted in 1.5c; their copies are deleted, and later saves
  are not uploaded;
- **unlocked keys**: wiped, never handed to the new process; the user unlocks them again;
- **terminals and programs**: connected `ssh` sessions go on. An `ssh` that still needs the agent
  or a password fails and must be run again. Grants "until PenSSH closes" end, and waiting access
  requests are dropped;
- **SFTP windows**: closed, not opened again.

A new version must read the data files of the one before it, and must not write them in a way the
one before cannot read: an undo gives them back to the old version.

### Screens

- **Help menu** (1.1l): "Check for updates…" opens Updates and checks at once, then "About PenSSH".
- **Banners on Hosts**, under the existing ones (`crates/app/src/main_window/hosts.rs:182`-`:206`),
  one at a time:
  - 1.1k "PenSSH <version> is available. You have <own>." with Update…, which opens 1.12b. Once
    downloaded: "PenSSH <version> is ready to install." with Restart…, which opens 1.12d. The x
    hides the banner for this version for good; the Help menu still offers it.
  - 1.1m "PenSSH was updated to <version>." with What's new.
  - 1.1n "PenSSH <to> did not start. PenSSH <from> is back. <reason>" with Release page.
  Files that could not go back are named in 1.1m or 1.1n. At a later start, when neither shows,
  they have a red banner of their own (1.1o) above the available or ready one: "An earlier update
  needs your help. <sentences>". Its x hides it until the next start.
- **Updates dialog**: "You have PenSSH <own>.", the state, and the check box "Check for updates
  once a day", which saves at once.
  - checking: a spinner and "Checking for updates…", button Close;
  - 1.12 nothing newer: "This is the newest version. Last checked <date and time>."; Check now,
    Close (default);
  - 1.12b newer: version, size, "What's new on GitHub"; Later, Download (default);
  - 1.12c downloading: the bytes and a bar; Cancel, Hide (default). Then "Checking the download…";
  - 1.12d ready: Later, Restart now (default). While installing both are off and Restart now reads
    "Installing…";
  - 1.12e failed: Release page, Close, Try again (default). A failed install is tried again with
    the zip in memory, a failed download from the start;
  - not available: "Updates are not available in this build." or "This PenSSH was not installed
    from the release zip, so it cannot update itself."; no check box, no daily check, only Close.
- When the kind of state changes by itself while the dialog is open (not by the user's own press),
  Enter and the buttons at the bottom do nothing for half a second: a press meant for Hide or Close
  must not land on the Restart now or Download that took its place.
- Escape does what Close, Later or Hide does. A download goes on while the dialog is closed; when
  it ends the banner changes and no dialog opens by itself.
- The links open `https://github.com/pencodio/penssh/releases/tag/v<version>`, built from the
  checked version and never taken from the answer, with `local::open_url`
  (`crates/core/src/local.rs:543`).
- Sizes use `format_size` (`crates/core/src/transfer/queue/view.rs:285`); counts of 1,000 and more
  in 1.5c have the comma (`group_thousands`, `view.rs:217`).

### Rules for every later release

An installed PenSSH updates with its own old code, so each release must keep to these rules. They
go into `docs/release.md`; `scripts/check-package.ps1` already checks the zip's file list:
1. The repository stays `pencodio/penssh`, public. Tags are `v` and three numbers. Releases for
   users are published as the latest.
2. The zip keeps its name, its top folder and the seven files. A new version must run without any
   other file, because an old updater does not copy it.
3. The control pipe keeps its name and answers `Status` with `version` and `pid`.
4. The new version reads `pending.json` as written here and cleans up.

### Core API for the UI

- `penssh_core::VERSION`, used where the app, the command and the control pipe use
  `CARGO_PKG_VERSION` today (`crates/app/src/main_window/menus.rs:109`,
  `crates/cli/src/commands.rs:43`, `crates/core/src/other_programs/mod.rs:300`).
- From step 3, in `update::updater`, for the UI:
  - `look_at_start()` runs `at_start`; `main()` calls it before the window and gives the result to
    `Updater::start(found, notify)`, which also starts the clean-up. The handle is
    `MainWindow::updates`;
  - `Updater::view() -> UpdateView`: `own`, `state`, `newest`, `last_check`, `daily_check`,
    `daily_check_error` (the switch could not be saved), `banner` and `stuck` (sentences for the
    banner about the last update, or for 1.1o when another banner or none shows);
  - `UpdateState`: `NotAvailable(ThisBuild | NotFromZip)`, `Idle` (nothing checked since the start:
    send `Check`), `Checking`, `NothingNewer`, `Newer { version, size }`, `Downloading { version,
    received, size }`, `Verifying`, `Ready`, `Installing`, `Installed(RestartPlan)` and
    `Failed(UpdateFailure)` with `title()`, `reason`, `retry()` (the command of Try again) and
    `version` (for Release page);
  - `UpdateBanner`, one at a time: `Ready`, then `LastUpdate(StartBanner)`, then `Available`.
    `HideBanner` hides the one that shows;
  - `Updater::send(UpdateCommand)`: `Check`, `Download`, `Cancel`, `Install`, `SetDaily(bool)`,
    `HideBanner`, `HideStuck` (the x of 1.1o). It never waits, the view changes at once, and a
    command that does not fit the state does nothing. `Check` with a zip in memory shows `Ready`
    again and asks nothing; there is no daily check then either;
  - `Updater::fixed(view)` for fixtures and tests starts no thread and no request, and `sent()`
    lists its commands.
- From step 3, in the app: Restart now sets `MainWindow::restart.clicked`, it does not send
  `Install`. The app then sends it, or sets `restart.question` to the SFTP windows (`OpenWork::Busy`
  for 1.5c, `OpenWork::Idle` for 1.5d). Restart in that dialog sets `restart.confirmed`; Cancel sets
  `restart.question` to None. The app ignores closing while installing, and closes and hands the
  plan to `main()` when the state is `Installed`.
- `main()` calls `update::restart::run(&plan)` after the window is gone and shows the sentences it
  returns in a message box.
- From step 1, for the update thread:
  - `update::release::Version` (`parse`, `own`, ordered, prints as "0.7.0") and `Release`
    (`version`, `zip_url`, `size`, `sha256`). Only `release::judge` makes a `Release`, so one that
    exists passed every rule;
  - `update::http::Client::new()`, `update::check(&client, own, watch)` giving
    `LatestRelease::NothingNewer` or `Newer(Release)`, and `client.download(&release, watch)`
    giving the zip with its size checked, not its SHA-256. `watch` gets the bytes received so far
    and returns `ControlFlow::Break(())` to cancel, which ends in `HttpError::Cancelled`. A client
    stays on the thread that made it;
  - `CheckError` and `HttpError` print the texts of 1.12e;
  - `update::state::CheckState` (`read`, `write`, `is_due`, `banner_version`) with
    `paths::update_check_file()`;
  - `settings::read_daily_check(path)` and `settings::save_daily_check(path, on)`.
- From step 2, for the update thread and `main()`:
  - `UpdatePlaces::from_environment()`: the running exe, `pending.json`, `check.json` and the name
    of the mutex; None in a debug build;
  - `update::verify::verify(&release, bytes)` giving a `VerifiedZip`, which nothing else makes;
  - `update::swap::replace(&places, &zip, own, own_pipe_answers)` giving the `Pending` that was
    written, for the restart plan. `own_pipe_answers` asks the control pipe and is true when this
    process id answered; it is called before anything is written;
  - the undo is private to `update::restart`;
  - `update::pending::at_start(&places, own)` giving `banner` (`Updated`, `Undone`,
    `Interrupted`), `stuck` (files that could not be put back) and `clean_up`. Call it before the
    copy of the command is made. `clean_up.run()` waits for nothing: wait for
    `clean_up.watcher_pid()` first;
  - `VerifyError`, `SwapError` and `StuckFile` print the texts of 1.12e. `pending.json` also has
    `shown`: the user has been told, only files are left to clean up; and `stuck`, the names that
    could not go back, only when there are some;
  - `Start::busy`: another PenSSH worked on the files for more than 30 s and nothing was done.

### Secrets

None. The update files hold versions, times, a folder and a process id. The new process gets no
key, password or argument from the old one.

### Tests

Core, unit:
- versions: higher, same, lower, 0.10.0 over 0.9.0, bad tags; draft and prerelease;
- the answer: a saved real answer of GitHub; no zip, two zips, no digest, another algorithm, a
  wrong address, size 0 and too large;
- due times: never, 23 and 24 hours, one hour after a failure, a time in the future, switched off;
- redirects: allowed hosts, `http`, `github.com.evil.example`, a fourth hop;
- verify: wrong size, wrong SHA-256, a missing file, an unpacked size that lies, extra entries
  and `..` names ignored;
- the replacement in a temporary folder, with a running copy of `ping.exe` as one of the exes: all
  seven replaced; a failure at each file puts everything back; an `.old` in use stops before any
  change; a folder without write access;
- the start: each case of "At each start", and an interrupted replacement after every rename;
- the watch, with a fake start, pipe and clock: started, started by somebody else, ended at once,
  gone within 3 s, never answers; the undo.

UI (`ui_tests/updates.rs`): the Help line; the buttons of each state send their command; both
buttons are off while installing; Restart now with an SFTP window open asks, Cancel keeps the
download, Restart installs; closing is ignored while installing; the x hides the banner.

The whole path on this PC, without a release: a feature `update-test` of `penssh-core` (never in a
release build, like `test-hooks`) allows updates in a debug build, takes the server from
`PENSSH_UPDATE_TEST_URL` (only `http://127.0.0.1:<port>`), the version from
`PENSSH_TEST_VERSION` at build time, and, only while that server is set, clicks Download and
Restart now by itself. CI builds with every feature, so without these variables it changes
nothing. `scripts/test-update.ps1` builds this source twice (its own version and 99.0.0) and runs
the `#[ignore]` test `crates/core/tests/update_real.rs`. The test serves a release from a local
server, with its own `APPDATA`, `LOCALAPPDATA` and pipe suffix, so it never touches the user's
PenSSH:
- old to 99.0.0: it runs, all files are new, no leftovers;
- a zip whose `penssh.exe` is the askpass helper, which ends at once: the old version is back and
  names the reason;
- a wrong digest: nothing changes;
- `penssh open` in the gap between the two versions: one PenSSH runs at the end.

`penssh.exe --update-test-isolation` prints the folders, pipes and mutexes that it would use and
ends. The test asks this before it starts a PenSSH and stops when one is not its own. The feature
does not compile without debug assertions (`compile_error!`), so no release or dist build has it.

It opens windows, so it does not run in CI. Because the test server is plain HTTP on this PC, a
second `#[ignore]` test asks the real GitHub once through WinHTTP and downloads the latest zip.

By hand (owner), with real releases: install the first version with the updater, publish the next
one, then update with an SFTP upload running, with a key unlocked, and with a terminal connected;
look at whether the new window comes to the front, and what SmartScreen and the antivirus say.

### Questions for the owner

1. After the first release with the updater, publish a small one right away to try a real update?
   Recommended: yes. Otherwise the first real update is the next normal release.
2. Turn on immutable releases for the repository on GitHub (a published release can then not be
   changed)? Recommended: yes. Otherwise a published zip can still be replaced, and PenSSH would
   take the replaced one.

### Steps

Each step needs the one before it, and only one agent runs tests at a time.
1. Core, the check: `update/http.rs`, `update/release.rs`, `update/state.rs`, the setting,
   `VERSION`, the `sha2` and WinHTTP features (Opus).
2. Core, the files: `update/verify.rs`, `update/swap.rs`, `update/pending.rs`, the start cases
   (Opus).
3. Core and `main.rs`, the restart: `update/restart.rs`, the update thread and its API,
   `start_app` in core, the wiring in `app.rs` (Opus).
4. UI: Help line, banners, Updates dialog, 1.5c and 1.5d, previews, UI tests (Sonnet).
5. The local end-to-end test: the `update-test` feature, `scripts/test-update.ps1`,
   `update_real.rs` (Opus).
6. Docs: README (upgrade), a guide page, `docs/release.md` with the release rules, CHANGELOG
   (penssh-docs, Sonnet).
