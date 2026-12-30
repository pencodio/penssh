# Changelog

## 0.7.3 - 2026-12-30

- Lists that are longer than their box show it: the rows fade out at the edge that hides more, and
  a thin scroll bar always shows. This covers the hosts, the file lists, the Queue, the Log, long
  menus, the path suggestions and the access requests.
- The host list runs down to the status bar, so its last row no longer looks cut off above an empty
  strip.
- Moving through a file list or the path suggestions with the keys keeps the chosen row clear of the
  fade.

## 0.7.2 - 2026-12-28

- **Terminal** on a host of `~/.ssh/config` with the same name as a PenSSH profile unlocks the
  profile's key first. `ssh` no longer prints `Load key "….pub": invalid format` when the key is
  locked.

## 0.7.1 - 2026-12-23

- Starting `penssh.exe` twice at almost the same moment no longer opens two windows.

## 0.7.0 - 2026-12-23

- PenSSH updates itself. It asks GitHub once a day for a newer release and shows a banner;
  **Help** > **Check for updates…** asks at once. **Download** gets the zip and checks its size and
  SHA-256, and **Restart now** replaces the files and restarts. If the new version does not start,
  the old one comes back. You can turn the daily check off in the **Updates** dialog.
- Install this version by hand: PenSSH 0.6.1 and older cannot update themselves.

## 0.6.1 - 2026-12-23

- Counts of 1,000 and more are written with a comma ("10,512 items") instead of a space, everywhere:
  the pane footers, the Queue, dialogs, banners and the Log. Some texts had no separator at all.

## 0.6.0 - 2026-12-18

- Uploads and downloads count every file first ("Counting files…" with a sliding bar and the
  number found), then start. The Queue summary shows files done of all files and a percent by
  file count that only goes up; the time left is gone from the summary. Work added while the
  queue runs joins the running batch; work added to an idle queue starts again from 0 %.
- The Queue tab follows the work: it keeps the first unfinished row (or a row asking a
  question) at the top. Scrolling by hand stops that; **Follow** brings it back.
- Drag the edge above the Queue and Log panel to make it taller or shorter; double-click resets
  it. The height is kept for every SFTP window.

## 0.5.2 - 2026-12-17

- Only one PenSSH runs at a time: starting it again brings the running PenSSH's main window to
  the front instead of opening a second copy.

## 0.5.1 - 2026-12-17

- The ssh config list no longer shows PenSSH's own profiles again when `~/.ssh/config` includes
  PenSSH's generated config, so Import no longer makes a copy whose key is a `.pub` file.
- A double-click on a host row no longer opens SFTP; use the row's buttons.
- Right-click on a profile row of the Hosts page opens a menu: Open terminal, Open SFTP, Edit…,
  Duplicate, Move up, Move down (they reorder the profiles), Copy ssh command, Copy address and
  Delete….
- The Edit profile button of a profile row shows a gear, and the button next to the search box
  reads **Settings**.

## 0.5.0 - 2026-12-17

- Quitting PenSSH while SFTP windows are open now asks first: **Quit PenSSH?** lists the open
  windows. Terminals are not counted; they keep running after PenSSH quits.
- The path suggestions under the address bar show up to 10 lines before they scroll (was 8).

## 0.4.0 - 2026-12-16

- A profile no longer has its own terminal. Every terminal PenSSH opens uses **Default
  terminal** in Settings, so changing it there now changes the terminal of every profile. Edit
  profile has no Terminal field any more.
- The Refresh icon has two arrows, so it no longer looks like a circle at small sizes.

## 0.3.0 - 2026-12-16

- On the Hosts page, drag the borders between Name, User and host, and Login in the column
  heads to change the column widths. Both lists follow, and PenSSH remembers the widths.
- A name or address that is cut shows in full in a tooltip.
- In an SFTP window, a part of the address bar clicked (or a path typed) while the window is
  still connecting now opens once it is connected, instead of doing nothing.

## 0.2.0 - 2026-12-16

- The zip is flat and smaller: `penssh.exe`, `penssh-cli.exe`, `penssh-askpass.exe` and the
  licence files. It no longer holds the README, the changelog or the guide (read them on GitHub),
  and it has no `cli` folder.
- **Add to PATH…** in Settings copies the `penssh` command into `%LOCALAPPDATA%\penssh\cli` and
  puts that folder on your user `PATH`. The folder of the app never goes on `PATH`. A small note
  next to the copy names PenSSH, so `penssh open` and `penssh ssh` can start it. **Remove from
  PATH** also deletes the copy.
- PenSSH updates the copy each time it starts, so unpacking a new zip is enough to upgrade the
  command. A `cli` folder of PenSSH 0.1.0 on your `PATH` is swapped for the new folder at the first
  start; you can delete the old folder.
