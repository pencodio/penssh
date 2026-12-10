# penssh

An SSH profile manager and two-pane SFTP client for Windows, written in Rust with
[egui](https://github.com/emilk/egui).

- Profiles in one place, plus the hosts of `~/.ssh/config`.
- Terminals open in Windows Terminal, PowerShell 7 or Windows PowerShell with `ssh.exe`, logged in
  automatically through penssh's built-in key agent (keys stay in memory only).
- A two-pane SFTP window per server. Upload, download and drag files between the panes or drop
  them from Explorer. A queue shows the progress; many small files go in tar batches; a remote
  file opens in its Windows app and its saves go back to the server.

**Status:** under development. Profiles, terminals, keys, SFTP browsing and transfers are built.

## Guide

- [Uploads, downloads and opening files](docs/guide/transfers.md)
- [Terminal window position](docs/guide/terminals.md)
- [Installing OpenSSH Client](docs/guide/openssh-client.md) (terminals need `ssh.exe`; SFTP does not)

## Build

Windows x64 with the Rust toolchain from `rust-toolchain.toml`:

```powershell
cargo run -p penssh
```

## Licence and credits

penssh is released under the [MIT License](LICENSE).

- Parts of the SSH/SFTP code are based on [e-sh](https://github.com/Nexetry/e-sh) by Nexetry,
  MIT License ([LICENSES/e-sh-MIT.txt](LICENSES/e-sh-MIT.txt)).
- The UI uses egui and eframe (MIT or Apache-2.0).
