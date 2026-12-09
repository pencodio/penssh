# Plan: try cpui as penssh's UI toolkit (not started)

cpui (github.com/DEEIX-AI/cpui, Apache-2.0) is a Rust UI framework, immediate mode (like egui),
drawn on the CPU (no GPU), built on winit + softbuffer + AccessKit. Latest 0.1.4 (first release
29 Nov 2026, so very young: API changes between 0.1.x releases). MSRV 1.89, we use 1.100.

Goal: the same checks as the Slint spike (docs/brief.md, "Known Slint limits"), with the same fake
data, so the two can be compared side by side and the user can choose. Slint stays the choice
unless cpui is clearly better.

## Where

A throwaway crate at `E:\spikes\cpui-check`, outside the penssh repo (so no git noise and no
rust-analyzer lock inside penssh), with its own `[workspace]`, `cpui = "=0.1.4"`. Deleted after
the report.

## Steps

1. **Read first** (no code): cpui.io guides (getting started, layout, theming, widgets,
   distribution), the `NOTICE` file (the renderer comes from Winc: attribution terms), the
   examples `list`, `windows`, `gallery`, and the source for how "dropped files" reach the app.
2. **Run the official examples** in release: `list` (100 000 rows), `windows`, `gallery`.
   Cheap first look at speed, look and DPI.
3. **Build the same spike as with Slint:**
   - Main window with fake hosts; "New SFTP" opens one more OS window per host.
   - SFTP window: two panes of 10 500 fake rows (Name / Size / Modified), sort by column.
   - Multi-select with Explorer rules (click, Ctrl, Shift, Ctrl+A), and pressing a selected row
     keeps the selection so the whole selection can be dragged.
   - Right-click menu on rows.
   - Drag rows from one pane to the other (`Ui::drag_source` / `Ui::drop_target`).
   - Drop files from Explorer and tell which pane they landed on.
   - Queue tab with live progress bars, Log tab.
   - Vietnamese file names (with diacritics) in the list and in a text field, typed with the IME.
4. **Measure** (release build, same machine): time to open an SFTP window, sort 10 500 rows,
   frame time while scrolling fast, **CPU use while idle and while scrolling** (CPU renderer),
   RAM with 3 windows, exe size, cold and warm build time.
5. **Look**: screenshots next to the Slint spike's; Windows 11 feel (cpui has its own style, not
   Fluent), 100 % and 150 % scaling, light/dark following the system.

## Blockers (stop and tell the user)

- No way to receive files dragged from Explorer, even through winit events.
- Scrolling 10 500 rows slower than 16 ms per frame, or high CPU use while idle.
- No second OS window, or Vietnamese text / IME broken.
- Licence or NOTICE terms that do not fit an MIT app.

## Report

A table Slint vs cpui for each check above, plus: API fit with the core/app split (immediate mode
reads the core's snapshot every frame), maturity risk (0.1.x, weekly releases), and a
recommendation. The user decides; nothing in penssh changes until then.
