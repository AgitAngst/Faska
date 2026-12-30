# Changelog

## 0.7.0

Use **Folder → Check models…** to review a group of game assets against
the same limits. Find a problem in the summary, inspect it on the model,
then recheck just the file you fixed.

### Choose the files and limits

- **Ctrl+G** in the folder grid opens a confirmation page with the folder,
  search, number of eligible files, excluded formats and active limits.
  Edit the query before starting. An empty query includes the whole grid.
- Include every matching GLB, glTF, OBJ, STL, PLY and FBX file, even if
  it is off screen or its preview failed. Subfolders and Favorites stay
  outside the check. Referenced textures, buffers and material libraries
  are read as dependencies.
- Use the saved profile, including explicit zero limits. Unsaved edits
  stay out of the run. A missing profile uses standard checks. For a
  damaged, inaccessible or newer profile, retry reading it or explicitly
  continue without limits. The profile file stays untouched.

### Follow the review

- Review one model at a time in the background. The order and limits are
  fixed at launch. Each model and its local resources are read at its turn,
  so changes to a shared texture can affect later files. Source analysis
  runs independently of preview generation and does not test F3D rendering.
- Keep browsing, change the language or switch folders. **Ctrl+Shift+G**
  in the grid returns to the latest summary. Individual A/B reviews take
  priority between files. Cancelling one review leaves the other running.
- See progress, the current file and completed results. **Cancel** keeps
  accepted results and marks the remaining files **No result**. A read
  error counts as a processed file. Processing continues with the next one.
- Filter by errors, warnings, skipped checks, passed models or missing
  results. Search by name or extension within the selected group. The
  counts cover all models and may overlap. Each row shows its own check
  counts, main issue, completeness, scene triangles including instances
  and estimated RGBA8 texture memory. A dash distinguishes missing data
  from zero.

### Inspect, fix and share

- **Open report** or **Enter** reads the file and its dependencies again,
  even if the path is already open. The report uses the current limits.
  Separate messages flag changed sources, missing copies and different
  limits. A failed import keeps the last good scene. Highlights use only
  findings from the displayed version.
- **Back to folder summary** or **Alt+←** restores the row, search, filter
  and scroll position. After completion or cancellation, **Recheck** reads
  one processed file with the original limits. A new read error replaces
  stale numbers. Cancelling a recheck keeps the previous result.
- **Save summary as JSON…** (**Ctrl+Shift+S**) writes a new local file
  using `faska.folder-review` version 1. It includes the profile, language,
  completion state, counts and every file in the original order. Unprocessed
  files have a null result. Search text, paths and internal identifiers
  stay out of the export. Existing files are never replaced.

### Upgrade and limitations

- Only the latest summary is kept in the window. Save it before starting
  another review or closing Faska. Folder review does not monitor the
  directory for subsequent changes.
- The detailed `faska.game-review` version 1 report, clipboard text, profile,
  bookmarks, favorites and thumbnail cache keep their existing formats.
  No migration or additional dependencies are required. Extract the Windows
  x64 ZIP and keep F3D 3.5.0 installed separately.

### Verification

- Compared folder and individual checks on all six formats, including a
  1,000-triangle limit with 1,000 and 1,001 instanced triangles. Verified
  partial results for missing textures and unavailable dependencies.
- Cancelled before the first result and after seven of ten files. Verified
  that cancelling a recheck preserves the previous row and that exporting
  a filtered summary still includes every file in the original order.
- Tested the full workflow, from choosing files to inspecting a UV overlap
  and rechecking a fix, in English and Russian, in all three theme settings
  and at two window sizes. Checked keyboard focus on return and after a
  folder refresh.
- Ran two 300-model sets with empty and populated thumbnail caches, including
  a million-triangle GLB. Each set produced the same summary on both passes.
  The folder worker held at most one temporary copy and released all 2,414
  copies across twelve runs. An individual review waits for the current file
  to finish, which can take several seconds on a large mesh.
- Added `--heavy` to `scripts/review_samples.py` to reproduce the larger
  test set. Running the script without this option produces the same files
  as in 0.6.0. Both modes require a new output directory.
- Compared detailed JSON and clipboard text with 0.6.0 in both languages.
  Opened bookmarks written by 0.4.0.14 in 0.7.0 and vice versa.
- Passed 220 local tests and 12 additional WGL tests with F3D 3.5.0 on
  Windows x64. Formatting and Clippy checks passed, including Clippy for Linux.

