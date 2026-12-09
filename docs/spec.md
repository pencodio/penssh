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
  terminal = "windows-terminal"    # windows-terminal | pwsh | powershell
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
