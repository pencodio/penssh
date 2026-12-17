# Open a terminal from the SFTP window

Each pane of the SFTP window has a terminal button. It opens a terminal that starts in the folder
the pane shows. The left pane opens a terminal on your PC. The right pane opens an SSH terminal on
the server.

## The two buttons

The button is the small terminal icon after **Refresh** in the tools of each pane. Hover over it
to see what it does.

- **Left pane (your PC).** The tooltip says "Open Windows Terminal in this folder". The name
  follows the **Default terminal** of Settings: Windows Terminal, PowerShell 7 (pwsh) or Windows
  PowerShell.
- **Right pane (the server).** The tooltip says "Open an SSH terminal in this folder". It runs
  `ssh.exe` for the server of the window, the same way **Terminal** on the Hosts page does, and
  logs in with the profile's key or the `~/.ssh/config` host. Terminals need the OpenSSH Client;
  see [Installing OpenSSH Client](openssh-client.md).

The folder is the one the pane shows now. A path you typed in the address bar but did not open
yet does not count.

The button is off while the pane has not listed its first folder. The tooltip then says "The
folder is still loading." (left) or "The server folder is still loading." (right). After the
first listing the right button stays on while the connection is lost or reconnecting. The
terminal makes its own connection with `ssh.exe` and uses the last folder the pane showed.

The SFTP window has no toolbar. The terminal buttons are in the panes, and the connection status
is in the status bar at the bottom right of the window.

## Open in terminal in the right-click menu

The right-click menus of both panes have **Open in terminal**, right after **Open**. The
empty-space menu has it after **New folder**.

- On a folder, or on a link to a folder, it opens a terminal in that folder.
- On a file, on several rows, or on empty space, it opens a terminal in the folder the pane
  shows.

It is off for the same reasons as the pane's button, with the same tooltips.

![The right-click menu of a server row, with Open in terminal](images/sftp-2.16.png)

## Where the terminal starts on the server

PenSSH adds a command to `ssh`. In short it asks the server's login shell to change into the
folder and then start a new login shell there. If the folder cannot be opened (you deleted it,
or you have no permission), the shell prints its own error and the terminal starts in your
login folder, as a plain **Terminal** would.

When the pane shows your **login folder** (the folder the server puts you in when you log in,
usually your home folder), PenSSH adds no command. The terminal is the same as the one on the
Hosts page.

The terminal's title is the profile or host name. If the key of the profile is locked, PenSSH asks
for its passphrase first, as for the Hosts page (see [Keys](keys.md)); the terminal then starts in
the folder you chose.

## The terminal on your PC

- **Windows Terminal** opens a new tab in the folder. The tab uses Windows Terminal's default
  profile.
- **PowerShell 7** and **Windows PowerShell** open a window and change to the folder. Names with
  `[`, `]` or `*` work, and so do paths longer than 260 characters.

The title of the terminal is the last name of the folder, for example `2026`, or `D:` for the root
of a drive. If the folder is gone when the terminal starts, Windows Terminal shows its own error
and opens in its default folder. PowerShell prints the error and stays in its start folder.

If the terminal program is not installed, a banner says that it "was not found" and tells you to
pick another terminal in **Settings**.

## The Log

The **Log** tab of the SFTP window records each terminal you open:

- "Opened a terminal in <folder>" (left pane) or "Opened an SSH terminal in <folder>" (right pane).
  This means PenSSH handed the command to Windows. It does not mean that the login worked.
- "Could not open a terminal: <reason>". The main window shows its red error banner too, for
  example "Could not open a terminal for web-01." or, for the left pane, "Could not open a terminal
  in <folder>."

## Limits

These limits come from how the shell on the server reads the folder name.

- A host whose `~/.ssh/config` block has `RemoteCommand` makes `ssh` refuse the folder command. The
  terminal shows "Cannot execute command-line and remote command." Remove `RemoteCommand` for that
  host, or use **Terminal** on the Hosts page.
- A folder name with `!` can fail under csh and tcsh, which read `!` as history. The shell then
  starts in your login folder.
- A folder name with `"` reaches the server changed, because Windows Terminal and Windows
  PowerShell rebuild the command line without escaping it. Nothing extra runs: the `cd` fails and
  the shell starts in your login folder.
- A folder name with a line break fails under csh and tcsh ("Unmatched '"") and the shell starts in
  your login folder.
- A server that only allows SFTP (`internal-sftp`, or a chroot) closes the terminal with its own
  message. A path inside a chroot may not exist for the shell.

## The Hosts page

**Terminal** on a profile row of the Hosts page starts the same terminal as the buttons above, in
your login folder. Right-click a profile row (the buttons too) to select it and open a menu:
**Open terminal** and **Open SFTP** do what the row's buttons do, **Edit…** opens Edit profile,
**Duplicate** opens New profile filled with a copy (nothing is saved until you click Save),
**Move up** and **Move down** move the profile one place in the list and save the new order at
once (off at the ends of the list, and while the search box has text),
**Copy ssh command** puts `ssh <name>` on the clipboard (the name PenSSH's ssh config gives the
profile; the line is off for a key profile without a key file), **Copy address** puts
`user@host` (`user@host:port` when the port is not 22) on the clipboard, and **Delete…** asks
first. The hosts from `~/.ssh/config` have no menu.