## 0.6.0

Open **Game asset review** with **Ctrl+G**, choose **Findings** and select **Show on
model** to inspect the face, edge or UV coordinates behind a result. Use
**Back to findings** or **Esc** to return to the same row.

### Finding locations

- Game asset review now retains the source triangles behind degenerate and duplicate
  faces, inverted normals, open edges, non-manifold edges and inconsistent
  winding. An edge points to its first occurrence, even across split vertices.
- Degenerate, mirrored, out-of-range and overlapping UVs keep the original UV
  set and triangle numbers. Each overlap counts as one pair. Touching borders
  still count as zero overlaps.
- Keep up to 64 reproducible examples per row. Totals include every case
  found within the existing analysis limits. Running out of comparisons is
  reported separately from the example limit.
- Reapplying a profile preserves the locations when rows change status or move
  in the list. The clipboard text and version 1 game review JSON keep the
  same fields and counts. Locations live only in memory.
- Selecting a status still marks the row for copying. For scene totals,
  missing resources, skipped checks and rejected imports, the info button
  explains why there is no location to display.

### Inspect a location

- Pause on the last displayed pose. In Compare, the report side fills the
  viewport for the inspection. Each side keeps its own clip time at the shared
  playback position.
- Fit the location while keeping the current direction and projection. Orbit,
  pan, zoom or change views using a separate camera and history. **Enter**
  fits the location again. The pinned view stays unchanged.
- Read the side, version, mesh, primitive, node, face and triangle indices.
  Step through locations and active instances independently. A yellow outline
  marks the selected location; a wider cyan outline marks the other face of
  a pair. Dashes indicate hidden sections. A collapsed face appears as a
  segment or a point.
- For UV findings, toggle **3D** and **UV** to see the same triangle in its
  original coordinate set. Pan and zoom beyond the unit square. Choose
  **Face 1** or **Face 2** to inspect either participant in an overlap.
  The two outlines use different widths so both remain visible when they coincide.
- Use **Ctrl+S** or **Ctrl+Shift+C** to save or copy the highlighted viewport
  with the current background setting. Controls, measurements and comparison
  guides stay out of the image.
- Return to the previous material or diagnostic view, camera history, comparison
  layout, page, search, filter and copy selection. Playback stays paused.

### Reliability and compatibility

- Prepare the geometry from the displayed copy in the background. Paging uses
  the same posed vertices. Cancel preparation or retry a failed display without
  reopening the file. A failed frame keeps the last confirmed selection.
- Discard stale requests when the file, side, report, pose or layout changes.
  A rejected export can still be reviewed without marking the previous model.
- Source checks still evaluate the original geometry. Highlights follow the
  sampled pose, including supported skinning and morph targets. Animated FBX
  inspection requires a single stack. Draco and meshopt analysis requires
  complete uncompressed fallback data.
- Existing bookmarks, the local review profile, favorites and thumbnail cache
  use the same formats. No migration or new dependencies are required.
  Install F3D 3.5.0 separately and replace the previous Faska files with the
  contents of the Windows x64 ZIP.

### Verification

- Checked finding locations on GLB, glTF, OBJ, STL, PLY and FBX samples.
  Verified all ten rules on a single OBJ by checking face and edge indices
  and the outlines in ten 3D snapshots and four UV snapshots.
- Inspected an animated overlap on side B, returned to the original wipe
  and verified that both the viewport PNG and the JSON report were byte
  identical to the originals. Reloading a corrected export removed the pair.
- Confirmed that 0.4.0.14 and 0.6.0 can restore each other's bookmarks.
  Compared the review profile and reports across a round trip to 0.5.0.
- Tested keyboard navigation and both interface languages at the minimum
  and default window sizes, with light and dark themes. Verified cancellation,
  retry after a failed frame, and the absence of new frames while idle.

## 0.5.0

Play motion, compare poses and check an export against your project's limits
before bringing it into a game. This release also adds surface diagnostics,
favorites, a persistent thumbnail cache and an optional File Explorer command.

### Animation

- Open an animated model paused at its first pose. Drag the timeline, enter a
  time in seconds or use **Space** to play and pause. **Shift+Space** stops
  and rewinds. Static models keep the full viewport.
- Use **↑** and **↓** to step forward and back by a frame, or hold **Shift**
  to jump between keys. The frame step defaults to 25 fps and can be set
  from 1 to 1,000 fps independently of playback speed.
