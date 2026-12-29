//! Дисковое хранилище миниатюр и избранное в локальном профиле.
//!
//! Всё лежит под каталогом профиля, который передаёт вызывающий код
//! (например, `%LOCALAPPDATA%\Faska`):
//!
//! - `thumbs/` — удаляемый дисковый кэш миниатюр (см. [`ThumbCache`]);
//! - `favorites.json` — постоянный список избранных файлов (см. [`Favorites`]),
//!   независимо от закладок с ракурсами (`bookmarks.json`) и от кэша.
//!
//! Кэш — не источник истины: повреждённая запись считается промахом и
//! удаляется, отказ записи не мешает вызывающему коду держать миниатюру
//! в памяти. Избранное пишется атомарно и под эксклюзивной блокировкой,
//! как закладки (`crate::bookmarks::atomic_file`), и переживает отказ
//! записи в прежнем виде. Формат и поведение самих списков описаны в
//! документации типов.

use crate::bookmarks::atomic_file::{self, link, open_entry};
use crate::resources::Snapshot;
use serde_json::{Map, Value};
use std::collections::HashSet;
use std::fmt;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Текущая версия формата файла избранного.
const FAVORITES_VERSION: u64 = 1;
/// Имя файла избранного в каталоге профиля.
const FAVORITES_FILE: &str = "favorites.json";
/// Каталог дискового кэша миниатюр внутри каталога профиля.
const CACHE_DIR_NAME: &str = "thumbs";
/// Пределы разбора и ввода избранного: защищают от чрезмерных пользовательских данных.
const MAX_FAVORITES: usize = 10_000;
const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_PATH_CHARS: usize = 4096;
/// Сколько изменение избранного ждёт блокировку другого процесса.
const LOCK_TIMEOUT: Duration = Duration::from_secs(5);

/// Начальный предел дискового кэша миниатюр: 512 МиБ.
pub const DEFAULT_CACHE_LIMIT_BYTES: u64 = 512 * 1024 * 1024;
/// Версия способа построения миниатюр. Поднимать при любом изменении
/// рендера, после которого прежние миниатюры стали бы вводить в заблуждение.
pub const BUILDER_VERSION: u32 = 1;

/// Версия формата одной записи кэша на диске.
const ENTRY_SCHEMA: u32 = 1;
/// Сигнатура записи кэша.
const ENTRY_MAGIC: &[u8; 8] = b"FASKTHMB";
/// Длина неподвижной части заголовка записи; за ней — строки версии F3D
/// и расширения, затем пиксели.
const FIXED_HEADER_LEN: u64 = 96;
/// Поле `last_used_ns` в заголовке: оно обновляется при чтении
/// отдельной короткой записью и не входит в контрольную сумму пикселей.
const LAST_USED: std::ops::Range<usize> = 64..72;
/// Пределы миниатюры: размеры кадра и объём пикселей одной записи.
const MAX_DIM: u32 = 16_384;
const MAX_PIXEL_BYTES: u64 = 512 * 1024 * 1024;
const MAX_F3D_VERSION_BYTES: usize = 64;
const MAX_EXTENSION_CHARS: usize = 16;

/// Каталог профиля по умолчанию: `%LOCALAPPDATA%\Faska`.
/// `None`, если переменная отсутствует или не абсолютна.
pub fn default_profile_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from).filter(|p| p.is_absolute()).map(|p| p.join("Faska"))
}

/// Ошибки хранилища. Варианты не содержат готовых локализованных строк:
/// интерфейс переводит вариант на язык пользователя.
#[derive(Debug)]
pub enum Error {
    /// Ключ миниатюры непригоден: нулевой размер, неконечный фон,
    /// пустая или слишком длинная версия F3D, недопустимое расширение.
    InvalidKey,
    /// Пиксели не соответствуют размеру кадра ключа.
    InvalidPixels,
    /// Путь избранного пустой, не представим в UTF-8 или длиннее предела.
    InvalidPath,
    /// Файл избранного повреждён или не проходит проверки формата.
    Corrupt,
    /// Файл избранного записан более новой или иной версией формата;
    /// его нельзя затирать.
    UnsupportedVersion { found: u64 },
    /// Другое изменение не отпустило блокировку за отведённое время.
    Conflict,
    /// Достигнут предел числа записей избранного.
    LimitExceeded,
    /// Сбой файловой операции (каталог, чтение, запись, блокировка).
    Io(io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::InvalidKey => write!(f, "invalid thumbnail key"),
            Error::InvalidPixels => write!(f, "thumbnail pixels do not match the frame size"),
            Error::InvalidPath => write!(f, "invalid favorites path"),
            Error::Corrupt => write!(f, "favorites file is damaged"),
            Error::UnsupportedVersion { found } => {
                write!(f, "unsupported favorites file version {found}")
            }
            Error::Conflict => write!(f, "favorites file is being changed by another process"),
            Error::LimitExceeded => write!(f, "favorites limit exceeded"),
            Error::Io(e) => write!(f, "favorites file I/O error: {e}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Error::Io(e)
    }
}

// ---------------------------------------------------------------------
// Ключ миниатюры
// ---------------------------------------------------------------------

/// Ключ записи кэша: всё, что меняет картинку миниатюры.
///
/// Включает отпечаток содержимого снимка ([`Snapshot::fingerprint`], то есть
/// модель и её локальные зависимости), размер кадра, цвет фона (по битам,
/// без округления), расширение файла модели, версию построителя и версию
/// F3D, переданную вызывающим кодом (рантайм известен только потоку
/// миниатюр). Смена любого поля — другая запись на диске.
#[derive(Debug, Clone, PartialEq)]
pub struct ThumbKey {
    fingerprint: u64,
    width: u32,
    height: u32,
    background: [f64; 3],
    extension: String,
    builder_version: u32,
    f3d_version: String,
}

impl ThumbKey {
    /// Ключ по снимку: отпечаток и расширение берутся из снимка.
    pub fn for_snapshot(
        snapshot: &Snapshot,
        width: u32,
        height: u32,
        background: [f64; 3],
        builder_version: u32,
        f3d_version: &str,
    ) -> Result<Self, Error> {
        let extension = snapshot.path().extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
        Self::from_parts(snapshot.fingerprint(), &extension, width, height, background, builder_version, f3d_version)
    }

    /// Ключ из частей. Расширение приводится к нижнему регистру, ведущая
    /// точка снимается; фон должен быть конечным.
    pub fn from_parts(
        fingerprint: u64,
        extension: &str,
        width: u32,
        height: u32,
        background: [f64; 3],
        builder_version: u32,
        f3d_version: &str,
    ) -> Result<Self, Error> {
        if width == 0
            || height == 0
            || width > MAX_DIM
            || height > MAX_DIM
            || u64::from(width) * u64::from(height) * 4 > MAX_PIXEL_BYTES
        {
            return Err(Error::InvalidKey);
        }
        if !background.iter().all(|c| c.is_finite()) {
            return Err(Error::InvalidKey);
        }
        let extension = clean_extension(extension)?;
        if f3d_version.is_empty()
            || f3d_version.len() > MAX_F3D_VERSION_BYTES
            || f3d_version.chars().any(|c| c.is_control())
        {
            return Err(Error::InvalidKey);
        }
        Ok(Self {
            fingerprint,
            width,
            height,
            background,
            extension,
            builder_version,
            f3d_version: f3d_version.to_owned(),
        })
    }

    /// Отпечаток содержимого снимка, по которому построен ключ.
    pub fn fingerprint(&self) -> u64 {
        self.fingerprint
    }

    /// Размер кадра миниатюры `(ширина, высота)`.
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Цвет фона в том виде, в каком ключ его хранит (не обязательно 0..=1).
    pub fn background(&self) -> [f64; 3] {
        self.background
    }

