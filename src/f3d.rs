//! Динамическая обёртка над C API libf3d 3.5 (`f3d_c_api.dll`).
//!
//! Библиотека загружается по абсолютному пути. Все вызовы движка — с потока,
//! владеющего GL-контекстом. Заголовки — `include/f3d/*_c_api.h` из SDK.

use crate::camera::CamState;
use std::cell::Cell;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::{Mutex, MutexGuard};

/// Два движка F3D в одном процессе (основной и миниатюр) нельзя вызывать
/// одновременно: внутри VTK есть общие глобальные состояния, параллельные
/// вызовы падали в `f3d.dll`. Все последовательности вызовов движка в обоих
/// потоках сериализуем этим замком. Внутри `Engine` замка нет — чтобы
/// вложенные вызовы (например, рендер в `apply_state`) не заклинили.
pub static F3D_LOCK: Mutex<()> = Mutex::new(());

pub fn f3d_lock() -> MutexGuard<'static, ()> {
    F3D_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

type Mod = *mut c_void;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn LoadLibraryExW(name: *const u16, file: Mod, flags: u32) -> Mod;
    fn FreeLibrary(module: Mod) -> c_int;
    fn GetProcAddress(module: Mod, name: *const c_char) -> *mut c_void;
}

struct Library(Mod);

impl Drop for Library {
    fn drop(&mut self) {
        unsafe { FreeLibrary(self.0) };
    }
}

impl Library {
    fn open(path: &Path) -> Option<Self> {
        if !path.is_absolute() || !path.is_file() {
            return None;
        }
        let name: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
        // LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS.
        // Каталог просматриваемой модели не добавляем к путям поиска DLL.
        let module = unsafe { LoadLibraryExW(name.as_ptr(), ptr::null_mut(), 0x1100) };
        if module.is_null() { None } else { Some(Self(module)) }
    }
}

/// Каталоги, где ищем `f3d_c_api.dll`, по порядку.
pub fn dll_candidates() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(dir) = std::env::var("F3D_BIN_DIR") {
        out.push(PathBuf::from(dir).join("f3d_c_api.dll"));
    }
    if let Ok(exe) = std::env::current_exe() {
        out.push(exe.with_file_name("f3d_c_api.dll"));
    }
    out.push(PathBuf::from(r"C:\Program Files\F3D\bin\f3d_c_api.dll"));
    if let Some(path) = std::env::var_os("PATH") {
        out.extend(std::env::split_paths(&path).filter(|p| p.is_absolute()).map(|p| p.join("f3d_c_api.dll")));
    }
    out
}

type FnVoid = unsafe extern "C" fn();
type FnEngineNew = unsafe extern "C" fn() -> *mut c_void;
type FnEngineDel = unsafe extern "C" fn(*mut c_void);
type FnGetObj = unsafe extern "C" fn(*mut c_void) -> *mut c_void;
type FnSceneAdd = unsafe extern "C" fn(*mut c_void, *const c_char) -> c_int;
type FnSetSize = unsafe extern "C" fn(*mut c_void, c_int, c_int);
type FnRender = unsafe extern "C" fn(*mut c_void) -> c_int;
type FnResetBounds = unsafe extern "C" fn(*mut c_void, f64);
type FnCamState = unsafe extern "C" fn(*mut c_void, *mut CamRaw);
type FnCamSetState = unsafe extern "C" fn(*mut c_void, *const CamRaw);
type FnWorld = unsafe extern "C" fn(*mut c_void, *const f64, *mut f64);
type FnToImage = unsafe extern "C" fn(*mut c_void, c_int) -> *mut c_void;
type FnImgInt = unsafe extern "C" fn(*mut c_void) -> u32;
type FnImgContent = unsafe extern "C" fn(*mut c_void) -> *const u8;
type FnOptBool = unsafe extern "C" fn(*mut c_void, *const c_char, c_int);
type FnOptDouble = unsafe extern "C" fn(*mut c_void, *const c_char, f64);
type FnOptVec = unsafe extern "C" fn(*mut c_void, *const c_char, *const f64, usize);
type FnReaders = unsafe extern "C" fn(*mut c_int) -> *mut ReaderInfo;
type FnFreePtr = unsafe extern "C" fn(*mut c_void);
type FnCamZoom = unsafe extern "C" fn(*mut c_void, f64);