- Settings says why the command is not available ("Not available in this build", "<file> is
  missing next to penssh.exe") and shows an amber line when the copy could not be updated or moved.
- A `penssh` command that cannot find PenSSH exits with 3 and says "Ask the user to start PenSSH;
  it updates the penssh command."

## 0.1.0 - 2026-12-15

First release.

- Keep all your servers as profiles in one place, and import the hosts of `~/.ssh/config`. The
  main window is the hosts list; a gear button opens Settings.
- Open a terminal for a profile in Windows Terminal, PowerShell 7 or Windows PowerShell with
  `ssh.exe`, logged in automatically through PenSSH's built-in key agent. Keys stay in memory
  only.
- Give each profile its own key with Import key… or Change…. PenSSH keeps only the path of the
  file, asks for its passphrase once for terminals and SFTP windows, and keeps the key in memory
  until the lock time of the Settings dialog (15 minutes, 1 hour, 4 hours or until PenSSH closes).
  The status bar shows the unlocked keys and Lock all. Passwords and key passphrases can be saved
  in Windows Credential Manager. PuTTY `.ppk` keys work in terminals. Profiles of an older PenSSH
  that logged in with the Agent are changed to Key; the old file is kept as
  `profiles.toml.before-keys`.
- Open a terminal in the folder a pane shows: the terminal button of each pane and **Open in
  terminal** in the right-click menus. The server pane opens an SSH terminal there, the PC pane
  opens your default Windows terminal.
- The SFTP window has no toolbar. The connection status is in a status bar at the bottom right.
- Open `~/.ssh/config` in your editor from the hosts list or the File menu.
- Let other programs use your profiles. The command `penssh` (`penssh --help`, `list`, `status`,
  `request`, `ssh`, `open`) is in the `cli` folder of the zip, and Settings can add that folder to
  your `PATH`. `penssh ssh web-01 uptime` logs in with a profile's key or password; AI agents and
  scripts should use it instead of plain `ssh`, which Git Bash cannot point at PenSSH. The first
  time a program uses a profile, PenSSH shows who asks, flashes its taskbar button and sends a
  Windows notification, and you choose Deny, Allow once, Allow for 1 hour or Allow until PenSSH
  closes. A locked key asks for its passphrase in the same prompt. The Program access log lists
  every grant. Unknown or changed host keys of such programs are shown in PenSSH, never in the
  terminal. `penssh list --json` has no `stored` field: keys stay in their files. The prompt is
  a guard, not a wall; the guide lists its limits.
- Make plain `ssh web-01`, `scp` and `sftp` of Windows know every profile: Settings can add two
  lines at the top of `~/.ssh/config` that include the file PenSSH writes for them.
- See the host name for `ssh` ("Other programs: ssh web-01") next to the Name in the profile
  dialog.
- Pause and resume transfers, one row or all of them. A transfer cut off by a lost connection, a
  closed window or a crash goes on from the byte where it stopped; unfinished transfers come back
  paused when you open the host again, with Resume all and Discard.
- See the permissions and owner of each file in the server pane, and change permissions with
  Permissions… for one item, several, or a whole folder tree (files only, folders only, or both).
- Compress files and folders to `.zip` or `.tar.gz` with Compress…, and unpack `.zip`, `.tar`,
  `.tar.gz` and `.tgz` with Extract here or Extract to…, in both panes. On the server PenSSH runs
  its `tar`, `gzip`, `zip` and `unzip`, so nothing is downloaded. Each job is a Queue row with
  Cancel and Retry; extracting keeps files that already exist and never replaces them.
- Cut, copy and paste files and folders in both panes, with the menus and Ctrl+X, Ctrl+C and
  Ctrl+V. In the same pane a paste copies or moves on that side: on your PC in PenSSH, on the
  server with its own `cp` and `mv` or an SFTP rename, so nothing goes through your PC. In the
  other pane a paste is an upload or a download through the queue, and a cut removes the sources
  only after the transfer is done. The left pane shares the Windows clipboard with Explorer both
  ways. The status bar shows what waits for a paste, with × to clear it. Paste never replaces a
  file: it uses free names such as `index (1).php` or asks you once.
- The panes follow changes on their own. The PC pane lists its folder again within about half a
  second when anything in it changes; the server pane lists its folder when an upload row ends.
  The listings are quiet: no Loading cover, the selection stays and the list does not scroll.
  A deleted folder moves the pane to the nearest folder above, with a Log line. USB, SD and CD
  drives, a network drive that went away and network servers that send no changes still need F5.
- Delete folders and many items on the server fast: PenSSH runs the server's own `rm -rf` in one
  script, or SFTP with many requests at once when the server has no `rm`. A big delete is a Queue
  row with a count and Cancel (no Retry; what was deleted stays deleted). PenSSH never deletes `/`,
  your home folder or an item right under `/`, and the Delete dialog says when folders go with
  everything in them.
- Each host remembers the last folder of both panes. Bookmark folders in either pane with the
  Bookmarks button or Ctrl+D (up to 50 per list).
- Browse a server in a two-pane SFTP window: connect with host key checks, password or key login,
  ProxyJump and automatic reconnect; create, rename, delete and move files and folders.
- Upload, download and drag files between the panes, or drop them from Windows Explorer. Drag
  remote files out to an Explorer folder to download them. A queue shows the progress; many small
  files go in tar batches.
- Open a remote file in its Windows app; saving it sends the new version back to the server.
- PenSSH remembers where its main window and SFTP windows were and opens them there next time.
- If `ssh.exe` (the OpenSSH Client of Windows) is missing, a banner says so and offers to install
  it. SFTP windows work without it.
- The About dialog links open the third-party licence notices and the project page.
