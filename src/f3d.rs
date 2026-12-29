//! Динамическая обёртка над C API libf3d 3.5 (`f3d_c_api.dll`).
//!
//! Библиотека загружается по абсолютному пути. Все вызовы движка — с потока,
//! владеющего GL-контекстом. Заголовки — `include/f3d/*_c_api.h` из SDK.

use crate::camera::CamState;
use crate::inspect::Appearance;
use faska::animation::{MAX_CLIPS, MAX_KEYS, Track};
use faska::resources::Snapshot;
use std::cell::Cell;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::{Mutex, MutexGuard};

/// Движки F3D в одном процессе (A, B и миниатюры) нельзя вызывать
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
type FnImgCreate = unsafe extern "C" fn(u32, u32, u32, c_int) -> *mut c_void;
type FnImgEncode = unsafe extern "C" fn(*mut c_void, c_int, *mut u32) -> *mut u8;
type FnOptBool = unsafe extern "C" fn(*mut c_void, *const c_char, c_int);
type FnOptDouble = unsafe extern "C" fn(*mut c_void, *const c_char, f64);
type FnOptVec = unsafe extern "C" fn(*mut c_void, *const c_char, *const f64, usize);
type FnOptStr = unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char);
type FnOptReset = unsafe extern "C" fn(*mut c_void, *const c_char);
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
    scene_animations: FnImgInt,
    animation_range: unsafe extern "C" fn(*mut c_void, *mut f64, *mut f64),
    animation_time: unsafe extern "C" fn(*mut c_void, f64),
    animation_keys: unsafe extern "C" fn(*mut c_void, *mut u32) -> *mut f64,
    free_keys: unsafe extern "C" fn(*mut f64),
    set_indices: unsafe extern "C" fn(*mut c_void, *const c_char, *const c_int, usize),
    get_indices: unsafe extern "C" fn(*mut c_void, *const c_char, *mut c_int, *mut usize),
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
    image_type_size: FnImgInt,
    image_new: FnImgCreate,
    image_set_content: unsafe extern "C" fn(*mut c_void, *mut c_void),
    image_encode: FnImgEncode,
    image_free_buffer: FnFreePtr,
    #[cfg(test)]
    image_open: unsafe extern "C" fn(*const c_char) -> *mut c_void,
    options_set_bool: FnOptBool,
    options_set_double: FnOptDouble,
    options_set_double_vec: FnOptVec,
    options_set_string: FnOptStr,
    options_reset: FnOptReset,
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
            scene_animations: unsafe { std::mem::transmute(sym!("f3d_scene_available_animations")) },
            animation_range: unsafe { std::mem::transmute(sym!("f3d_scene_animation_time_range")) },
            animation_time: unsafe { std::mem::transmute(sym!("f3d_scene_load_animation_time")) },
            animation_keys: unsafe { std::mem::transmute(sym!("f3d_scene_get_animation_keyframes")) },
            free_keys: unsafe { std::mem::transmute(sym!("f3d_scene_free_animation_keyframes")) },
            set_indices: unsafe { std::mem::transmute(sym!("f3d_options_set_as_int_vector")) },
            get_indices: unsafe { std::mem::transmute(sym!("f3d_options_get_as_int_vector")) },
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
            image_type_size: unsafe { std::mem::transmute(sym!("f3d_image_get_channel_type_size")) },
            image_new: unsafe { std::mem::transmute(sym!("f3d_image_new_params")) },
            image_set_content: unsafe { std::mem::transmute(sym!("f3d_image_set_content")) },
            image_encode: unsafe { std::mem::transmute(sym!("f3d_image_save_buffer")) },
            image_free_buffer: unsafe { std::mem::transmute(sym!("f3d_image_free_buffer")) },
            #[cfg(test)]
            image_open: unsafe { std::mem::transmute(sym!("f3d_image_new_path")) },
            options_set_bool: unsafe { std::mem::transmute(sym!("f3d_options_set_as_bool")) },
            options_set_double: unsafe { std::mem::transmute(sym!("f3d_options_set_as_double")) },
            options_set_double_vec: unsafe { std::mem::transmute(sym!("f3d_options_set_as_double_vector")) },
            options_set_string: unsafe { std::mem::transmute(sym!("f3d_options_set_as_string")) },
            options_reset: unsafe { std::mem::transmute(sym!("f3d_options_reset")) },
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
    appearance: Cell<Option<Appearance>>,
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
                appearance: Cell::new(None),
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

    pub fn reader_extensions(&self) -> Vec<String> {
        self.api.reader_extensions()
    }
}

