# Report: cpui 0.1.4 as penssh's UI toolkit

Trial of the plan in `docs/cpui-trial-plan.md`, done on 2026-12-09. The throwaway crate is at
`E:\spikes\cpui-check` (one file, about 650 lines), the cpui source at `E:\spikes\cpui-src`.
Same machine as the Slint spike, display at 100 % scaling, release builds.

## Decision

2026-12-09: the user chose to keep Slint. The hand checks below were not finished; they are kept
for reference if cpui is looked at again.

## Status

Every check that could be driven from here passed. Four checks need a person at the keyboard and
are still open (see "Still to check by hand"). Two of them (files dropped from Explorer, typing
with EVKey) are on the blocker list, so the recommendation below holds only if they pass.

## Slint vs cpui

| Check | Slint 1.19.1 (earlier spike) | cpui 0.1.4 |
|---|---|---|
| Several OS windows | Yes | Yes: `ui.open_window`, one `App` for all windows, `close_requested` per window. 46–58 ms from the click to the first frame of an SFTP window (includes making 21 000 fake rows) |
| 2 × 10 500 rows, sort by column | 6–16 ms | 0.4–2 ms by size or date, 25 ms by name (that is our `to_lowercase` compare, not cpui) |
| Fast scrolling | Up to 140 FPS | Benchmark (F5): both panes jump 37 rows every frame for 5 s. Frame interval p95 5.1 ms, worst 7–24 ms in 4 runs; `ui()` takes 0.1–0.3 ms. Two earlier runs had one stall of 0.26 s and 0.67 s that did not come back; keep an eye on it |
| CPU while scrolling non-stop | not measured | 33–38 % of one core |
| CPU while idle | not measured | 47 ms of CPU in 10 s with 4 windows open (about 0.5 %); an idle window draws nothing |
| RAM, main window + 3 SFTP windows | not measured | Working set 40 MB, private 23 MB |
| Exe size | not measured | 3.78 MB with the size profile (13.7 MB with a plain release build) |
| Build time | not measured | Cold release build 110 s, warm 3.6–5 s |
| Multi-select (click, Ctrl, Shift, Ctrl+A) | Own code in Rust model | Built in for `ui.table`, but table rows cannot be drag sources. Used `ui.list` with our own rows and selection code instead (about 60 lines), same as with Slint. Ctrl+A selects all 10 500 |
| Press on a selected row keeps the selection | Needed a fix | Works with our own code: collapse on release only if no drag started (`drag_source` suppresses the click) |
| Right-click menu on rows | Yes, no shortcuts in `ContextMenuArea` | Yes (`ui.context_menu`), menu items take `.shortcut(...)`, submenus, danger items. A right click inside the selection keeps it |
| Drag rows from one pane to the other | Yes | Yes: `ui.drag_source` / `ui.drop_target`, the whole selection of 7 rows moved, with a "7 items" badge next to the pointer (`ui.drag_preview`) |
| Files dropped from Explorer | Needs `unstable-winit-030` + Win32 for the position | `ui.dropped_files()` gives the paths with no position, like Slint. The pane is found with Win32 `WindowFromPoint` + `ScreenToClient` against the panes' rects, no unstable feature needed. **Not yet checked by hand** |
| Drag files out to Explorer | Not possible | Not possible either (`take_dropped_outside` only returns our own payload) |
| Queue tab with live progress | Yes | Yes: `ui.progress`, redraw with `request_repaint_after(33 ms)` only while jobs run |
| Vietnamese names in lists, titles, text field | Yes | Yes, drawn with the system font (Segoe UI); pasted Vietnamese text with stacked diacritics shows correctly. cpui handles winit IME events (preedit, commit). **Typing with EVKey not yet checked by hand** |
| Look | Fluent, close to Windows 11 | cpui's own style (like shadcn/ui): clean but not Fluent. Light theme followed the system. Screenshot: `E:\spikes\cpui-check\screenshot-sftp-100pct.jpg` |

## Still to check by hand

1. Drag one or more files from Explorer onto the left pane, then the right pane, of an SFTP
   window. The Log tab must name the right pane each time.
2. Click the filter field and type a Vietnamese phrase with EVKey (Telex). Check the
   underlined preedit text, the caret, and that backspace works.
3. Set Windows scaling to 150 %: text sharp, sizes right, the window keeps its layout.
4. Switch Windows to dark mode while the app runs: all windows follow.

Run: `E:\spikes\cpui-check\target\release\cpui-check.exe`. F5 in an SFTP window runs the scroll
benchmark; results go to the Log tab.

## API fit with the core/app split

- Immediate mode suits the split: the app holds a snapshot from `penssh-core` and draws it every
  frame; a background thread wakes the UI with `ui.waker()`. No models or callbacks to keep in
  sync, unlike Slint's `VecModel` and `.slint` properties.
- No markup language: the UI is plain Rust, so no `.slint` files, no live preview and no
  designer-friendly file. The "design first, then .slint" rule would become "design first, then
  Rust".
- The API is easy to guess: the spike compiled on the first try from the docs and source.
- Layout needs care: the bottom panel left empty space that a fixed `h(200)` did not explain at
  first sight.

## Maturity risk

- First release 2026-11-28, five releases in nine days (0.1.0 to 0.1.4). `main` already holds a
  long list of unreleased changes, some that penssh would want (`raw-window-handle` access,
  scrollbar modes, `scroll_metrics`, window parent/centered, `row_key`).
- Breaking changes go only into minor versions (docs/versioning.md), but 0.x minor versions will
  come often. Pin with `=` and expect to fix code on each upgrade.
- One small team (DEEIX AI). Apache-2.0; ship its `NOTICE` (the renderer comes from Winc) in our
  third-party notices. Our app may say "built with CPUI" but may not use the name or logo as its
  own (TRADEMARKS.md). Both fit an MIT app.

## Recommendation

Keep Slint. cpui passed every check that could be run here and is lighter (memory, idle CPU, a
simpler drop path, menu shortcuts), but it does not do anything penssh needs that Slint cannot,
and it is three weeks old with a fast-moving API and no Fluent look. That is not "clearly better",
the bar the plan set. Look again when cpui reaches 0.2 or 0.3.

If the two hand checks (Explorer drop, EVKey) fail, that settles it. If they pass and you prefer a
lighter app, written only in Rust, over the Fluent look and Slint's maturity, cpui is a workable
choice.

## Exe size

The release profile cpui recommends (`lto = "fat"`, `codegen-units = 1`, `strip = true`,
`panic = "abort"`): 3.78 MB, built in 83 s (deps already compiled). cpui's own examples are
3.4–4.0 MB. No fonts are bundled: cpui uses the system fonts.
