# design/

Design reference for penssh, the same way pendevo does it (`E:\pendevo\design\README.md`).

- `screens/`: one standalone HTML file per screen, named by screen number
  (`2.1-sftp.html`). The planned screens are listed in `docs/brief.md` ("Project structure").
- `INDEX.md`: every screen with its size and the Slint / Rust files that draw it.
- `tokens.json`: colours, fonts, radii and sizes; `crates/app/ui/theme.slint` must match it.
- `render.ps1` (to come): renders `screens/` to `png/` with Microsoft Edge in headless mode.
  `png/` is not committed.

**Checking a screen:** build with `--features design-preview`, run
`penssh.exe --preview 2.1 --screenshot target\preview\2.1.png`, render the mockup, and compare
the two images. Fix differences in layout, text and colour.
