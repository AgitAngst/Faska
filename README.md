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

GLB, OBJ and STL have been tested. Other formats depend on the readers in your F3D
installation. Keep any external textures and material files alongside the model in
their original locations.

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
  Faska generates previews for the first 256 supported files in a folder.
- **Inspect** — switch between the original materials and matte grey clay, show
  mesh edges or the floor grid, and adjust the light. Returning to the original
  materials reloads the file and keeps your camera position.

Press **Enter** in the viewport to fit the model, **Home** to restore the opening
view, or **Backspace** to undo a camera move. **H** hides the panels, **Esc** brings
them back and **F1** shows the controls. The interface supports English and Russian,
with light, dark and system themes.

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