    /// Нормализованное расширение модели, без точки (может быть пустым).
    pub fn extension(&self) -> &str {
        &self.extension
    }

    /// Версия способа построения миниатюры.
    pub fn builder_version(&self) -> u32 {
        self.builder_version
    }

    /// Версия F3D, переданная вызывающим кодом при построении ключа.
    pub fn f3d_version(&self) -> &str {
        &self.f3d_version
    }

    /// Имя файла записи в каталоге кэша: хэш канонической записи ключа.
    /// Полный ключ дополнительно хранится в заголовке записи и сверяется
    /// при чтении, поэтому коллизия хэша не выдаст чужую миниатюру.
    fn file_name(&self) -> String {
        format!("t{:016x}.bin", key_hash(self))
    }
}

fn clean_extension(extension: &str) -> Result<String, Error> {
    let extension = extension.strip_prefix('.').unwrap_or(extension).to_ascii_lowercase();
    if extension.chars().count() > MAX_EXTENSION_CHARS || !extension.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err(Error::InvalidKey);
    }
    Ok(extension)
}

/// FNV-1a 64 по канонической записи ключа.
fn key_hash(key: &ThumbKey) -> u64 {
    let mut h = Hasher::new();
    h.write_u32(ENTRY_SCHEMA);
    h.write_u64(key.fingerprint);
    h.write_u32(key.width);
    h.write_u32(key.height);
    for c in key.background {
        h.write_u64(c.to_bits());
    }
    h.write_u32(key.builder_version);
    h.write(key.f3d_version.as_bytes());
    h.write(&[0]);
    h.write(key.extension.as_bytes());
    h.finish()
}

/// FNV-1a 64 для ключа и контрольной суммы пикселей.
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
    fn write_u32(&mut self, v: u32) {
        self.write(&v.to_le_bytes());
    }
    fn write_u64(&mut self, v: u64) {
        self.write(&v.to_le_bytes());
    }
    fn finish(&self) -> u64 {
        self.0
    }
}

fn checksum(bytes: &[u8]) -> u64 {
    let mut h = Hasher::new();
    h.write_u64(bytes.len() as u64);
    h.write(bytes);
    h.finish()
}

/// Общая метка для всех ключей и экземпляров кэша в процессе. Если часы
/// не сдвинулись или пошли назад, порядок обращений сохраняем шагом в 1 нс.
fn access_stamp(now: SystemTime) -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    static LAST: AtomicU64 = AtomicU64::new(0);
    let nanos = now.duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
    let wall = u64::try_from(nanos).unwrap_or(u64::MAX);
    let next = |last: u64| wall.max(last.saturating_add(1));
    let previous = LAST.update(Relaxed, Relaxed, next);
    next(previous)
}

// ---------------------------------------------------------------------
// Запись кэша на диске
// ---------------------------------------------------------------------

/// Заголовок записи, разобранный из её первых байтов (без пикселей).
struct Header {
    key: ThumbKey,
    last_used_ns: u64,
    pixel_len: u64,
    pixel_checksum: u64,
    header_len: u64,
}

fn build_entry(key: &ThumbKey, rgba: &[u8]) -> Vec<u8> {
    let header_len = FIXED_HEADER_LEN + key.f3d_version.len() as u64 + key.extension.len() as u64;
    let mut out = Vec::with_capacity((header_len as usize).saturating_add(rgba.len()));
    out.extend_from_slice(ENTRY_MAGIC);
    out.extend_from_slice(&ENTRY_SCHEMA.to_le_bytes());
    out.extend_from_slice(&header_len.to_le_bytes());
    out.extend_from_slice(&key.fingerprint.to_le_bytes());
    out.extend_from_slice(&key.width.to_le_bytes());
    out.extend_from_slice(&key.height.to_le_bytes());
    for c in key.background {
        out.extend_from_slice(&c.to_bits().to_le_bytes());
    }
    out.extend_from_slice(&key.builder_version.to_le_bytes());
    debug_assert_eq!(out.len(), LAST_USED.start);
    out.extend_from_slice(&0u64.to_le_bytes()); // Метку ставим под блокировкой перед публикацией.
    out.extend_from_slice(&(rgba.len() as u64).to_le_bytes());
    out.extend_from_slice(&checksum(rgba).to_le_bytes());
    out.extend_from_slice(&(key.f3d_version.len() as u16).to_le_bytes());
    out.extend_from_slice(&(key.extension.len() as u16).to_le_bytes());
    debug_assert_eq!(out.len() as u64, FIXED_HEADER_LEN - 4);
    out.extend_from_slice(&[0u8; 4]);
    debug_assert_eq!(out.len() as u64, FIXED_HEADER_LEN);
    out.extend_from_slice(key.f3d_version.as_bytes());
    out.extend_from_slice(key.extension.as_bytes());
    out.extend_from_slice(rgba);
    out
}

/// Разобрать заголовок из начала записи. `available` — длина уже прочитанных
/// байтов (для полного чтения — весь файл, для сканирования — только начало);
/// `file_len` сверяется с объявленными длинами до любого выделения памяти
/// под пиксели.
fn parse_header(bytes: &[u8], file_len: u64) -> Option<Header> {
    if (bytes.len() as u64) < FIXED_HEADER_LEN || file_len < FIXED_HEADER_LEN {
        return None;
    }
    if &bytes[0..8] != ENTRY_MAGIC {
        return None;
    }
    let schema = u32::from_le_bytes(bytes[8..12].try_into().ok()?);
    if schema != ENTRY_SCHEMA {
        return None;
    }
    let header_len = u64::from_le_bytes(bytes[12..20].try_into().ok()?);
    let fingerprint = u64::from_le_bytes(bytes[20..28].try_into().ok()?);
    let width = u32::from_le_bytes(bytes[28..32].try_into().ok()?);
    let height = u32::from_le_bytes(bytes[32..36].try_into().ok()?);
    let mut background = [0.0f64; 3];
    for (i, slot) in background.iter_mut().enumerate() {
        let bits = u64::from_le_bytes(bytes[36 + i * 8..44 + i * 8].try_into().ok()?);
        *slot = f64::from_bits(bits);
    }
    let builder_version = u32::from_le_bytes(bytes[60..64].try_into().ok()?);
    let last_used_ns = u64::from_le_bytes(bytes[LAST_USED].try_into().ok()?);
    let pixel_len = u64::from_le_bytes(bytes[72..80].try_into().ok()?);
    let pixel_checksum = u64::from_le_bytes(bytes[80..88].try_into().ok()?);
    let f3d_len = u16::from_le_bytes(bytes[88..90].try_into().ok()?) as u64;
    let ext_len = u16::from_le_bytes(bytes[90..92].try_into().ok()?) as u64;
    if header_len != FIXED_HEADER_LEN + f3d_len + ext_len {
        return None;
    }
    if header_len > FIXED_HEADER_LEN + MAX_F3D_VERSION_BYTES as u64 + MAX_EXTENSION_CHARS as u64 {
        return None;
    }
    if (bytes.len() as u64) < header_len {
        return None;
    }
    // Объявленные размеры должны ровно сходиться с длиной файла; пиксели
    // читаются и выделяются только после этой проверки.
    let expected_pixels = u64::from(width).checked_mul(u64::from(height))?.checked_mul(4)?;
    if width == 0 || height == 0 || width > MAX_DIM || height > MAX_DIM {
        return None;
    }
    if pixel_len != expected_pixels || pixel_len > MAX_PIXEL_BYTES {
        return None;
    }
    if header_len.checked_add(pixel_len)? != file_len {
        return None;
    }
    let f3d_start = FIXED_HEADER_LEN as usize;
    let f3d_version = std::str::from_utf8(&bytes[f3d_start..f3d_start + f3d_len as usize]).ok()?;
    let ext_start = f3d_start + f3d_len as usize;
    let extension = std::str::from_utf8(&bytes[ext_start..ext_start + ext_len as usize]).ok()?;
    let key =
        ThumbKey::from_parts(fingerprint, extension, width, height, background, builder_version, f3d_version).ok()?;
    // Нормализация расширения не должна менять записанное значение.
    if key.extension != extension {
        return None;
    }
    Some(Header { key, last_used_ns, pixel_len, pixel_checksum, header_len })
}

