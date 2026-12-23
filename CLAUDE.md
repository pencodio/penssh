# Notes for Claude Code

Talk to the user in Vietnamese.

penssh is a Windows-only SSH profile manager and two-pane SFTP client (Rust + egui). Read
`docs/brief.md` first: goal, decisions (profiles, secrets, keys, licence), known egui limits and
the environment.

Rules that matter most:
- `crates/core` owns SSH, SFTP, files, secrets, the key agent and processes; `crates/app` only
  shows state and sends commands.
- Design first: mockup in `design/screens/`, values in `design/tokens.json`, then the Rust
  UI code. Each window and UI file starts with a comment naming the design screens it draws.
- e-sh (`github.com/trananhmanh89/e-sh`, no local copy) is reference only. Code borrowed from it starts with the e-sh credit line
  from the brief ("Licence and credit").
- Secrets (passwords, passphrases, decrypted keys) never go to files, logs, the Log tab, command
  lines or environment variables.
- File size: keep a source file under about 800 lines of non-test code and a function under
  about 80 lines (UI drawing functions up to about 150). These are guides, not hard limits.
  - Split by responsibility into a folder module (`queue/mod.rs`, `queue/journal.rs`,
    `queue/view.rs`), not at an arbitrary line count. Each new file starts with a short comment
    saying what it holds.
  - Unit tests longer than about 300 lines go in a sibling `tests.rs` (`#[cfg(test)] mod tests;`).
  - Before adding to a file or function already over the guide, split the part the task touches
    first, in its own move-only commit (no behaviour change), then make the change in the next
    commit.
  - Do not split a whole file only for its size; split what a task touches.
- Run cargo from PowerShell, not Git Bash.
- Build, test and run through `scripts/build.ps1`
  (`powershell -ExecutionPolicy Bypass -File scripts/build.ps1 <cargo arguments>`; no arguments
  builds the release exe), not cargo directly; only `cargo fmt` and `cargo deny` may run directly.
  Exception: the GitHub workflows in `.github/workflows/` call cargo directly (CI runners need no
  target clean-up).
- Build files are kept small by `scripts/clean-target.ps1` (target\debug 15 GB,
  target\release 10 GB, target\dist 10 GB, target\tmp 5 GB; never the exes). `scripts/build.ps1` runs it after cargo, and a hook in
  `.claude/settings.json` runs it after every cargo build, test or run command. Any new script
  that runs cargo must call it at its end.
- Git: the default identity from the global git config, "Mr. Meo" with the no-reply email
  `20571336+trananhmanh89@users.noreply.github.com`. Commit and push only when the user asks;
  one-line commit messages, no co-author or "generated with" lines.
