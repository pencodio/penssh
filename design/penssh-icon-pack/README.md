# PenSSH icon pack

Icon: 02f, a `>_` prompt on a cream tile: graphite `>`, the `_` in yellow colored pencil (PenDevo family style).
- `penssh-icon.svg`: sketch version (wobble filter + colored-pencil hatching on the _), for 128 px and up.
- `penssh-icon-small.svg`: simplified version (solid fills, thicker lines, no wobble), for 96 px and below.

## Windows app (Rust)
- `windows/penssh.ico` holds 16, 20, 24, 32, 40, 48, 64 and 256 px. Embed it in the exe with `winres` in `build.rs`:
  ```rust
  let mut res = winres::WindowsResource::new();
  res.set_icon("assets/icons/penssh.ico");
  res.compile().unwrap();
  ```
- Window icon in eframe: load `png/penssh-256.png` into `egui::IconData` and pass it to `ViewportBuilder::with_icon`.

## Web
Copy the files in `web/` to the site root and add to `<head>`:
```html
<link rel="icon" href="/favicon.ico" sizes="any">
<link rel="icon" href="/favicon.svg" type="image/svg+xml">
<link rel="apple-touch-icon" href="/apple-touch-icon.png">
<link rel="manifest" href="/site.webmanifest">
```
