# design/

Design reference for penssh, the same way pendevo does it (`E:\pendevo\design\README.md`).

- `screens/`: one standalone HTML file per screen, named by screen number
  (`2.1-sftp.html`), plus `index.html` with every screen on one page. Built by
  `build-screens.js`: change the script, then run `node design/build-screens.js design/screens`.
- `INDEX.md`: every screen with its size and the Slint files that draw it.
- `tokens.json`: colours, fonts, radii and sizes; `crates/app/ui/theme.slint` must match it.
- `render.ps1`: renders the mockups with Microsoft Edge (headless) and the app with
  `--preview`, both at scale 1, to `target\preview\<screen>-mockup.png` and `<screen>-app.png`.

**Checking a screen:** build with `cargo build -p penssh --features design-preview`, run
`.\design\render.ps1 2.1` (or no argument for every screen), and compare the two images. Fix
differences in layout, text and colour. The app screenshot leaves out the menu bar of the main
window: Slint's snapshot draws the window content only.

To open a screen yourself: `penssh.exe --preview 2.5b` (no `--screenshot`) keeps the window open.
