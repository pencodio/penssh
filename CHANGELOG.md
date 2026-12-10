# Changelog

## 0.1.0 - unreleased

First release.

- Keep all your servers as profiles in one place, and import the hosts of `~/.ssh/config`.
- Open a terminal for a profile in Windows Terminal, PowerShell 7 or Windows PowerShell with
  `ssh.exe`, logged in automatically through PenSSH's built-in key agent. Keys stay in memory
  only.
- Manage keys in the Keys screen: load, unlock and remove them. Passwords and key passphrases can
  be saved in Windows Credential Manager.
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