/// Готовая миниатюра из кэша: пиксели RGBA, строки сверху вниз.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedThumb {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Итог записи в кэш.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PutOutcome {
    /// Запись сохранена (и кэш после этого вытеснен под предел).
    Stored,
    /// Поколение задания успело устареть до записи: ничего не сохранено.
    StaleGeneration,
    /// Одна запись больше предела кэша: не сохранена.
    ExceedsLimit,
}

/// Объём дискового кэша: число собственных записей и их суммарный размер
/// в байтах (включая повреждённые файлы записей: они занимают место и
/// первыми вытесняются).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CacheStats {
    pub entries: u64,
    pub bytes: u64,
}

/// Одна собственная запись каталога при сканировании.
struct ScannedEntry {
    path: PathBuf,
    name: String,
    file_len: u64,
    /// Момент последнего использования; у повреждённой записи — 0
    /// (вытесняется первой).
    last_used_ns: u64,
}

/// Кэш удаляет и помечает лишь собственные файлы. В частности, путь к
/// кэшу нельзя направить на другую папку через ссылку или junction.
fn check_location(path: &Path, dir: bool) -> Result<bool, Error> {
    match std::fs::symlink_metadata(path) {
        Ok(m) if !link(&m) && (if dir { m.is_dir() } else { m.is_file() }) => Ok(true),
        Ok(_) => Err(Error::InvalidPath),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

/// Дисковый кэш миниатюр в `<профиль>/thumbs/`.
///
/// Запись — один файл `t<хэш ключа>.bin` (см. формат в начале модуля).
/// Чтение проверяет заголовок, полный ключ и контрольную сумму пикселей
/// до выдачи; повреждённая запись удаляется и считается промахом.
/// Запись пишется атомарно ([`atomic_file::write_cache`]) только после
/// проверки callback'а поколения, затем суммарный объём вытесняется
/// под предел по давности последнего использования. Чужие файлы в
/// каталоге не трогаются и не учитываются.
#[derive(Debug, Clone)]
pub struct ThumbCache {
    dir: PathBuf,
    limit_bytes: u64,
    writers: Arc<std::sync::Mutex<()>>,
}

impl ThumbCache {
    /// Кэш с пределом [`DEFAULT_CACHE_LIMIT_BYTES`] в `<профиль>/thumbs/`.
    pub fn new(profile_dir: impl Into<PathBuf>) -> Self {
        Self::with_limit(profile_dir, DEFAULT_CACHE_LIMIT_BYTES)
    }

    /// Кэш с заданным пределом в байтах (для тестов — малые значения).
    pub fn with_limit(profile_dir: impl Into<PathBuf>, limit_bytes: u64) -> Self {
        Self { dir: profile_dir.into().join(CACHE_DIR_NAME), limit_bytes, writers: Default::default() }
    }

    /// Каталог кэша.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Предел суммарного объёма кэша в байтах.
    pub fn limit_bytes(&self) -> u64 {
        self.limit_bytes
    }

    fn entry_path(&self, key: &ThumbKey) -> PathBuf {
        self.dir.join(key.file_name())
    }

    /// Файл блокировки операций записи и очистки кэша.
    fn lock_path(&self) -> PathBuf {
        self.dir.join("cache.lock")
    }

    fn ready(&self) -> Result<bool, Error> {
        let profile = self.dir.parent().ok_or(Error::InvalidPath)?;
        if !check_location(profile, true)? || !check_location(&self.dir, true)? {
            return Ok(false);
        }
        check_location(&self.lock_path(), false)?;
        Ok(true)
    }

    /// Забрать миниатюру по ключу. Отсутствующий каталог или запись —
    /// `Ok(None)` (ничего не создаётся). Повреждённая запись или несовпадение
    /// ключа тоже даёт `Ok(None)`. Успешное чтение
    /// обновляет момент последнего использования записи (лучшая попытка:
    /// сбой обновления чтение не ломает).
    pub fn get(&self, key: &ThumbKey) -> Result<Option<CachedThumb>, Error> {
        let path = self.entry_path(key);
        if !self.ready()? || !check_location(&path, false)? {
            return Ok(None);
        }
        let mut file = match open_entry(&path, false) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(Error::Io(e)),
        };
        let file_len = file.metadata()?.len();
        let discard = |path: &Path| {
            // Между чтением и блокировкой другой процесс мог опубликовать
            // исправленную запись. Проверяем её заново под замком.
            if let Ok(_lock) = atomic_file::acquire_exclusive_lock(&self.lock_path(), Duration::ZERO)
                && let Ok(mut candidate) = open_entry(path, false)
                && matches!(read_entry(&mut candidate, key), Ok(None))
            {
                let _ = std::fs::remove_file(path);
            }
            Ok(None)
        };
        let Some((header, rgba)) = read_entry(&mut file, key)? else { return discard(&path) };
        let thumb = CachedThumb { width: key.width, height: key.height, rgba };
        self.touch(&path, file_len, &header);
        Ok(Some(thumb))
    }

    /// Обновить момент последнего использования короткой записью в заголовок.
    /// Поле не входит в контрольную сумму, а порча его при сбое даёт лишь
    /// неверный порядок вытеснения, поэтому ошибка игнорируется.
    fn touch(&self, path: &Path, len: u64, expected: &Header) {
        let Ok(mut file) = open_entry(path, true) else { return };
        let Ok(Some(header)) = header_from(&mut file, len) else { return };
        if header.key != expected.key || header.pixel_checksum != expected.pixel_checksum {
            return;
        }
        if file.seek(SeekFrom::Start(LAST_USED.start as u64)).is_err() {
            return;
        }
        let _ = file.write_all(&access_stamp(SystemTime::now()).to_le_bytes());
    }

    /// Сохранить миниатюру по ключу.
    ///
    /// `is_current` проверяется перед записью: ложный результат означает,
    /// что задание устарело (сменилась папка, фон или поколение), и запись
    /// не выполняется ([`PutOutcome::StaleGeneration`]). Пиксели обязаны
    /// соответствовать размеру ключа ([`Error::InvalidPixels`]); запись
    /// крупнее предела не сохраняется ([`PutOutcome::ExceedsLimit`]).
    /// После успешной записи кэш вытесняется под предел.
    pub fn put(&self, key: &ThumbKey, rgba: &[u8], is_current: &dyn Fn() -> bool) -> Result<PutOutcome, Error> {
        let expected = (key.width as u64)
            .checked_mul(key.height as u64)
            .and_then(|n| n.checked_mul(4))
            .ok_or(Error::InvalidPixels)?;
        if rgba.len() as u64 != expected {
            return Err(Error::InvalidPixels);
        }
        if !is_current() {
            return Ok(PutOutcome::StaleGeneration);
        }
        let mut bytes = build_entry(key, rgba);
        if bytes.len() as u64 > self.limit_bytes {
            return Ok(PutOutcome::ExceedsLimit);
        }
        let _writer = self.writers.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if !self.ready()? {
            std::fs::create_dir_all(&self.dir)?;
            self.ready()?;
        }
        let _guard = atomic_file::acquire_exclusive_lock(&self.lock_path(), LOCK_TIMEOUT)
            .map_err(|e| if e.kind() == io::ErrorKind::WouldBlock { Error::Conflict } else { Error::Io(e) })?;
        // Поколение могло смениться, пока ждали блокировку.
        if !is_current() {
            return Ok(PutOutcome::StaleGeneration);
        }
        let target = self.entry_path(key);
        check_location(&target, false)?;
        bytes[LAST_USED].copy_from_slice(&access_stamp(SystemTime::now()).to_le_bytes());
        if !atomic_file::write_cache(&target, &bytes, is_current)? {
            return Ok(PutOutcome::StaleGeneration);
        }
        self.evict_locked(Some(&key.file_name()))?;
        Ok(PutOutcome::Stored)
    }

    /// Объём кэша: собственные записи и их суммарный размер.
    /// Отсутствующий каталог — нулевая статистика, ничего не создаётся.
    pub fn stats(&self) -> Result<CacheStats, Error> {
        let mut stats = CacheStats::default();
        for entry in self.scan()? {
            stats.entries += 1;
            stats.bytes = stats.bytes.saturating_add(entry.file_len);
        }
        Ok(stats)
    }

    /// Вытеснить записи под предел (вызывается из `put`; открыто для
    /// восстановления после ручных правок каталога).
    pub fn trim(&self) -> Result<CacheStats, Error> {
        let _writer = self.writers.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if !self.ready()? {
            return Ok(CacheStats::default());
        }
        std::fs::create_dir_all(&self.dir)?;
        let _guard = atomic_file::acquire_exclusive_lock(&self.lock_path(), LOCK_TIMEOUT)
            .map_err(|e| if e.kind() == io::ErrorKind::WouldBlock { Error::Conflict } else { Error::Io(e) })?;
        self.evict_locked(None)?;
        self.stats()
    }

    /// Вытеснение под предел: сначала повреждённые (момент 0), затем давно
    /// не использованные. Только что записанная запись (`keep`) в этом
    /// вызове не вытесняется. Читаем заголовки только при превышении лимита.
    fn evict_locked(&self, keep: Option<&str>) -> Result<(), Error> {
        let mut entries = self.scan()?;
        let mut total = entries.iter().fold(0u64, |n, e| n.saturating_add(e.file_len));
        if total <= self.limit_bytes {
            return Ok(());
        }
        for entry in &mut entries {
            entry.last_used_ns = read_header(&entry.path, entry.file_len).map_or(0, |h| h.last_used_ns);
        }
        entries.sort_by(|a, b| a.last_used_ns.cmp(&b.last_used_ns).then_with(|| a.name.cmp(&b.name)));
        for entry in &entries {
            if total <= self.limit_bytes {
                break;
            }
            if Some(entry.name.as_str()) == keep {
                continue;
            }
            if std::fs::remove_file(&entry.path).is_ok() {
                total = total.saturating_sub(entry.file_len);
            }
        }
        if total > self.limit_bytes {
            return Err(Error::LimitExceeded);
        }
        Ok(())
    }

    /// Очистить кэш: удалить только собственные записи и собственные
    /// временные файлы прерванных записей. Чужие файлы, каталоги,
    /// избранное и закладки не затрагиваются. Возвращает объём удалённого
    /// в байтах. Отсутствующий каталог — `Ok(0)`.
    pub fn clear(&self) -> Result<u64, Error> {
        if !self.ready()? {
            return Ok(0);
        }
        let _writer = self.writers.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let _guard = atomic_file::acquire_exclusive_lock(&self.lock_path(), LOCK_TIMEOUT)
            .map_err(|e| if e.kind() == io::ErrorKind::WouldBlock { Error::Conflict } else { Error::Io(e) })?;
        let mut removed: u64 = 0;
        for entry in self.scan()? {
            let len = entry.file_len;
            std::fs::remove_file(&entry.path)?;
            removed = removed.saturating_add(len);
        }
        // Временные файлы атомарной записи собственных записей.
        for entry in std::fs::read_dir(&self.dir)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if !is_temp_name(&name) {
                continue;
            }
            let meta = entry.metadata()?;
            if !meta.is_file() || link(&meta) {
                continue;
            }
            std::fs::remove_file(entry.path())?;
            removed = removed.saturating_add(meta.len());
        }
        Ok(removed)
    }

    /// Собственные записи каталога: обычные файлы с именем записи.
    /// Ссылки и каталоги пропускаются; повреждённые записи попадают
    /// в список с моментом 0.
    fn scan(&self) -> Result<Vec<ScannedEntry>, Error> {
        if !self.ready()? {
            return Ok(Vec::new());
        }
        let list = match std::fs::read_dir(&self.dir) {
            Ok(l) => l,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(Error::Io(e)),
        };
        let mut out = Vec::new();
        for entry in list {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if !is_entry_name(&name) {
                continue;
            }
            let meta = match entry.metadata() {
                Ok(m) => m,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e.into()),
            };
            if !meta.is_file() || link(&meta) {
                continue;
            }
            let path = entry.path();
            let file_len = meta.len();
            out.push(ScannedEntry { path, name, file_len, last_used_ns: 0 });
        }
        Ok(out)
    }
}

