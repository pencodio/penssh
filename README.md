# penssh

An SSH profile manager and two-pane SFTP client for Windows, written in Rust with
[egui](https://github.com/emilk/egui).

- Profiles in one place, plus the hosts of `~/.ssh/config`.
- Terminals open in Windows Terminal, PowerShell 7 or Windows PowerShell with `ssh.exe`, logged in
  automatically through penssh's built-in key agent (keys stay in memory only).
- A two-pane SFTP window per server, with a transfer queue and fast folder uploads.

**Status:** early skeleton. The design screens come first; see `docs/brief.md`.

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
