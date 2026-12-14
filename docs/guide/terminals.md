# Terminal window position

**New terminal** starts `ssh <Host>` in Windows Terminal (`wt.exe`), PowerShell 7 (`pwsh`) or
Windows PowerShell. These windows belong to Windows, not to PenSSH, so PenSSH does not place
them and cannot know where you moved them. Set their place in the terminal program instead.
(PenSSH does remember its own main and SFTP windows; see "Where windows open" in
[Uploads, downloads and opening files](transfers.md).)

For a terminal that starts in a folder of an SFTP pane, see
[Open a terminal from the SFTP window](open-terminal.md).

## Windows Terminal

Open Windows Terminal, then **Settings** > **Startup**:

- **Launch position** (`initialPosition` in `settings.json`): where a new window opens, in
  pixels from the top-left corner of the primary monitor.
- **Center on launch**: opens the window in the middle of the screen.
- **Launch mode**: default, maximized or full screen.
- **Launch size** (`initialCols`, `initialRows`): the size in character columns and rows.
- **When Terminal starts**: choose to open windows from the previous session
  (`"firstWindowPreference": "persistedWindowLayout"`). Windows Terminal then restores its own
  windows where you left them.
- **New instance behavior**: choose to attach to the most recently used window
  (`"windowingBehavior": "useExisting"`). Each new PenSSH terminal then opens as a tab in your
  last Windows Terminal window, not in a new window.

## Classic console

This applies when the Windows setting "Default terminal application" is **Windows Console
Host**. (When it is Windows Terminal, use the section above.)

1. Open the console window's title bar menu and click **Defaults**.
2. Open the **Layout** tab.
3. Clear **Let system position window**, then set the position and size.