- Open **Animation** with **Ctrl+J**. Choose one clip, add or remove clips,
  select all or search a long list. Set speed from 0.25× to 4×, reverse the
  direction and choose Once, Loop or Bounce.
- Compare two clips by their progress through each interval. For example,
  halfway through 1–3 s on A and 4–8 s on B shows 2 s and 6 s. Swapping A
  and B keeps each file's clips. A static side stays still.
- Preserve the displayed pose when inspecting materials or saving a PNG.
  Hidden time does not advance the animation. Starting a measurement pauses
  playback; moving to a different pose clears the previous measurement.
- Match clips by unique name after re-export. Report a missing clip, failed
  seek or unavailable channel. When a new frame cannot be shown, keep the
  last confirmed time and poses.
- Open a warning on the timeline to see the affected clip number and, in
  Compare, the side. Each affected clip also carries a note in the list.
- Long clip names leave the add and remove buttons accessible. Hover to see
  the name wrapped inside the panel. For very long names, select one clip and
  open Animation details to read the full name. Reopening Animation clears
  the search and keeps the selected clips.

### Game asset review

- Press **Ctrl+G** to inspect the displayed version and its local resources.
  Compare applies one profile to both models and shows B minus A. When an
  import fails, switch between the last displayed version and the available
  data from the failed attempt.
- Count source geometry and scene instances separately. Check indices,
  transforms, world bounds, scale, winding, duplicate and degenerate faces,
  open edges and edges shared by more than two faces.
- Check normals, tangents and UV sets, including overlaps with positive area,
  collapsed triangles, mirrored faces and coordinates outside the unit square.
  Review material bindings, missing and unused maps, image dimensions, alpha
  modes and an estimated RGBA8 texture budget.
- Compare explicit LOD chains and suspected groups identified by name. Check
  joints, bind matrices, original weights, influences, morph targets, channel
  targets, key order, rotation values and cubic spline data.
- Press **Ctrl+Shift+G** to set six numeric budgets and five LOD and UV rules.
  A blank budget has no limit. Zero is a real limit. Changing the profile
  reevaluates the current results without rereading models.
- Filter **Findings** by status and search with **Ctrl+F**. Search accepts
  localized values, limits and the original units. Copy selected
  rows with **Ctrl+C** outside a text field. **Ctrl+Shift+S** saves a new
  `faska.game-review` version 1 JSON report with all findings, the profile,
  completeness flags and comparison deltas. Reports keep model names and
  omit full paths. An existing report is never overwritten.
- Reopen the review to clear the search, status filter and row selection
  while keeping the current results and saved limits.

### Inspect surfaces

- Open **Inspect → Surface** with **Ctrl+I**. Press **N** to show normal
  directions. Color and text distinguish original normals from calculated
  face normals.
- Press **U** for a UV checker, **L** for a flat UV layout and **V** or
  **Shift+V** to move between UV sets. Zoom and pan the layout independently
  of the 3D camera. **Home** fits all islands, including those outside 0–1.
- Press **A** to inspect alpha, including material factors, vertex colors,
  texture alpha and mask cutoffs. Press **O** to adjust overall opacity
  between 0% and 100%. The starting value is 45%.
- Press **0** to restore the model. Diagnostic views preserve the original
  scene for picking, retain the camera and animation position, and appear
  in snapshots. Folder previews continue to use the original materials.
- Press **F1** for the updated shortcuts. Scroll with the arrow keys or
  Page Up and Page Down. Home and End jump to the first and last entries.
- Windows UI Automation now exposes the text of notes, full clip names,
  labeled measurements and review metrics, and each action with its shortcut
  in the help dialog.

### Folder, favorites and cache

- Remove the 256-file preview limit. The grid builds visible rows first;
  the strip holds one page and the remaining previews are prepared in the
  background. **F5** refreshes the current list.
- Reuse 320 × 180 previews across launches. Keys include model and dependency
  contents, background, dimensions, renderer and cache format. Corrupt entries
  are rebuilt. If disk storage is unavailable, visible previews still work
  in memory.
- Inspect usage and clear the 512 MiB cache under **Folder → Cache**.
  When the cache fills up, the least recently used previews are removed first.
  Successive reads and writes within one process keep their order even when
  the system clock returns the same time twice or moves backwards.
  Clearing cancels old work and keeps visible previews. Scrolling then uses
  memory until the list, folder or background changes.
