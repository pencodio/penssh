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