#[repr(C)]
struct CamRaw {
    position: [f64; 3],
    focal: [f64; 3],
    up: [f64; 3],
    angle: f64,
}

#[repr(C)]
struct ReaderInfo {
    _name: *const c_char,
    _description: *const c_char,
    extensions: *mut *const c_char,
    _mime_types: *mut *mut c_char,
    _plugin_name: *const c_char,
    _has_scene: c_int,
    _has_geometry: c_int,
}

#[repr(C)]
struct LibInfo {
    version: *const c_char,
    _version_full: *const c_char,
    _build_date: *const c_char,
    _build_system: *const c_char,
    _compiler: *const c_char,
    _modules: *const c_void,
    _vtk_version: *const c_char,
    _copyrights: *const c_void,
    _license: *const c_char,
}

pub struct Api {
    _library: Library,
    create_external_wgl: FnEngineNew,
    engine_delete: FnEngineDel,
    get_window: FnGetObj,
    get_scene: FnGetObj,
    get_options: FnGetObj,
    autoload_plugins: FnVoid,
    scene_add: FnSceneAdd,
    scene_supports: FnSceneAdd,
    scene_clear: FnEngineDel,
    window_set_size: FnSetSize,
    window_render: FnRender,
    window_get_camera: FnGetObj,
    camera_reset_to_bounds: FnResetBounds,
    camera_get_state: FnCamState,
    camera_set_state: FnCamSetState,
    camera_zoom: FnCamZoom,
    window_world_from_display: FnWorld,
    window_display_from_world: FnWorld,
    window_render_to_image: FnToImage,
    image_get_width: FnImgInt,
    image_get_height: FnImgInt,
    image_get_channel_count: FnImgInt,
    image_get_content: FnImgContent,
    image_delete: FnEngineDel,
    options_set_bool: FnOptBool,
    options_set_double: FnOptDouble,
    options_set_double_vec: FnOptVec,
    engine_get_readers_info: FnReaders,
    engine_free_readers_info: FnFreePtr,
    engine_get_lib_info: unsafe extern "C" fn() -> *mut LibInfo,
    engine_free_lib_info: FnFreePtr,
}

