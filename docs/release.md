# Release

## What is set up

- `.github/workflows/ci.yml`: on every push and pull request, on windows-latest: `cargo fmt --check`,
  clippy with `-D warnings`, tests (never the `--ignored` real-server tests) and `cargo deny check`.
- `.github/workflows/release.yml`: on a `v*` tag: checks the tag against the `Cargo.toml` version,
  builds `--release`, runs `scripts/package.ps1`, and creates a **draft** GitHub Release with the
  zip and its `.sha256` file. Only `GITHUB_TOKEN` is used.
- `about.toml` and `about.hbs`: cargo-about settings and template. The accepted licences are the
  same as `licenses.allow` in `deny.toml`; change both together.
- `scripts/package.ps1`: builds `dist\penssh-<version>-windows-x64.zip` (penssh.exe, LICENSE,
  LICENSES\, THIRD-PARTY-NOTICES.html, README.md) and a SHA-256 file. Needs a finished
  `cargo build --release -p penssh` and cargo-about. `dist/` is git-ignored.

None of it has been run yet. Action versions are pinned to majors (`@v4`, `@v2`).

## Left to do

1. Create the public GitHub repo `trananhmanh89/penssh` (MIT) and add the remote with the
   trananhmanh89 account rules from `CLAUDE.md` (username in the URL, wincred helper override,
   check with `git push --dry-run`).
2. Install cargo-about locally: `cargo install cargo-about --locked`.
3. Dry run: `cargo build --release -p penssh`, then `.\scripts\package.ps1`. Open the zip, start
   `penssh.exe` from it, read `THIRD-PARTY-NOTICES.html`. If cargo-about rejects a licence or
   needs a clarification, fix `about.toml`.
4. Push and check that CI is green (the first run shows whether `rustup show` installs the pinned
   toolchain and whether the deny action works with `deny.toml`).
5. **Open decision:** installer or portable zip only. The workflow builds the zip only.
6. **Decided: no code signing.** Unsigned exes trigger SmartScreen warnings, so the README
   says so and tells users to choose "More info" > "Run anyway".
7. **Open decision:** the version number of the first release and its changelog. The version is
   `version` in the root `Cargo.toml` (now 0.1.0). The draft's notes are generated from commits;
   edit them before publishing.
8. Tag and push:
   ```powershell
   git tag v0.1.0
   git push origin v0.1.0
   ```
9. Open the draft release, check the zip and checksum, edit the notes, publish.
