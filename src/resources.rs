//! Подготовка read-only снимков моделей с локальными зависимостями.
//!
//! Для GLB/glTF, OBJ/MTL, STL, PLY и карт модель и её локальные ресурсы копируются
//! в частный временный каталог; [`Snapshot::path`] указывает на копию для F3D.
//! Прочие форматы открываются напрямую по исходному пути (без копии).
//! Исходники открываются только для чтения с совместным доступом Windows
//! (чтение/запись/удаление), поэтому экспортёр может заменить файл под открытым
//! просмотрщиком. Временный каталог удаляется по RAII, когда умрёт последний
//! клон снимка.

use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(windows)]
use std::os::windows::fs::OpenOptionsExt;

/// Ошибка подготовки снимка: путь проблемного файла и вид ошибки IO.
#[derive(Debug)]
pub struct PrepareError {
    pub path: PathBuf,
    pub kind: io::ErrorKind,
    message: String,
}

impl PrepareError {
    fn new(path: &Path, kind: io::ErrorKind, message: impl Into<String>) -> Self {
        Self { path: path.to_path_buf(), kind, message: message.into() }
    }
    fn from_io(path: &Path, e: &io::Error, message: impl Into<String>) -> Self {
        Self::new(path, e.kind(), message)
    }
}

impl fmt::Display for PrepareError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {} ({:?})", self.path.display(), self.message, self.kind)
    }
}

impl std::error::Error for PrepareError {}

type Result<T> = std::result::Result<T, PrepareError>;

/// Пределы снимка: число файлов, размер одного файла и суммарный объём.
const MAX_SOURCES: usize = 257;
pub(crate) const MAX_FILE_BYTES: u64 = 512 * 1024 * 1024;
const MAX_TOTAL_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_TEXT_BYTES: u64 = 64 * 1024 * 1024;
const COPY_ATTEMPTS: usize = 3;

/// Снимок модели: неизменяемая копия (или прямой путь для неподдерживаемых
/// форматов) вместе с исходными путями и отпечатком содержимого.
#[derive(Debug, Clone)]
pub struct Snapshot {
    inner: std::sync::Arc<SnapshotInner>,
}

#[derive(Debug)]
struct SnapshotInner {
    owned_dir: Option<PathBuf>,
    f3d_path: PathBuf,
    sources: Vec<PathBuf>,
    model_bytes: u64,
    fingerprint: u64,
}

impl Drop for SnapshotInner {
    fn drop(&mut self) {
        if let Some(dir) = &self.owned_dir {
            let _ = fs::remove_dir_all(dir);
        }
    }
}

impl Snapshot {
    /// Путь, который следует передать в F3D (копия для поддерживаемых
    /// форматов, исходный путь для остальных).
    pub fn path(&self) -> &Path {
        &self.inner.f3d_path
    }
    /// Исходные пути файлов снимка, включая модель (модель — первая).
    pub fn sources(&self) -> &[PathBuf] {
        &self.inner.sources
    }
    /// Размер файла модели в снимке.
    pub fn bytes(&self) -> u64 {
        self.inner.model_bytes
    }
    /// Стабильный ключ по содержимому и связям (относительные пути, длины и
    /// хэши содержимого модели и зависимостей).
    pub fn fingerprint(&self) -> u64 {
        self.inner.fingerprint
    }
}

/// Подготовить снимок по пути `path` (см. документацию модуля).
pub fn prepare(path: &Path) -> Result<Snapshot> {
    prepare_until(path, || false)
}

/// Проверка между блоками чтения останавливает устаревшее задание.
/// Временная папка удаляется и при прерывании посреди записи.
pub fn prepare_until(path: &Path, cancelled: impl Fn() -> bool) -> Result<Snapshot> {
    let model_abs = absolutize(path);
    let check = || {
        if cancelled() {
            Err(PrepareError::new(&model_abs, io::ErrorKind::Interrupted, "чтение отменено"))
        } else {
            Ok(())
        }
    };
    check()?;
    if !local_path(&model_abs) {
        return Err(PrepareError::new(&model_abs, io::ErrorKind::PermissionDenied, "нужен путь к локальному файлу"));
    }
    // Существование и обычность файла проверяем сразу: для отсутствующей
    // зависимости ошибка обязана называть именно её путь.
    let meta = fs::metadata(&model_abs)
        .map_err(|e| PrepareError::from_io(&model_abs, &e, "не удалось получить сведения о модели"))?;
    if !meta.is_file() {
        return Err(PrepareError::new(&model_abs, io::ErrorKind::InvalidData, "модель не является обычным файлом"));
    }
    let ext = path.extension().map(|s| s.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "bin" if !crate::files::standalone(&model_abs) => {
            Err(PrepareError::new(&model_abs, io::ErrorKind::Unsupported, "внешний буфер не является моделью"))
        }
        // В ленту могут попасть сами карты. Даже их отдельный читатель F3D
        // должен получать копию, иначе он мешает замене карты экспортёром.
        "glb" | "gltf" | "obj" | "stl" | "ply" | "png" | "jpg" | "jpeg" | "bmp" | "tga" | "hdr" | "webp" | "exr"
        | "tiff" | "tif" => prepare_copy(&model_abs, &ext, &check),
        _ => prepare_direct(&model_abs, &check),
    }
}

/// Проверяем до первого обращения к файловой системе, включая чтение метаданных.
pub fn local_path(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    path.is_absolute()
        && path.components().all(|c| match c {
            Component::Prefix(p) => matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)),
            Component::Normal(s) => valid_component(&s.to_string_lossy()),
            Component::ParentDir => false,
            _ => true,
        })
}

pub(crate) fn valid_component(name: &str) -> bool {
    if name.is_empty() || name.ends_with(['.', ' ']) || name.contains([':', '\0']) {
        return false;
    }
    let stem = name.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    !matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        && !["COM", "LPT"].iter().any(|p| {
            stem.strip_prefix(p).is_some_and(|n| {
                n.chars().count() == 1 && n.starts_with(['1', '2', '3', '4', '5', '6', '7', '8', '9', '¹', '²', '³'])
            })
        })
}

fn absolutize(path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        match std::env::current_dir() {
            Ok(cwd) => cwd.join(path),
            Err(_) => path.to_path_buf(),
        }
    }
}

/// Открыть файл только для чтения; на Windows — с разрешением совместных
/// чтения, записи и удаления, чтобы не мешать экспортёру.
fn open_read(path: &Path) -> io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(windows)]
    {
        // FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE
        opts.share_mode(0x0000_0007);
    }
    opts.open(path)
}

