# Compress and extract

This page covers packing files into an archive and unpacking archives in the SFTP window. An
archive is one file that holds many files and folders. The examples use the server
`web-01.example.com` and the user `deploy`.

Both panes can do it. The left pane works on your PC. The right pane works on the server, and
nothing is downloaded: the server's own programs do the work (see "Programs needed on the
server").

## What PenSSH can make and open

| Task | Formats |
| --- | --- |
| Compress… | `.zip` and `.tar.gz` |
| Extract here, Extract to… | `.zip`, `.tar`, `.tar.gz` and `.tgz` |

PenSSH reads the kind of an archive from the end of its name. Letter case does not matter, so
`BACKUP.TAR.GZ` works. Other formats (`.7z`, `.rar`, `.tar.bz2`, `.tar.xz`, `.zst`) are not
supported. PenSSH does not list or change an existing archive, and it has no compression level
setting.

## Compress

1. Select the files and folders in a pane.
2. Right-click and choose **Compress…**. The line is in the group between **Download to…** (or
   **Upload to**) and **Rename**.
3. Check the **Archive name** and the **Format**, then click **Compress**.

The archive is made in the folder that the pane shows. PenSSH shows the **Queue** tab, and when
the job is done it lists the pane again and selects the new archive.

![The right-click menu of a server archive](images/sftp-2.16.png)

![The Compress dialog for three local files](images/sftp-2.17.png)

The dialog starts with a name that fits the selection:

- One folder: `<folder>.zip`, for example `Holiday.zip`.
- One file: its name without the last extension (`index.php` gives `index.zip`).
- Several entries: the name of the folder the pane shows (`2026.zip`), or `archive.zip` at a
  drive root or `/`.

If that name is taken, PenSSH adds a number: `2026 (1).zip`.

The **Format** control has `.zip` and `.tar.gz`. The default is `.zip` in the left pane and
`.tar.gz` in the right pane. When you change the format, the ending of the name changes with it.
A line under the control tells what the format means:

- Left pane, `.zip`: "Windows opens .zip files by itself."
- Left pane, `.tar.gz`: "Windows 11 opens .tar.gz files in Explorer."
- Right pane, `.zip`: ".zip keeps no permissions or links."
- Right pane, `.tar.gz`: ".tar.gz keeps permissions and links."

**Compress** is off, with a red line under the name, when the name is not allowed (the same checks
as Rename), does not end in the chosen format ("The name must end in .zip."), or is already in
the folder ("<name> already exists in this folder."). In the right pane it is also off when a
selected name has a line break in it, which the server's programs cannot take.

What goes into the archive:

- The selected names and everything under them, with paths relative to the folder of the pane.
- On your PC, hidden and system files are included. A link you select is followed. Inside a
  folder, links to files are stored as files, and links to folders, junctions and mount points
  are skipped (the Log says so).
- On the server, links are stored as links in a `.tar.gz` and in a `.zip`.
- A `.zip` made on your PC keeps the modified times, empty folders and non-English names.

While it works, PenSSH writes the archive as a hidden `.<name>.penssh-part` file in the same
folder. It gets its real name only when it is complete, and never replaces a file that already
has that name. If a file cannot be read, the job fails, the part file is deleted and the row says
why.

## Extract

Select one or more archives. **Extract here** and **Extract to…** appear in the menu only when
every selected entry is a file that ends in `.zip`, `.tar`, `.tar.gz` or `.tgz`.

- **Extract here** unpacks into the folder the pane shows. There is no dialog.
- **Extract to…** opens a dialog with the field **Into folder**. For one archive the field starts
  as the pane's folder plus the archive's name without its ending, for example
  `/var/www/shop/backup-2026-12-08`. For several archives it starts as the pane's folder, and
  each archive goes into a folder named after it. Type a full path, or a name to make a folder
  inside the pane's folder. PenSSH makes the folder if it does not exist.

![The Extract to dialog](images/sftp-2.18.png)

**Extract** is off with "Type a folder." when the field is empty or cannot be used, and with
"<name> is a file." when the name is a file in the listing.

### Existing files are kept, never replaced

If a file of the archive already exists in the destination, PenSSH keeps your file and does not
write that one. The row says how many it kept, for example "kept 3 files that already existed".
A folder that already exists is used. There is no question per file. To get a clean copy,
extract into a new folder with **Extract to…**.

On the server, a `.zip` extract does not count the files it kept, because `unzip` skips them
without saying so.

### What is skipped

Some entries are not extracted. Each skipped entry has a line in the **Log** tab, and the row
shows "skipped 2 entries".

- Entries whose path would leave the destination folder: a path with `..`, a path that starts at
  the root, a drive such as `C:` or a `\\server` path. The Log says "Skipped <name>: its path
  leaves the destination folder."