impl Api {
    /// Для регистрации команды нужны только плагины, без окна и контекста OpenGL.
    pub fn discover_readers() -> Result<Vec<String>, String> {
        let _guard = f3d_lock();
        let api = Self::load()?;
        unsafe { (api.autoload_plugins)() };
        Ok(api.reader_extensions())
    }

    /// Расширения всех доступных модулей чтения, в нижнем регистре.
    fn reader_extensions(&self) -> Vec<String> {
        let mut out = Vec::new();
        unsafe {
            let mut count: c_int = 0;
            let arr = (self.engine_get_readers_info)(&mut count);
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
            (self.engine_free_readers_info)(arr as *mut c_void);
        }
        out
    }
}

impl Engine {
    pub fn set_background(&self, rgb: [f64; 3]) {
        unsafe {
            (self.api.options_set_double_vec)(self.options, c"render.background.color".as_ptr(), rgb.as_ptr(), 3)
        };
    }

    pub fn set_light_intensity(&self, v: f64) {
        unsafe { (self.api.options_set_double)(self.options, c"render.light.intensity".as_ptr(), v) };
    }

    /// Только на временном движке: сброс этой опции не возвращает
    /// исходную непрозрачность уже импортированных материалов в F3D 3.5.
    pub fn set_opacity(&self, percent: u8) {
        unsafe {
            (self.api.options_set_bool)(self.options, c"render.effect.blending.enable".as_ptr(), 1);
            (self.api.options_set_double)(
                self.options,
                c"model.color.opacity".as_ptr(),
                f64::from(percent.min(100)) / 100.,
            );
        }
    }

    /// Пустые пути снимают текстуры, а одноцветная шкала перекрывает цвета
    /// вершин. Одного RGB недостаточно: он только тонирует исходный материал.
    fn set_clay(&self, enabled: bool) {
        let textures =
            [c"model.color.texture", c"model.emissive.texture", c"model.normal.texture", c"model.material.texture"];
        unsafe {
            if enabled {
                let gray = [0.7; 3];
                let map = [0.0, 0.7, 0.7, 0.7, 1.0, 0.7, 0.7, 0.7];
                for name in textures {
                    (self.api.options_set_string)(self.options, name.as_ptr(), c"".as_ptr());
                }
                for (name, values) in [
                    (c"model.color.rgb", gray.as_slice()),
                    (c"model.emissive.factor", &[0.0; 3]),
                    (c"model.scivis.colormap", &map),
                ] {
                    (self.api.options_set_double_vec)(self.options, name.as_ptr(), values.as_ptr(), values.len());
                }
                (self.api.options_set_bool)(self.options, c"model.scivis.enable".as_ptr(), 1);
                (self.api.options_set_bool)(self.options, c"model.unlit".as_ptr(), 0);
                (self.api.options_set_double)(self.options, c"model.material.metallic".as_ptr(), 0.0);
                (self.api.options_set_double)(self.options, c"model.material.roughness".as_ptr(), 0.9);
            } else {
                for name in textures.into_iter().chain([
                    c"model.color.rgb",
                    c"model.emissive.factor",
                    c"model.scivis.colormap",
                    c"model.scivis.enable",
                    c"model.unlit",
                    c"model.material.metallic",
                    c"model.material.roughness",
                ]) {
                    (self.api.options_reset)(self.options, name.as_ptr());
                }
            }
        }
    }