/// Между проверкой ссылки и открытием экспортёр может заменить файл или
/// каталог. До чтения сверяем назначение полученного дескриптора с корнем.
pub(crate) fn open_source(path: &Path, root: &Path) -> io::Result<File> {
    if !local_path(root) || !local_path(path) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let file = open_read(path)?;
    #[cfg(windows)]
    let actual = {
        use std::os::windows::{ffi::OsStringExt, io::AsRawHandle};
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetFinalPathNameByHandleW(handle: *mut std::ffi::c_void, name: *mut u16, size: u32, flags: u32) -> u32;
        }
        let mut name = vec![0_u16; 32768];
        let n = unsafe { GetFinalPathNameByHandleW(file.as_raw_handle(), name.as_mut_ptr(), name.len() as u32, 0) };
        if n == 0 {
            return Err(io::Error::last_os_error());
        }
        if n as usize >= name.len() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        PathBuf::from(std::ffi::OsString::from_wide(&name[..n as usize]))
    };
    #[cfg(target_os = "linux")]
    let actual = {
        use std::os::fd::AsRawFd;
        fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd()))?
    };
    #[cfg(not(any(target_os = "linux", windows)))]
    let actual = fs::canonicalize(path)?;
    if !actual.starts_with(root) || !file.metadata()?.is_file() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(file)
}

fn signature(meta: &fs::Metadata) -> (u64, Option<SystemTime>) {
    (meta.len(), meta.modified().ok())
}

/// FNV-1a 64: хэш содержимого для отпечатка и проверки стабильности.
#[derive(Clone)]
struct Hasher(u64);

impl Hasher {
    fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
    fn write(&mut self, bytes: &[u8]) {
        let mut h = self.0;
        for &b in bytes {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        self.0 = h;
    }
    fn write_u64(&mut self, v: u64) {
        self.write(&v.to_le_bytes());
    }
    fn finish(&self) -> u64 {
        self.0
    }
}

/// Потоково прочитать файл и вычислить (длину, хэш). Лимит размера одного
/// файла проверяется по ходу.
fn stream_hash(path: &Path, root: &Path, check: &dyn Fn() -> Result<()>) -> Result<(u64, u64)> {
    let mut file = open_source(path, root)
        .map_err(|e| PrepareError::from_io(path, &e, "не удалось открыть файл только для чтения"))?;
    let mut hasher = Hasher::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total: u64 = 0;
    loop {
        check()?;
        let n = file.read(&mut buf).map_err(|e| PrepareError::from_io(path, &e, "не удалось прочитать файл"))?;
        if n == 0 {
            break;
        }
        total = total.saturating_add(n as u64);
        if total > MAX_FILE_BYTES {
            return Err(PrepareError::new(path, io::ErrorKind::InvalidData, "файл превышает предельный размер снимка"));
        }
        hasher.write(&buf[..n]);
    }
    Ok((total, hasher.finish()))
}

/// Скопировать файл в снимок, проверив стабильность: метаданные до/после и
/// повторный хэш источника должны совпасть с скопированным. Изменился во
/// время чтения — повторить (до [`COPY_ATTEMPTS`]), затем отказ.
fn copy_stable(src: &Path, dst: &Path, root: &Path, check: &dyn Fn() -> Result<()>) -> Result<(u64, u64)> {
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent).map_err(|e| PrepareError::from_io(dst, &e, "не удалось создать каталог снимка"))?;
    }
    for _attempt in 0..COPY_ATTEMPTS {
        let before = fs::metadata(src)
            .map_err(|e| PrepareError::from_io(src, &e, "не удалось получить сведения об источнике"))?;
        let sig_before = signature(&before);
        if before.len() > MAX_FILE_BYTES {
            return Err(PrepareError::new(src, io::ErrorKind::InvalidData, "файл превышает предельный размер снимка"));
        }
        let (len, hash) = {
            let mut input = open_source(src, root)
                .map_err(|e| PrepareError::from_io(src, &e, "не удалось открыть источник только для чтения"))?;
            let mut output =
                File::create(dst).map_err(|e| PrepareError::from_io(dst, &e, "не удалось создать копию в снимке"))?;
            let mut hasher = Hasher::new();
            let mut buf = [0u8; 64 * 1024];
            let mut total: u64 = 0;
            loop {
                check()?;
                let n = input
                    .read(&mut buf)
                    .map_err(|e| PrepareError::from_io(src, &e, "не удалось прочитать источник"))?;
                if n == 0 {
                    break;
                }
                total = total.saturating_add(n as u64);
                if total > MAX_FILE_BYTES {
                    return Err(PrepareError::new(
                        src,
                        io::ErrorKind::InvalidData,
                        "файл превышает предельный размер снимка",
                    ));
                }
                output.write_all(&buf[..n]).map_err(|e| PrepareError::from_io(dst, &e, "не удалось записать копию"))?;
                hasher.write(&buf[..n]);
            }
            output.flush().map_err(|e| PrepareError::from_io(dst, &e, "не удалось записать копию"))?;
            drop(output);
            (total, hasher.finish())
        };
        let after = fs::metadata(src)
            .map_err(|e| PrepareError::from_io(src, &e, "не удалось получить сведения об источнике"))?;
        if signature(&after) != sig_before || after.len() != len {
            continue;
        }
        // Тот же размер и время могли сохраниться при замене содержимого —
        // сверяем хэш повторного чтения источника.
        let (len2, hash2) = stream_hash(src, root, check)?;
        if len2 == len && hash2 == hash {
            return Ok((len, hash));
        }
    }
    Err(PrepareError::new(src, io::ErrorKind::InvalidData, "файл изменялся во время чтения снимка"))
}

/// Прочитать файл целиком с пределом (текстовые описания и GLB-заголовок).
fn read_limited(path: &Path, limit: u64, check: &dyn Fn() -> Result<()>) -> Result<Vec<u8>> {
    let mut file =
        open_read(path).map_err(|e| PrepareError::from_io(path, &e, "не удалось открыть файл только для чтения"))?;
    let mut data = Vec::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        check()?;
        let n = file.read(&mut buf).map_err(|e| PrepareError::from_io(path, &e, "не удалось прочитать файл"))?;
        if n == 0 {
            break;
        }
        if (data.len() as u64).saturating_add(n as u64) > limit {
            return Err(PrepareError::new(
                path,
                io::ErrorKind::InvalidData,
                "файл превышает предельный размер описания",
            ));
        }
        data.extend_from_slice(&buf[..n]);
    }
    Ok(data)
}

