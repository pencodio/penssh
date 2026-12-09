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
