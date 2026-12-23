<p align="center">
  <img src="design/penssh-icon-pack/png/penssh-128.png" alt="PenSSH logo" width="128" height="128">
</p>

<h1 align="center">penssh</h1>

<p align="center">An SSH profile manager and two-pane SFTP client for Windows, written in Rust with <a href="https://github.com/emilk/egui">egui</a>.</p>

<p align="center">
  <img alt="Windows 10 and 11, x64" src="https://img.shields.io/badge/Windows-x64-0078D6">
  <a href="LICENSE"><img alt="MIT License" src="https://img.shields.io/badge/license-MIT-green"></a>
</p>

![The main window: the profiles, the hosts of ~/.ssh/config and the status bar](docs/guide/images/keys-1.1.png)

## Why PenSSH

- **Profiles in one place.** Each profile has its own key file (PenSSH keeps only the path), and
  the hosts of `~/.ssh/config` are listed next to them. A key's passphrase is asked once and can
  be saved in Windows Credential Manager.
- **Terminals that log in by themselves.** They open in Windows Terminal, PowerShell 7 or Windows
  PowerShell with `ssh.exe`, logged in through PenSSH's built-in key agent. Keys stay in memory
  only.
- **A two-pane SFTP window per server.** Upload, download and drag files between the panes, or
  drop them from Explorer, with a queue that shows the progress.
- **Server work done on the server.** Compress, extract, copy, move and delete run the server's
  own tools, so nothing is downloaded first.
- **Other programs use your profiles.** The `penssh` command lets a script or an AI agent log in
  through PenSSH, which asks you first. Keys and passwords stay in PenSSH.

## Highlights

### Profiles and keys

Profiles live in one place, each with its own key file (PenSSH keeps only the path), plus the
hosts of `~/.ssh/config`. A key's passphrase is asked once and can be saved in Windows Credential
Manager. See [Keys: import, passphrases and the built-in agent](docs/guide/keys.md).

### Terminals

Terminals open in Windows Terminal, PowerShell 7 or Windows PowerShell with `ssh.exe`, logged in
automatically through penssh's built-in key agent (keys stay in memory only). Each pane of the
SFTP window has a terminal button and an **Open in terminal** menu line that start a terminal in
that folder, on the server or on your PC. See
[Open a terminal from the SFTP window](docs/guide/open-terminal.md).

### Two-pane SFTP and transfers

A two-pane SFTP window per server. Upload, download and drag files between the panes or drop them
from Explorer. A queue shows the progress; many small files go in tar batches; a remote file opens
in its Windows app and its saves go back to the server. Transfers can be paused and resumed, and
unfinished ones come back after a restart. See
[Uploads, downloads and opening files](docs/guide/transfers.md).

![The Queue tab with transfers running](docs/guide/images/sftp-2.1b.png)

### Permissions, last folders and bookmarks

The server pane shows permissions and owners and changes permissions (one item, several, or a
whole folder tree). Each host remembers its last folders, and each pane has bookmarks. See
[Permissions and owners on the server](docs/guide/permissions.md) and
[Last folders and bookmarks](docs/guide/places.md).

### Compress and extract

Compress files and folders to `.zip` or `.tar.gz`, and extract `.zip`, `.tar`, `.tar.gz` and
`.tgz`, in both panes. On the server PenSSH runs the server's own `tar`, `gzip`, `zip` and
`unzip`, so nothing is downloaded. Each job is a row in the queue; extracting never replaces a
file. See [Compress and extract](docs/guide/archives.md).

### Cut, copy and paste

Cut, copy and paste files in both panes (Ctrl+X, Ctrl+C, Ctrl+V). A paste in the same pane copies
or moves on that side, on the server with its own `cp` and `mv`; a paste in the other pane uploads
or downloads. Files copied in Explorer paste in PenSSH and the other way. Paste never replaces a
file. See [Cut, copy and paste](docs/guide/copy-paste.md).

### Delete on the server

Delete on the server runs the server's own `rm -rf` (or SFTP with many requests at once), as a
Queue row with a count and Cancel for folders and big selections. PenSSH never deletes `/`, your
home folder or an item right under `/`. See [Deleting on the server](docs/guide/delete.md).

### Panes that follow changes

The panes list their folder again on their own: the PC pane when anything in the folder changes,
the server pane when an upload ends. USB and network drives may need F5. See
[Panes that follow changes](docs/guide/follow-changes.md).

### Other programs and AI agents

Other programs use your profiles. The `penssh` command (`penssh ssh web-01 uptime`, `list`,
`status`, `request`) lets a script or an AI agent log in through PenSSH, which asks you before a
program uses a profile for the first time and shows every grant in a log. After one click in
Settings, plain `ssh web-01`, `scp` and `sftp` of Windows know your profiles too. Keys and
passwords stay in PenSSH. See [Other programs and AI agents](docs/guide/other-programs.md).

## Install

Releases are on the GitHub Releases page of this project. Each one has a portable zip,
`penssh-<version>-windows-x64.zip`, and a file with the same name plus `.sha256`.

Requirements: Windows 10 or 11, 64-bit. Terminals need the OpenSSH Client; see
[Installing OpenSSH Client](docs/guide/openssh-client.md). SFTP windows do not need it.