fn read_text_limited(path: &Path, check: &dyn Fn() -> Result<()>) -> Result<String> {
    let bytes = read_limited(path, MAX_TEXT_BYTES, check)?;
    String::from_utf8(bytes)
        .map_err(|_| PrepareError::new(path, io::ErrorKind::InvalidData, "текст не в кодировке UTF-8"))
}

/// Временный каталог снимка; удаляется при ошибке и при передаче владения
/// снимку — только через [`SnapshotInner`].
struct TempGuard {
    path: Option<PathBuf>,
}

impl TempGuard {
    fn create() -> Result<Self> {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let base = std::env::temp_dir();
        for _ in 0..100 {
            let n = COUNTER.fetch_add(1, Ordering::Relaxed);
            let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0);
            let dir = base.join(format!(
                "faska-snapshot-{}-{:x}-{:x}",
                std::process::id(),
                nanos ^ n.wrapping_mul(0x9e37_79b9_7f4a_7c15),
                n
            ));
            match fs::create_dir(&dir) {
                Ok(()) => return Ok(Self { path: Some(dir) }),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => {
                    return Err(PrepareError::from_io(
                        &dir,
                        &e,
                        "не удалось создать каталог временного снимка (нужно место во временном каталоге)",
                    ));
                }
            }
        }
        Err(PrepareError::new(
            &base,
            io::ErrorKind::AlreadyExists,
            "не удалось подобрать свободное имя каталога снимка",
        ))
    }
    fn path(&self) -> &Path {
        self.path.as_deref().expect("temp path taken")
    }
    fn into_path(mut self) -> PathBuf {
        self.path.take().expect("temp path taken")
    }
}

impl Drop for TempGuard {
    fn drop(&mut self) {
        if let Some(dir) = &self.path {
            let _ = fs::remove_dir_all(dir);
        }
    }
}

/// Сырая ссылка из описания модели: текст ссылки, вид ресурса и каталог
/// источника (абсолютный), от которого ссылка разрешается.
struct RawRef {
    text: String,
    kind: RefKind,
    base_dir: PathBuf,
    /// Объявленная длина буфера, если известна (проверка целостности).
    declared: Option<u64>,
}

#[derive(Clone, Copy, PartialEq)]
enum RefKind {
    Buffer,
    Image,
    Mtl,
}

/// Неподдерживаемый формат: прямое открытие без копии. Отпечаток всё равно
/// считается по содержимому, со сверкой стабильности при чтении.
fn prepare_direct(model_abs: &Path, check: &dyn Fn() -> Result<()>) -> Result<Snapshot> {
    let root = fs::canonicalize(model_abs.parent().unwrap_or(model_abs))
        .map_err(|e| PrepareError::from_io(model_abs, &e, "не удалось проверить каталог модели"))?;
    let (model_len, model_hash) = {
        let mut last_err: Option<PrepareError> = None;
        let mut done = None;
        for _ in 0..COPY_ATTEMPTS {
            let before = fs::metadata(model_abs)
                .map_err(|e| PrepareError::from_io(model_abs, &e, "не удалось получить сведения о модели"))?;
            let sig = signature(&before);
            let (l, h) = stream_hash(model_abs, &root, check)?;
            let after = fs::metadata(model_abs)
                .map_err(|e| PrepareError::from_io(model_abs, &e, "не удалось получить сведения о модели"))?;
            if signature(&after) == sig && after.len() == l {
                done = Some((l, h));
                break;
            }
            last_err = Some(PrepareError::new(model_abs, io::ErrorKind::InvalidData, "файл изменялся во время чтения"));
        }
        match done {
            Some(v) => v,
            None => return Err(last_err.expect("attempts")),
        }
    };
    let mut hasher = Hasher::new();
    let name = model_abs.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    hasher.write(name.as_bytes());
    hasher.write(&[0xff]);
    hasher.write_u64(model_len);
    hasher.write_u64(model_hash);
    Ok(Snapshot {
        inner: std::sync::Arc::new(SnapshotInner {
            owned_dir: None,
            f3d_path: model_abs.to_path_buf(),
            sources: vec![model_abs.to_path_buf()],
            model_bytes: model_len,
            fingerprint: hasher.finish(),
        }),
    })
}

