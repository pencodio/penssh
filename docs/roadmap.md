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
9. **Resume, permissions, places and shared connections** (done except step 7, which the owner
   paused: the shared SSH connection is not built): pause and resume of queue rows,
   resuming interrupted uploads and downloads (also after a restart), Permissions and Owner
   columns and chmod in the remote pane, the last folders and bookmarks per host, one SSH
   connection shared by the SFTP windows of the same host.
10. **Keys made simple**: each profile owns its key (Import key… / Change…), no Keys page and no
    sidebar, one passphrase prompt in PenSSH for terminals and SFTP, a status bar with the unlocked
    keys and Lock all, a Settings dialog, and Open ~/.ssh/config in the user's editor.
11. **PenSSH keeps the keys, other programs use the profiles**: keys stored by PenSSH (DPAPI) with
    Import/Export, a generated ssh_config, the `penssh` command (`--help`, `list`, `status`,
    `request`, `ssh`) for AI agents and scripts, askpass for password profiles, an Access requests
    dialog with a Windows notification, and Include / PATH buttons in Settings.
