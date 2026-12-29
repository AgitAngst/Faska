# Changelog

## 0.2.0

Second stage: the Folder mode from the approved mockup — browse a folder by real thumbnails
instead of flipping files blindly, plus a hideable thumbnail strip in View mode.
Source files are still only read, never modified (checksum sets verified again for this stage).

### Added

- Folder mode (View/Folder tabs in the header): a grid of the supported models in the opened
  file's folder with a thumbnail, file name and size on each card; the folder path and a
  "shown of total" counter are visible. Empty states explain themselves (no file opened yet,
  no supported models in the folder).
- Search in Folder mode: substring match on the file name or exact extension match, case-insensitive
  including Cyrillic; a leading dot searches by extension only. `Ctrl+F`/`Ctrl+K` focuses the
  search, `Enter` in the field opens the first match, the clear button and `Esc` reset the query.
- Keyboard selection in the folder grid (arrows, `Home`/`End`, `Enter`); moving the selection
  never changes the shown model until a card is actually opened. The shown model is marked with
  an accent bar and a check mark on its card.
- Thumbnail strip in View mode: a hideable horizontal strip (the "Strip" toggle in the toolbar)
  with the same cards and the same active mark as the folder grid; clicking a card loads that
  file through the usual loading rules (pin view, error handling and stale-load discarding
  behave exactly as with arrow-key browsing). The strip hides together with the panels in
  Model-only mode.
- Background thumbnail thread with its own hidden WGL window and a second F3D engine: thumbnails
  are rendered offscreen (`render_to_image`, 320×180) in list order, in generation-tagged
  batches so a folder switch abandons the previous batch; the first 256 files of a folder get
  thumbnails, the rest keep a placeholder. A file that fails to render shows a warning icon
  instead of a thumbnail and can still be opened normally (with the usual error banner).
- All engine call sequences of both threads are serialized by one lock (`F3D_LOCK`): parallel
  calls into two engines crashed inside `f3d.dll` during live testing; no crashes occurred
  after serialization.

### Verified

- Full local checks pass on this PC: `cargo fmt --check`, 24 unit tests, clippy for Windows and
  for Linux (`cargo-zigbuild`), plus the two ignored WGL tests run separately (surface-depth
  picking from 0.1.0 and thumbnail orientation/alpha on an asymmetric fixture).
- Live window sessions with screenshots in RU/EN × light/dark at normal and minimum sizes:
  folder grid and strip with real thumbnails (including the 819,200-triangle sphere and the
  overlap detail in the correct orientation), broken-file warning card, active-model marks in
  both places, arrow-key selection followed by `Enter` (opens the selected file, selection
  alone leaves the scene untouched), card click opening, Cyrillic search ("дет" → one match),
  `Enter` in search opening the first match, `Ctrl+F`, `Esc` behaviour in search and grid,
  strip toggle off, Model-only hiding the strip, return from Folder preserving the camera,
  opening a damaged file from the folder (error banner, previous scene and name retained),
  empty-folder and no-file-opened states.
- The window stays responsive while thumbnails are being built (mode switches, search and
  viewing a heavy model during generation), stale-generation thumbnails never appear in a new
  folder, and the window closes cleanly: the thumbnail thread is stopped on close so its event
  sender releases the channel (processes exited with code 0 after `WM_CLOSE`).

### Known limitations

- Thumbnails are built for the first 256 files of a folder; there is no on-disk thumbnail cache
  and no virtualization of very large folders (the grid renders all cards). Regeneration after
  external file changes happens on folder re-entry.
- `Esc` with focus inside the search field clears the query and returns to View in one press
  (the field's own Escape handling runs first); with focus on the grid, `Esc` clears the query
  first and returns on the second press.
- Unverified carries over from 0.1.0: live Explorer drag-and-drop, display scaling other than
  125% and multi-monitor moves, the visible Tab focus ring and screen-reader announcements,
  live Windows system-theme switching. Clipboard paste into the search field was not confirmed
  by automation; typing in the Russian layout was verified live.
- Inspect and Compare modes from the approved mockup are not part of this version yet.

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
  28.5–33.0 ms; an 819,200-triangle GLB — 226.0 ms, 177.0 ms, p95 30.2–43.5 ms.
  Frame stamps are `SwapBuffers` returns on a hidden window, not on-screen presentation times.

### Known limitations

- Live drag-and-drop from Explorer was not exercised (only a synthetic `WM_DROPFILES` message to
  the scene window); display scaling verified live at 125% only — 100%/150%/200% and moving the
  window between monitors are unverified (depth/zoom math is covered by the DPI 96–192 test).
- Visible Tab focus ring and screen-reader announcements are wired in code but were not confirmed
  by screenshot or listening; live switching of the Windows system theme is unverified.
- Folder, Inspect and Compare modes from the approved mockup are not part of this version yet.