/// Поддерживаемый формат: копия модели и локальных зависимостей в снимке.
fn prepare_copy(model_abs: &Path, ext: &str, check: &dyn Fn() -> Result<()>) -> Result<Snapshot> {
    let root_abs = model_abs.parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("/"));
    let root_canon = fs::canonicalize(&root_abs)
        .map_err(|e| PrepareError::from_io(model_abs, &e, "не удалось проверить каталог модели"))?;
    let file_name = model_abs
        .file_name()
        .map(PathBuf::from)
        .ok_or_else(|| PrepareError::new(model_abs, io::ErrorKind::InvalidData, "у модели нет имени файла"))?;

    let guard = TempGuard::create()?;
    let snap_model = guard.path().join(&file_name);
    let (model_len, model_hash) = copy_stable(model_abs, &snap_model, &root_canon, check)?;
    let mut total: u64 = model_len;

    // Ссылки из описания модели (модель уже в снимке, парсим копию, чтобы
    // набор соответствовал скопированным байтам).
    let mut queue: Vec<RawRef> = match ext {
        "glb" => parse_glb(&snap_model, model_abs, &root_abs, check)?,
        "gltf" => parse_gltf(&snap_model, model_abs, &root_abs, check)?,
        "obj" => wavefront_refs(&snap_model, model_abs, true, check)?,
        _ => Vec::new(), // STL, PLY и растровые карты: внешних ссылок нет.
    };

    let mut sources: Vec<PathBuf> = vec![model_abs.to_path_buf()];
    // (относительный путь в снимке, длина, хэш) для отпечатка.
    let mut entries: Vec<(PathBuf, u64, u64)> = vec![(file_name.clone(), model_len, model_hash)];
    let mut seen = BTreeMap::from([(file_name.clone(), model_len)]);

    let mut idx = 0;
    while idx < queue.len() {
        check()?;
        let raw = &queue[idx];
        idx += 1;
        let (source, rel) = resolve_ref(&root_abs, &root_canon, &raw.base_dir, &raw.text, model_abs)?;
        if let Some(&len) = seen.get(&rel) {
            if rel == file_name || raw.declared.is_some_and(|required| len < required) {
                return Err(PrepareError::new(&source, io::ErrorKind::InvalidData, "некорректная повторная ссылка"));
            }
            if raw.kind == RefKind::Image {
                validate_image_file(&guard.path().join(&rel), &source)?;
            }
            continue;
        }
        if sources.len() >= MAX_SOURCES {
            return Err(PrepareError::new(
                &source,
                io::ErrorKind::InvalidData,
                "превышено предельное число файлов снимка",
            ));
        }
        let dest = guard.path().join(&rel);
        let (len, hash) = copy_stable(&source, &dest, &root_canon, check)?;
        seen.insert(rel.clone(), len);
        total = total.saturating_add(len);
        if total > MAX_TOTAL_BYTES {
            return Err(PrepareError::new(
                &source,
                io::ErrorKind::InvalidData,
                "превышен предельный суммарный объём снимка",
            ));
        }
        // Целостность известного ресурса до подмены сцены: импортёр может
        // сообщить об успехе даже при пропущенной карте.
        match raw.kind {
            RefKind::Buffer => {
                if raw.declared.is_some_and(|declared| len < declared) {
                    return Err(PrepareError::new(
                        &source,
                        io::ErrorKind::InvalidData,
                        "локальный буфер короче объявленной длины",
                    ));
                }
            }
            RefKind::Image => validate_image_file(&dest, &source)?,
            RefKind::Mtl => {
                let mut maps = wavefront_refs(&dest, &source, false, check)?;
                queue.append(&mut maps);
            }
        }
        sources.push(source);
        entries.push((rel, len, hash));
    }

    // Зависимости могли обновляться, пока копировался следующий файл.
    // Перепроверяем снимок как целое до передачи пути движку.
    if entries.len() > 1 {
        for (path, &(_, length, hash)) in sources.iter().zip(&entries) {
            if stream_hash(path, &root_canon, check)? != (length, hash) {
                return Err(PrepareError::new(
                    path,
                    io::ErrorKind::InvalidData,
                    "набор файлов изменился во время копирования",
                ));
            }
        }
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let mut hasher = Hasher::new();
    hasher.write_u64(sources.len() as u64);
    for (rel, len, hash) in &entries {
        hasher.write(rel_to_unix(rel).as_bytes());
        hasher.write(&[0]);
        hasher.write_u64(*len);
        hasher.write_u64(*hash);
    }

    Ok(Snapshot {
        inner: std::sync::Arc::new(SnapshotInner {
            owned_dir: Some(guard.into_path()),
            f3d_path: snap_model,
            sources,
            model_bytes: model_len,
            fingerprint: hasher.finish(),
        }),
    })
}

fn rel_to_unix(rel: &Path) -> String {
    rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/")
}

/// Проверить, что файл — декодируемое изображение (заголовок), по копии.
fn validate_image_file(copy_path: &Path, source: &Path) -> Result<()> {
    imagesize::size(copy_path).map_err(|_| {
        PrepareError::new(source, io::ErrorKind::InvalidData, "локальная карта не является читаемым изображением")
    })?;
    Ok(())
}

/// Разрешить ссылку относительно каталога источника, оставаясь внутри корня
/// модели. Возвращает (абсолютный путь источника, относительный путь).
fn resolve_ref(
    root_abs: &Path,
    root_canon: &Path,
    base_dir: &Path,
    text: &str,
    model_abs: &Path,
) -> Result<(PathBuf, PathBuf)> {
    let denied = |path: &Path, msg: &str| PrepareError::new(path, io::ErrorKind::PermissionDenied, msg);
    if text.trim().is_empty() {
        return Err(PrepareError::new(model_abs, io::ErrorKind::InvalidData, "пустая ссылка на ресурс"));
    }
    if text.starts_with('/') || text.starts_with('\\') {
        return Err(denied(model_abs, "абсолютная ссылка на ресурс запрещена"));
    }
    if has_scheme(text) {
        return Err(denied(model_abs, "внешняя ссылка на ресурс запрещена"));
    }
    let base_rel: PathBuf = base_dir.strip_prefix(root_abs).unwrap_or(Path::new("")).to_path_buf();
    let mut stack: Vec<String> = base_rel
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    for comp in text.split(['/', '\\']) {
        match comp {
            "" | "." => continue,
            ".." => {
                if stack.pop().is_none() {
                    return Err(denied(model_abs, "ссылка выходит за пределы корня модели"));
                }
            }
            _ => {
                if !valid_component(comp) || stack.len() >= 64 {
                    return Err(denied(model_abs, "недопустимый компонент или глубина пути"));
                }
                stack.push(comp.to_string());
            }
        }
    }
    if stack.is_empty() {
        return Err(PrepareError::new(model_abs, io::ErrorKind::InvalidData, "ссылка не указывает на файл"));
    }
    let rel: PathBuf = stack.iter().collect();
    let candidate = root_abs.join(&rel);
    let canon = fs::canonicalize(&candidate).map_err(|e| {
        if e.kind() == io::ErrorKind::NotFound {
            PrepareError::new(&candidate, io::ErrorKind::NotFound, "отсутствует локальная зависимость модели")
        } else {
            PrepareError::from_io(&candidate, &e, "не удалось получить канонический путь зависимости")
        }
    })?;
    if !canon.starts_with(root_canon) {
        return Err(denied(model_abs, "ссылка выходит за пределы корня модели (символическая ссылка)"));
    }
    let meta = fs::metadata(&candidate)
        .map_err(|e| PrepareError::from_io(&candidate, &e, "не удалось получить сведения о зависимости"))?;
    if !meta.is_file() {
        return Err(PrepareError::new(
            &candidate,
            io::ErrorKind::InvalidData,
            "зависимость не является обычным файлом",
        ));
    }
    Ok((candidate, rel))
}

/// Есть ли у строки схема URI (`http:`, `C:` и т. п.) до любого разделителя.
fn has_scheme(text: &str) -> bool {
    let mut chars = text.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() => {}
        _ => return false,
    }
    for c in chars {
        match c {
            ':' => return true,
            '/' | '\\' => return false,
            c if c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.') => {}
            _ => return false,
        }
    }
    false
}

/// Процент-декодирование URI (glTF). Плюс не превращается в пробел.
fn percent_decode(text: &str, model_abs: &Path) -> Result<String> {
    let out = percent_bytes(text, model_abs)?;
    if out.contains(&0) {
        return Err(PrepareError::new(model_abs, io::ErrorKind::InvalidData, "NUL в URI ресурса"));
    }
    String::from_utf8(out)
        .map_err(|_| PrepareError::new(model_abs, io::ErrorKind::InvalidData, "URI ресурса не в кодировке UTF-8"))
}

