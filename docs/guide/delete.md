# Deleting on the server

This page covers **Delete** in the server pane (the right pane). The examples use the server
`web-01.example.com` and the user `deploy`. **Delete** in the left pane (your PC) is not changed:
it moves items to the Recycle Bin.

A delete on the server cannot be undone. The server has no Recycle Bin, and PenSSH has no Undo.

## Delete items

Select items in the server pane and click **Delete**, press `Del`, or choose **Delete** in the
right-click menu. PenSSH asks once. The dialog lists the first five names and "and 3 more", and
says "From /var/www/shop. Remote files cannot be restored after deleting." When you selected a
folder, a line in red adds "Folders are deleted with everything in them." A link to a folder does
not count as a folder: PenSSH deletes the link and never the folder it points to. It never
follows a link into another folder.

Click **Delete** to go on. **Cancel** or `Escape` closes the dialog and deletes nothing. There is
no second question and you type no name.

## Small and big deletes

- **Small.** Files and links only, 100 at most: PenSSH deletes them at once. The footer of the
  pane shows its spinner and the pane lists the folder again. There is no row in the Queue tab.
- **Big.** A selection that holds a folder, or more than 100 items, becomes a row in the
  **Queue** tab, and PenSSH shows that tab. The name reads "Delete logs/ in /var/www/shop". While
  it runs, the name adds a count:
  - "(4 210 of 10 312 items)" with a bar, when the server could count the items first;
  - "(1 980 items deleted)" with a striped bar, when it could not;
  - "(1 of 3 items)" with a striped bar, when the server does not report the entries it deletes.

  The status of a running row is "Deleting…". A row has no size and no speed. When it ends, the
  name says "(10 312 items)" and the pane lists its folder again. If the pane showed a folder
  inside what you deleted, it opens the folder you deleted from.

A window runs one job on the server at a time, together with its compress, extract, copy and move
jobs; the others wait.

## How the server deletes

After each connection PenSSH checks which programs the server has (the check of [Compress and
extract](archives.md)).

- **With `rm`.** When the server runs commands and has `rm`, PenSSH runs one `rm -rf` script on a
  new channel. A folder with 10 000 files goes in about the time `rm` needs on the server. The
  row says "on the server". The paths go to the script on its standard input, never on a command
  line, so the server's shell reads no name. When the server's `rm` has the option
  `--one-file-system`, PenSSH uses it, so a disk mounted inside a folder you delete is not
  emptied. The delete of that folder then fails with `rm`'s message.
- **Without `rm`.** On a server that runs no commands, or has no `rm`, PenSSH deletes over SFTP.
  It lists several folders together and keeps up to 64 removes in flight at once. The row says
  "on the server · over SFTP". This is slower than `rm`, because every entry is its own request.
  When the check finds no `rm`, the Log says "Delete on the server uses SFTP (rm was not found)."

An item that is already gone counts as deleted. When one item fails, for example with "Permission
denied", PenSSH goes on with the others.

## Cancel

**Cancel** on a delete row stops the delete at once. Rest the pointer on the button: "Stop
deleting. What was already deleted stays deleted." The row stays in the Queue tab as
**Cancelled**, with the note "stopped after 3 870 items; what was deleted stays deleted". The Log
says "Cancelled Delete logs/ in /var/www/shop after 3 870 items. What was deleted stays deleted."
PenSSH asks nothing before it stops.

Closing the SFTP window stops a delete in the same way. The close dialog says "Closing stops 2
compress, extract, copy, move or delete jobs." and the **Quit PenSSH?** dialog says "Compress,
extract, copy, move and delete jobs stop."

A delete row never has **Retry**. A row that ends **Failed** shows the reason in red, for
example "uploads/2026/a.jpg: Permission denied", or "2 of 3 items failed: Permission denied" for
several items. The Log has one Error line for each failed item (20 at most, then "… and 5 more
errors"). The pane lists its folder again, so you see what is left. To finish, select the items
again and click **Delete**. This is safe: what is gone counts as deleted. **Clear finished**
removes Done, Failed and Cancelled delete rows. **Retry failed** leaves them alone.

### When the connection drops

If the connection breaks while a delete runs, the row ends **Failed** with "Connection lost after
4 210 items. rm may still be running on the server; delete again to finish." Over SFTP the row
says only "Connection lost after 4 210 items." The server does not stop a command when the
connection goes, so `rm` may go on for a while. After the reconnect the pane lists its folder.
Delete the items again to finish. While the old `rm` still runs, the new delete may report "No
such file" or "not empty" for entries the old one removed at the same moment. Delete once more.

## What PenSSH refuses

PenSSH checks every item before it deletes anything. If one item breaks a rule, PenSSH deletes
none of them. The banner says "Could not delete <name>." (or "Could not delete 3 items.") with the
first reason, and the Log has a Warning line "Did not delete <path>: <reason>" for each refused
item. No row is made.

| Item | Sentence |
| --- | --- |
| The server's root folder `/` | PenSSH does not delete the server's root folder. |
| Your home folder (the folder the server opens at login) | deploy is your home folder on the server. PenSSH does not delete it. |
| A folder that holds your home folder | home holds your home folder on the server. PenSSH does not delete it. |
| Any item right under `/`, such as `/usr`, `/var` or a link like `/bin` | usr is a top-level item of the server. PenSSH does not delete it. |
| A name that is empty, `.` or `..`, or has a `/` in it | .. is not a name PenSSH can delete. |
| Any delete, when PenSSH does not know your home folder | Not connected. |

The sentences name the item. PenSSH also checks where a link leads: if `/data` is a link to
`/home`, then `/data/deploy` is refused as your home folder. A link itself is not followed, so
deleting only the link is allowed. PenSSH never deletes a folder above the folder the pane shows:
every item is a name in that folder.

"Not connected." appears when the server did not tell PenSSH its home folder at login. Reconnect
the window and try again.

## Limits

- PenSSH checks a path before it deletes. In a folder that other users can change (such as
  `/tmp`), another user could swap a folder for a link between the check and the delete, and the
  delete would follow it. This is as risky with any SFTP client.
- On a server whose `rm` has no `--one-file-system` option, and over SFTP, a disk mounted inside
  a folder you delete is emptied too.
- A top-level item whose name has a line break is deleted over SFTP, in the same row.
- Local deletes still go to the Recycle Bin.

The same safety rules and the same engine apply when a cut is pasted from the server into your PC
(the sources are deleted after the download; see [Cut, copy and paste](copy-paste.md)) and when
a paste on the server clears the half copies of an earlier try.