fn is_temp_name(name: &str) -> bool {
    let Some((entry, suffix)) = name.strip_prefix('.').and_then(|s| s.split_once(".tmp-")) else { return false };
    let mut parts = suffix.split('-');
    is_entry_name(entry)
        && (0..3).all(|_| parts.next().is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())))
        && parts.next().is_none()
}

/// Имя собственной записи: `t` + 16 шестнадцатеричных цифр + `.bin`.
fn is_entry_name(name: &str) -> bool {
    let Some(hex) = name.strip_prefix('t').and_then(|n| n.strip_suffix(".bin")) else {
        return false;
    };
    hex.len() == 16 && hex.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Прочитать только начало записи и разобрать заголовок (для сканирования
/// пиксели не нужны). `None` — файл не является целой записью.
fn read_header(path: &Path, file_len: u64) -> Option<Header> {
    header_from(&mut open_entry(path, false).ok()?, file_len).ok()?
}

fn header_from(file: &mut File, file_len: u64) -> io::Result<Option<Header>> {
    if file_len < FIXED_HEADER_LEN {
        return Ok(None);
    }
    let mut bytes = [0u8; FIXED_HEADER_LEN as usize + MAX_F3D_VERSION_BYTES + MAX_EXTENSION_CHARS];
    let n = file_len.min(bytes.len() as u64) as usize;
    file.read_exact(&mut bytes[..n])?;
    Ok(parse_header(&bytes[..n], file_len))
}

fn read_entry(file: &mut File, key: &ThumbKey) -> io::Result<Option<(Header, Vec<u8>)>> {
    let len = file.metadata()?.len();
    let Some(header) = header_from(file, len)? else {
        return Ok(None);
    };
    if header.key != *key {
        return Ok(None);
    }
    file.seek(SeekFrom::Start(header.header_len))?;
    let mut pixels = vec![0; header.pixel_len as usize];
    file.read_exact(&mut pixels)?;
    if file.metadata()?.len() != len || checksum(&pixels) != header.pixel_checksum {
        return Ok(None);
    }
    Ok(Some((header, pixels)))
}

// ---------------------------------------------------------------------
// Избранное
// ---------------------------------------------------------------------

/// Избранное: уникальный список путей файлов из разных папок в
/// `<профиль>/favorites.json`. Не зависит от закладок с ракурсами и от
/// существования самих файлов: запись пропавшего ресурса остаётся в
/// списке и снова доступна после восстановления файла.
#[derive(Debug, Clone)]
pub struct Favorites {
    dir: PathBuf,
    writers: Arc<std::sync::Mutex<()>>,
}

impl Favorites {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into(), writers: Default::default() }
    }

    /// Все избранные пути в порядке добавления. Отсутствующий каталог
    /// или файл — пустой список, ничего не создаётся.
    pub fn list(&self) -> Result<Vec<PathBuf>, Error> {
        self.read_document()
    }

    /// Есть ли путь в избранном (по точному совпадению записанного пути).
    pub fn contains(&self, path: &Path) -> Result<bool, Error> {
        Ok(self.read_document()?.iter().any(|p| p == path))
    }

    /// Добавить путь. `Ok(true)` — добавлен; `Ok(false)` — уже был
    /// (дубль не создаётся и файл не переписывается). Существование
    /// файла не проверяется.
    pub fn add(&self, path: &Path) -> Result<bool, Error> {
        let path = clean_path(path)?;
        self.mutate(|doc| {
            if doc.iter().any(|p| p == &path) {
                return Ok(false);
            }
            if doc.len() >= MAX_FAVORITES {
                return Err(Error::LimitExceeded);
            }
            doc.push(path);
            Ok(true)
        })
    }

    /// Убрать путь. `Ok(true)` — был и убран; `Ok(false)` — не было.
    /// Удаление последней записи даёт пустой список, файл остаётся
    /// валидным.
    pub fn remove(&self, path: &Path) -> Result<bool, Error> {
        let path = clean_path(path)?;
        self.mutate(|doc| {
            let Some(pos) = doc.iter().position(|p| p == &path) else {
                return Ok(false);
            };
            doc.remove(pos);
            Ok(true)
        })
    }

    fn file_path(&self) -> PathBuf {
        self.dir.join(FAVORITES_FILE)
    }

    /// Изменение под эксклюзивной блокировкой: свежий файл, правка,
    /// атомарная запись. Отказ правки файл не трогает; конкурирующие
    /// экземпляры и процессы не теряют чужих правок.
    /// Правка под блокировкой. Возвращаемое замыканием `Ok(changed)`:
    /// файл переписывается только при реальном изменении (дубль при
    /// добавлении и отсутствие при удалении файл не трогают).
    fn mutate(&self, apply: impl FnOnce(&mut Vec<PathBuf>) -> Result<bool, Error>) -> Result<bool, Error> {
        let _writer = self.writers.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        std::fs::create_dir_all(&self.dir)?;
        let target = self.file_path();
        let _guard = atomic_file::acquire_exclusive_lock(&atomic_file::lock_path_for(&target), LOCK_TIMEOUT)
            .map_err(|e| if e.kind() == io::ErrorKind::WouldBlock { Error::Conflict } else { Error::Io(e) })?;
        let mut doc = self.read_document()?;
        let changed = apply(&mut doc)?;
        if !changed {
            return Ok(false);
        }
        let bytes = serialize_document(&doc)?;
        if bytes.len() as u64 > MAX_FILE_BYTES {
            return Err(Error::LimitExceeded);
        }
        atomic_file::write_atomic(&target, &bytes)?;
        Ok(true)
    }

    fn read_document(&self) -> Result<Vec<PathBuf>, Error> {
        let target = self.file_path();
        let mut file = match open_entry(&target, false) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(Error::Io(e)),
        };
        if file.metadata().map(|m| m.len() > MAX_FILE_BYTES).unwrap_or(false) {
            return Err(Error::Corrupt);
        }
        let mut bytes = Vec::new();
        Read::by_ref(&mut file).take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_FILE_BYTES {
            return Err(Error::Corrupt);
        }
        parse_document(&bytes)
    }
}

