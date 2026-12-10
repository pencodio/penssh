# Last folders and bookmarks

PenSSH remembers the folders you worked in on each server, and keeps a list of bookmarked folders
for each pane. This page covers both. The examples use the server `web-01.example.com` and the
user `deploy`.

## Last folders

When you close an SFTP window (or quit PenSSH), PenSSH saves the folder of each pane. The next
time you open an SFTP window for that host, the panes open in those folders.

- The server pane opens the last folder of the host. If there is none, or it cannot be opened any
  more, it opens the **Remote folder** of the profile, and then the login folder of the server, as
  before. A last folder that fails to open adds a line to the **Log** tab, for example "Could not
  open the last folder /srv/shop: No such file or folder." There is no red banner.
- The PC pane opens the last local folder of the host, or your Windows user folder when there is
  none or it cannot be opened. A last local folder that fails to open adds a line to the Log in
  the same way.
- After a dropped connection and a reconnect, the window opens the folder it showed before.
- A host is a profile or a host of `~/.ssh/config`. Two windows of the same host save the same
  place: the one you close last wins.
- If the server pane never finished listing, its last folder is left as it was.
- PenSSH writes the folders when the window closes. If PenSSH crashes, the folders of that run
  are lost.

## Bookmarks

Both panes have a **Bookmarks** button (a bookmark icon) after the **Up** button.

![The Bookmarks list of the server pane](images/sftp-2.13.png)

- The server pane keeps its own bookmarks for each host.
- The PC pane keeps one list that every host shares, because your local folders are the same
  whichever server you open.

Click the button to open the list. It shows the bookmarks in the order you added them. The folder
the pane shows now has a check mark. Click a bookmark to open it, as if you had typed the path.
**Back** returns to the folder you left. If the folder cannot be opened, the pane stays where it
is, a banner says why, and the bookmark stays in the list. Rest the pointer on a long path to see
it whole. With no bookmarks, the list says "No bookmarks yet."

The last line of the list is **Bookmark this folder**. When the pane already shows a bookmarked
folder, it is **Remove this bookmark** instead. The shortcut is **Ctrl+D** with the file list
active, and it does the same. The Log says "Bookmarked /var/www/shop" or "Removed the bookmark
/var/www/shop".

The server button is off while the window is not connected (tooltip "Not connected."). The last
line is also off while the pane has not listed its folder yet.

Limits:

- A list holds up to 50 bookmarks. At 50, **Bookmark this folder** is off with the tooltip "50
  bookmarks at most. Remove one first." Ctrl+D shows the same text in a banner.
- A path longer than 4096 characters is not saved ("The path is longer than 4096 characters.").

If PenSSH cannot save a bookmark, a banner says "Could not save the bookmark." with the reason.
The list stays as it was. Windows of the same host see a change the next time their list opens.

## Where it is saved

PenSSH saves both in `%APPDATA%\penssh\places.toml`, next to your profiles. The file holds folder
paths only, no passwords and no file content. It looks like this:

```toml
# Written by PenSSH: folders only.
[local]
bookmarks = ['D:\Photos\2026']

[hosts."profile/3f2a9c1e"]
last_remote = "/var/www/shop"
last_local = 'D:\Photos\2026'
bookmarks = ["/var/www/shop", "/var/log/nginx"]
```

`[local]` holds the PC bookmarks. Each host has its own part, named after its profile id (or
`config/<host name>` for a host of `~/.ssh/config`).

- Deleting a profile removes its part of the file. A host that disappears from `~/.ssh/config`
  keeps its part.
- Several PenSSH programs can run at once. They take turns writing, and each one changes only its
  own part of the file.
- Delete the file to forget every folder and bookmark. PenSSH writes a new one when needed.

### A damaged file

If PenSSH cannot read the file (it is not valid TOML, for example), each SFTP window that opens
writes "Bookmarks and last folders could not be read: <reason>" to the **Log** tab. The window
works without last folders and bookmarks, and PenSSH does not write over the file in that run, so
you can fix it. Trying to bookmark a folder then shows the banner "Could not save the bookmark."
Fix or delete the file and start PenSSH again.

If PenSSH cannot save the last folders when a window closes, it writes "Could not save the last
folders: <reason>" to the Log. There is no banner, because the window is closing.