- On your PC, links in archives. The Log says "Skipped the link <name>: links in archives are not
  made on this PC." An entry whose folder is a link, junction or mount point under the
  destination is skipped too ("Skipped <name>: its folder is a link."), so an archive cannot
  write outside the destination. Devices and pipes are skipped ("Skipped <name>: not a file or
  folder.").
- On the server, the server's `tar` and `unzip` refuse unsafe paths and handle links themselves.

On your PC, a name that Windows does not allow (for example `CON` or a name with `:`) fails that
one file with the reason, and the other files go on.

### Encrypted and damaged archives

PenSSH does not read encrypted zip files and never asks for a password for one. The row fails
with "<name> is encrypted. PenSSH cannot extract encrypted zip files." A file that is not a real
archive fails with "<name> is not a valid zip file." (or ".tar", ".tar.gz"). A zip entry packed
with a method PenSSH cannot read fails that file with "<name> uses a compression method PenSSH
cannot read (<method>)." On your PC, `.zip` files made by Windows Explorer for big files open
too.

## Programs needed on the server

In the right pane PenSSH does not pack or unpack bytes itself. It runs these programs of the
server over the SSH connection (a command run this way is called an exec request) and reads what
they print: `tar`, `gzip`, `zip` and `unzip`, started through `sh`. To stop a job it uses `kill`.

| Job | Needs on the server |
| --- | --- |
| Compress… `.tar.gz` | `tar` and `gzip` |
| Compress… `.zip` | `zip` |
| Extract `.tar` | `tar` |
| Extract `.tar.gz`, `.tgz` | `tar` and `gzip` |
| Extract `.zip` | `unzip` |

After each connection PenSSH checks which of the four programs the server has and writes one line
to the **Log** tab, for example "Archive tools on the server: tar, gzip (zip and unzip not
found)". Paths are given to the programs in a way that a bash, zsh, csh or fish login shell never
reads them.

When a program is missing, the lines that need it are off in the menu, and a tooltip says why:

- "Checking the server's tools…" until the check has answered.
- "The server does not run commands (SFTP only)." when the server refuses exec requests. The Log
  says "The server does not run commands: Compress and Extract are off in the remote pane."
- "tar and zip were not found on the server." for **Compress…**.
- "unzip was not found on the server.", "tar was not found on the server." or "tar and gzip are
  needed on the server." for the extract lines, depending on the selected archives.

In the Compress dialog, a format whose program is missing is off, and the hint says so, for
example ".zip needs zip on the server, which was not found." PenSSH has no fallback that downloads
the archive: on such a server, use **Download**, extract on your PC, and upload again.

![The Compress dialog on a server without zip](images/sftp-2.17b.png)

## Archive jobs in the Queue tab

Each job is a row in the **Queue** tab with an archive icon.

![The Queue tab with compress and extract rows](images/sftp-2.19.png)

- The name reads "Compress to Holiday.zip (37 of 128 files)" while it runs and "(128 files)" when
  done. An extract shows "(37 of 128 files)" when PenSSH knows the count (a local `.zip`) and the
  number of files so far when it does not (a local `.tar` and every extract on the server).
- Rows on the server say "on the server". After a " · " the row can say "kept 3 files that
  already existed", "skipped 2 entries" and, for a failed row, the reason in red.
- The statuses are Checking… (a compress counts the files first), Waiting, Done and Failed. While
  it runs the status is the time left, or "Compressing…" or "Extracting…" when the end is not
  known.
- The bar of an extract on the server is striped, because PenSSH cannot know how far the server's
  program is. Other bars fill as bytes are read.
- **Cancel** stops the job. A compress deletes its part file. An extract on your PC deletes the
  file it was writing. An extract on the server stops the program with `kill` and deletes the file
  it started last. Files that were already unpacked stay. The Log says "Cancelled <row name>".
- **Retry** on a failed row (or **Retry failed**) runs the job again from the start.
- **Clear finished** removes the Done rows.
- There is no Pause or Resume. **Pause all** and **Resume all** leave archive rows alone, and an
  archive job is not kept for the next start of PenSSH.

A window runs one job on your PC and one job on the server at a time; the others wait. These jobs
do not use the transfer slots of the `[transfers] parallel` setting.

The Log has "Compress <what> in <folder> to <archive>" when a job starts and "Done <archive> in
12 s (128 files, 612 MB)" when it ends. An extract writes "Extract <archive> to <folder>" and
"Done extracting <archive> in 4 s (128 files, kept 3)". A failed job writes "Failed <row name>:
<reason>". PenSSH never writes the names inside an archive to the Log, except the entries it
skipped.

If a row fails with "Connection lost. The command may still be running on the server." the
server's program may still be running. **Retry** first deletes what the earlier try left, then
runs again. Jobs on your PC are not affected by a lost connection.

## Closing the window or quitting

Archive jobs cannot be paused, so closing stops them. The close dialog of the SFTP window says
"Closing stops 2 compress, extract, copy, move or delete jobs." When you quit PenSSH with SFTP windows that have work
left, the **Quit PenSSH?** dialog lists them and says "Compress, extract, copy, move and delete jobs stop." after the
sentence about transfers, when both kinds of work exist.

## See also

- [Cut, copy and paste](copy-paste.md) uses the same job rows.
- [Deleting on the server](delete.md) has job rows too.