impl Api {
    // Трансмьюции указателей функций из DLL: типы заданы полями целевых сигнатур.
    #[allow(clippy::missing_transmute_annotations)]
    pub fn load() -> Result<Api, String> {
        let library = dll_candidates()
            .iter()
            .find_map(|path| Library::open(path))
            .ok_or_else(|| "Cannot load f3d_c_api.dll (F3D 3.5 x64)".to_string())?;
        let module = library.0;
        macro_rules! sym {
            ($name:literal) => {{
                let cname = CString::new($name).unwrap();
                let p = GetProcAddress(module, cname.as_ptr());
                if p.is_null() {
                    return Err(format!("Missing symbol in f3d_c_api.dll: {}", $name));
                }
                p
            }};
        }
        Ok(Api {
            _library: library,
            create_external_wgl: unsafe { std::mem::transmute(sym!("f3d_engine_create_external_wgl")) },
            engine_delete: unsafe { std::mem::transmute(sym!("f3d_engine_delete")) },
            get_window: unsafe { std::mem::transmute(sym!("f3d_engine_get_window")) },
            get_scene: unsafe { std::mem::transmute(sym!("f3d_engine_get_scene")) },
            get_options: unsafe { std::mem::transmute(sym!("f3d_engine_get_options")) },
            autoload_plugins: unsafe { std::mem::transmute(sym!("f3d_engine_autoload_plugins")) },
            scene_add: unsafe { std::mem::transmute(sym!("f3d_scene_add")) },
            scene_supports: unsafe { std::mem::transmute(sym!("f3d_scene_supports")) },
            scene_clear: unsafe { std::mem::transmute(sym!("f3d_scene_clear")) },
            window_set_size: unsafe { std::mem::transmute(sym!("f3d_window_set_size")) },
            window_render: unsafe { std::mem::transmute(sym!("f3d_window_render")) },
            window_get_camera: unsafe { std::mem::transmute(sym!("f3d_window_get_camera")) },
            camera_reset_to_bounds: unsafe { std::mem::transmute(sym!("f3d_camera_reset_to_bounds")) },
            camera_get_state: unsafe { std::mem::transmute(sym!("f3d_camera_get_state")) },
            camera_set_state: unsafe { std::mem::transmute(sym!("f3d_camera_set_state")) },
            camera_zoom: unsafe { std::mem::transmute(sym!("f3d_camera_zoom")) },
            window_world_from_display: unsafe { std::mem::transmute(sym!("f3d_window_get_world_from_display")) },
            window_display_from_world: unsafe { std::mem::transmute(sym!("f3d_window_get_display_from_world")) },
            window_render_to_image: unsafe { std::mem::transmute(sym!("f3d_window_render_to_image")) },
            image_get_width: unsafe { std::mem::transmute(sym!("f3d_image_get_width")) },
            image_get_height: unsafe { std::mem::transmute(sym!("f3d_image_get_height")) },
            image_get_channel_count: unsafe { std::mem::transmute(sym!("f3d_image_get_channel_count")) },
            image_get_content: unsafe { std::mem::transmute(sym!("f3d_image_get_content")) },
            image_delete: unsafe { std::mem::transmute(sym!("f3d_image_delete")) },
            options_set_bool: unsafe { std::mem::transmute(sym!("f3d_options_set_as_bool")) },
            options_set_double: unsafe { std::mem::transmute(sym!("f3d_options_set_as_double")) },
            options_set_double_vec: unsafe { std::mem::transmute(sym!("f3d_options_set_as_double_vector")) },
            engine_get_readers_info: unsafe { std::mem::transmute(sym!("f3d_engine_get_readers_info")) },
            engine_free_readers_info: unsafe { std::mem::transmute(sym!("f3d_engine_free_readers_info")) },
            engine_get_lib_info: unsafe { std::mem::transmute(sym!("f3d_engine_get_lib_info")) },
            engine_free_lib_info: unsafe { std::mem::transmute(sym!("f3d_engine_free_lib_info")) },
        })
    }
}

/// Движок F3D. Создаётся, используется и удаляется на потоке с текущим GL-контекстом.
pub struct Engine {
    api: Api,
    engine: *mut c_void,
    window: *mut c_void,
    scene: *mut c_void,
    options: *mut c_void,
    camera: *mut c_void,
    orthographic: Cell<bool>,
    height: Cell<i32>,
}

impl Engine {
    /// Движок на внешнем WGL-контексте вызывающего потока.
    pub fn create_external_wgl(api: Api) -> Option<Engine> {
        unsafe { (api.autoload_plugins)() };
        let engine = unsafe { (api.create_external_wgl)() };
        Self::wrap(api, engine)
    }

    fn wrap(api: Api, engine: *mut c_void) -> Option<Engine> {
        if engine.is_null() {
            return None;
        }
        unsafe {
            let window = (api.get_window)(engine);
            let scene = (api.get_scene)(engine);
            let options = (api.get_options)(engine);
            if window.is_null() || scene.is_null() || options.is_null() {
                (api.engine_delete)(engine);
                return None;
            }
            let camera = (api.window_get_camera)(window);
            if camera.is_null() {
                (api.engine_delete)(engine);
                return None;
            }
            Some(Engine {
                api,
                engine,
                window,
                scene,
                options,
                camera,
                orthographic: Cell::new(false),
                height: Cell::new(2),
            })
        }
    }

    pub fn version(&self) -> String {
        unsafe {
            let info = (self.api.engine_get_lib_info)();
            if info.is_null() {
                return String::new();
            }
            let s = if (*info).version.is_null() {
                String::new()
            } else {
                CStr::from_ptr((*info).version).to_string_lossy().into_owned()
            };
            (self.api.engine_free_lib_info)(info as *mut c_void);
            s
        }
    }

    /// Расширения всех доступных модулей чтения, в нижнем регистре.
    pub fn reader_extensions(&self) -> Vec<String> {
        let mut out = Vec::new();
        unsafe {
            let mut count: c_int = 0;
            let arr = (self.api.engine_get_readers_info)(&mut count);
            if arr.is_null() {
                return out;
            }
            for i in 0..count.max(0) as usize {
                let entry = &*arr.add(i);
                let mut exts = entry.extensions;
                while !exts.is_null() && !(*exts).is_null() {
                    let e = CStr::from_ptr(*exts).to_string_lossy().trim_start_matches('.').to_lowercase();
                    if !e.is_empty() && !out.contains(&e) {
                        out.push(e);
                    }
                    exts = exts.add(1);
                }
            }
            (self.api.engine_free_readers_info)(arr as *mut c_void);
        }
        out
    }