fn clean_path(path: &Path) -> Result<PathBuf, Error> {
    let Some(s) = path.to_str() else { return Err(Error::InvalidPath) };
    if !crate::resources::local_path(path) || s.chars().count() > MAX_PATH_CHARS || s.contains('\0') {
        return Err(Error::InvalidPath);
    }
    Ok(path.to_path_buf())
}

fn parse_document(bytes: &[u8]) -> Result<Vec<PathBuf>, Error> {
    let root: Value = serde_json::from_slice(bytes).map_err(|_| Error::Corrupt)?;
    let root = root.as_object().ok_or(Error::Corrupt)?;
    let version = root.get("version").and_then(Value::as_u64).ok_or(Error::Corrupt)?;
    if version != FAVORITES_VERSION {
        return Err(Error::UnsupportedVersion { found: version });
    }
    let entries = root.get("favorites").and_then(Value::as_array).ok_or(Error::Corrupt)?;
    if entries.len() > MAX_FAVORITES {
        return Err(Error::Corrupt);
    }
    let mut out = Vec::with_capacity(entries.len());
    let mut seen = HashSet::with_capacity(entries.len());
    for entry in entries {
        let text = entry.as_str().ok_or(Error::Corrupt)?;
        let path = clean_path(Path::new(text))?;
        if !seen.insert(path.clone()) {
            return Err(Error::Corrupt);
        }
        out.push(path);
    }
    Ok(out)
}