fn percent_bytes(text: &str, model_abs: &Path) -> Result<Vec<u8>> {
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return Err(PrepareError::new(model_abs, io::ErrorKind::InvalidData, "битая процентная запись в URI"));
            }
            let hi = hex_val(bytes[i + 1]);
            let lo = hex_val(bytes[i + 2]);
            match (hi, lo) {
                (Some(h), Some(l)) => out.push((h << 4) | l),
                _ => {
                    return Err(PrepareError::new(
                        model_abs,
                        io::ErrorKind::InvalidData,
                        "битая процентная запись в URI",
                    ));
                }
            }
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    Ok(out)
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Декодировать data URI (base64 или процентные байты); вернуть байты.
fn decode_data_uri(text: &str, model_abs: &Path) -> Result<Vec<u8>> {
    use base64::Engine as _;
    let comma = text
        .find(',')
        .ok_or_else(|| PrepareError::new(model_abs, io::ErrorKind::InvalidData, "data URI без разделяющей запятой"))?;
    let meta = &text[5..comma];
    let payload = &text[comma + 1..];
    if meta.to_ascii_lowercase().contains("base64") {
        let cleaned: String = payload.chars().filter(|c| !c.is_whitespace()).collect();
        base64::engine::general_purpose::STANDARD
            .decode(&cleaned)
            .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(&cleaned))
            .map_err(|_| PrepareError::new(model_abs, io::ErrorKind::InvalidData, "битый base64 в data URI"))
    } else {
        percent_bytes(payload, model_abs)
    }
}

/// glTF JSON: ссылки на внешние буферы/карты и проверка встроенных данных.
fn gltf_refs(root: &serde_json::Value, model_abs: &Path, root_abs: &Path, bin: Option<&[u8]>) -> Result<Vec<RawRef>> {
    let base_dir = root_abs.to_path_buf();
    let mut refs = Vec::new();
    let buffers = root.get("buffers").and_then(|v| v.as_array()).map(Vec::as_slice).unwrap_or_default();
    if buffers.len() > 4096 || root.get("images").and_then(|i| i.as_array()).is_some_and(|i| i.len() > 4096) {
        return Err(PrepareError::new(model_abs, io::ErrorKind::InvalidData, "слишком много ссылок на ресурсы"));
    }
    let buf_len =
        |idx: usize| -> Option<u64> { buffers.get(idx).and_then(|b| b.get("byteLength")).and_then(|v| v.as_u64()) };

    // Границы bufferView внутри своих буферов.
    if let Some(views) = root.get("bufferViews").and_then(|v| v.as_array()) {
        for view in views {
            let buf_idx = view.get("buffer").and_then(|v| v.as_u64()).unwrap_or(u64::MAX) as usize;
            let off = view.get("byteOffset").map_or(Some(0), |v| v.as_u64()).unwrap_or(u64::MAX);
            let len = view.get("byteLength").and_then(|v| v.as_u64()).unwrap_or(0);
            if buf_idx >= buffers.len() {
                return Err(PrepareError::new(
                    model_abs,
                    io::ErrorKind::InvalidData,
                    "bufferView указывает за пределы buffers",
                ));
            }
            if len == 0 || off.checked_add(len).is_none_or(|end| end > buf_len(buf_idx).unwrap_or(0)) {
                return Err(PrepareError::new(
                    model_abs,
                    io::ErrorKind::InvalidData,
                    "bufferView выходит за пределы буфера",
                ));
            }
        }
    }

    for (index, buf) in buffers.iter().enumerate() {
        let declared = buf.get("byteLength").and_then(|v| v.as_u64());
        if declared.is_none_or(|d| d == 0 || d > MAX_FILE_BYTES) {
            return Err(PrepareError::new(model_abs, io::ErrorKind::InvalidData, "недопустимая длина буфера"));
        }
        match buf.get("uri").and_then(|v| v.as_str()) {
            None if index == 0 && bin.is_some_and(|b| declared.is_some_and(|d| d <= b.len() as u64)) => {}
            None => {
                return Err(PrepareError::new(
                    model_abs,
                    io::ErrorKind::InvalidData,
                    "встроенный буфер отсутствует или обрезан",
                ));
            }
            Some(uri) if uri.starts_with("data:") => {
                let data = decode_data_uri(uri, model_abs)?;
                if declared.is_some_and(|d| (data.len() as u64) < d) {
                    return Err(PrepareError::new(
                        model_abs,
                        io::ErrorKind::InvalidData,
                        "data URI буфера короче объявленной длины",
                    ));
                }
            }
            Some(uri) => {
                if uri.contains('?') || uri.contains('#') {
                    return Err(PrepareError::new(
                        model_abs,
                        io::ErrorKind::InvalidData,
                        "URI ресурса содержит ? или #",
                    ));
                }
                let decoded = percent_decode(uri, model_abs)?;
                refs.push(RawRef { text: decoded, kind: RefKind::Buffer, base_dir: base_dir.clone(), declared });
            }
        }
    }

    let views = root.get("bufferViews").and_then(|v| v.as_array()).map(Vec::as_slice).unwrap_or_default();
    if let Some(images) = root.get("images").and_then(|v| v.as_array()) {
        for img in images {
            match (img.get("uri").and_then(|v| v.as_str()), img.get("bufferView")) {
                (Some(uri), _) if uri.starts_with("data:") => {
                    let data = decode_data_uri(uri, model_abs)?;
                    imagesize::blob_size(&data).map_err(|_| {
                        PrepareError::new(
                            model_abs,
                            io::ErrorKind::InvalidData,
                            "data URI карты не является читаемым изображением",
                        )
                    })?;
                }
                (Some(uri), _) => {
                    if uri.contains('?') || uri.contains('#') {
                        return Err(PrepareError::new(
                            model_abs,
                            io::ErrorKind::InvalidData,
                            "URI ресурса содержит ? или #",
                        ));
                    }
                    let decoded = percent_decode(uri, model_abs)?;
                    refs.push(RawRef {
                        text: decoded,
                        kind: RefKind::Image,
                        base_dir: base_dir.clone(),
                        declared: None,
                    });
                }
                (None, Some(view_val)) => {
                    let vi = view_val.as_u64().unwrap_or(usize::MAX as u64) as usize;
                    let view = views.get(vi).ok_or_else(|| {
                        PrepareError::new(
                            model_abs,
                            io::ErrorKind::InvalidData,
                            "карта указывает за пределы bufferViews",
                        )
                    })?;
                    if let Some(bin_data) = bin {
                        let buf_idx = view.get("buffer").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                        let off = view.get("byteOffset").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                        let len = view.get("byteLength").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                        // Встраивается только буфер 0 из BIN-чанка.
                        if buf_idx == 0
                            && buffers.first().is_some_and(|b| b.get("uri").is_none())
                            && off.saturating_add(len) <= bin_data.len()
                        {
                            let slice = &bin_data[off..off + len];
                            imagesize::blob_size(slice).map_err(|_| {
                                PrepareError::new(
                                    model_abs,
                                    io::ErrorKind::InvalidData,
                                    "встроенная карта не является читаемым изображением",
                                )
                            })?;
                        }
                    }
                }
                (None, None) => {
                    return Err(PrepareError::new(model_abs, io::ErrorKind::InvalidData, "карта без uri и bufferView"));
                }
            }
        }
    }
    Ok(refs)
}