- Use **Ctrl+D** to toggle a favorite and **Ctrl+Shift+D** to open the
  searchable list, even in an empty window. Distinguish same-name models by
  folder. Missing files stay listed so you can restore or remove them.
  Opening a favorite resumes browsing its actual folder.

### Windows integration and upgrades

- Use **Ctrl+Shift+E** to select the displayed source in File Explorer,
  including the selected side in Compare. This works without enabling the
  context menu.
- **Ctrl+E** opens **Tools → File Explorer**. Enable **Open in Faska** for
  the current user, update it after moving the executable or disable it before
  removing the app. The default application and neighboring commands are
  preserved. On Windows 11, look under **Show more options**.
- The equivalent commands are `--install-explorer`, `--update-explorer`
  and `--remove-explorer`. Installation uses supported F3D readers; removal
  works without F3D. Registration checks ownership and contents, reports
  conflicts and rolls back completed writes on failure.
- Extract the ZIP to a local folder. Existing 0.4.0 bookmarks keep their
  format. Favorites and review limits use separate `favorites.json` and
  `game-profile.json` files under `%LOCALAPPDATA%\Faska`. Only generated
  previews live in `thumbs`. F3D 3.5.0 remains a separate installation.
- Faska checks favorites, bookmarks, review limits, cache entries and lock
  files before opening them. A link in place of a profile file is rejected.
- Windows packaging remaps local build paths in native C headers as well as
  Rust sources, keeping ufbx assertions enabled.

### Format coverage and verification

- Inspect glTF 2 (GLB or JSON), OBJ/MTL, STL, PLY and FBX source data.
  Text and binary FBX use ufbx 0.11.8 with independent external loading
  disabled. Local buffers, maps and material libraries must stay under the
  model's directory. Keep their relative paths when moving a model.
- Checked three poses for node, joint and morph animation in GLB and glTF.
  The F3D 3.5.0 reader animated the node and joint in both text and binary
  FBX, but skipped the morph. Select one clip and use **Inspect → Normals**
  or **Alpha channel** to check the shape directly from the FBX data. All three
  poses were visible in the alpha view.
- For Draco and meshopt, review requires a complete uncompressed fallback
  for the affected geometry.
  Unsupported data and checks that hit a resource limit are marked as skipped.
- Verified synchronized poses, UV sets, alpha masks, overlapping translucent
  surfaces, failed exports and retry, profile persistence, read-only source
  files and JSON deltas after re-export. A second pass over 300 distinct OBJ
  models reused the thumbnail cache with zero new preview renders.
- Tested bookmarks in both directions with Faska 0.4.0.14. After saving a
  second view in 0.5.0, the older viewer restored both the perspective and
  orthographic views and left bookmarks, favorites and review limits intact.
- Verified the Explorer command in an isolated Windows 10 registry hive,
  including opening a file before and after moving Faska, selecting A and B
  in their folders, detecting conflicts and removing the command without F3D.
  The Windows 11 menu has not been tested directly.

## 0.4.0

Compare two exports from the same viewpoint, keep an eye on the next export
and save the views you want to revisit. This release adds the fourth workspace
tab, **Compare**, and a **Tools** panel that also works in View and Inspect.

### Compare revisions

- Choose models A and B independently, including files with the same name in
  different folders. Use **Ctrl+Shift+O** to replace B or **X** to swap sides.
  Cancelling a file dialog keeps the current pair.
- Press **S** for side by side or **W** for a wipe. Drag the divider or use its
  percentage slider. Switch to **A** or **B** for a full view, then return to
  the previous wipe position. The divider reuses the two rendered images.
- Orbit, pan, pick a surface and zoom under the pointer from either side. The
  pair shares one camera, projection, undo history, lighting and material
  settings. **Enter** fits A and **Home** restores A's initial camera. Faska
  keeps the original coordinates and scale of both assets.

### Reload after export

- Press **F5** to reload the selected model or turn on **Auto-reload** for the
  session. Faska watches both open files and known local dependencies, waits for
  writes to settle and retries an incomplete export up to three times.
- Keep the displayed scene while a replacement loads. A successful frame
  updates the file details, home view, thumbnail and dimensions. Failed or
  superseded requests leave the last working view available.