    pub fn set_background(&self, rgb: [f64; 3]) {
        unsafe {
            (self.api.options_set_double_vec)(self.options, c"render.background.color".as_ptr(), rgb.as_ptr(), 3)
        };
    }

    pub fn set_light_intensity(&self, v: f64) {
        unsafe { (self.api.options_set_double)(self.options, c"render.light.intensity".as_ptr(), v) };
    }

    fn set_orthographic(&self, on: bool) {
        if self.orthographic.get() != on {
            unsafe { (self.api.options_set_bool)(self.options, c"scene.camera.orthographic".as_ptr(), on as c_int) };
            // F3D меняет проекцию и пересчитывает расстояние только при рендере.
            // Этот промежуточный кадр остаётся в заднем буфере.
            self.render();
            self.orthographic.set(on);
        }
    }

    pub fn set_size(&self, w: i32, h: i32) {
        self.height.set(h);
        unsafe { (self.api.window_set_size)(self.window, w, h) };
    }

    pub fn supports(&self, path: &Path) -> bool {
        let Ok(name) = CString::new(path.to_string_lossy().as_bytes()) else { return false };
        unsafe { (self.api.scene_supports)(self.scene, name.as_ptr()) != 0 }
    }

    /// Загружает файл в сцену (предварительно очищенную вызывающим).
    pub fn add_file(&self, path: &Path) -> bool {
        let text = path.to_string_lossy().into_owned();
        let Ok(cpath) = CString::new(text) else { return false };
        unsafe { (self.api.scene_add)(self.scene, cpath.as_ptr()) == 1 }
    }

    pub fn clear_scene(&self) {
        unsafe { (self.api.scene_clear)(self.scene) };
    }

    /// Начальный вид всегда строится с одного направления и для фактических размеров окна.
    pub fn home(&self, orthographic: bool) -> CamState {
        let front = CamState::new([0.0, 0.0, 1.0], [0.0; 3], [0.0, 1.0, 0.0], 30.0);
        let mut home = self.fit(&front);
        home.orthographic = orthographic;
        home
    }

    /// F3D вписывает с текущего направления. В перспективе API возвращает
    /// все параметры, в том числе подобранный для границ угол обзора.
    pub fn fit(&self, current: &CamState) -> CamState {
        let mut perspective = *current;
        perspective.orthographic = false;
        self.apply_state(&perspective);
        unsafe { (self.api.camera_reset_to_bounds)(self.camera, 0.9) };
        let mut state = self.get_state();
        state.orthographic = current.orthographic;
        state
    }

    pub fn get_state(&self) -> CamState {
        let mut raw = CamRaw { position: [0.0; 3], focal: [0.0; 3], up: [0.0, 1.0, 0.0], angle: 40.0 };
        unsafe { (self.api.camera_get_state)(self.camera, &mut raw) };
        CamState::new(raw.position, raw.focal, raw.up, raw.angle)
    }

    pub fn apply_state(&self, state: &CamState) {
        self.set_orthographic(state.orthographic);
        let raw = CamRaw { position: state.position, focal: state.focal, up: state.up, angle: state.angle };
        unsafe { (self.api.camera_set_state)(self.camera, &raw) };
        if state.orthographic {
            // parallelScale не входит в f3d_camera_state_t. Измеряем проекцию
            // половины высоты кадра и восстанавливаем абсолютный масштаб.
            let top = crate::camera::add(state.focal, crate::camera::scale(state.true_up(), state.half_height()));
            let actual = self.display_from_world(top)[1] - self.display_from_world(state.focal)[1];
            let factor = f64::from(self.height.get()) / (2.0 * actual);
            if factor.is_finite() && factor > 0.0 && (factor - 1.0).abs() > 1e-9 {
                unsafe { (self.api.camera_zoom)(self.camera, factor) };
            }
        }
    }

