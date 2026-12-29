# Changelog

## 0.1.0

First working version: a fast viewer for local 3D models with an Anvil (GPUI) interface and
rendering by the installed libf3d 3.5.0 through its C API. Source files are only read, never modified
(verified by checksums before and after the test sessions).

### Added

- View mode in a single window: open models with the Open button, `Ctrl+O`, drag-and-drop, or
  `--open <path>`; formats come from the installed F3D readers (GLB, OBJ, STL, FBX and others).
- Browse neighbouring files in the current folder with `←`/`→`; the last requested file wins when
  several loads are queued, and a pinned camera (`P`) carries the exact view (position, direction,
  orbit centre, scale and projection) between versions.
- Camera: orbit with the left mouse button, pan with `Shift`+drag or the middle button, zoom to the
  cursor with the wheel (surface point eased to the pointer), orbit centre on the visible surface
  with a double-click (depth taken from the `display_depth` pass — the public C API has no picker),
  standard views `1`/`3`/`7`/`9`, fit `Enter`, home view `Home`, previous view `Backspace`,
  orthographic projection `5`.
- Orientation cube in the side column (clickable faces with axis letters), model-only mode `H`,
  controls help `F1`, an info (`i`) explanation toggle, Russian/English UI, system/light/dark themes.
- Background render thread owning the WGL context and F3D engine; the scene is presented in a
  borderless popup window because GPUI's DirectComposition surface hides Win32 child windows.
  The window closes only after the render thread released the engine, so shutting down during a
  load is clean.
- `--bench` measurement mode: first frame including file read and fit, median of five repeated
  openings, and three 10-second rotation runs with per-run frame counts and p95 frame intervals.

### Verified

- Full local checks pass on this PC: `cargo fmt --check`, 20 unit tests, clippy for Windows and
  for Linux (`cargo-zigbuild`), plus a separately run ignored WGL depth test.
- Depth picking against known geometry at DPI 96/120/144/192 in both projections: front faces at
  z=0.8 and z=1.45 reproduced within 0.006; zoom drift of the picked point stays within 1 physical
  pixel (limit is 2).
- Live window sessions with screenshots in RU/EN × light/dark at normal and minimum sizes:
  empty state, GLB/OBJ/STL opening (including the file dialog from a Cyrillic path), rapid
  A→B→C browsing ending at "3 of 3", pinned view across versions, help dialog, model-only mode,
  error banner that keeps the previous scene under its own name, synthetic `WM_DROPFILES`
  drop onto the native scene window, minimize/restore.
- No rendering while idle: in an 11-second idle interval the performance log recorded zero frames.
- Measurements at 1280x720 (release, hidden window, AMD Radeon Graphics, swap interval 0):
  a 24-triangle GLB — first frame 27.4 ms, median repeated opening 21.7 ms, rotation p95
  28.5–33.0 ms; a 3,920,000-triangle GLB — 226.0 ms, 177.0 ms, p95 30.2–43.5 ms.
  Frame stamps are `SwapBuffers` returns on a hidden window, not on-screen presentation times.

### Known limitations

- Live drag-and-drop from Explorer was not exercised (only a synthetic `WM_DROPFILES` message to
  the scene window); display scaling verified live at 125% only — 100%/150%/200% and moving the
  window between monitors are unverified (depth/zoom math is covered by the DPI 96–192 test).
- Visible Tab focus ring and screen-reader announcements are wired in code but were not confirmed
  by screenshot or listening; live switching of the Windows system theme is unverified.
- Folder, Inspect and Compare modes from the approved mockup are not part of this version yet.
