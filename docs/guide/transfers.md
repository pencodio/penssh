# Uploads, downloads and opening files

This page covers moving files between your PC and a server in the SFTP window, the Queue tab,
and opening a remote file in a Windows app. The examples use the server `web-01.example.com` and
the user `deploy`.

The SFTP window has two panes. The left pane shows your PC, the right pane shows the server.

## Upload and download

You can start a transfer in four ways. The destination is always the folder that is open in the
other pane, never the folder under the mouse pointer. The `..` row is never sent.

- **Toolbar.** Select files in the left pane and click **Upload**. Select files in the right pane
  and click **Download**.
- **Right-click.** On a local row, choose **Upload to** followed by the server folder. On a remote
  row, choose **Download to** followed by the local folder, or **Download to…** to pick another
  folder in the Windows folder picker. The picked folder must be on a drive with a letter.
- **Dragging rows.** Press the selected rows and move the pointer more than a few points. Drag over
  the other pane. A drop target shows "Drop to upload 3 files to /var/www/shop" or "Drop to
  download … to …". Release to start the transfer. Release anywhere else, or press Escape, to drop
  nothing.
- **Dropping from Explorer.** Drag files or folders from Windows Explorer onto the right pane.
  The pane shows the same drop target with the number of files. The left pane ignores such drops.
- **Dragging out to Explorer.** Drag files or folders from the right pane out of the window and
  drop them on an Explorer window, a folder icon in it, the desktop or a folder on the desktop.
  PenSSH downloads them there through the queue, as **Download** does. Dropped anywhere else (a
  file, a zip, the folder tree, This PC, a phone, another app), the "Download to…" folder picker
  opens instead. Escape, or dropping back on PenSSH, does nothing. The PenSSH window does not
  redraw while you drag.

![Dragging three files onto the server pane](images/sftp-2.9.png)

![The right-click menu of a remote row](images/sftp-2.6d.png)

A button or menu line is off while the window is not connected (tooltip "Not connected."), while
nothing is selected in that pane ("Select files in the local pane first." or "Select files on the
server first."), and while the panes are still loading their first listing ("The folders are
still loading."). If you drop files from Explorer in those states, a banner says "Could not
upload" with the reason.

When a transfer starts, the window shows the **Queue** tab and writes a line to the **Log** tab.

What is sent:

- Files, folders and links. A link to a file sends that file. A link to a folder sends the
  folder's content under the link's name. Inside a folder, links to files are sent as files, and
  links to folders, junctions and mount points are skipped (the Log says so). This keeps a mount
  point from copying a whole drive.
- Empty folders are created. Hidden and system files are sent like the others.
- New files and folders on the server get the server's default permissions.
- Files keep their modified time, on upload and on download.
- Remote names that Windows does not allow (`\ / : * ? " < > |`, a trailing dot or space, `CON`,
  `NUL`, `COM1`…) fail with "The name <name> is not allowed on Windows."

A file is never visible under its real name until it is complete. An upload first writes a part
file ending in `.penssh-part` on the server. A download writes `<name>.penssh-part` in the local
folder. When the file is complete, the part file gets the real name. If a transfer fails or you
cancel it, the part file is deleted.

## The Queue tab

Every transfer is a row in the **Queue** tab. A row is one file, one folder, or, when you upload 50
or more plain files from one folder, one row for all of them ("412 files"). The number on the tab
is the number of rows.

Each row shows an icon (upload, download, or an eye for a file opened for editing), the name, a
progress bar, the size, the speed, a status and a button.

| Status | Meaning |
| --- | --- |
| Checking… | PenSSH counts the files and looks for names that already exist. |
| Waiting | The row waits for a free slot. |
| `37 s`, `2 min`, `1 h 5 min` | The row is running. The text is the time left. |
| Asking… | A file of the row waits for your answer in the file-exists dialog. |
| Paused | The connection is down. The row continues after it comes back. |
| Done | Finished. |
| Failed | At least one file failed. The reason follows the name in red. |

A folder row shows how many files are done while it runs: "Holiday/ (37 of 128 files)". A finished
row shows "Holiday/ (128 files)". A failed folder says, for example, "· 2 of 128 files failed:
Permission denied". Files that did work stay on the other side. The Log has one line per failed
file.

![The Queue tab with running, finished and failed rows](images/sftp-2.1b.png)

The summary next to the tabs reads like "1 of 5 done · 38 of 132 files · 1 failed", followed by a
bar, the percent, the speed and the time left. While a folder is still being checked, the file
total has a "+" after it ("2 100+ files"). While the connection is down, the speed and time are
replaced by "paused". Numbers of 1 000 and more use a space as the thousands separator.

Buttons:

- **Cancel** on a row stops it, deletes its part files and removes the row. Files of the row that
  were already finished stay.
- **Retry** on a failed row (or **Retry failed** at the top right for all of them) sends only the
  files that failed or were not sent. A file that is already on the other side with the same size
  and modified time counts as done.
- **Clear finished** removes the rows that are Done.

The queue belongs to its window. It is gone when the window closes.

### How many files run at once

PenSSH sends up to 4 files at a time per window. A folder can use all of them. Each running file
uses its own SFTP channel on the window's SSH connection, and a file is sent with several requests
in flight, so a slow connection stays busy.

You can change the number in `%APPDATA%\penssh\settings.toml`. There is no Settings page yet.
PenSSH only reads this file, and only when an SFTP window opens.

```toml
[transfers]
parallel = 4      # 1 to 8
```

If the file or the key is missing, or the value is outside 1 to 8, PenSSH uses 4. A wrong value
adds a warning to the **Log** tab.

## When a file already exists

PenSSH never replaces a file without asking. When a file of the same name is already in the
destination, the file-exists dialog opens. It shows the size and modified time of both files. The
newer one has a blue border.

![The file-exists dialog](images/sftp-2.2.png)

Choose one option:

- **Overwrite** replaces the file.
- **Overwrite if newer** replaces it only when the source's modified time is later (compared in
  whole seconds). Otherwise the file is skipped, and the Log says "Skipped … not newer than the
  copy on the server" (or "on this PC").