    pub fn render(&self) -> bool {
        unsafe { (self.api.window_render)(self.window) == 1 }
    }

    pub fn world_from_display(&self, x: f64, y: f64, z: f64) -> [f64; 3] {
        let mut out = [0.0f64; 3];
        unsafe { (self.api.window_world_from_display)(self.window, [x, y, z].as_ptr(), out.as_mut_ptr()) };
        out
    }

    pub fn display_from_world(&self, point: [f64; 3]) -> [f64; 3] {
        let mut out = [0.0; 3];
        unsafe { (self.api.window_display_from_world)(self.window, point.as_ptr(), out.as_mut_ptr()) };
        out
    }

    /// Точка на видимой поверхности под пикселем (x, y снизу от левого нижнего угла
    /// области рендера) по карте глубины `render.effect.display_depth`: серое
    /// значение — та же нормированная глубина, что принимает
    /// `window_get_world_from_display`. Фон (255) — промах.
    pub fn pick_surface(&self, x: i32, y_bottom: i32) -> Option<[f64; 3]> {
        let name = c"render.effect.display_depth";
        unsafe { (self.api.options_set_bool)(self.options, name.as_ptr(), 1) };
        let img = unsafe { (self.api.window_render_to_image)(self.window, 0) };
        unsafe { (self.api.options_set_bool)(self.options, name.as_ptr(), 0) };
        if img.is_null() {
            return None;
        }
        let (w, h, ch) = unsafe {
            ((self.api.image_get_width)(img), (self.api.image_get_height)(img), (self.api.image_get_channel_count)(img))
        };
        let result = (|| {
            let x = u32::try_from(x).ok()?;
            let y_bottom = u32::try_from(y_bottom).ok()?;
            if x >= w || y_bottom >= h || !matches!(ch, 3 | 4) {
                return None;
            }
            let content = unsafe { (self.api.image_get_content)(img) };
            if content.is_null() {
                return None;
            }
            let idx = y_bottom.checked_mul(w)?.checked_add(x)?.checked_mul(ch)? as usize;
            let gray = unsafe { *content.add(idx) };
            (gray != 255).then(|| self.world_from_display(x as f64, y_bottom as f64, gray as f64 / 255.0))
        })();
        unsafe { (self.api.image_delete)(img) };
        result.filter(|p| p.iter().all(|v| v.is_finite()))
    }

    /// Текущая сцена кадром в RGBA для миниатюры: рендер в изображение и копия
    /// пикселей. Строки источника идут снизу вверх — переворачиваем под
    /// порядок GPUI (сверху вниз); ориентация проверена тестом миниатюр.
    pub fn render_rgba(&self, width: i32, height: i32) -> Option<(u32, u32, Vec<u8>)> {
        self.set_size(width, height);
        if !self.render() {
            return None;
        }
        let img = unsafe { (self.api.window_render_to_image)(self.window, 0) };
        if img.is_null() {
            return None;
        }
        let (w, h, ch) = unsafe {
            ((self.api.image_get_width)(img), (self.api.image_get_height)(img), (self.api.image_get_channel_count)(img))
        };
        let result = (|| {
            if w == 0 || h == 0 || !matches!(ch, 3 | 4) {
                return None;
            }
            let content = unsafe { (self.api.image_get_content)(img) };
            if content.is_null() {
                return None;
            }
            let (w, h, ch) = (w as usize, h as usize, ch as usize);
            let total = w.checked_mul(h)?.checked_mul(ch)?;
            let src = unsafe { std::slice::from_raw_parts(content, total) };
            let mut rgba = vec![255u8; w.checked_mul(h)?.checked_mul(4)?];
            for row in 0..h {
                let src_row = (h - 1 - row) * w * ch;
                let dst_row = row * w * 4;
                for x in 0..w {
                    let s = src_row + x * ch;
                    let d = dst_row + x * 4;
                    rgba[d..d + 3].copy_from_slice(&src[s..s + 3]);
                }
            }
            Some((w as u32, h as u32, rgba))
        })();
        unsafe { (self.api.image_delete)(img) };
        result
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        if !self.engine.is_null() {
            unsafe { (self.api.engine_delete)(self.engine) };
            self.engine = ptr::null_mut();
        }
    }
}