fn parse_gltf(
    snap_model: &Path,
    model_abs: &Path,
    root_abs: &Path,
    check: &dyn Fn() -> Result<()>,
) -> Result<Vec<RawRef>> {
    let text = read_text_limited(snap_model, check).map_err(|e| PrepareError::new(model_abs, e.kind, e.message))?;
    let value: serde_json::Value = serde_json::from_str(&text)
        .map_err(|_| PrepareError::new(model_abs, io::ErrorKind::InvalidData, "неразборчивый JSON glTF"))?;
    gltf_refs(&value, model_abs, root_abs, None)
}

fn parse_glb(
    snap_model: &Path,
    model_abs: &Path,
    root_abs: &Path,
    check: &dyn Fn() -> Result<()>,
) -> Result<Vec<RawRef>> {
    let data = read_limited(snap_model, MAX_FILE_BYTES, check)?;
    let bad = |msg: &str| PrepareError::new(model_abs, io::ErrorKind::InvalidData, msg);
    if data.len() < 12 || &data[0..4] != b"glTF" {
        return Err(bad("неверная сигнатура GLB"));
    }
    let version = u32::from_le_bytes(data[4..8].try_into().unwrap());
    let total = u32::from_le_bytes(data[8..12].try_into().unwrap()) as usize;
    if version != 2 {
        return Err(bad("неподдерживаемая версия GLB"));
    }
    if total != data.len() {
        return Err(bad("длина GLB не совпадает с заголовком"));
    }
    let mut json: Option<&[u8]> = None;
    let mut bin: Option<&[u8]> = None;
    let mut pos = 12usize;
    while pos < data.len() {
        if pos + 8 > data.len() {
            return Err(bad("оборванный чанк GLB"));
        }
        let clen = u32::from_le_bytes(data[pos..pos + 4].try_into().unwrap()) as usize;
        let ctype = &data[pos + 4..pos + 8];
        let start = pos + 8;
        let end = start.checked_add(clen).ok_or_else(|| bad("размер чанка GLB переполнен"))?;
        if end > data.len() {
            return Err(bad("чанк GLB выходит за пределы файла"));
        }
        if ctype == b"JSON" {
            if json.is_some() || pos != 12 || clen as u64 > MAX_TEXT_BYTES {
                return Err(bad("некорректный JSON-чанк в GLB"));
            }
            json = Some(&data[start..end]);
        } else if ctype == b"BIN\x00" {
            if bin.is_some() {
                return Err(bad("повторный BIN-чанк в GLB"));
            }
            bin = Some(&data[start..end]);
        }
        pos = end;
    }
    let json_bytes = json.ok_or_else(|| bad("в GLB нет JSON-чанка"))?;
    let text = std::str::from_utf8(json_bytes).map_err(|_| bad("JSON GLB не в UTF-8"))?;
    let value: serde_json::Value = serde_json::from_str(text)
        .map_err(|_| PrepareError::new(model_abs, io::ErrorKind::InvalidData, "неразборчивый JSON в GLB"))?;
    gltf_refs(&value, model_abs, root_abs, bin)
}

/// Токены строки OBJ/MTL с учётом кавычек (имена с пробелами).
fn split_tokens(line: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut in_token = false;
    for c in line.chars() {
        match quote {
            Some(q) => {
                if c == q {
                    quote = None;
                } else {
                    cur.push(c);
                }
            }
            None => match c {
                '#' if !in_token => break,
                '"' | '\'' => {
                    quote = Some(c);
                    in_token = true;
                }
                c if c.is_whitespace() => {
                    if in_token {
                        tokens.push(std::mem::take(&mut cur));
                        in_token = false;
                    }
                }
                _ => {
                    cur.push(c);
                    in_token = true;
                }
            },
        }
    }
    if in_token {
        tokens.push(cur);
    }
    tokens
}