fn serialize_document(paths: &[PathBuf]) -> Result<Vec<u8>, Error> {
    let mut items = Vec::with_capacity(paths.len());
    for path in paths {
        let text = path.to_str().ok_or(Error::InvalidPath)?;
        items.push(Value::String(text.to_owned()));
    }
    let mut root = Map::new();
    root.insert("version".to_owned(), Value::from(FAVORITES_VERSION));
    root.insert("favorites".to_owned(), Value::Array(items));
    let mut text = serde_json::to_string_pretty(&Value::Object(root)).map_err(|_| Error::Corrupt)?;
    text.push('\n');
    Ok(text.into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

    /// Временный каталог теста под системным TEMP; убирается при завершении.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
            let path = std::env::temp_dir().join(format!(
                "faska-library-test-{tag}-{}-{}-{nanos}",
                std::process::id(),
                SEQ.fetch_add(1, AtomicOrdering::Relaxed)
            ));
            std::fs::create_dir_all(&path).unwrap();
            TempDir(path)
        }
        fn path(&self) -> &Path {
            &self.0
        }
        fn profile(&self) -> PathBuf {
            self.0.join("Faska")
        }
        fn cache(&self) -> ThumbCache {
            ThumbCache::new(self.profile())
        }
        fn favorites(&self) -> Favorites {
            Favorites::new(self.profile())
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn key(fingerprint: u64) -> ThumbKey {
        ThumbKey::from_parts(fingerprint, "glb", 4, 4, [0.1, 0.2, 0.3], BUILDER_VERSION, "3.5").unwrap()
    }

    fn pixels(width: u32, height: u32, seed: u8) -> Vec<u8> {
        (0..width * height * 4).map(|i| seed.wrapping_add(i as u8)).collect()
    }

    fn png_1x1() -> Vec<u8> {
        use base64::Engine as _;
        base64::engine::general_purpose::STANDARD
            .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8Xw9AAwMCAO+ip1sAAAAASUVORK5CYII=")
            .unwrap()
    }

    #[test]
    fn cache_roundtrip_survives_restart() {
        let tmp = TempDir::new("roundtrip");
        let k = key(42);
        let data = pixels(4, 4, 7);
        assert_eq!(tmp.cache().put(&k, &data, &|| true).unwrap(), PutOutcome::Stored);

        // «Перезапуск»: новый экземпляр на тот же каталог.
        let got = tmp.cache().get(&k).unwrap().expect("запись есть");
        assert_eq!((got.width, got.height), (4, 4));
        assert_eq!(got.rgba, data);
        let stats = tmp.cache().stats().unwrap();
        assert_eq!(stats.entries, 1);
        assert!(stats.bytes > data.len() as u64, "учёт включает заголовок");
        assert!(tmp.cache().entry_path(&k).exists());
    }

    #[test]
    fn cache_get_missing_creates_nothing() {
        let tmp = TempDir::new("missing");
        assert_eq!(tmp.cache().get(&key(1)).unwrap(), None);
        assert_eq!(tmp.cache().stats().unwrap(), CacheStats::default());
        assert!(!tmp.cache().dir().exists(), "чтение не должно создавать каталог");
    }

    #[test]
    fn key_changes_with_every_field() {
        let base = key(10);
        let variants = [
            // Другой отпечаток: изменилась модель или её карта.
            ThumbKey::from_parts(11, "glb", 4, 4, [0.1, 0.2, 0.3], BUILDER_VERSION, "3.5").unwrap(),
            // Другой фон.
            ThumbKey::from_parts(10, "glb", 4, 4, [0.1, 0.2, 0.4], BUILDER_VERSION, "3.5").unwrap(),
            // Другой размер кадра.
            ThumbKey::from_parts(10, "glb", 8, 4, [0.1, 0.2, 0.3], BUILDER_VERSION, "3.5").unwrap(),
            // Другое расширение.
            ThumbKey::from_parts(10, "obj", 4, 4, [0.1, 0.2, 0.3], BUILDER_VERSION, "3.5").unwrap(),
            // Другая версия построителя.
            ThumbKey::from_parts(10, "glb", 4, 4, [0.1, 0.2, 0.3], BUILDER_VERSION + 1, "3.5").unwrap(),
            // Другая версия F3D.
            ThumbKey::from_parts(10, "glb", 4, 4, [0.1, 0.2, 0.3], BUILDER_VERSION, "3.6").unwrap(),
        ];
        let tmp = TempDir::new("keyfields");
        let data = pixels(4, 4, 1);
        tmp.cache().put(&base, &data, &|| true).unwrap();
        for v in &variants {
            assert_ne!(v.file_name(), base.file_name());
            assert_eq!(tmp.cache().get(v).unwrap(), None, "старая запись не выдаётся под новым ключом: {v:?}");
        }
        assert!(tmp.cache().get(&base).unwrap().is_some(), "исходная запись цела");
        // Расширение нормализуется: точка и регистр не меняют ключ.
        let dotted = ThumbKey::from_parts(10, ".GLB", 4, 4, [0.1, 0.2, 0.3], BUILDER_VERSION, "3.5").unwrap();
        assert_eq!(dotted, base);
    }

    #[test]
    fn snapshot_fingerprint_tracks_shared_texture_change() {
        use std::io::Write as _;
        let tmp = TempDir::new("snapshot");
        let root = tmp.path().join("models");
        // Три папки с моделью, ссылающейся на общую по смыслу карту tex.png.
        let prepare_model = |name: &str, tex_byte: u8| {
            let dir = root.join(name);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("data.bin"), [1, 2, 3, 4]).unwrap();
            let mut png = png_1x1();
            png.push(tex_byte);
            std::fs::write(dir.join("tex.png"), &png).unwrap();
            std::fs::write(
                dir.join("model.gltf"),
                r#"{"asset":{"version":"2.0"},"buffers":[{"uri":"data.bin","byteLength":4}],"images":[{"uri":"tex.png"}]}"#,
            )
            .unwrap();
            crate::resources::prepare(&dir.join("model.gltf")).unwrap_or_else(|e| panic!("{e}"))
        };
        let snap_a = prepare_model("a", 10);
        let snap_b = prepare_model("b", 20);
        let snap_c = prepare_model("c", 30);
        let key_of = |s: &Snapshot| ThumbKey::for_snapshot(s, 4, 4, [0.0, 0.0, 0.0], BUILDER_VERSION, "3.5").unwrap();
        let (ka, kb, kc) = (key_of(&snap_a), key_of(&snap_b), key_of(&snap_c));
        assert_eq!(ka.extension(), "gltf");
        let data = pixels(4, 4, 3);
        let cache = tmp.cache();
        for k in [&ka, &kb, &kc] {
            cache.put(k, &data, &|| true).unwrap();
        }
        // У моделей A и B «экспортёр» меняет только карту.
        let _ = std::io::stdout().flush();
        let snap_a2 = prepare_model("a", 99);
        let snap_b2 = prepare_model("b", 98);
        let snap_c2 = prepare_model("c", 30);
        assert_ne!(key_of(&snap_a2).fingerprint(), ka.fingerprint());
        assert_ne!(key_of(&snap_b2).fingerprint(), kb.fingerprint());
        assert_eq!(key_of(&snap_c2), kc, "неизменная модель сохраняет ключ");
        assert_eq!(cache.get(&key_of(&snap_a2)).unwrap(), None);
        assert_eq!(cache.get(&key_of(&snap_b2)).unwrap(), None);
        assert!(cache.get(&kc).unwrap().is_some(), "третья миниатюра берётся из кэша");
    }

    #[test]
    fn corrupt_entries_are_misses_and_get_deleted() {
        let tmp = TempDir::new("corrupt");
        let cache = tmp.cache();
        let k = key(5);
        let data = pixels(4, 4, 9);
        cache.put(&k, &data, &|| true).unwrap();
        let path = cache.entry_path(&k);
        let good = std::fs::read(&path).unwrap();

        // Обрезанный файл.
        std::fs::write(&path, &good[..good.len() / 2]).unwrap();
        assert_eq!(cache.get(&k).unwrap(), None);
        assert!(!path.exists(), "повреждённая запись удаляется");
        cache.put(&k, &data, &|| true).unwrap();

        // Испорченный пиксель: контрольная сумма не сходится.
        let mut bad = std::fs::read(&path).unwrap();
        let last = bad.len() - 1;
        bad[last] ^= 0xff;
        std::fs::write(&path, &bad).unwrap();
        assert_eq!(cache.get(&k).unwrap(), None);
        assert!(!path.exists());

        // Заголовок обещает огромный кадр при малом файле: отказать без
        // выделения памяти под обещанное.
        cache.put(&k, &data, &|| true).unwrap();
        let mut bad = std::fs::read(&path).unwrap();
        bad[28..32].copy_from_slice(&u32::MAX.to_le_bytes());
        std::fs::write(&path, &bad).unwrap();
        assert_eq!(cache.get(&k).unwrap(), None);
        assert!(!path.exists());

        // После повреждений запись снова строится и читается.
        cache.put(&k, &data, &|| true).unwrap();
        assert_eq!(cache.get(&k).unwrap().unwrap().rgba, data);
    }

    #[test]
    fn stale_generation_and_oversize_are_not_stored() {
        let tmp = TempDir::new("stale");
        let cache = tmp.cache();
        let k = key(6);
        let data = pixels(4, 4, 1);
        assert_eq!(cache.put(&k, &data, &|| false).unwrap(), PutOutcome::StaleGeneration);
        assert_eq!(cache.stats().unwrap(), CacheStats::default());
        assert!(!cache.entry_path(&k).exists());

        let tiny = ThumbCache::with_limit(tmp.profile(), 16);
        assert_eq!(tiny.put(&k, &data, &|| true).unwrap(), PutOutcome::ExceedsLimit);
        assert_eq!(tiny.stats().unwrap(), CacheStats::default());
    }

    #[test]
    fn invalid_keys_and_pixels_are_rejected() {
        assert!(matches!(ThumbKey::from_parts(1, "glb", 0, 4, [0.0; 3], 1, "3.5"), Err(Error::InvalidKey)));
        assert!(matches!(ThumbKey::from_parts(1, "glb", 4, 4, [f64::NAN, 0.0, 0.0], 1, "3.5"), Err(Error::InvalidKey)));
        assert!(matches!(ThumbKey::from_parts(1, "glb", 4, 4, [0.0; 3], 1, ""), Err(Error::InvalidKey)));
        assert!(matches!(ThumbKey::from_parts(1, "g lb!", 4, 4, [0.0; 3], 1, "3.5"), Err(Error::InvalidKey)));

        let tmp = TempDir::new("invalidpixels");
        // Ключ 4x4, пикселей на 2x2.
        assert!(matches!(tmp.cache().put(&key(3), &pixels(2, 2, 0), &|| true), Err(Error::InvalidPixels)));
        assert_eq!(tmp.cache().stats().unwrap(), CacheStats::default());
    }

    #[test]
    fn put_overwrites_same_key() {
        let tmp = TempDir::new("overwrite");
        let k = key(8);
        tmp.cache().put(&k, &pixels(4, 4, 1), &|| true).unwrap();
        tmp.cache().put(&k, &pixels(4, 4, 2), &|| true).unwrap();
        assert_eq!(tmp.cache().stats().unwrap().entries, 1);
        assert_eq!(tmp.cache().get(&k).unwrap().unwrap().rgba, pixels(4, 4, 2));
    }

    #[test]
    fn eviction_uses_least_recently_used_first() {
        let tmp = TempDir::new("evict");
        let unlimited = tmp.cache();
        let (a, b, c) = (key(101), key(102), key(103));
        let data = pixels(4, 4, 4);
        unlimited.put(&a, &data, &|| true).unwrap();
        unlimited.put(&b, &data, &|| true).unwrap();
        let one = unlimited.stats().unwrap().bytes / 2;
        assert!(one > 0);
        let limited = ThumbCache::with_limit(tmp.profile(), one * 2);
        let stamp = |k| read_header(&limited.entry_path(k), one).unwrap().last_used_ns;
        assert!(stamp(&a) < stamp(&b));
        // Использование A делает B самым давним.
        assert!(limited.get(&a).unwrap().is_some());
        assert!(stamp(&b) < stamp(&a));
        limited.put(&c, &data, &|| true).unwrap();
        assert!(stamp(&a) < stamp(&c));
        assert!(limited.get(&a).unwrap().is_some(), "недавняя запись сохранена");
        assert_eq!(limited.get(&b).unwrap(), None, "давняя запись вытеснена");
        assert!(limited.get(&c).unwrap().is_some(), "новая запись сохранена");
        assert!(limited.stats().unwrap().bytes <= one * 2);
    }

    #[test]
    fn eviction_preserves_access_order_when_clock_stalls_or_rewinds() {
        let tmp = TempDir::new("evict-clock");
        let cache = tmp.cache();
        std::fs::create_dir_all(cache.dir()).unwrap();
        let (a, b, c) = (key(101), key(102), key(103));
        let data = pixels(4, 4, 4);
        let tick = UNIX_EPOCH + Duration::from_millis(1001);
        let earlier = tick - Duration::from_millis(1);
        // Запись B и чтение A в один такт. При равенстве меток сортировка
        // по имени ошибочно вытеснила бы A. Затем часы переводятся назад.
        assert!(a.file_name() < b.file_name());
        for (key, time) in [(&a, earlier), (&b, tick), (&a, tick), (&c, earlier)] {
            let mut entry = build_entry(key, &data);
            entry[LAST_USED].copy_from_slice(&access_stamp(time).to_le_bytes());
            std::fs::write(cache.entry_path(key), entry).unwrap();
        }
        let one = cache.stats().unwrap().bytes / 3;
        let limited = ThumbCache::with_limit(tmp.profile(), one * 2);
        assert_eq!(limited.trim().unwrap(), CacheStats { entries: 2, bytes: one * 2 });
        assert!(!limited.entry_path(&b).exists());
        assert_eq!(limited.get(&a).unwrap().unwrap().rgba, data);
        assert_eq!(limited.get(&c).unwrap().unwrap().rgba, data);
    }

    #[test]
    fn parallel_puts_all_survive() {
        let tmp = TempDir::new("parallel");
        let cache = Arc::new(tmp.cache());
        let mut handles = Vec::new();
        for t in 0..8u64 {
            let cache = Arc::clone(&cache);
            handles.push(std::thread::spawn(move || {
                for i in 0..5u64 {
                    let k = key(1000 + t * 10 + i);
                    cache.put(&k, &pixels(4, 4, (t * 5 + i) as u8), &|| true).unwrap();
                }
            }));
        }
        for h in handles {
            h.join().unwrap();
        }
        assert_eq!(tmp.cache().stats().unwrap().entries, 40);
        for t in 0..8u64 {
            let k = key(1000 + t * 10);
            assert_eq!(tmp.cache().get(&k).unwrap().unwrap().rgba, pixels(4, 4, (t * 5) as u8));
        }
        // Параллельная запись одного и того же ключа: итог — одна из версий, целая.
        let cache = Arc::new(tmp.cache());
        let k = Arc::new(key(777));
        let mut handles = Vec::new();
        for seed in 1..=4u8 {
            let (cache, k) = (Arc::clone(&cache), Arc::clone(&k));
            handles.push(std::thread::spawn(move || {
                let _ = cache.put(&k, &pixels(4, 4, seed), &|| true);
            }));
        }
        for h in handles {
            h.join().unwrap();
        }
        let got = tmp.cache().get(&k).unwrap().expect("запись цела после параллельной записи");
        assert!((1..=4u8).any(|s| got.rgba == pixels(4, 4, s)), "значение — одна из записанных версий");
    }

    #[test]
    fn clear_removes_only_cache_entries() {
        let tmp = TempDir::new("clear");
        let cache = tmp.cache();
        cache.put(&key(21), &pixels(4, 4, 1), &|| true).unwrap();
        cache.put(&key(22), &pixels(4, 4, 2), &|| true).unwrap();
        // Чужие файлы в каталоге кэша и рядом с ним.
        std::fs::write(cache.dir().join("keep.txt"), b"foreign").unwrap();
        let unrelated = cache.dir().join(".test.tmp-1-2-3");
        let unfinished = cache.dir().join(format!(".{}.tmp-123-0-456", key(30).file_name()));
        std::fs::write(&unrelated, b"foreign").unwrap();
        std::fs::write(&unfinished, b"unfinished").unwrap();
        std::fs::create_dir_all(cache.dir().join(key(23).file_name())).unwrap();
        let model = tmp.path().join("модель.glb");
        tmp.favorites().add(&model).unwrap();
        let sentinel = tmp.profile().join("bookmarks.json");
        std::fs::create_dir_all(tmp.profile()).unwrap();
        std::fs::write(&sentinel, b"{\"version\":1}").unwrap();

        let removed = cache.clear().unwrap();
        assert!(removed > 0);
        assert_eq!(cache.stats().unwrap(), CacheStats::default());
        assert_eq!(std::fs::read(cache.dir().join("keep.txt")).unwrap(), b"foreign".to_vec());
        assert!(unrelated.is_file() && !unfinished.exists());
        assert!(cache.dir().join(key(23).file_name()).is_dir(), "каталог с именем записи не тронут");
        assert_eq!(tmp.favorites().list().unwrap(), vec![model], "избранное сохранено");
        assert_eq!(std::fs::read(&sentinel).unwrap(), b"{\"version\":1}", "закладки не тронуты");
        // Повторная очистка пустого каталога — ноль и без ошибки.
        assert_eq!(cache.clear().unwrap(), 0);
    }

    #[test]
    fn cache_refuses_redirects_and_interrupted_write() {
        let tmp = TempDir::new("links");
        let cache = tmp.cache();
        let k = key(2);
        let pixels = pixels(4, 4, 4);
        let original = tmp.path().join("original");
        let bytes = build_entry(&k, &pixels);
        std::fs::write(&original, &bytes).unwrap();
        std::fs::create_dir_all(cache.dir()).unwrap();
        let file = cache.entry_path(&k);
        std::fs::hard_link(&original, &file).unwrap();
        assert!(cache.get(&k).is_err());
        assert_eq!(std::fs::read(&original).unwrap(), bytes);
        std::fs::remove_file(&file).unwrap();
        let steps = std::cell::Cell::new(0);
        assert_eq!(
            cache
                .put(&k, &pixels, &|| {
                    steps.set(steps.get() + 1);
                    steps.get() <= 2
                })
                .unwrap(),
            PutOutcome::StaleGeneration
        );
        assert!(!file.exists());
        assert_eq!(cache.clear().unwrap(), 0);
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&original, &file).unwrap();
            assert!(cache.get(&k).is_err());
            assert!(cache.put(&k, &pixels, &|| true).is_err());
            assert_eq!(cache.clear().unwrap(), 0);
            assert!(file.is_symlink());
        }
        let bad = ThumbCache::new(&original);
        assert!(bad.put(&k, &pixels, &|| true).is_err());
        assert_eq!(std::fs::read(&original).unwrap(), bytes);
    }

    #[test]
    fn favorites_refuse_linked_document_and_lock_without_changing_the_target() {
        let tmp = TempDir::new("fav-links");
        let fav = tmp.favorites();
        let model = tmp.path().join("original.glb");
        let file = fav.file_path();
        let lock = atomic_file::lock_path_for(&file);
        let foreign = tmp.path().join("other.json");
        let bytes = serialize_document(std::slice::from_ref(&model)).unwrap();
        std::fs::create_dir_all(tmp.profile()).unwrap();
        std::fs::write(&foreign, &bytes).unwrap();
        std::fs::hard_link(&foreign, &file).unwrap();
        assert!(fav.list().is_err());
        assert!(fav.remove(&model).is_err());
        assert_eq!(std::fs::read(&file).unwrap(), bytes);
        std::fs::remove_file(&file).unwrap();
        std::fs::remove_file(&lock).unwrap();
        std::fs::hard_link(&foreign, &lock).unwrap();
        assert!(fav.add(&model).is_err());
        assert!(!file.exists());
        std::fs::remove_file(&lock).unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&foreign, &file).unwrap();
            assert!(fav.list().is_err());
            assert!(fav.remove(&model).is_err());
            assert!(file.is_symlink());
            std::fs::remove_file(&file).unwrap();
        }
        assert_eq!(std::fs::read(&foreign).unwrap(), bytes);
        assert!(fav.add(&model).unwrap());
        assert_eq!(fav.list().unwrap(), [model]);
    }

    #[test]
    fn favorites_dedupes_and_keeps_same_names_in_different_folders() {
        let tmp = TempDir::new("fav");
        let fav = tmp.favorites();
        let a = tmp.path().join("папка-а").join("модель.glb");
        let b = tmp.path().join("папка-б").join("модель.glb");
        assert!(fav.add(&a).unwrap());
        assert!(fav.add(&b).unwrap(), "одноимённые модели из разных папок — две записи");
        assert!(!fav.add(&a).unwrap(), "дубль не добавляется");
        // Перезапуск.
        assert_eq!(tmp.favorites().list().unwrap(), vec![a.clone(), b.clone()]);
        assert!(tmp.favorites().contains(&b).unwrap());
        assert!(!tmp.favorites().contains(&tmp.path().join("нет.glb")).unwrap());
    }

    #[test]
    fn favorites_survive_missing_file_and_last_removal() {
        let tmp = TempDir::new("favmissing");
        let model = tmp.path().join("gone.glb");
        std::fs::write(&model, b"x").unwrap();
        tmp.favorites().add(&model).unwrap();
        std::fs::remove_file(&model).unwrap();
        assert_eq!(tmp.favorites().list().unwrap(), vec![model.clone()], "пропавшая запись остаётся");
        std::fs::write(&model, b"y").unwrap();
        assert!(tmp.favorites().contains(&model).unwrap(), "вернувшийся файл снова доступен");

        assert!(tmp.favorites().remove(&model).unwrap());
        assert!(!tmp.favorites().remove(&model).unwrap(), "повторное удаление — не было");
        assert!(tmp.favorites().list().unwrap().is_empty(), "после удаления последней записи список пуст");
        // Файл остаётся валидным и читаемым.
        let raw = std::fs::read_to_string(tmp.profile().join(FAVORITES_FILE)).unwrap();
        assert!(raw.contains("\"version\": 1"), "{raw}");
    }

    #[test]
    fn favorites_instances_merge_and_bad_files_are_preserved() {
        let tmp = TempDir::new("favmerge");
        let a = tmp.path().join("a.glb");
        let b = tmp.path().join("b.glb");
        assert!(tmp.favorites().add(&a).unwrap());
        assert!(tmp.favorites().add(&b).unwrap(), "второй экземпляр не теряет первую правку");
        assert_eq!(tmp.favorites().list().unwrap(), vec![a, b]);

        // Повреждённый файл не затирается.
        let file = tmp.profile().join(FAVORITES_FILE);
        std::fs::write(&file, "это не json").unwrap();
        assert!(matches!(tmp.favorites().list(), Err(Error::Corrupt)));
        assert!(matches!(tmp.favorites().add(&tmp.path().join("c.glb")), Err(Error::Corrupt)));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "это не json");

        // Чужая версия не затирается.
        std::fs::write(&file, "{\"version\":9,\"favorites\":[]}").unwrap();
        assert!(matches!(tmp.favorites().list(), Err(Error::UnsupportedVersion { found: 9 })));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "{\"version\":9,\"favorites\":[]}");

        // Пустой путь отклоняется без создания файла.
        let tmp2 = TempDir::new("favempty");
        assert!(matches!(tmp2.favorites().add(Path::new("")), Err(Error::InvalidPath)));
        assert!(!tmp2.profile().join(FAVORITES_FILE).exists());
    }

    #[test]
    fn favorites_concurrent_instances_all_survive() {
        let tmp = TempDir::new("favconc");
        let barrier = std::sync::Barrier::new(2);
        std::thread::scope(|threads| {
            let (tmp, barrier) = (&tmp, &barrier);
            for label in ["а.glb", "б.glb"] {
                threads.spawn(move || {
                    let fav = tmp.favorites();
                    barrier.wait();
                    fav.add(&tmp.path().join(label)).unwrap();
                });
            }
        });
        assert_eq!(tmp.favorites().list().unwrap().len(), 2);
    }

    #[test]
    fn favorites_write_failure_preserves_previous_file() {
        let tmp = TempDir::new("favfail");
        let model = tmp.path().join("m.glb");
        tmp.favorites().add(&model).unwrap();
        let file = tmp.profile().join(FAVORITES_FILE);
        let before = std::fs::read(&file).unwrap();
        // Блокировка недоступна: путь блокировки занят каталогом.
        let lock = atomic_file::lock_path_for(&file);
        let _ = std::fs::remove_file(&lock);
        std::fs::create_dir_all(&lock).unwrap();
        assert!(matches!(tmp.favorites().add(&tmp.path().join("n.glb")), Err(Error::Io(_))));
        assert_eq!(std::fs::read(&file).unwrap(), before, "прежний файл цел");
        assert_eq!(tmp.favorites().list().unwrap(), vec![model]);
        std::fs::remove_dir_all(&lock).unwrap();
        assert!(tmp.favorites().add(&tmp.path().join("n.glb")).unwrap());
        assert_eq!(tmp.favorites().list().unwrap().len(), 2);
    }
}