- Open GLB, glTF, OBJ, STL and PLY from temporary copies so the exporter can
  replace the originals. Copies include glTF buffers and images, OBJ material
  libraries and their texture maps. Thumbnail readers also use copies of
  standalone texture images. Keep these resources under the model's
  folder. The limits are 512 MiB per file, 1 GiB and 257 files per set, and
  64 MiB for JSON. Other readers still open the source file directly.
- Check the TerraScan signature before treating a `.bin` as a point cloud.
  This prevents F3D from trying to render a glTF buffer as a folder thumbnail.
- Recheck each opened file against the model directory before copying or
  fingerprinting its contents. An export that redirects a dependency outside
  the model directory is rejected.

### Bookmarks, measurements and snapshots

- **Ctrl+B** opens named bookmarks, including before a model is loaded. Save
  several views of one asset, search by name or path, rename entries and
  confirm removal. Each entry stores the full path, camera and projection in
  `%LOCALAPPDATA%\Faska\bookmarks.json`. A missing file keeps its bookmark.
- **Ctrl+M** shows the selected model's X, Y and Z extents in its original pose.
  The geometry readers cover GLB/glTF 2, OBJ, STL and PLY. Incomplete geometry
  is reported explicitly. The limits for OBJ, STL and PLY are 256 MiB each.
- Pick two points on the same surface model with the mouse or keyboard. The
  segment follows the model as you move the camera or swap sides. Replacing
  that version clears the measurement. Distances use an 8-bit depth image and
  are approximate, in model units.
- Save a new PNG with **Ctrl+S** or copy the image with **Ctrl+Shift+C**.
  Capture the viewport at its current pixel size, including the visible A/B
  layout, with the current or a transparent background. Controls, divider
  lines and measurement markers are excluded. Existing files are never replaced.
  Windows clipboard formats are PNG and DIBV5; alpha support depends on the
  receiving application.

### Verification

- Exercised a re-export, comparison, bookmark, two-point measurement, snapshot
  and restart in one Windows session. Verified the original files afterwards.
  Replacing then restoring an OBJ texture or glTF buffer reproduced the
  original PNG byte for byte. Closing during a 128 MiB read left no copies.
- Checked the two interface languages in both themes at 1040 × 640 and
  1440 × 900 on a 125% display, plus system theme startup and accessible
  control names. On a five-unit test segment spanning 630 pixels the measured
  error stayed below 0.002 units in both projections.

### Install or upgrade

