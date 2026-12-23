# Updates

PenSSH can update itself. It finds a newer release on GitHub, downloads it, checks it, replaces
its own files and restarts. Nothing is downloaded, replaced or restarted until you click.

PenSSH 0.6.1 and older cannot do this. Install the first version with the updater by hand, as the
[README](../../README.md#install) says.

## The daily check

PenSSH asks GitHub once a day whether a newer release exists. A failed check says nothing and is
tried again after an hour. To check at once, choose **Help** > **Check for updates…**, or press
**Check now** in the **Updates** dialog.

To turn the daily check off, clear **Check for updates once a day** in the **Updates** dialog. The
change is saved at once, in `%APPDATA%\penssh\settings.toml` (`daily_check` under `[updates]`).
If PenSSH cannot read that file, it does not check by itself. **Check for updates…** still works.

When a newer version exists, the Hosts page shows "PenSSH 0.8.0 is available. You have 0.7.0."
with **Update…**. The x hides the banner for that version. **Help** > **Check for updates…** still
offers it.

![The Hosts page with the banner of a newer version](images/updates-1.1k.png)

## What is sent to GitHub

A check is a web request to `api.github.com` for the latest release of `pencodio/penssh`. A
download is a request to GitHub for the zip. GitHub sees your internet address, as with any web
request. PenSSH names itself only as `PenSSH`. It sends no cookie, no token, no login, and no
data about your version, your user, your PC or your profiles.

PenSSH uses HTTPS and the Windows proxy settings. A proxy that asks for a password does not work.

## Download and Restart now

1. In the **Updates** dialog, press **Download**. You can press **Hide** and go on working. The
   download goes on. **Cancel** stops it.
2. PenSSH checks the size and the SHA-256 (a fingerprint of the file) against what GitHub gives
   for the release. The download stays in memory. If you quit PenSSH before you restart, it is
   downloaded again next time.
3. Press **Restart now**. On the Hosts page, the banner "PenSSH 0.8.0 is ready to install." has
   **Restart…**, which opens this dialog. **Later** keeps the download.
4. PenSSH replaces its files, closes and starts the new version. Then it shows "PenSSH was updated
   to 0.8.0." with **What's new**.

PenSSH is not code signed. The SHA-256 check finds a damaged, cut or swapped download. It does not
protect you against someone who can publish or change releases of `pencodio/penssh` on GitHub.

PenSSH never asks for administrator rights. Keep its folder in a place you can write to.

![The Updates dialog with a downloaded version and Restart now](images/updates-1.12d.png)

## What a restart does

If SFTP windows are open, **Restart PenSSH to update?** asks first. It lists the windows, with the
work that is not finished. **Restart** goes on. **Cancel** keeps the download.

- **Transfers** pause. After the restart, the Hosts page offers to resume them (see
  [Pause, resume and unfinished transfers](transfers.md#pause-resume-and-unfinished-transfers)).
- **Compress, extract, copy, move and delete jobs** stop.
- **Files open for editing**: PenSSH deletes their temporary copies. Saves after that are not
  uploaded.
- **Keys** are locked. Unlock them again when you need them. Passwords and passphrases that you
  saved stay in Windows Credential Manager.
- **Terminals** that are already connected stay open. An `ssh` that still needs a key or a
  password from PenSSH fails; run it again.
- **Other programs** must ask you again before they use a profile. Waiting requests are dropped.
- **SFTP windows** close and are not opened again.

![The question before a restart with unfinished work](images/updates-1.5c.png)

## When updates are not available

The **Updates** dialog then has only **Close**, and PenSSH does no daily check.

- "Updates are not available in this build." You run a development build.
- "This PenSSH was not installed from the release zip, so it cannot update itself." The file
  `THIRD-PARTY-NOTICES.html` is not next to `penssh.exe`. This is so for a build from source.

## When something fails

The dialog shows the reason, with **Close**, **Try again** and, when a newer version is known,
**Release page**. When a download or a replacement fails, your version keeps running. Some reasons
tell you what to do:

- "PenSSH cannot write to its own folder, …": move the folder to a place you can write to, or
  [unpack the new version by hand](#unpack-a-release-by-hand).
- "… from an earlier update is still in use. Close the terminals that use penssh and try again."
- "PenSSH runs as …, not as penssh.exe, so it cannot replace itself.": rename the program back to
  `penssh.exe`.
- "The update of the PenSSH in … is not finished. Start that PenSSH once, then try again."

## When the new version does not start

The old PenSSH watches the new one. The new version must start and answer within 120 seconds. If
it does not, PenSSH puts the old files back and starts the old version. The Hosts page then shows,
for example, "PenSSH 0.8.0 did not start. PenSSH 0.7.0 is back." with the reason and **Release
page**.

If the PC goes off while the files are replaced, the next start puts the old files back and says
"The update to PenSSH 0.8.0 was interrupted. PenSSH 0.7.0 is still installed."

![The banner after a new version did not start](images/updates-1.1n.png)

## Repair by hand

These cases are rare. Quit PenSSH first.

### Only `penssh.exe.old` is left

`penssh.exe` is missing from the folder, for example after a power cut. Rename `penssh.exe.old` to
`penssh.exe` and start it.

### A file could not be put back

PenSSH says "Could not put … back: … Rename ….old to … by hand." In the PenSSH folder, delete the
file with the name in the message, if it is there. Then rename the file with `.old` at the end to
that name. Do this only when the `.old` file exists.

### Unpack a release by hand

Do this when the new version does not start and the old one did not come back, or when PenSSH says
"penssh.exe.old is missing, …".

1. Close the terminals that run `penssh`.
2. Download `penssh-<version>-windows-x64.zip` from the GitHub Releases page.
3. Copy the files from the folder in the zip into your PenSSH folder, and replace the old ones.
4. Start `penssh.exe`.

### "Delete that file"

PenSSH says "… `pending.json` cannot be read: … Delete that file, then try again." The file is
`%LOCALAPPDATA%\penssh\update\pending.json`, the note about an unfinished update. Delete it and
try again.