1. Optional: check the zip. In PowerShell, in the folder of the download, run
   `Get-FileHash .\penssh-<version>-windows-x64.zip -Algorithm SHA256` and compare the hash with
   the one in the `.sha256` file.
2. Unpack the zip anywhere.
3. Run `penssh.exe`. There is no installer and no admin rights are needed.

The zip holds only the programs and the licence files, in one folder: `penssh.exe` (the app),
`penssh-cli.exe` (the `penssh` command), `penssh-askpass.exe` (a helper for password profiles),
`LICENSE`, `LICENSES\` and `THIRD-PARTY-NOTICES.html`. It has no README, changelog or guide; read
them here on GitHub, for example [Other programs and AI agents](docs/guide/other-programs.md).

To get the `penssh` command in your terminals, open **Settings** and, in the section **Other
programs**, press **Add to PATH…**. PenSSH copies the command into `%LOCALAPPDATA%\penssh\cli`
and adds that folder to your user `PATH`. The app folder never goes on `PATH`.

PenSSH updates itself from version 0.7.0: it checks GitHub once a day, and downloads and restarts
only when you click. See [Updates](docs/guide/updates.md). PenSSH 0.6.1 and older cannot do this,
so install the first version with the updater by hand: close PenSSH, unpack the new zip (in a new
folder, or over the old one) and run its `penssh.exe`. You can still upgrade this way later.

If the command is on your `PATH`, PenSSH updates its copy each time it starts. A
`cli` folder of PenSSH 0.1.0 that is on your `PATH` is replaced by the new folder at the first
start.

PenSSH is not code signed, so Windows SmartScreen may show "Windows protected your PC". Choose
**More info**, then **Run anyway**.

PenSSH keeps its data here:

- `%APPDATA%\penssh`: profiles (and the backup `profiles.toml.before-keys` of an upgrade), settings,
  and the last folders and bookmarks (`places.toml`).
- `%LOCALAPPDATA%\penssh`: window positions, temporary copies of opened remote files, public key
  files for `ssh.exe` (`public`), the list of unfinished transfers (`queue`), the ssh config that
  PenSSH writes for other programs (`ssh_config`), the icon of its Windows notifications
  (`penssh-64.png`), the files of the updater (`update`) and, after **Add to PATH…**, the copy of
  the `penssh` command (`cli`).
- Windows Credential Manager: saved passwords (`penssh/<profile id>`) and key passphrases
  (`penssh/key/<fingerprint>`). Keys stay in memory only.

To remove PenSSH, first remove the command from your `PATH` if you added it: in Settings, press
**Remove from PATH**. That takes the folder out of `PATH` and deletes the copy. Then delete the
unpacked folder and the two `penssh` folders above, and the two lines that PenSSH added to
`~/.ssh/config`, if you added them. To remove saved passwords, open
Credential Manager, then Windows Credentials, and delete the entries that start with `penssh/`.
The registry key for Windows notifications is described in
[Other programs and AI agents](docs/guide/other-programs.md).

## Quick start

1. Run `penssh.exe`. Press **New profile**, fill in the server, and for a key login press
   **Import key…** and choose your private key file. Press **Save**.
2. Press **Terminal** on the profile. PenSSH asks for the key's passphrase once, then opens
   `ssh.exe` in your terminal, already logged in.
3. Press **SFTP** on the profile to open the two-pane window. Drag files between the panes; the
   **Queue** tab shows the progress.

## The guide

The pages of [docs/guide](docs/guide) explain each feature.

- [Keys: import, passphrases and the built-in agent](docs/guide/keys.md)
- [Other programs and AI agents: the `penssh` command, `ssh web-01`, the permission prompt](docs/guide/other-programs.md)
- [Uploads, downloads and opening files](docs/guide/transfers.md)
- [Compress and extract](docs/guide/archives.md)
- [Cut, copy and paste](docs/guide/copy-paste.md)
- [Deleting on the server](docs/guide/delete.md)
- [Panes that follow changes](docs/guide/follow-changes.md)
- [Permissions and owners on the server](docs/guide/permissions.md)
- [Last folders and bookmarks](docs/guide/places.md)
- [Open a terminal from the SFTP window](docs/guide/open-terminal.md)
- [Terminal window position](docs/guide/terminals.md)
- [Updates: the daily check, restarting into a new version and repair by hand](docs/guide/updates.md)
- [Installing OpenSSH Client](docs/guide/openssh-client.md) (terminals need `ssh.exe`; SFTP does not)

## Building from source

Windows x64 with the Rust toolchain from `rust-toolchain.toml`:

```powershell
powershell -ExecutionPolicy Bypass -File scripts\build.ps1
```

This builds the release exe.

## Security

PenSSH keeps passwords and passphrases in Windows Credential Manager only, keeps unlocked keys in
memory only, and never writes a secret to a file, a log, a command line or an environment
variable. Only your Windows account can reach the built-in agent's pipe, and a program must be
allowed by you before it uses a profile. The details are in [Keys](docs/guide/keys.md) and
[Other programs and AI agents](docs/guide/other-programs.md).

## Licence and credits

penssh is released under the [MIT License](LICENSE).

- Parts of the SSH/SFTP code are based on [e-sh](https://github.com/Nexetry/e-sh) by Nexetry,
  MIT License ([LICENSES/e-sh-MIT.txt](LICENSES/e-sh-MIT.txt)).
- The UI uses egui and eframe (MIT or Apache-2.0).
