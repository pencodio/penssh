# penssh

An SSH profile manager and two-pane SFTP client for Windows, written in Rust with
[egui](https://github.com/emilk/egui).

- Profiles in one place, each with its own key file (PenSSH keeps only the path), plus the hosts
  of `~/.ssh/config`. A key's passphrase is asked once and can be saved in Windows Credential
  Manager.
- Terminals open in Windows Terminal, PowerShell 7 or Windows PowerShell with `ssh.exe`, logged in
  automatically through penssh's built-in key agent (keys stay in memory only). Each pane of the
  SFTP window has a terminal button and an Open in terminal menu line that start a terminal in
  that folder, on the server or on your PC.
- A two-pane SFTP window per server. Upload, download and drag files between the panes or drop
  them from Explorer. A queue shows the progress; many small files go in tar batches; a remote
  file opens in its Windows app and its saves go back to the server. Transfers can be paused and
  resumed, and unfinished ones come back after a restart.
- The server pane shows permissions and owners and changes permissions (one item, several, or a
  whole folder tree). Each host remembers its last folders, and each pane has bookmarks.
- Compress files and folders to `.zip` or `.tar.gz`, and extract `.zip`, `.tar`, `.tar.gz` and
  `.tgz`, in both panes. On the server PenSSH runs the server's own `tar`, `gzip`, `zip` and
  `unzip`, so nothing is downloaded. Each job is a row in the queue; extracting never replaces a
  file.
- Cut, copy and paste files in both panes (Ctrl+X, Ctrl+C, Ctrl+V). A paste in the same pane
  copies or moves on that side, on the server with its own `cp` and `mv`; a paste in the other
  pane uploads or downloads. Files copied in Explorer paste in PenSSH and the other way. Paste
  never replaces a file.
- Delete on the server runs the server's own `rm -rf` (or SFTP with many requests at once), as a
  Queue row with a count and Cancel for folders and big selections. PenSSH never deletes `/`, your
  home folder or an item right under `/`.
- The panes list their folder again on their own: the PC pane when anything in the folder
  changes, the server pane when an upload ends. USB and network drives may need F5.
- Other programs use your profiles. The `penssh` command (`penssh ssh web-01 uptime`, `list`,
  `status`, `request`) lets a script or an AI agent log in through PenSSH, which asks you before a
  program uses a profile for the first time and shows every grant in a log. After one click in
  Settings, plain `ssh web-01`, `scp` and `sftp` of Windows know your profiles too. Keys and
  passwords stay in PenSSH.

## Download

Releases are on the GitHub Releases page of this project. Each one has a portable zip,
`penssh-<version>-windows-x64.zip`, and a file with the same name plus `.sha256`.

Requirements: Windows 10 or 11, 64-bit. Terminals need the OpenSSH Client; see
[Installing OpenSSH Client](docs/guide/openssh-client.md). SFTP windows do not need it.

1. Optional: check the zip. In PowerShell, in the folder of the download, run
   `Get-FileHash .\penssh-<version>-windows-x64.zip -Algorithm SHA256` and compare the hash with
   the one in the `.sha256` file.
2. Unpack the zip anywhere.
3. Run `penssh.exe`. There is no installer and no admin rights are needed.

The zip also has a folder `cli` with the `penssh` command (`cli\penssh.exe`) and its helper
`penssh-askpass.exe`. See [Other programs and AI agents](docs/guide/other-programs.md).

PenSSH is not code signed, so Windows SmartScreen may show "Windows protected your PC". Choose
**More info**, then **Run anyway**.

PenSSH keeps its data here:

- `%APPDATA%\penssh`: profiles (and the backup `profiles.toml.before-keys` of an upgrade), settings,
  and the last folders and bookmarks (`places.toml`).
- `%LOCALAPPDATA%\penssh`: window positions, temporary copies of opened remote files, public key
  files for `ssh.exe` (`public`), the list of unfinished transfers (`queue`), the ssh config that
  PenSSH writes for other programs (`ssh_config`) and the icon of its Windows notifications
  (`penssh-64.png`).
- Windows Credential Manager: saved passwords (`penssh/<profile id>`) and key passphrases
  (`penssh/key/<fingerprint>`). Keys stay in memory only.

To remove PenSSH, delete the unpacked folder and the two `penssh` folders above. If you added the
`cli` folder to your `PATH`, remove it in Settings first (**Remove from PATH**), and delete the two
lines that PenSSH added to `~/.ssh/config`, if you added them. To remove saved passwords, open
Credential Manager, then Windows Credentials, and delete the entries that start with `penssh/`.
The registry key for Windows notifications is described in
[Other programs and AI agents](docs/guide/other-programs.md).

## Guide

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
- [Installing OpenSSH Client](docs/guide/openssh-client.md) (terminals need `ssh.exe`; SFTP does not)

## Build

Windows x64 with the Rust toolchain from `rust-toolchain.toml`:

```powershell
powershell -ExecutionPolicy Bypass -File scripts\build.ps1
```

This builds the release exe.

## Licence and credits

penssh is released under the [MIT License](LICENSE).

- Parts of the SSH/SFTP code are based on [e-sh](https://github.com/Nexetry/e-sh) by Nexetry,
  MIT License ([LICENSES/e-sh-MIT.txt](LICENSES/e-sh-MIT.txt)).
- The UI uses egui and eframe (MIT or Apache-2.0).
