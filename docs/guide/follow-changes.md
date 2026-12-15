# Panes that follow changes

The panes of an SFTP window list their folder again on their own when something changes. You do
not have to press **Refresh** or F5 for the common cases. The examples use the server
`web-01.example.com` and the user `deploy`.

## What refreshes by itself

- **The PC pane (left).** PenSSH asks Windows to tell it when something changes in the folder the
  pane shows. A file or folder that Explorer, an editor, a build, a download or an archive job
  makes, deletes, renames or writes to shows within about half a second. The sizes and Modified
  times of files that are being written change at the same pace. PenSSH watches only the folder
  the pane shows, not its subfolders, and nothing polls the disk.
- **The server pane (right).** When an upload row of the **Queue** tab ends, the pane lists its
  folder again, about 0.2 seconds later. This happens when the pane shows the folder the row
  uploaded into, or a folder inside it. A whole folder upload lists once, at the end of its row.
  Rows that end close together give one listing. A row that fails, or that you cancel after it
  started, also lists, because some files may have arrived. While the connection is down, the
  pane lists its folder after it reconnects, as before.
- **A PC folder that is not watched.** When a download row ends in the folder the PC pane shows
  (or in a folder inside it), the pane lists the folder again. This covers the drives in "Where
  you still press F5".

A pane starts at most two of these listings per second, and the last change is always listed.

## What you see

These listings are quiet.

- The old rows stay on screen, and you can keep working with them, until the new rows replace
  them in place. There is no "Loading…" cover and the spinner does not run.
- Your selection and the cursor stay on their names. A name that is gone leaves the selection.
- The list does not scroll.
- The filter, the sort order, the **Back** history and the address bar do not change.
- A new listing waits while you press a mouse button over the list (a click, a rubber band, a
  drag of rows), while a right-click menu of that pane is open, and while you drag files out of
  that pane. It appears as soon as you let go or close the menu. Open dialogs such as **Rename**
  or **Delete** do not hold it; they keep the names they were opened with.
- If you open another folder, or press F5, while a quiet listing is on its way, only the newest
  listing is shown.

New folder, Rename, Delete and a permissions change list the folder as before: they select and
scroll to the name you changed. They only lose the "Loading…" cover.

## A folder that is gone

If the folder the PC pane shows is deleted, renamed or moved to the Recycle Bin, the pane opens
the nearest folder above it that still exists, and the **Log** tab says:

`C:\work\site\old is no longer there; showing C:\work\site.`

The gone folder is not added to **Back**. If no folder above opens, the pane shows your Windows
user folder.

If the PC pane shows a folder of a network drive and the drive goes away (the server is off or
the network is down), the pane stays where it is. It does not jump to another folder. The **Log**
tab says that changes are not followed (see below). Press F5 when the drive is back.

## Where you still press F5

- **USB sticks, SD cards, CD drives and other removable drives.** While PenSSH has a folder of a
  drive open for watching, the Windows "Safely remove" says the drive is in use. So PenSSH does
  not watch a removable or CD drive, or a drive on a USB, SD or MMC bus (a USB hard disk shows as
  a fixed disk to Windows, but it has a USB bus, so it is not watched either). The first time the
  pane shows a folder of such a drive, the **Log** tab says:
  `Changes on E: are not followed, so Windows can remove the drive safely. Press F5 to refresh.`
  A download that ends in the shown folder still refreshes the pane.
- **A watch that cannot start or stops** (access denied, a network server that refuses change
  notices, a network drive that went away). The **Log** tab says:
  `Changes in <folder> are not followed: <reason> Press F5 to refresh.`
  You get this line once per drive in a window. Showing another folder tries again, without a
  new line for the same drive.
- **A network server that is quiet.** A network folder can accept the watch and never send a
  change. PenSSH cannot know this, so the pane does not update. Press F5.
- **Other changes on the server.** Another program or another window that changes the server
  folder is not noticed. Saves of a file you opened with the **Editing** rows do not refresh the
  server pane either. Press F5.

## Log lines

The **Log** tab shows only these lines for this feature. A watch that starts or works gives no
line.

- `Changes in <folder> are not followed: <reason> Press F5 to refresh.` (once per drive)
- `Changes on <drive> are not followed, so Windows can remove the drive safely. Press F5 to
  refresh.` (once per drive)
- `<folder> is no longer there; showing <other folder>.`
- `Could not refresh <folder>: <reason>` (a warning). A quiet listing failed. The old rows stay,
  and there is no banner. You get the line once per folder until a listing of it works again.
