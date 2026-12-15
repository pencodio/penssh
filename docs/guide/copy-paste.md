# Cut, copy and paste

This page covers Cut, Copy and Paste in the SFTP window. Both panes have them. The left pane works
on your PC and the right pane works on the server. The examples use the server `web-01.example.com`
and the user `deploy`.

Paste never replaces a file or folder. If a name is already taken, PenSSH asks you (see "When
names already exist") or uses a free name.

## Cut, copy and paste

1. Select files and folders in a pane.
2. Right-click and choose **Cut** or **Copy**, or press a key (see "Keys").
3. Open the folder where the files should go, right-click a row or empty space, and choose
   **Paste**.

The three lines are in a group after the download or upload lines. **Paste** is also in the menu
of empty space, after **New folder**. The lines show their keys.

![The right-click menu of a server file, with Cut, Copy and Paste](images/paste-2.6d.png)

**Cut** and **Copy** are off while nothing is selected in the pane, and in the right pane while
the server is not ready. They never touch the server. A cut moves nothing yet: the files move when
you paste them.

### Keys

| Key | Does |
| --- | --- |
| `Ctrl+X` or `Shift+Del` | Cut |
| `Ctrl+C` or `Ctrl+Insert` | Copy |
| `Ctrl+V`, `Shift+Insert` or the Paste key of your keyboard | Paste |

The keys act on files only while no text box has the keyboard. In the address bar and the filter
box they cut, copy and paste text as usual. `Del` alone still deletes.

## What a paste does

Paste puts the files into the folder the pane shows.

| Cut or copied in | Pasted in | What happens |
| --- | --- | --- |
| Left pane, or Windows Explorer | Left pane | A copy or move on your PC. |
| Left pane, or Windows Explorer | Right pane | An upload. |
| Right pane | Right pane (same server) | A copy or move on the server. |
| Right pane | Left pane | A download. |

### In the same pane

- **Left pane, copy.** PenSSH copies the files and folders on your PC. They keep their modified
  time. The copy is a row in the **Queue** tab. While it runs, each file is written as a hidden
  `<name>.penssh-part` file and gets its real name when it is complete.
- **Left pane, cut on one drive.** Each item is renamed into the folder at once. There is no
  Queue row. The Log says "Moved <what> to <folder>".
- **Left pane, cut to another drive.** PenSSH copies the items in a Queue row, then moves each
  source to the Recycle Bin.
- **Right pane, copy.** The server copies the files itself with its `cp` program. Nothing travels
  through your PC. The Queue row says "on the server".
- **Right pane, cut.** PenSSH asks the server to rename each item into the folder, which is
  instant and has no Queue row. If the server refuses a rename (most often because the folder is
  on another file system) and it has `mv`, `mv` does the rest in a Queue row.

### Between the panes

A paste in the other pane is an upload or a download. It works like the **Upload** and
**Download** buttons: the row is in the **Queue** tab, files keep their times, and the
file-exists dialog of [Uploads, downloads and opening files](transfers.md) asks about clashes.

A cut also removes the sources, but only after the row is **Done** with no failed or skipped
file. While the row runs, its note says "moved: removed from this PC when done" or "moved: removed
from the server when done". Then:

- Sources on your PC go to the Recycle Bin, as **Delete** does.
- Sources on the server are deleted for good, with the safety rules of
  [Deleting on the server](delete.md): PenSSH never deletes `/`, your home folder or an item
  right under `/`.

If a source stays, the row says "<name> was not removed" and the Log says "<name> was not
removed: <reason>".

The files come from the folder they were cut or copied in, even if the pane shows another folder
now.

### With Windows Explorer

The left pane shares the Windows clipboard with Explorer, both ways.

- Files you copy or cut in Explorer paste into either pane of PenSSH. PenSSH moves an Explorer cut
  itself, and then empties the Windows clipboard so the cut cannot be pasted twice.
- Files you copy or cut in the left pane paste in Explorer, also after PenSSH has closed.
- PenSSH puts only the paths on the Windows clipboard, never file contents. Text on the clipboard
  is never pasted as files.
- Server files cannot be pasted into Explorer. Cut or Copy in the right pane puts their paths on
  the Windows clipboard as text, and Explorer pastes no files from that. Use **Download** or drag
  them out (see [Uploads, downloads and opening files](transfers.md)).

If the Windows clipboard cannot be used (another program holds it), Cut and Copy still work inside
PenSSH, and the Log says "Could not use the Windows clipboard: <reason>".

## When names already exist

![The question when pasted names already exist](images/paste-2.20.png)

- **Same folder.** A copy pasted into the folder it came from makes copies under free names, with
  no question: `index.php` becomes `index (1).php`, then `index (2).php`. A cut pasted into its
  own folder does nothing, and the cut stays.
- **Another folder in the same pane.** If some of the top-level names exist there, PenSSH asks
  once. The title is "2 items already exist" (or "index.php already exists" for one). The dialog
  lists at most five names, then "and <n> more". Choose one option:
  - **Keep both** (the default) pastes the clashing items under free names. The line next to it
    shows them, for example "(paste them as index (1).php, robots (1).txt)".
  - **Skip them** pastes only the other items. When every item clashes, nothing is left to paste.

  Then click **Paste** (or press Enter), or **Cancel** (or press Escape). The dialog says "Paste
  never replaces a file or folder. To replace them, delete them first."
- **Inside a folder** nothing is merged. A folder that already exists is pasted whole under a
  free name, or skipped.
- **Between the panes** the file-exists dialog of the transfers applies instead.

Names on your PC are compared without letter case. Names on the server are compared exactly. If a
name is taken after you answered and before the job starts, the item gets the next free name.

## The clipboard in the status bar

While something waits for a paste, the left end of the status bar shows it: a cut or copy icon,
then text such as "3 items copied on this PC" or "1 item cut on the server".

![Three items copied, waiting in the status bar](images/paste-2.21b.png)

The **×** button (tooltip "Clear the clipboard") empties it. It empties the Windows clipboard too
while that still holds what PenSSH put there. Files copied in Explorer show here as "on this PC".
The part is hidden when nothing waits. Copied rows get no mark.

Rows you cut are drawn faded in the pane they came from while they wait. The fading ends when you
paste, clear the clipboard, cut or copy something else, or close the window.

How long things wait:

- PenSSH has one clipboard for all SFTP windows. A new Cut or Copy in any window replaces what
  waited. So does a copy of text in any other program.
- After you paste a **cut**, the clipboard is empty. After you paste a **copy**, it stays, so you
  can paste again.
- Server files are dropped when the window they came from closes. Files on your PC stay on the
  Windows clipboard.

## When Paste is off

A tooltip on the grey **Paste** line says why.

| Tooltip | Reason |
| --- | --- |
| Nothing to paste. | Nothing waits on the clipboard. |
| These files are on <host>. Open them there, or download them first. | The server files come from the window of another server. |
| The server does not run commands (SFTP only). | You paste server files on a server that refuses commands. |
| cp was not found on the server. | You copied server files and the server has no `cp`. |
| Checking the server's tools… | You copied server files and the check after connecting has not answered yet. |
| Not connected. | You pasted server files and the connection is down. |
| A folder cannot be pasted into itself. | The target folder is the pasted folder or is inside it. |

There is no tooltip while the pane is still loading.

After each connection PenSSH checks which programs the server has (the check of [Compress and
extract](archives.md)). When `cp` or `mv` is missing, the Log gets one line, for example "Copy
tools on the server: cp (mv not found)".

## Copy and move rows in the Queue tab

![The Queue tab with copy and move rows, and two items cut](images/paste-2.21.png)

A copy row has a copy icon and a move row has an arrow. The name tells what and where, for example
"Copy 3 items to /var/www/backup (1 of 3 items)" or "Move Holiday/ to E:\Backup (37 of 128 files)".

- On your PC the bar, size, speed and time left follow the bytes copied.
- On the server the bar and name count top-level items, and there is no speed.
- **Cancel** stops the job. A copy on your PC deletes the file it was writing and keeps the files
  already copied. The Log says "Cancelled <row name>".
- **Retry** on a failed row (or **Retry failed**) runs the job again. Items that a move already
  put in place are not moved again.
- **Clear finished** removes the Done rows.
- There is no Pause. **Pause all** and **Resume all** leave these rows alone, closing the SFTP
  window stops them, and they are not kept for the next start of PenSSH.
- A file that fails does not stop the others. The row ends Failed with the first reason. A move
  removes a source only when everything under it was copied.
- A name with a line break cannot go to the server's programs. It fails with "<name> has a line
  break in its name, which the server's tools cannot take."

### What stays on the server after Cancel or Retry

- A move's target is never removed. `mv` between file systems may already be deleting the source,
  so the target may be the only full copy.
- A copy that failed keeps its half copy until you **Cancel** or **Retry** the row. **Cancel**
  removes the item that was being copied. **Retry** removes the item being copied when the
  connection broke and the items that failed. Only a target made by that job is removed.
- The server does not stop a command whose connection broke. Before a Retry removes anything,
  PenSSH stops the earlier command and waits until it has ended. If it cannot be sure, the row
  stays Failed with "The earlier try may still be running on the server. Try again later."

## Limits

- Server files cannot be pasted into Explorer.
- Server files cannot be pasted into the window of another server. Download them, then upload.
- On a server that runs no commands (SFTP only), pasting server files into the right pane is
  off. There is no copy through your PC.
- There is no Undo. A cut pasted from the server into your PC deletes the server files when the
  download is done.
- Another program can create the same name on the server between PenSSH's check and the `cp` or
  `mv`. PenSSH removes nothing in that case. A move can overwrite a file made at that moment.