/// OBJ бывает больше лимита JSON. Построчно читаем только ссылки, пропуская
/// геометрию и комментарии без преобразования целого файла в строку.
fn wavefront_refs(copy: &Path, source: &Path, obj: bool, check: &dyn Fn() -> Result<()>) -> Result<Vec<RawRef>> {
    let read_error = |e: io::Error| PrepareError::from_io(source, &e, "не удалось прочитать описание материалов");
    let bad = || PrepareError::new(source, io::ErrorKind::InvalidData, "не удалось разобрать ссылку на материал");
    let base = source.parent().ok_or_else(bad)?;
    let mut input = BufReader::new(open_read(copy).map_err(read_error)?);
    let mut bytes = Vec::new();
    let mut refs = Vec::new();
    let mut unchecked = 0;
    loop {
        bytes.clear();
        let n = input.by_ref().take(1024 * 1024).read_until(b'\n', &mut bytes).map_err(read_error)?;
        if n == 0 {
            break;
        }
        unchecked += n;
        if unchecked >= 64 * 1024 {
            check()?;
            unchecked = 0;
        }
        if n == 1024 * 1024 {
            return Err(bad());
        }
        let line = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes).trim_ascii();
        let key = line.split(|c| c.is_ascii_whitespace()).next().unwrap_or_default();
        if obj && !key.eq_ignore_ascii_case(b"mtllib") {
            continue;
        }
        if !obj {
            let key = String::from_utf8_lossy(key).to_ascii_lowercase();
            if !key.starts_with("map_") && !matches!(key.as_str(), "bump" | "disp" | "decal" | "refl" | "norm") {
                continue;
            }
        }
        let tokens = split_tokens(std::str::from_utf8(line).map_err(|_| bad())?);
        if tokens.len() < 2 {
            return Err(bad());
        }
        let first = if obj { 1 } else { tokens.len() - 1 };
        for name in &tokens[first..] {
            if refs.len() >= 4096 {
                return Err(bad());
            }
            refs.push(RawRef {
                text: name.clone(),
                kind: if obj { RefKind::Mtl } else { RefKind::Image },
                base_dir: base.to_owned(),
                declared: None,
            });
        }
    }
    Ok(refs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU64;

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TestDir(PathBuf);
    impl TestDir {
        fn new(tag: &str) -> Self {
            let n = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!("faska-res-test-{}-{n}-{tag}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
        fn path(&self) -> &Path {
            &self.0
        }
        fn write(&self, rel: &str, data: &[u8]) -> PathBuf {
            let p = self.0.join(rel);
            if let Some(parent) = p.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::write(&p, data).unwrap();
            p
        }
    }
    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn png_1x1() -> Vec<u8> {
        use base64::Engine as _;
        base64::engine::general_purpose::STANDARD
            .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8Xw8AAwMCAO+ip1sAAAAASUVORK5CYII=")
            .unwrap()
    }

    fn glb(json: &str, bin: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut jb = json.as_bytes().to_vec();
        while !jb.len().is_multiple_of(4) {
            jb.push(b' ');
        }
        let mut bb = bin.to_vec();
        while !bb.len().is_multiple_of(4) {
            bb.push(0);
        }
        let total = 12 + 8 + jb.len() + 8 + bb.len();
        out.extend_from_slice(b"glTF");
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&(total as u32).to_le_bytes());
        out.extend_from_slice(&(jb.len() as u32).to_le_bytes());
        out.extend_from_slice(b"JSON");
        out.extend_from_slice(&jb);
        out.extend_from_slice(&(bb.len() as u32).to_le_bytes());
        out.extend_from_slice(b"BIN\x00");
        out.extend_from_slice(&bb);
        out
    }

    fn gltf_with(uri: &str, extra_image: &str) -> String {
        format!(
            r#"{{"asset":{{"version":"2.0"}},"buffers":[{{"uri":"data.bin","byteLength":4}}],"images":[{{"uri":"{uri}"{extra_image}}}]}}"#
        )
    }

    #[test]
    fn opened_file_must_belong_to_the_original_root() {
        let td = TestDir::new("root");
        let path = td.write("model/map.png", &png_1x1());
        let other = td.write("model-sibling/map.png", &png_1x1());
        let root = fs::canonicalize(path.parent().unwrap()).unwrap();
        assert!(open_source(&path, &root).is_ok());
        assert_eq!(open_source(&other, &root).unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        #[cfg(unix)]
        {
            fs::remove_file(&path).unwrap();
            std::os::unix::fs::symlink(&other, &path).unwrap();
            assert_eq!(open_source(&path, &root).unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        }
    }

    #[test]
    fn standalone_texture_can_be_replaced_during_thumbnail_rendering() {
        let td = TestDir::new("texture");
        let path = td.write("map.PNG", &png_1x1());
        let snap = prepare(&path).unwrap();
        assert_ne!(snap.path(), path);
        fs::rename(&path, td.path().join("old.png")).unwrap();
        td.write("map.PNG", b"new pixels");
        assert_eq!(fs::read(snap.path()).unwrap(), png_1x1());
        assert_eq!(fs::read(&path).unwrap(), b"new pixels");
    }

    #[test]
    fn cancel_during_copy_or_verification_preserves_original() {
        use std::cell::Cell;
        let td = TestDir::new("cancel");
        let bytes = vec![2; 256 * 1024];
        let path = td.write("model.stl", &bytes);
        for stop in [1, 3, 8] {
            let calls = Cell::new(0);
            let err = prepare_until(&path, || {
                calls.set(calls.get() + 1);
                calls.get() >= stop
            })
            .unwrap_err();
            assert_eq!(err.kind, io::ErrorKind::Interrupted);
            assert_eq!(fs::read(&path).unwrap(), bytes);
        }
        assert_eq!(prepare(&path).unwrap().bytes(), bytes.len() as u64);
    }

    #[test]
    fn special_names_and_reused_buffers_are_checked_before_loading() {
        let td = TestDir::new("special");
        for filename in ["image.png:x", "con", "COM¹.obj", "aUX.txt", "LPT2.file", "dir.", "name "] {
            assert!(!local_path(&td.path().join(filename)), "{filename}");
        }
        let m = td.write("alias.gltf", br#"{"asset":{"version":"2.0"},"buffers":[{"uri":"s.bin","byteLength":1},{"uri":"s.bin","byteLength":999}]}"#);
        td.write("s.bin", &[1]);
        assert!(prepare(&m).unwrap_err().path.ends_with("s.bin"));
        assert_eq!(decode_data_uri("data:application/octet-stream,%00%FF%20", &m).unwrap(), [0, 255, 32]);
    }

    #[test]
    fn obj_nested_maps_quotes_and_comments() {
        let td = TestDir::new("nested");
        let m = td.write("m.obj", b"mtllib mat/ink.mtl # model comment\nv 0 0 0\n");
        td.write("mat/ink.mtl", b"newmtl ink\nmap_Kd -s 1 1 1 \"../maps/dark ink.png\" # note\n");
        td.write("maps/dark ink.png", &png_1x1());
        let snap = prepare(&m).unwrap();
        assert!(snap.path().parent().unwrap().join("maps/dark ink.png").is_file());
        assert_eq!(snap.sources().len(), 3);
    }

    #[test]
    fn gltf_external_buffer_and_image_snapshot() {
        let td = TestDir::new("gltf");
        td.write("data.bin", &[1, 2, 3, 4]);
        td.write("tex.png", &png_1x1());
        let model = td.write("m.gltf", gltf_with("tex.png", "").as_bytes());

        let snap = prepare(&model).unwrap();
        assert_eq!(snap.sources().len(), 3);
        assert_eq!(snap.sources()[0], model);
        assert_eq!(snap.bytes(), fs::metadata(&model).unwrap().len());
        assert!(snap.path().is_file());
        assert_ne!(snap.path(), model);
        assert!(snap.path().parent().unwrap().join("tex.png").is_file());
        assert!(snap.path().parent().unwrap().join("data.bin").is_file());

        let snap2 = prepare(&model).unwrap();
        assert_eq!(snap.fingerprint(), snap2.fingerprint());
        assert_ne!(snap.path(), snap2.path());

        // RAII: каталог снимка уходит с последним клоном.
        let dir = snap.path().parent().unwrap().to_path_buf();
        let cloned = snap.clone();
        drop(snap);
        assert!(dir.exists(), "клон ещё держит снимок");
        drop(cloned);
        assert!(!dir.exists(), "каталог снимка должен удалиться");
    }

    #[test]
    fn autonomous_glb_snapshot() {
        let td = TestDir::new("glb");
        let model =
            td.write("a.glb", &glb(r#"{"asset":{"version":"2.0"},"buffers":[{"byteLength":4}]}"#, &[9, 8, 7, 6]));
        let snap = prepare(&model).unwrap();
        assert_eq!(snap.sources().len(), 1);
        assert_eq!(snap.bytes(), fs::metadata(&model).unwrap().len());
        assert!(snap.path().is_file());
        assert_ne!(snap.path(), model);
    }

    #[test]
    fn missing_texture_fails_with_its_path() {
        let td = TestDir::new("missing");
        td.write("data.bin", &[1, 2, 3, 4]);
        let model = td.write("m.gltf", gltf_with("nope.png", "").as_bytes());
        let err = prepare(&model).unwrap_err();
        assert_eq!(err.kind, io::ErrorKind::NotFound);
        assert!(err.path.ends_with("nope.png"), "путь: {}", err.path.display());
        assert!(err.to_string().contains("nope.png"));
    }

    #[test]
    fn escaping_and_absolute_refs_rejected() {
        let td = TestDir::new("escape");
        td.write("data.bin", &[1, 2, 3, 4]);
        let up = td.write("m.gltf", gltf_with("../outside.png", "").as_bytes());
        let err = prepare(&up).unwrap_err();
        assert_eq!(err.kind, io::ErrorKind::PermissionDenied);

        let abs = td.write("m2.gltf", gltf_with("C:/windows/x.png", "").as_bytes());
        let err = prepare(&abs).unwrap_err();
        assert_eq!(err.kind, io::ErrorKind::PermissionDenied);

        let url = td.write("m3.gltf", gltf_with("https://example.com/x.png", "").as_bytes());
        let err = prepare(&url).unwrap_err();
        assert_eq!(err.kind, io::ErrorKind::PermissionDenied);
    }

    #[test]
    fn obj_mtl_and_map_snapshot() {
        let td = TestDir::new("obj");
        td.write("tex.png", &png_1x1());
        td.write("mat.mtl", b"newmtl m\nmap_Kd -s 1 1 1 tex.png\n");
        let model = td.write("m.obj", b"mtllib mat.mtl\nv 0 0 0\nf 1 1 1\n");
        let snap = prepare(&model).unwrap();
        assert_eq!(snap.sources().len(), 3);
        assert!(snap.path().parent().unwrap().join("tex.png").is_file());
        assert!(snap.path().parent().unwrap().join("mat.mtl").is_file());
    }

    #[test]
    fn obj_missing_map_fails_with_path() {
        let td = TestDir::new("objmissing");
        td.write("mat.mtl", b"newmtl m\nmap_Kd gone.png\n");
        let model = td.write("m.obj", b"mtllib mat.mtl\nv 0 0 0\n");
        let err = prepare(&model).unwrap_err();
        assert_eq!(err.kind, io::ErrorKind::NotFound);
        assert!(err.path.ends_with("gone.png"), "путь: {}", err.path.display());
    }

    #[test]
    fn stl_and_ply_copied_without_refs() {
        let td = TestDir::new("stlply");
        let stl = td.write("s.stl", b"solid s\nendsolid s\n");
        let snap = prepare(&stl).unwrap();
        assert_eq!(snap.sources().len(), 1);
        assert_ne!(snap.path(), stl);
        assert!(snap.path().is_file());

        let ply = td.write("p.ply", b"ply\nend_header\n");
        let snap = prepare(&ply).unwrap();
        assert_eq!(snap.sources().len(), 1);
        assert_ne!(snap.path(), ply);
    }

    #[test]
    fn other_format_direct_path() {
        let td = TestDir::new("direct");
        let model = td.write("m.fbx", b"fake-fbx-bytes");
        let snap = prepare(&model).unwrap();
        assert_eq!(snap.path(), model.as_path());
        assert_eq!(snap.sources().len(), 1);
        assert_eq!(snap.sources()[0], model);
        assert_eq!(snap.bytes(), 14);
        let again = prepare(&model).unwrap();
        assert_eq!(snap.fingerprint(), again.fingerprint());
    }

    #[test]
    fn corrupt_image_rejected() {
        let td = TestDir::new("corrupt");
        td.write("data.bin", &[1, 2, 3, 4]);
        td.write("bad.png", b"not a png at all");
        let model = td.write("m.gltf", gltf_with("bad.png", "").as_bytes());
        let err = prepare(&model).unwrap_err();
        assert_eq!(err.kind, io::ErrorKind::InvalidData);
        assert!(err.path.ends_with("bad.png"));
    }

    #[test]
    fn short_buffer_and_bad_data_uri_rejected() {
        let td = TestDir::new("shortbuf");
        td.write("data.bin", &[1, 2]);
        let model = td.write("m.gltf", gltf_with("tex.png", "").as_bytes());
        td.write("tex.png", &png_1x1());
        let err = prepare(&model).unwrap_err();
        assert_eq!(err.kind, io::ErrorKind::InvalidData);
        assert!(err.path.ends_with("data.bin"), "путь: {}", err.path.display());
    }

    #[test]
    fn percent_encoded_and_cyrillic_names() {
        let td = TestDir::new("pct");
        td.write("data.bin", &[1, 2, 3, 4]);
        td.write("мой tex.png", &png_1x1());
        let model = td.write("m.gltf", gltf_with("%D0%BC%D0%BE%D0%B9%20tex.png", "").as_bytes());
        let snap = prepare(&model).unwrap();
        assert_eq!(snap.sources().len(), 3);
        assert!(snap.path().parent().unwrap().join("мой tex.png").is_file());
    }

    #[test]
    fn missing_model_fails_with_its_path() {
        let td = TestDir::new("nomodel");
        let missing = td.path().join("nope.glb");
        let err = prepare(&missing).unwrap_err();
        assert_eq!(err.kind, io::ErrorKind::NotFound);
        assert_eq!(err.path, missing);
    }
}