- **Skip** leaves the file as it is. It counts as done.
- **Keep both** sends the file under a free name: `IMG_1 (1).jpg`, then `(2)`, and so on, before
  the last extension.

The box "Do the same for the other 6 files that already exist" applies your choice to the rest of
that row. It is ticked at first, and it is hidden when no other file of the row clashes.
**Continue** (Enter) accepts. **Cancel upload** or **Cancel download** (Escape) cancels the whole
row, like **Cancel** in the queue.

Only one dialog is open at a time. Other rows keep running, and the files of the same row that do
not clash keep going. Two other cases do not ask. A file sent onto a folder of the same name fails
("A folder with this name exists."), and a folder sent onto a file fails ("A file with this name
exists."). A folder sent onto a folder merges with it, and the files inside are checked one by
one.

## Many small files: tar batches

Sending thousands of tiny files one at a time is slow on a connection with a long delay. When an
upload row has at least 50 files of 1 MiB or less, PenSSH packs them into archives of up to 1 000
files or 64 MiB each and sends them in a faster way:

1. PenSSH builds a `tar` archive and uploads it to a temporary file on the server.
2. When the upload is complete, PenSSH runs the server's `tar` command to unpack it into the
   destination folder.

The server needs the `tar` command. PenSSH checks this once per connection, and the Log says
"tar found on the server" or "tar not found on the server: files go one by one". Without `tar`,
every file is sent one at a time. Files larger than 1 MiB, files that need an answer in the
file-exists dialog, and all downloads never use tar.

In the Queue tab a row sent this way has "tar stream" in the brackets, for example "412 files
(226 of 412, tar stream)". A file counts as done when its archive is unpacked.

The temporary files live in the folder `~/.penssh-tmp/` in your home folder on the server. The
folder is private to you (mode 0700). Each time a window connects, PenSSH deletes the entries
there that are more than 1 hour old, for example after a crash. If PenSSH cannot make the folder,
the Log warns you and the archives and part files go to the destination folder instead.

If you cancel or the connection drops while an archive is uploading, nothing in the destination
changed. If `tar` fails while unpacking, PenSSH removes the files that `tar` was writing and did
not finish, and the row fails with `tar`'s message. Retry sends the rest.

After all files of a row are in place, folders get the modified time of their source.

## Order of names

Both panes sort names in natural order: folders first, then links, then files. Within each group,
names compare without regard to case, and numbers inside names compare as numbers. So `IMG_2`
comes before `IMG_10`, and `file-1` comes before `file9`.

## Opening and editing a remote file

Open a file on the server with Enter, a double-click, or **Open** in the right-click menu.

![A file open for editing, with the Queue tab](images/sftp-2.1f.png)

1. PenSSH downloads the file to a temporary folder on your PC and keeps its modified time.
2. It opens the copy with the Windows app for that file type. If no app is set for the type,
   Windows shows its "Open with" dialog.
3. The Queue tab gets a row with an eye icon. Its status is **Watching** and the note says "open
   for editing, saves are uploaded".
4. Each time you save in the app, PenSSH waits a second for the app to finish writing and uploads
   the file to the original path. The status changes to **Saved 12:47** (the time of the last
   upload) and the Log says "Uploaded … after a save".

While it works, the status can also read **Opening…**, **Saving…**, **Asking…**, **Paused** (the
connection is down; the save goes up after it comes back) or **Not saved** (the last save could
not be uploaded). Rows that are open for editing are not counted as transfers in the summary; it
adds "· 1 open for editing" instead.

Open the same remote file again in the same window and PenSSH opens the copy it already has,
without a new download.

Click **Stop** on the row to end the watch. PenSSH removes the row and deletes the temporary
copy. Saves after that are not uploaded.

### When the server's file changed

Before PenSSH uploads a save, it compares the file on the server with the version you downloaded
or last uploaded. If they differ, or the file is gone, a dialog asks what to do.

![The dialog for a file that changed on the server](images/sftp-2.2b.png)

- **Overwrite the server's file** uploads your copy and replaces the server's file. If the file
  was deleted, it is created again.
- **Keep both** uploads your copy under a free name. This is the default.
- **Don't upload this save** keeps the server's file as it is (Escape).

After **Keep both** or **Don't upload this save**, your next save asks again.

### Where the temporary copies live

Copies of opened files are in `%LOCALAPPDATA%\penssh\temp`. Each running PenSSH has its own folder
there, named `instance-` followed by random letters and digits, with the copies in subfolders. You
can run several PenSSH windows or programs at once without them touching each other's files. The
Log shows the full path of each copy, never its content.

PenSSH deletes a copy when you click **Stop**, when you close its SFTP window, and when PenSSH
quits. When PenSSH starts, it also deletes the folders of PenSSH programs that are no longer
running (for example after a crash). It never touches the folder of a program that is still
running. A copy that its app still holds open stays until a later start finds it free.

## Where windows open

PenSSH remembers where its main window and its SFTP windows were: position, size and whether
they were maximized. They open there again at the next start. The places are saved in
`%LOCALAPPDATA%\penssh\windows.toml`. The file holds only numbers. Delete it to reset all
windows; PenSSH writes a new one when a window moves.

- All SFTP windows share one place: the one where you last moved, resized, maximized or closed
  an SFTP window. When an SFTP window is already open, the next one opens a little lower and to
  the right of it, so you can see both.
- If the screen a window was on is gone (a monitor is unplugged, or the resolution or scale
  changed), the window opens on a visible part of the screen instead.
- If the file cannot be read, a banner says "Window positions could not be read." and PenSSH uses
  the default places. If it cannot be written, the banner says "Window positions could not be
  saved."

## Closing a window with work left

If you close an SFTP window while rows are Checking, Waiting, Asking, running or Paused, or files
are open for editing, PenSSH asks first.

![Closing a window with transfers and an open file](images/sftp-2.10.png)

The dialog "Close web-01?" says how many transfers run or wait, and warns that "config.php is
open for editing. Saves after the window closes are not uploaded." **Close window** stops the
transfers: unfinished files are removed, finished files stay. **Cancel** (Escape) keeps the
window.

Quitting PenSSH (**File** > **Quit**, or closing the main window) asks "Quit PenSSH?" when any
SFTP window has such work. It lists each busy window, for example "web-01: 3 transfers, 1 file
open for editing". **Quit** stops them in the same way. **Cancel** keeps PenSSH running. Without
such work, windows and PenSSH close at once.

## Coming later

- Pausing and resuming transfers, and resuming an interrupted transfer, also after PenSSH was
  closed.
- Permission and owner columns and chmod.
- The last folder and bookmarks per host.
- One SSH connection shared by windows of the same host.