    /// При перетаскивании ползунка не трогаем материалы и текстуры.
    pub fn apply_appearance(&self, next: Appearance) {
        let previous = self.appearance.replace(Some(next));
        if previous.is_none_or(|old| old.clay != next.clay) {
            self.set_clay(next.clay);
        }
        if previous.is_none_or(|old| old.edges != next.edges) {
            unsafe { (self.api.options_set_bool)(self.options, c"render.show_edges".as_ptr(), next.edges as c_int) };
        }
        if previous.is_none_or(|old| old.grid != next.grid) {
            unsafe { (self.api.options_set_bool)(self.options, c"render.grid.enable".as_ptr(), next.grid as c_int) };
        }
        if previous.is_none_or(|old| old.light != next.light) {
            self.set_light_intensity(next.light);
        }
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

    fn reader_for(&self, path: &Path) {
        // Автоопределение в 3.5.0 пропускает текстовые FBX. Для следующей
        // миниатюры обязательно снимаем выбор, даже если импорт не удался.
        unsafe {
            if path.extension().is_some_and(|s| s.eq_ignore_ascii_case("fbx")) {
                (self.api.options_set_string)(self.options, c"scene.force_reader".as_ptr(), c"FBX".as_ptr());
            } else {
                (self.api.options_reset)(self.options, c"scene.force_reader".as_ptr());
            }
        }
    }

    pub fn supports(&self, path: &Path) -> bool {
        self.reader_for(path);
        let Ok(name) = CString::new(path.to_string_lossy().as_bytes()) else { return false };
        unsafe { (self.api.scene_supports)(self.scene, name.as_ptr()) != 0 }
    }

    /// Загружает файл в сцену (предварительно очищенную вызывающим).
    pub fn add_file(&self, path: &Path) -> bool {
        if !crate::files::standalone(path) {
            return false;
        }
        self.reader_for(path);
        let text = path.to_string_lossy().into_owned();
        let Ok(cpath) = CString::new(text) else { return false };
        unsafe { (self.api.scene_add)(self.scene, cpath.as_ptr()) == 1 }
    }

    pub fn clear_scene(&self) {
        unsafe { (self.api.scene_clear)(self.scene) };
    }

    /// Опции материала должны быть установлены до создания объектов новой сцены.
    pub fn load_model(&self, path: &Path, appearance: Appearance) -> bool {
        self.clear_scene();
        unsafe { (self.api.set_indices)(self.options, c"scene.animation.indices".as_ptr(), &0, 1) };
        self.appearance.set(None);
        self.apply_appearance(appearance);
        self.add_file(path)
    }

    pub fn track(&self, source: &Snapshot) -> Track {
        let count = unsafe { (self.api.scene_animations)(self.scene) } as usize;
        if count == 0 || count > MAX_CLIPS {
            return Track { unavailable: count != 0 || !source.clips().is_empty(), ..Track::default() };
        }
        let mut track = Track { count, ..Default::default() };
        if source.clips().len() == count {
            track.names = source.clips().iter().map(|c| c.name.clone()).collect();
            track.limits = source.clips().iter().map(|c| c.limit).collect();
        }
        track
    }

    pub fn select(&self, mut track: Track, indices: &[usize], gltf: bool) -> Option<Track> {
        if indices.is_empty()
            || indices.len() > track.count
            || indices.iter().any(|&i| i >= track.count)
            || !indices.windows(2).all(|v| v[0] < v[1])
        {
            return None;
        }
        let list: Vec<c_int> = indices.iter().map(|&i| i as c_int).collect();
        let name = c"scene.animation.indices".as_ptr();
        let mut read = vec![0; MAX_CLIPS];
        let mut size = read.len();
        let (mut start, mut end) = (f64::NAN, f64::NAN);
        let mut n = 0;
        let keys = unsafe {
            (self.api.set_indices)(self.options, name, list.as_ptr(), list.len());
            (self.api.get_indices)(self.options, name, read.as_mut_ptr(), &mut size);
            if read.get(..size) != Some(&list[..]) {
                return None;
            }
            (self.api.animation_range)(self.scene, &mut start, &mut end);
            let ptr = (self.api.animation_keys)(self.scene, &mut n);
            if ptr.is_null() {
                (n == 0).then(Vec::new)
            } else {
                let copied = (n as usize <= MAX_KEYS).then(|| std::slice::from_raw_parts(ptr, n as usize).to_vec());
                (self.api.free_keys)(ptr);
                copied
            }
        }?;
        track.selected = indices.into();
        track.with_times([start, end], keys, gltf)
    }

    pub fn pose(&self, seconds: f64) {
        unsafe { (self.api.animation_time)(self.scene, seconds) };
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
        // Одноцветная шкала глины окрашивает и карту глубины. Сетка меняет
        // плоскости отсечения и снижает точность 8-битной глубины. Снимаем
        // обе опции до обратной проекции точки, затем возвращаем для кадра.
        let appearance = self.appearance.get().unwrap_or_default();
        let overlays = |show: bool| unsafe {
            if appearance.clay {
                (self.api.options_set_bool)(self.options, c"model.scivis.enable".as_ptr(), show as c_int);
            }
            if appearance.grid {
                (self.api.options_set_bool)(self.options, c"render.grid.enable".as_ptr(), show as c_int);
            }
        };
        overlays(false);
        let point = self.pick_depth(x, y_bottom);
        overlays(true);
        point
    }

    fn pick_depth(&self, x: i32, y_bottom: i32) -> Option<[f64; 3]> {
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

    /// У F3D, OpenGL, положительного DIB и кодировщика PNG начало снизу.
    /// До передачи миниатюры в GPUI строки не переворачиваем.
    pub fn capture(&self, size: (i32, i32), alpha: bool) -> Option<Frame> {
        Frame::len(size, 4)?;
        let img = unsafe { (self.api.window_render_to_image)(self.window, alpha as c_int) };
        let frame = self.read_image(img, size)?;
        (!alpha || frame.channels == 4).then_some(frame)
    }

    fn read_image(&self, img: *mut c_void, size: (i32, i32)) -> Option<Frame> {
        if img.is_null() {
            return None;
        }
        let (w, h, ch) = unsafe {
            ((self.api.image_get_width)(img), (self.api.image_get_height)(img), (self.api.image_get_channel_count)(img))
        };
        let result = (|| {
            if (w as i32, h as i32) != size || unsafe { (self.api.image_type_size)(img) } != 1 {
                return None;
            }
            let len = Frame::len(size, ch as usize)?;
            let content = unsafe { (self.api.image_get_content)(img) };
            if content.is_null() {
                return None;
            }
            let mut data = Vec::new();
            data.try_reserve_exact(len).ok()?;
            data.extend_from_slice(unsafe { std::slice::from_raw_parts(content, len) });
            Some(Frame { size, channels: ch as usize, data })
        })();
        unsafe { (self.api.image_delete)(img) };
        result
    }

    pub fn encode_png(&self, frame: &Frame) -> Option<Vec<u8>> {
        if !frame.valid() {
            return None;
        }
        let (w, h) = frame.size;
        unsafe {
            let img = (self.api.image_new)(w as u32, h as u32, frame.channels as u32, 0);
            if img.is_null() {
                return None;
            }
            // f3d_image_set_content копирует байты в собственное хранилище.
            (self.api.image_set_content)(img, frame.data.as_ptr().cast_mut().cast());
            let mut len = 0;
            let buffer = (self.api.image_encode)(img, 0, &mut len);
            (self.api.image_delete)(img);
            if buffer.is_null() {
                return None;
            }
            let mut bytes = Vec::new();
            let ok = (8..=256 * 1024 * 1024).contains(&len) && bytes.try_reserve_exact(len as usize).is_ok();
            if ok {
                bytes.extend_from_slice(std::slice::from_raw_parts(buffer, len as usize));
            }
            (self.api.image_free_buffer)(buffer.cast());
            bytes.starts_with(b"\x89PNG\r\n\x1a\n").then_some(bytes)
        }
    }

    #[cfg(test)]
    pub fn decode_png(&self, path: &Path, size: (i32, i32)) -> Option<Frame> {
        let name = CString::new(path.to_str()?).ok()?;
        self.read_image(unsafe { (self.api.image_open)(name.as_ptr()) }, size)
    }

    pub fn render_rgba(&self, width: i32, height: i32) -> Option<(u32, u32, Vec<u8>)> {
        self.set_size(width, height);
        if !self.render() {
            return None;
        }
        let frame = self.capture((width, height), false)?;
        let mut rgba = Frame::rgba(frame.size)?;
        for (source, dest) in frame
            .data
            .chunks_exact(width as usize * frame.channels)
            .rev()
            .zip(rgba.data.chunks_exact_mut(width as usize * 4))
        {
            for (p, pixel) in source.chunks_exact(frame.channels).zip(dest.as_chunks_mut::<4>().0) {
                pixel[..3].copy_from_slice(&p[..3]);
            }
        }
        Some((width as u32, height as u32, rgba.data))
    }
}

#[derive(Debug)]
pub struct Frame {
    pub size: (i32, i32),
    pub channels: usize,
    pub data: Vec<u8>,
}

impl Frame {
    pub fn len((w, h): (i32, i32), channels: usize) -> Option<usize> {
        if !matches!(channels, 3 | 4) || !(1..=16384).contains(&w) || !(1..=16384).contains(&h) {
            return None;
        }
        let pixels = (w as usize).checked_mul(h as usize)?;
        (pixels <= 33_554_432).then_some(pixels * channels)
    }

    pub fn valid(&self) -> bool {
        Self::len(self.size, self.channels) == Some(self.data.len())
    }

    pub fn rgba(size: (i32, i32)) -> Option<Self> {
        let len = Self::len(size, 4)?;
        let mut data = Vec::new();
        data.try_reserve_exact(len).ok()?;
        data.resize(len, 255);
        Some(Self { size, channels: 4, data })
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wgl::GlWindow;

    const PNG: [u8; 77] = [
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 4, 0, 0, 0, 4, 8, 2, 0, 0, 0, 38, 147,
        9, 41, 0, 0, 0, 20, 73, 68, 65, 84, 120, 156, 99, 248, 207, 192, 192, 240, 159, 1, 66, 50, 16, 199, 1, 0, 166,
        155, 15, 241, 34, 234, 43, 158, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
    ];

    /// Текстурированный GLB: куб с нормалями и красной/зелёной PNG-текстурой 4×4.
    fn textured_glb() -> Vec<u8> {
        type Face = ([[f32; 3]; 4], [f32; 3]);
        let faces: [Face; 6] = [
            ([[0., 0., 1.], [1., 0., 1.], [1., 1., 1.], [0., 1., 1.]], [0., 0., 1.]),
            ([[1., 0., 0.], [0., 0., 0.], [0., 1., 0.], [1., 1., 0.]], [0., 0., -1.]),
            ([[0., 0., 0.], [0., 0., 1.], [0., 1., 1.], [0., 1., 0.]], [-1., 0., 0.]),
            ([[1., 0., 1.], [1., 0., 0.], [1., 1., 0.], [1., 1., 1.]], [1., 0., 0.]),
            ([[0., 1., 0.], [0., 1., 1.], [1., 1., 1.], [1., 1., 0.]], [0., 1., 0.]),
            ([[0., 0., 1.], [0., 0., 0.], [1., 0., 0.], [1., 0., 1.]], [0., -1., 0.]),
        ];
        let uvs = [[0.0f32, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
        // Буфер по группам атрибутов: позиции, нормали, UV, индексы, PNG.
        let mut bin = Vec::new();
        for (quad, _) in faces {
            bin.extend(quad.into_iter().flatten().flat_map(f32::to_le_bytes));
        }
        for (_, normal) in faces {
            bin.extend([normal; 4].into_iter().flatten().flat_map(f32::to_le_bytes));
        }
        for _ in faces {
            bin.extend(uvs.into_iter().flatten().flat_map(f32::to_le_bytes));
        }
        for face in 0..6u16 {
            let start = face * 4;
            for i in [start, start + 1, start + 2, start, start + 2, start + 3] {
                bin.extend(i.to_le_bytes());
            }
        }
        let png_offset = bin.len();
        bin.extend(PNG);
        let json = format!(
            concat!(
                r#"{{"asset":{{"version":"2.0"}},"scene":0,"scenes":[{{"nodes":[0]}}],"nodes":[{{"mesh":0}}],"#,
                r#""meshes":[{{"primitives":[{{"attributes":{{"POSITION":0,"NORMAL":1,"TEXCOORD_0":2}},"indices":3,"material":0}}]}}],"#,
                r#""materials":[{{"pbrMetallicRoughness":{{"baseColorTexture":{{"index":0}}}},"doubleSided":true,"#,
                r#""emissiveFactor":[0.35,0.35,0],"emissiveTexture":{{"index":0}}}}],"#,
                r#""textures":[{{"source":0}}],"images":[{{"bufferView":4,"mimeType":"image/png"}}],"#,
                r#""accessors":[{{"bufferView":0,"componentType":5126,"count":24,"type":"VEC3","min":[0,0,0],"max":[1,1,1]}},"#,
                r#"{{"bufferView":1,"componentType":5126,"count":24,"type":"VEC3"}},{{"bufferView":2,"componentType":5126,"count":24,"type":"VEC2"}},"#,
                r#"{{"bufferView":3,"componentType":5123,"count":36,"type":"SCALAR"}}],"#,
                r#""bufferViews":[{{"buffer":0,"byteOffset":0,"byteLength":288}},{{"buffer":0,"byteOffset":288,"byteLength":288}},"#,
                r#"{{"buffer":0,"byteOffset":576,"byteLength":192}},{{"buffer":0,"byteOffset":768,"byteLength":72}},"#,
                r#"{{"buffer":0,"byteOffset":{},"byteLength":77}}],"#,
                r#""buffers":[{{"byteLength":{}}}]}}"#,
            ),
            png_offset,
            bin.len()
        );
        let mut json = json.into_bytes();
        json.resize(json.len().next_multiple_of(4), b' ');
        bin.resize(bin.len().next_multiple_of(4), 0);
        let total = 12 + 8 + json.len() + 8 + bin.len();
        let mut out = Vec::with_capacity(total);
        out.extend(b"glTF");
        out.extend(2u32.to_le_bytes());
        out.extend((total as u32).to_le_bytes());
        out.extend((json.len() as u32).to_le_bytes());
        out.extend(b"JSON");
        out.extend(json);
        out.extend((bin.len() as u32).to_le_bytes());
        out.extend(b"BIN\x00");
        out.extend(bin);
        out
    }

    #[test]
    #[ignore = "Requires a Windows desktop with WGL and F3D 3.5"]
    fn clay_hides_texture_and_reload_restores() {
        let _guard = f3d_lock();
        let dir = std::env::temp_dir().join(format!("faska-inspect-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let fixture = dir.join("текстура.glb");
        let data = textured_glb();
        std::fs::write(&fixture, &data).unwrap();
        let window = GlWindow::new(0, 320, 180, None).unwrap();
        let engine = Engine::create_external_wgl(Api::load().unwrap()).unwrap();
        engine.set_background([0.2, 0.2, 0.2]);
        engine.set_size(320, 180);
        let defaults = Appearance::default();
        assert!(engine.load_model(&fixture, defaults));
        let home = engine.home(false);
        engine.apply_state(&home);
        let (_, _, original) = engine.render_rgba(320, 180).expect("original frame");
        let camera = engine.get_state();
        let px = |rgba: &[u8], x: usize, y_top: usize| -> [u8; 3] {
            let i = (y_top * 320 + x) * 4;
            [rgba[i], rgba[i + 1], rgba[i + 2]]
        };
        let bg = px(&original, 0, 0);
        let row: Vec<usize> = (0..320).filter(|&x| px(&original, x, 90) != bg).collect();
        assert!(!row.is_empty(), "The model is missing from the centre row");
        let (lo, hi) = (*row.first().unwrap(), *row.last().unwrap());
        let (left_x, right_x) = (lo + (hi - lo) / 8, lo + 7 * (hi - lo) / 8);
        let left = px(&original, left_x, 90);
        let right = px(&original, right_x, 90);
        assert!(
            left[0].abs_diff(right[0]) > 20 && left[1].abs_diff(right[1]) > 20,
            "Missing texture: {left:?}, {right:?}"
        );
        let center = lo.midpoint(hi) as i32;
        let pick = engine.pick_surface(center, 90).expect("cube face");
        let matte = Appearance { clay: true, ..defaults };
        engine.apply_appearance(matte);
        let (_, _, clay) = engine.render_rgba(320, 180).expect("clay frame");
        for (x, sample) in [(left_x, px(&clay, left_x, 90)), (right_x, px(&clay, right_x, 90))] {
            assert_ne!(sample, bg);
            let spread = sample.iter().max().unwrap() - sample.iter().min().unwrap();
            assert!(spread <= 3, "Clay is not grey at x={x}: {sample:?}");
        }
        assert_eq!(engine.get_state(), camera);
        let dark = Appearance { light: 0.5, ..matte };
        engine.apply_appearance(dark);
        let (_, _, dimmed) = engine.render_rgba(320, 180).expect("dimmed frame");
        assert!(px(&dimmed, left_x, 90)[0] < px(&clay, left_x, 90)[0]);
        let edges = Appearance { edges: true, ..dark };
        engine.apply_appearance(edges);
        let (_, _, outlined) = engine.render_rgba(320, 180).expect("edges");
        assert!(outlined != dimmed, "Edges must affect the image");
        engine.apply_appearance(Appearance { grid: true, ..edges });
        let (_, _, grid) = engine.render_rgba(320, 180).expect("grid");
        assert!(grid != outlined, "The floor grid must affect the image");
        assert_eq!(engine.get_state(), camera);
        assert_eq!(engine.pick_surface(center, 90), Some(pick));
        // Проверяем пиксель видимой сетки за границей модели.
        let floor = (0..180)
            .find_map(|y| (0..lo.saturating_sub(2)).find(|&x| px(&grid, x, y) != px(&outlined, x, y)).map(|x| (x, y)))
            .expect("visible floor outside the cube");
        assert_eq!(engine.pick_surface(floor.0 as i32, 179 - floor.1 as i32), None);
        assert!(engine.render_rgba(320, 180).unwrap().2 == grid, "Picking must restore the grid and shading");
        assert!(engine.load_model(&fixture, defaults));
        engine.apply_state(&camera);
        let (_, _, restored) = engine.render_rgba(320, 180).expect("restored frame");
        assert!(restored == original, "Original pixels changed after leaving Clay");
        assert_eq!(engine.get_state(), camera);
        drop(engine);
        drop(window);
        assert!(std::fs::read(&fixture).unwrap() == data);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    #[ignore = "Requires a Windows desktop with WGL and F3D 3.5"]
    fn clay_on_load_keeps_external_obj_texture_and_ortho_scale() {
        let _guard = f3d_lock();
        let dir = std::env::temp_dir().join(format!("faska-external-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let fixture = dir.join("пластина.obj");
        let model = "mtllib plate.mtl\nv -1 -1 0\nv 1 -1 0\nv 1 1 0\nv -1 1 0\n\
                     vt 0 0\nvt 1 0\nvt 1 1\nvt 0 1\nvn 0 0 1\nusemtl checker\n\
                     f 1/1/1 2/2/1 3/3/1\nf 1/1/1 3/3/1 4/4/1\n";
        let material = "newmtl checker\nKd 1 1 1\nmap_Kd check.png\n";
        let files = [
            (fixture.clone(), model.as_bytes()),
            (dir.join("plate.mtl"), material.as_bytes()),
            (dir.join("check.png"), PNG.as_slice()),
        ];
        for (path, bytes) in &files {
            std::fs::write(path, bytes).unwrap();
        }
        let window = GlWindow::new(0, 320, 180, None).unwrap();
        let engine = Engine::create_external_wgl(Api::load().unwrap()).unwrap();
        engine.set_size(320, 180);
        let defaults = Appearance::default();
        assert!(engine.load_model(&fixture, defaults));
        let mut camera = engine.home(true);
        camera.orbit(12.0, -6.0);
        camera.zoom_at_point([0.2, 0.2, 0.0], 1.1);
        engine.apply_state(&camera);
        let frame = || engine.render_rgba(320, 180).unwrap().2;
        let original = frame();
        let projected = engine.display_from_world([0.5, -0.5, 0.0]);
        let coloured = |rgba: &[u8]| {
            let (pixels, rest) = rgba.as_chunks::<4>();
            assert!(rest.is_empty());
            pixels.iter().filter(|px| px[0].abs_diff(px[1]) > 20).count()
        };
        assert!(coloured(&original) > 1000, "External texture not visible");
        let clay = Appearance { clay: true, ..defaults };
        assert!(engine.load_model(&fixture, clay));
        engine.apply_state(&camera);
        let grey = frame();
        assert_eq!(coloured(&grey), 0);
        assert!(engine.pick_surface(160, 90).is_some());
        assert!(frame() == grey, "Picking must not change Clay");
        assert!(engine.load_model(&fixture, defaults));
        engine.apply_state(&camera);
        assert!(frame() == original, "External texture or projection changed after leaving Clay");
        let restored = engine.display_from_world([0.5, -0.5, 0.0]);
        assert!(restored.into_iter().zip(projected).all(|(a, b)| (a - b).abs() < 1e-9));
        drop(engine);
        drop(window);
        for (path, bytes) in files {
            assert_eq!(std::fs::read(path).unwrap(), bytes);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
