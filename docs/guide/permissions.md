# Permissions and owners on the server

This page covers the **Permissions** and **Owner** columns of the server pane and the
**Permissions…** dialog, which changes the permissions of files and folders on the server. The
examples use the server `web-01.example.com` and the user `deploy`.

PenSSH changes permissions over SFTP, the same connection that lists the files. It needs no shell
on the server, so it also works on servers that allow SFTP only. It never changes the owner or
the group of a file.

## The columns

The right pane (the server) has two more columns after **Modified**. The left pane (your PC)
keeps **Name**, **Size** and **Modified**.

![The server pane with the Permissions and Owner columns, and the right-click menu](images/sftp-2.11.png)

- **Permissions** shows the nine characters that `ls -l` shows after the type letter, for example
  `rwxr-xr-x`. A set user ID or set group ID shows `s` (or `S` when the execute bit is off) in
  the owner's or the group's execute place. The sticky bit shows `t` (or `T`) in the last place.
  The column is empty when the server sent no permissions, and for the `..` row. A link shows its
  own permissions, not those of its target.
- **Owner** shows the name of the owner. PenSSH reads the name from the server's listing (the
  text `ls -l` would show). If it cannot read a name, for example on a server that lists in
  another format, the column shows the user number. Long names end with `…`.

Rest the pointer on either cell to see more, for example "Owner deploy (1000) · group www-data
(33) · 0644". The group is only shown here and in the dialog. Parts the server did not send are
left out.

Click the heading of a column to sort. **Permissions** sorts by the permission number, **Owner**
by the shown text. Folders stay first, as in the other columns.

## Change permissions

1. Select one or more rows in the server pane.
2. Right-click and choose **Permissions…**.

The entry is off while the window is not connected, and while another permissions change of this
window is still running (tooltip "A permissions change is running."). It is not in the local
menu.

![The dialog for three items, two of them folders](images/sftp-2.12b.png)

The title is "Permissions of index.php" for one item, or "Permissions of 3 items". The line below
it says which folder the items are in. The names after **Owner** and **Group** show the owner and
group when all selected items have the same ones.

- **The boxes.** A grid with **Read**, **Write** and **Execute** for **Owner**, **Group** and
  **Others**, and three more boxes: **Set user ID**, **Set group ID** and **Sticky**.
- **Octal.** The same permissions as a number, for example `0644`. The hint reads "Same as chmod
  0644". Type 3 or 4 digits from 0 to 7 and the boxes follow. Click a box and the number follows.
  Other text shows "Type 3 or 4 digits from 0 to 7." and turns **Change** off.
- **A dash means keep.** When you select several items with different permissions, a box that
  differs shows a dash. The **Octal** field is empty with the text "mixed", and the hint reads
  "Boxes with a dash stay as they are on each item." Click a dash box to tick it, click again to
  clear it, and again to go back to the dash. Typing a full number in **Octal** removes all
  dashes.
- **Also change everything inside.** This part shows only when the selection has a folder (not a
  link to a folder). Tick **Also change everything inside <name>** ("inside the 2 folders" for
  more) to change the content of the folders as well. It is off at first. Then choose
  **Files and folders**, **Only files** or **Only folders**. The choice also applies to the items
  you selected: with **Only files**, a selected folder itself stays as it is. The hint says
  "Links are not changed or followed."

Click **Change** (or press Enter) to start. **Cancel** or Escape closes the dialog. If nothing
would change, **Change** closes the dialog and sends nothing. An item whose permissions already
match gets no request.

Each item gets the boxes you set or cleared; boxes with a dash are left alone on that item. Only
the permission bits change, never the size, the times or the owner.

### Links

Links are never changed and never entered. A selected link is skipped, and the Log says "Skipped
the link <name>: the permissions of links are not changed." Links inside a folder are skipped
without a line. A change on a link would change its target, which is why PenSSH leaves links out.

### The order inside a folder tree

A folder that its owner cannot enter cannot be read. So PenSSH chooses the order with care:

- A folder whose new permissions keep the owner's read and execute (`r-x`) is changed first and
  read afterwards. A change to `0755` on a whole tree therefore repairs a tree that was left at
  `0644`.
- Any other folder is read with its old permissions and changed at the end, the deepest folders
  first.

The rule looks at the owner's bits only, because only the owner (or root) can change
permissions. A folder that PenSSH can neither read nor enter is reported, not skipped. It counts
once in the banner, and the Log gives its reason, usually "Permission denied."

### While it runs

The server pane footer shows a small spinner. For more than one item it also shows how far the
change is, for example "Changing permissions… 340 of 1,204+ items". The "+" stays while folders
are still being read. You can go on working, and transfers go on. When the change ends, PenSSH
lists the folder again and keeps your selection.

Closing the window stops the change. A change is not a transfer, so the close dialog does not
count it.

### What the Log and the banner say

- One item: "Changed the permissions of <name> to rw-r--r--."
- Several: "Changed the permissions of 1,204 items in /var/www/shop."
- Each item that failed has its own line: "<path>: <reason>". The change goes on with the other
  items.
- At the end, if something failed, a red banner says "Could not change the permissions of
  <name>." or "Could not change the permissions of 2 of 12 items." with the reason of the first
  failure.
- If the connection drops, the change stops. The banner gives the reason "Connection lost." After
  PenSSH reconnects, it does not start the change again. Open the dialog and start it again.
