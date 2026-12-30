# Faska

Faska is a fast, read-only 3D model viewer for Windows x64. Open a model, zoom in on a
detail, then press **P** to pin the camera. Use **←** and **→** to step through files
in the same folder and inspect each revision from the same angle.

Faska uses [F3D](https://f3d.app/) for rendering and [Anvil GPUI](https://github.com/AgitAngst/Anvil)
for the desktop interface. It leaves your models, textures and material files unchanged.

## Install

1. Install [F3D 3.5.0 for Windows x64](https://github.com/f3d-app/f3d/releases/tag/v3.5.0)
   using `F3D-3.5.0-Windows-x86_64.exe`. Faska loads the rendering library at runtime.
2. Download the Windows x64 ZIP and `SHA256SUMS` from the
   [latest Faska release](https://github.com/AgitAngst/Faska/releases/latest).
   To verify the archive in PowerShell, compare the output of
   `Get-FileHash .\faska-*-windows-x64.zip -Algorithm SHA256` with `SHA256SUMS`.
3. Extract the ZIP, run `faska.exe` and press **Ctrl+O** to open a file.

Faska can open GLB, glTF, OBJ, STL, PLY and FBX. Other formats depend on the readers in
your F3D installation. Keep external buffers, textures and material files under
the model's directory, preserving their relative paths.

If Windows reports that `VCRUNTIME140.dll` is missing, install the
[Microsoft Visual C++ Redistributable for x64](https://learn.microsoft.com/en-us/cpp/windows/latest-supported-vc-redist).
For a custom F3D installation, set `F3D_BIN_DIR` to the absolute path of the folder
containing `f3d_c_api.dll` and its dependencies. For example:

```powershell
$env:F3D_BIN_DIR = 'C:\Tools\F3D\bin'
.\faska.exe --en --dark --open "C:\Models\Demo Model.glb"
```

## Explore a model

- **View** — drag to orbit, hold **Shift** and drag to pan, or scroll to zoom at
  the pointer. Double-click a surface to make it the centre of rotation.
- **Folder** — press **Ctrl+F** to search by file name or extension. Choose a
  thumbnail or press **Enter** in the search field to open the first match.
  Faska builds previews for the whole folder, starting with visible files.
  **Ctrl+D** toggles a favorite. **Ctrl+Shift+D** opens Favorites across folders.
- **Inspect** — switch between the original materials and matte grey clay, show
  mesh edges or the floor grid, and adjust the light. Returning to the original
  materials rebuilds the displayed scene and keeps your camera position.
  **Ctrl+I** opens Surface: press **N** for normals, **U** for a UV checker,
  **L** for a flat UV layout, **A** for alpha, **O** for adjustable opacity
  and **0** to return to the model. **V** and **Shift+V** switch UV sets.
- **Compare** — open A, then press **Ctrl+Shift+O** to choose B from any folder.
  Press **S** for side by side, **W** for a draggable wipe, **A** or **B** for
  a full view of that side, and **X** to swap the files. Both sides share the
  camera. **Home** and **Enter** use A as the reference.

Press **Enter** in the viewport to fit the model, **Home** to restore the opening
view, or **Backspace** to undo a camera move. **H** hides the panels, **Esc** brings
them back and **F1** shows the controls. The interface supports English and Russian,
with light, dark and system themes.

## Review a game asset

1. **Check the motion.** Press **Space** to play or pause, **Shift+Space** to
   rewind, **↑** or **↓** to step by one frame, or hold **Shift** to step by
   key. Drag the timeline or press **Ctrl+J** to enter a time, choose clips,
   adjust speed or play in reverse. Compare synchronizes clips by progress:
   halfway through 1–3 s on A is 2 s, and halfway through 4–8 s on B is 6 s.
2. **Check the source.** Press **Ctrl+G** for geometry, topology, transforms,
   vertex attributes, UVs, materials, textures, levels of detail, skinning,
   morph targets and animation channels. In Compare, the difference is B minus A.
   A failed export can have a partial report while the last good model stays
   on screen. Check the file name, version and source above the results.
3. **Set limits.** Press **Ctrl+Shift+G** to set budgets for triangles, materials,
   texture size and estimated memory, bones and influences per vertex. You can
   also require explicit LODs and check UV coverage, overlap and mirroring.
   A blank limit is off; zero is a limit. Saving rechecks both sides in memory.
4. **Find the problem.** In Findings, choose **Show on model** under a face,
   edge, normal or UV finding. Playback pauses on the displayed pose. Step
   through locations and mesh instances, switch between **3D** and **UV**, or
   select either face of a UV overlap. Yellow marks the selection; a wider
   cyan outline marks the other face. Dashes show hidden sections.
   **Back to findings** or **Esc** returns to the same row, view and selection.
   Playback stays paused. A row can hold up to 64 examples; the count
   includes every case found.
5. **Share the results.** In Findings, use **Ctrl+F** to filter and **Ctrl+C**
   outside the search box to copy selected rows. **Ctrl+Shift+S** writes all
   results and the profile to a new JSON file, omitting full source paths.

Playback depends on the installed F3D reader. Click a timeline warning to
identify an affected clip. F3D 3.5.0 can skip FBX morphs in the material view.
To check the shape, open the file as A, select one clip and press **Ctrl+I**,
then **N**. This view evaluates the pose directly from the FBX data.

The source checks cover glTF 2 (GLB and JSON), OBJ/MTL, STL, PLY and FBX.
Draco and meshopt geometry needs
a complete uncompressed fallback for analysis. Skipped checks and estimates
are marked in the report. See the [format matrix and report schema](https://github.com/AgitAngst/Faska/blob/main/docs/guide/audit.md)
for details in Russian.

## Check a folder

Open **Folder**, optionally search for a name or extension such as `.obj`,
then choose **Check models…** (**Ctrl+G**). Check the folder, file counts
and saved limits before pressing **Start**. Faska includes every matching
GLB, glTF, OBJ, STL, PLY and FBX file in the grid, including off-screen files.
Subfolders and Favorites are excluded.

- The list and limits stay fixed. Each model and its local resources are
  read when its turn comes. Keep browsing while the check runs. In the grid,
  **Ctrl+Shift+G** returns to the latest summary.
- Search the summary with **Ctrl+F**. A model can have both errors and
  warnings, or some skipped checks. The filter counts refer to models.
  The numbers on each row count individual checks.
- Select a processed file and press **Enter** to open a fresh report using
  the current limits. This opens the model in View and can replace a comparison.
  Use **Back to folder summary** (**Alt+←**) to return. After fixing a file,
  **Recheck** updates just that row using the original limits.
- **Cancel** keeps the results already received. Once processing stops,
  **Ctrl+Shift+S** saves the entire list, including files with no result,
  as `faska.folder-review` version 1 JSON. It includes file names without
  directory paths. Save before starting another check or closing the window.

## Work with revisions

- Enable **Tools → Auto-reload** to see a new export. **F5** reloads the selected
  side on demand. If an export is incomplete, you can keep inspecting the previous
  version and retry. GLB, glTF, OBJ, STL, PLY and FBX use temporary copies (512 MiB per
  file, 1 GiB and 257 files per set, 64 MiB of JSON). Other readers may hold the
  source file open. For those formats, Faska watches only the main file and
  the reader handles any external references directly.
- **Ctrl+B** opens bookmarks. Save several named camera positions per model,
  search by name or path and restore a view after restarting. The list lives
  in `%LOCALAPPDATA%\Faska\bookmarks.json`.
- **Ctrl+M** shows dimensions and lets you measure between two surface points.
  The distance is approximate and uses model units. Use the arrow keys to move
  the crosshair and **Enter** to pick a point. **Esc** ends picking.
- **Ctrl+S** saves the current viewport as a new PNG. **Ctrl+Shift+C** copies the
  image to the Windows clipboard. For a transparent background, enable it in
  **Tools → Snapshot**. Both commands include the current finding highlight
  and exclude controls and measurement markers.

## File Explorer and local data

Press **Ctrl+Shift+E** to select the displayed source file in File Explorer.
In Compare, first select the A or B label. To add **Open in Faska** to the
context menu for one file, press **Ctrl+E** and choose **Enable command**.
On Windows 11, look under **Show more options**. This is optional, applies to
the current user and keeps the default app. Choose **Update command** after
moving Faska and **Disable command** before deleting it.

The same actions are available separately as `--install-explorer`,
`--update-explorer` and `--remove-explorer`. Removal works without F3D.

Faska stores `favorites.json`, `game-profile.json` and a 512 MiB `thumbs`
cache alongside `bookmarks.json` in `%LOCALAPPDATA%\Faska`. **Folder → Cache**
shows usage and lets you clear previews while preserving your lists and limits.

## Build from source

Use Git, [rustup](https://rustup.rs/), the MSVC C++ build tools and the Windows SDK.
The repository pins Rust in `rust-toolchain.toml` and dependencies in `Cargo.lock`.
Clone the full history so the displayed build number matches the commit count.

```powershell
git clone https://github.com/AgitAngst/Faska.git
cd Faska
cargo build --release --locked
.\target\release\faska.exe
```

Run `cargo test --locked` for the unit tests. On a Windows desktop with F3D 3.5.0
and a working OpenGL driver, run `cargo test --locked --bin faska -- --ignored --test-threads=1`
to exercise the renderer.

## License

Faska is available under the [MIT License](LICENSE). When redistributing Faska,
keep the copyright and permission notices included in `LICENSE`. The Windows ZIP
also includes `THIRD-PARTY-NOTICES.txt` and `Rust-COPYRIGHT-library.html` for
components distributed under their own licenses.

[Changelog](https://github.com/AgitAngst/Faska/blob/main/CHANGELOG.md) ·
[User guide in Russian](https://github.com/AgitAngst/Faska/blob/main/docs/README.md)