Verify `faska-0.4.0-windows-x64.zip` against `SHA256SUMS` and extract the full
archive. Keep your existing [F3D 3.5.0 installation](https://github.com/f3d-app/f3d/releases/tag/v3.5.0).
Open **Tools** with **Ctrl+T** and press **F1** for the updated keyboard reference.

## 0.3.2

Faska is now available under the [MIT License](https://github.com/AgitAngst/Faska/blob/v0.3.2/LICENSE).
You can use, modify and redistribute Faska, including commercially, as long as you
keep the copyright and permission notices in copies or substantial portions of the software.

### Licensing and packaging

- Added `LICENSE` to the repository and declared `MIT` in the Cargo package metadata.
- Included the same `LICENSE` next to `faska.exe` in the Windows ZIP. The separate
  notices for Rust and third-party dependencies remain in the archive.
- The release check now rejects a missing license file or inconsistent license
  metadata before building the archive.

### Install or upgrade

Verify `faska-0.3.2-windows-x64.zip` against `SHA256SUMS`, then extract the entire ZIP.
The viewer controls, model readers and command-line options are unchanged. An existing
[F3D 3.5.0 installation](https://github.com/f3d-app/f3d/releases/tag/v3.5.0) still works.

### Verification

- Passed formatting, Clippy for Windows and Linux, 28 unit tests and five rendering
  tests on Windows with F3D 3.5.0.
- Tested eight invalid license and manifest cases. Both the release check and the
  preview command stopped before the build. Restoring the files cleared the errors.

## 0.3.1

**Faska** is the new name of the Windows 3D model viewer previously called F3D UI.
This first public release includes View, Folder and Inspect. Open a model, press **P**
to pin the camera and use the arrow keys to browse revisions from the same angle.

### Install or upgrade

- Install [F3D 3.5.0 for Windows x64](https://github.com/f3d-app/f3d/releases/tag/v3.5.0)
  separately. Extract `faska-0.3.1-windows-x64.zip` and run `faska.exe`.
- Update shortcuts and scripts that refer to `f3d-ui.exe`. The Cargo package, library
  and binary are now named `faska`. The command-line options and the `F3D_BIN_DIR`,
  `F3D_UI_PERF` and `F3D_UI_DEBUG` environment variables are unchanged.

### Changed

- The header and the Windows title bar show Faska in both languages. Launching the
  viewer and switching languages now use the same translated window title.
- The benchmark usage message uses the executable name from Cargo. The render engine,
  supported file readers and camera controls are unchanged.
- The English README covers installation, model navigation and building from source.
  The Russian guide includes the updated commands and release procedure.
- GitHub Actions checks the current changelog entry, formatting, Clippy and unit tests
  on Windows and Linux. The Windows package includes third-party notices and ships
  with a separate `SHA256SUMS` file.

### Verification

- Passed formatting, Windows and Linux Clippy checks, 28 unit tests and five Windows
  rendering tests with F3D 3.5.0. Verified the ZIP checksum and ran the extracted viewer.
- Checked the English and Russian window titles in light and dark themes at 1440 × 900
  and 1040 × 640. Switching languages preserved the camera and the loaded model.
- Opened a GLB from a path containing spaces, recovered from a missing file in the
  same window and verified the model's checksum. Tested `--bench` with a model and
  with an empty file list.

## 0.3.0

Inspect mode adds material and lighting controls to the existing viewer. The changes apply to
the current model and subsequent files for the rest of the session. Models, textures and
material files remain read-only.

### Added

- The **Inspect** tab replaces the orientation cube with a 260-pixel side panel. The viewport
  still responds to orbit, pan, zoom, surface focus and standard view shortcuts. The toolbar,
  thumbnail strip and **Model only** command remain available.
- **Original** shows the file's materials. **Clay** uses matte grey shading, removes colour,
  emissive, normal and material textures, overrides metalness and roughness, and suppresses
  emission, unlit shading and vertex colours.
- Independent **Edges** and **Floor grid** switches and a **Light intensity** slider from 0 to 2
  (default 1.25). Arrow keys change the value by 0.05, Page Up/Down by 0.25, and Home/End
  select the limits. Each setting has its own expandable explanation in Russian and English.
- **Model info** shows the displayed file's name, format, size and full path. Long names and
  paths wrap inside the panel. The full path can be copied. Keyboard navigation scrolls the
  relevant setting or the copy button into view.
- **Home view** resets the camera. **Reset inspection settings** restores the file's materials,
  turns off edges and the grid, and resets the light. Both commands stay visible while scrolling.

### Changed

- The render thread updates only the F3D options that changed during interaction. It applies
  the full set before loading each model. Thumbnails keep their own materials and lighting;
  their initial light setup now runs under the shared F3D lock.
- Switching from Clay to Original reloads the displayed file through the existing asynchronous
  load queue. This preserves the camera, projection, orbit centre, home view and undo history.
  The viewer checks file access before clearing the scene. If a read fails after that point,
  it tries to restore the previous model, camera and inspection settings.
- Surface picking temporarily disables the uniform colour map and floor grid so the depth
  pass measures the model alone. Both options are restored before the next visible frame.
- The keyboard help includes Inspect and fits the minimum window size.

### Verification

- Local checks passed: formatting, 27 unit tests, Windows and Linux clippy, and all five
  WGL tests run separately on Windows with F3D 3.5.0.
- Added tests for material transitions and localised file details. New WGL tests use a GLB
  with an embedded texture and OBJ fixtures, including one with external MTL and PNG files.
  They cover pixel-exact restoration, orthographic scale, picking, lighting, edges, the grid,
  missing-file recovery and source file contents.
- Checked the running window in Russian and English, in both light and dark themes, at
  1440 × 900 and 1040 × 640 logical pixels. Compared camera traces, rendered frames and
  source file checksums before and after inspection.
- Verified that skipping ahead while a large GLB reloads discards the superseded result
  and shows the last requested file with the pinned camera and selected settings.

### Known limitations

- F3D 3.5 cannot restore an existing object's materials by resetting options alone. Reloading
  a large file may take time and uses the file's current contents on disk. On Windows the
  GLB reader may keep a file open and prevent renaming it while it is loaded.
- Model info is limited to file details. The F3D 3.5 C API does not expose geometry counts.
  Material overrides were checked on GLB, OBJ and STL; other readers may behave differently.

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
