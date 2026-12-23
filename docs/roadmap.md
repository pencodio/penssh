# Roadmap

Milestones in order. Details for each are in `docs/brief.md`; the full behaviour goes to
`docs/spec.md` as each milestone is planned.

1. **Skeleton** (done): workspace, `penssh-core` and `penssh` crates, placeholder window with
   About, licences.
2. **Design** (done): `design/tokens.json` and the HTML screens listed in the brief; the user
   approves them.
3. **UI prototype** (done): the screens in egui with fixture data, preview mode
   (`--preview <screen> --screenshot <png>`) compared against the mockups.
4. **Profiles and terminals** (done): profile store, `~/.ssh/config` reading and import, opening
   terminals (wt / pwsh / powershell).
5. **Keys** (done): built-in agent (keys in RAM, named pipe for the current
   user only), Keys screen, Credential Manager for passwords and passphrases.
6. **SFTP** (done): connect (host keys, auth, ProxyJump, keepalive, reconnect), browse, file operations.
7. **Transfers** (done): queue, file-exists dialog, mtime kept, tar batches for many small files,
   pipelined parallel uploads, open/edit remote file, natural name order, drop from Explorer.
8. **Release**: CI on Windows, `cargo deny`, `cargo-about` notices, installer or portable zip.
9. **Resume, permissions and places** (done; step 7, one SSH connection shared by the SFTP
   windows of a host, was dropped by the owner on 2026-12-12): pause and resume of queue rows,
   resuming interrupted uploads and downloads (also after a restart), Permissions and Owner
   columns and chmod in the remote pane, the last folders and bookmarks per host.
10. **Keys made simple** (done): each profile owns its key (Import key… / Change…), no Keys page and no
    sidebar, one passphrase prompt in PenSSH for terminals and SFTP, a status bar with the unlocked
    keys and Lock all, a Settings dialog, and Open ~/.ssh/config in the user's editor.
11. **Other programs use the profiles** (done; the key store first planned here was dropped by the
    owner on 2026-12-12; profiles keep their key file path): a generated ssh_config, the `penssh` command (`--help`, `list`, `status`,
    `request`, `ssh`) for AI agents and scripts, askpass for password profiles, an Access requests
    dialog with a Windows notification, and Include / PATH buttons in Settings.
12. **Compress and extract** (done): in both panes of the SFTP window, Compress… to `.zip` or
    `.tar.gz` and Extract here / Extract to… for `.zip`, `.tar`, `.tar.gz` and `.tgz`; on this
    PC in Rust (`zip`, `tar`, `flate2`), on the server with its own `tar`, `gzip`, `zip` and
    `unzip` over SSH, no download; each job a Queue row with Cancel; extracting never replaces
    a file.
13. **Copy, cut and paste** (done): Cut, Copy and Paste (Ctrl+X, Ctrl+C, Ctrl+V) in both panes; a
    paste in the same pane copies or moves on that side (Rust on this PC, `cp` / `mv` or an SFTP
    rename on the server), a paste in the other pane uploads or downloads through the queue;
    the local pane shares the Windows clipboard with Explorer; paste never replaces a file.
14. **Open terminal per pane** (done): the SFTP toolbar's Open terminal goes; each pane gets a terminal
    button and the row menus "Open in terminal": the remote pane opens `ssh` in the folder it
    shows, the local pane the default Windows terminal in its folder. Independent of 12 and 13.
15. **Panes follow changes on their own** (done): the local pane watches
    the folder it shows and lists it again when it changes; the remote pane lists its folder
    again when an upload into it ends; these listings are quiet (no Loading cover, the old rows
    stay until the new ones replace them). Independent of 13.
16. **Fast delete on the server** (done): a remote delete runs the server's
    own `rm -rf` in one script (SFTP with many requests in flight when there is no shell), as a
    Queue row with a count and Cancel (no Retry); safety rules in core refuse `/`, the home folder,
    items right under `/` and folders that hold the home folder.
17. **The penssh command lives in PenSSH's data** (done): the release zip holds only
    `penssh.exe`, `penssh-cli.exe`, `penssh-askpass.exe` and the licence files, flat; Add to PATH
    copies the command to `%LOCALAPPDATA%\penssh\cli` (as `penssh.exe`) and puts that folder on
    the user PATH, as PenDevo does. Spec: docs/spec.md, Milestone 17.
19. **PenSSH updates itself** (in progress): a daily check of the GitHub releases, a download checked
    against the release metadata, replacing the files in place, a watched restart with undo.
    Spec: docs/spec.md, Milestone 19.
