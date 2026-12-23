# Release

Everything below runs on the owner's PC except the GitHub steps. The GitHub repository is
`pencodio/penssh` (remote and credentials as in the pencodio notes of the owner's `CLAUDE.md`).

## What is set up

- `.github/workflows/ci.yml`: on every push to a branch, every pull request and when
  `release.yml` calls it, on GitHub's runners: `cargo fmt --check`, clippy with `-D warnings` and
  tests (never the `#[ignore]` real-server tests) on `windows-latest`; `cargo deny check` on
  `ubuntu-latest` (the deny action is a Docker action, which Windows runners cannot run).
- `.github/workflows/release.yml`: on a `v*` tag, three jobs:
  1. `ci`: the CI workflow above.
  2. `build` (`windows-latest`, `contents: read`, no stored credentials, because it runs
     third-party build scripts): checks the tag against the `Cargo.toml` version, takes the release
     notes from `CHANGELOG.md`, builds with `--profile dist`, runs `scripts/package.ps1` and
     `scripts/check-package.ps1`, and uploads the artifact `release` (the zip, its `.sha256` file
     and `release-notes.md`).
  3. `publish` (`ubuntu-latest`, `contents: write`): downloads the artifact `release` and runs
     only `gh release create --draft` with the zip, the `.sha256` file and the notes. It does not
     check out the repository, so it runs no repository code.
  Only `GITHUB_TOKEN` is used.
- Workflows call cargo directly, not `scripts/build.ps1`: a runner starts empty, so
  `scripts/clean-target.ps1` has nothing to clean. This is the one exception to the `CLAUDE.md`
  rule. Third-party actions are pinned by commit SHA with the tag in a comment; to update one,
  look up the tag's commit and change both.
- `about.toml` and `about.hbs`: cargo-about settings and template. The accepted licences are the
  same as `licenses.allow` in `deny.toml`; change both together.
- `scripts/release-notes.ps1 -Version <v>`: prints the `CHANGELOG.md` section of a version; fails
  when it is missing, still "unreleased" or empty.
- `Cargo.toml` profiles: `release` (local builds, `scripts/build.ps1` with no arguments) uses thin
  LTO so a rebuild is quick; `dist` inherits it with fat LTO and one codegen unit for the exes
  that ship. The exes of `dist` are in `target\dist` (`target\x86_64-pc-windows-msvc\dist` in CI).
- `scripts/package.ps1`: builds `dist\penssh-<version>-windows-x64.zip` and its SHA-256 file
  from a finished `dist` build. `dist/` is git-ignored. The zip has one top folder with exactly
  seven files: `penssh.exe`, `penssh-cli.exe`, `penssh-askpass.exe`, `LICENSE`,
  `LICENSES\e-sh-MIT.txt`, `LICENSES\Noto-fonts-OFL.txt` and `THIRD-PARTY-NOTICES.html`. It has
  no README, changelog or guide (they are read on GitHub) and no `cli` folder: Add to PATH in
  Settings copies `penssh-cli.exe` as `penssh.exe` into `%LOCALAPPDATA%\penssh\cli`.
- `scripts/check-package.ps1 [-Launch]`: smoke test of that zip (the file list above, checksum,
  version, `penssh-cli.exe --version`, the askpass helper, notices, licence files; `-Launch`
  starts the unpacked exe and closes it again, with its own `APPDATA` and `LOCALAPPDATA` in the
  work folder, so it never touches your PenSSH data, the copy of the command or your `PATH`).

Decided: portable zip only (no installer for now), no code signing (the README says how to get
past SmartScreen), first version `0.1.0`.

## Rules for every later release

An installed PenSSH updates itself with its own old code (docs/spec.md, Milestone 19), so each
release must keep these rules. `scripts/check-package.ps1` checks the file list of the zip.

1. The repository stays `pencodio/penssh`, public. Tags are `v` and three numbers. Releases for
   users are published as the latest.
2. The zip keeps its name (`penssh-<version>-windows-x64.zip`), its top folder of the same name
   and the seven files. A new version must run without any other file, because an old updater does
   not copy it.
3. The control pipe keeps its name and answers `Status` with `version` and `pid`.
4. The new version reads `pending.json` as docs/spec.md describes it, and cleans up.

A new version must also read the data files of the version before it, and must not write them in a
way that version cannot read: an undo gives them back to the old version.

The updater installs only a zip for which GitHub gives a SHA-256 digest. Whoever can publish or
change a release decides what every updating PenSSH runs.

Optional: turn on immutable releases in the settings of the GitHub repository. A published release
can then not be changed, so nobody can replace a published zip.

## Dry run (no GitHub needed)

1. Once: `cargo install cargo-about --locked --features cli`.
2. `powershell -ExecutionPolicy Bypass -File scripts\build.ps1 build --profile dist -p penssh -p penssh-cli`
   (the exes that ship).
3. `powershell -ExecutionPolicy Bypass -File scripts\package.ps1`
4. `powershell -ExecutionPolicy Bypass -File scripts\check-package.ps1 -Launch`
   (it prints `OK`, or one `FAIL:` line for each failed check).
5. Optional, by hand: unpack the zip to a new folder, start `penssh.exe`, and in Settings try
   **Add to PATH…** and **Remove from PATH** (this changes your real user `PATH`). Then
   `penssh --version` in a new terminal names the new version. Over a 0.1.0 install whose `cli`
   folder is on `PATH`, the first start swaps that folder for `%LOCALAPPDATA%\penssh\cli`.
6. Open `THIRD-PARTY-NOTICES.html` from the zip and read it. If cargo-about rejects a crate's
   licence, add a clarification to `about.toml`; never widen `accepted`.

A zip built here is only for the dry run; release zips come from CI.

## First release

1. The repo `pencodio/penssh` and its remote exist (2026-12-15). Push; both CI jobs must be
   green. If a test fails only on
   the runner, fix it or mark it `#[ignore = "<reason>"]`.
2. In `CHANGELOG.md` change `## 0.1.0 - unreleased` to `## 0.1.0 - <YYYY-MM-DD>`; commit.
3. Tag and push:
   ```powershell
   git tag v0.1.0
   git push origin v0.1.0
   ```
4. Open the draft release, download and run the zip, check the checksum, publish.

If the run fails after the draft exists, delete the draft and the tag before pushing the tag
again.

## Next release

Bump `version` in the root `Cargo.toml`, build so `Cargo.lock` follows, add the changelog section
(`## <version> - unreleased`, then the date when tagging), commit, tag `v<version>`.
