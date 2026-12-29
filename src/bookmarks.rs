//! Закладки ресурсов с ракурсом в локальном профиле.
//!
//! Формат, поведение и ограничения описаны в `docs/architecture/bookmarks.md`.
//! Хранилище не кэширует состояние: каждое изменение заново читает файл под
//! эксклюзивной блокировкой, поэтому конкурирующие экземпляры и процессы
//! не теряют чужие правки. Запись — атомарная замена через временный файл
//! (`bookmarks::atomic_file`, переиспользуется будущим избранным).

#[path = "bookmarks/atomic_file.rs"]
pub(crate) mod atomic_file;

use crate::camera::CamState;
use serde_json::{Map, Value};
use std::collections::HashSet;
use std::fmt;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Текущая версия формата файла закладок.
const FORMAT_VERSION: u64 = 1;
/// Имя файла в каталоге профиля.
const FILE_NAME: &str = "bookmarks.json";
/// Ограничение чтения: файл больше этого объёма считается повреждённым.
const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;
/// Пределы разбора и ввода: защищают от чрезмерных пользовательских данных.
const MAX_BOOKMARKS: usize = 10_000;
const MAX_NAME_CHARS: usize = 512;
const MAX_PATH_CHARS: usize = 4096;
/// Сколько изменение ждёт блокировку другого процесса, прежде чем
/// вернуть [`Error::Conflict`].
const LOCK_TIMEOUT: Duration = Duration::from_secs(5);

/// Одна закладка: файл и сохранённый ракурс.
#[derive(Debug, Clone, PartialEq)]
pub struct Bookmark {
    /// Устойчивый идентификатор, не переиспользуется после удаления.
    pub id: u64,
    /// Имя, обрезанное по краям; пустое недопустимо.
    pub name: String,
    /// Полный путь к ресурсу, как передан вызывающим кодом.
    pub path: PathBuf,
    /// Положение камеры, центр вращения, «верх», угол и проекция.
    pub camera: CamState,
}

/// Ошибки хранилища. Варианты не содержат готовых локализованных строк:
/// интерфейс переводит вариант (и поле `InvalidCamera`) на язык пользователя.
#[derive(Debug)]
pub enum Error {
    /// Имя пустое (после обрезки пробелов), с управляющими символами или длиннее предела.
    InvalidName,
    /// Путь пустой, не представим в UTF-8 или длиннее предела.
    InvalidPath,
    /// Камера непригодна: нечисловое/неконечное значение, угол вне (0, 180),
    /// нулевое расстояние до фокуса или вырожденный базис («верх» параллелен взгляду).
    InvalidCamera { field: &'static str },
    /// Закладки с таким идентификатором нет.
    NotFound { id: u64 },
    /// Файл записан более новой или иной версией формата; его нельзя затирать.
    UnsupportedVersion { found: u64 },
    /// Файл повреждён или не проходит проверки формата.
    Corrupt,
    /// Другое изменение не отпустило блокировку за отведённое время.
    Conflict,
    /// Достигнут предел числа закладок или исчерпаны идентификаторы.
    LimitExceeded,
    /// Сбой файловой операции (каталог, чтение, запись, блокировка).
    Io(io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::InvalidName => write!(f, "invalid bookmark name"),
            Error::InvalidPath => write!(f, "invalid bookmark path"),
            Error::InvalidCamera { field } => write!(f, "invalid camera field: {field}"),
            Error::NotFound { id } => write!(f, "bookmark {id} not found"),
            Error::UnsupportedVersion { found } => write!(f, "unsupported bookmarks file version {found}"),
            Error::Corrupt => write!(f, "bookmarks file is damaged"),
            Error::Conflict => write!(f, "bookmarks file is being changed by another process"),
            Error::LimitExceeded => write!(f, "bookmark limit exceeded"),
            Error::Io(e) => write!(f, "bookmarks file I/O error: {e}"),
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

/// Хранилище закладок в каталоге профиля (`dir` задаёт вызывающий код,
/// например `%LOCALAPPDATA%\Faska`).
#[derive(Debug, Clone)]
pub struct Store {
    dir: PathBuf,
    writers: std::sync::Arc<std::sync::Mutex<()>>,
}

/// Документ файла целиком: записи в порядке сохранения и следующий
/// свободный идентификатор (хранится в файле, чтобы после удаления всех
/// записей идентификаторы не повторялись).
struct Document {
    next_id: u64,
    bookmarks: Vec<Bookmark>,
}

impl Store {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir, writers: Default::default() }
    }

    /// Все закладки в порядке сохранения. Отсутствующий каталог или файл —
    /// пустой список, ничего на диске не создаётся. Существование самих
    /// файлов ресурсов не проверяется.
    pub fn list(&self) -> Result<Vec<Bookmark>, Error> {
        Ok(self.read_document()?.bookmarks)
    }

    /// Сохранить новую закладку. Имя обрезается по краям. Каталог профиля
    /// создаётся при необходимости. Существование `path` не проверяется.
    pub fn add(&self, name: &str, path: &Path, camera: CamState) -> Result<Bookmark, Error> {
        let name = clean_name(name)?;
        let path = clean_path(path)?;
        validate_camera(&camera).map_err(|field| Error::InvalidCamera { field })?;
        self.mutate(|doc| {
            if doc.bookmarks.len() >= MAX_BOOKMARKS {
                return Err(Error::LimitExceeded);
            }
            let id = doc.next_id;
            doc.next_id = id.checked_add(1).ok_or(Error::LimitExceeded)?;
            let bookmark = Bookmark { id, name, path, camera };
            doc.bookmarks.push(bookmark.clone());
            Ok(bookmark)
        })
    }

    /// Переименовать закладку; имя обрезается по краям.
    pub fn rename(&self, id: u64, name: &str) -> Result<(), Error> {
        let name = clean_name(name)?;
        self.mutate(|doc| {
            let bookmark = doc.bookmarks.iter_mut().find(|b| b.id == id).ok_or(Error::NotFound { id })?;
            bookmark.name = name;
            Ok(())
        })
    }

    /// Удалить закладку из локального хранилища; файл ресурса не затрагивается.
    pub fn remove(&self, id: u64) -> Result<(), Error> {
        self.mutate(|doc| {
            let pos = doc.bookmarks.iter().position(|b| b.id == id).ok_or(Error::NotFound { id })?;
            doc.bookmarks.remove(pos);
            Ok(())
        })
    }

    fn file_path(&self) -> PathBuf {
        self.dir.join(FILE_NAME)
    }

    /// Изменение под эксклюзивной блокировкой: свежий файл, правка,
    /// атомарная запись. Ошибка правки (например, `NotFound`) файл не трогает.
    fn mutate<R>(&self, apply: impl FnOnce(&mut Document) -> Result<R, Error>) -> Result<R, Error> {
        // Не расходуем тайм-аут межпроцессной блокировки на очередь своих
        // же операций: сброс файла на занятом диске может занять секунды.
        let _writer = self.writers.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        std::fs::create_dir_all(&self.dir)?;
        let target = self.file_path();
        let _guard = atomic_file::acquire_exclusive_lock(&atomic_file::lock_path_for(&target), LOCK_TIMEOUT)
            .map_err(|e| if e.kind() == io::ErrorKind::WouldBlock { Error::Conflict } else { Error::Io(e) })?;
        let mut doc = self.read_document()?;
        let result = apply(&mut doc)?;
        let bytes = serialize_document(&doc)?;
        if bytes.len() as u64 > MAX_FILE_BYTES {
            return Err(Error::LimitExceeded);
        }
        atomic_file::write_atomic(&target, &bytes)?;
        Ok(result)
    }

    /// Прочитать и проверить документ. Вызывается без блокировки из `list`
    /// (атомарная замена исключает чтение «наполовину») и под блокировкой
    /// из `mutate`.
    fn read_document(&self) -> Result<Document, Error> {
        let target = self.file_path();
        let mut file = match File::open(&target) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Ok(Document { next_id: 1, bookmarks: Vec::new() });
            }
            Err(e) => return Err(Error::Io(e)),
        };
        if file.metadata().map(|m| m.len() > MAX_FILE_BYTES).unwrap_or(false) {
            return Err(Error::Corrupt);
        }
        let mut bytes = Vec::new();
        // Читаем на байт больше предела: выросший за время чтения файл
        // не должен разбираться как попало.
        file.by_ref().take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_FILE_BYTES {
            return Err(Error::Corrupt);
        }
        parse_document(&bytes)
    }
}

fn clean_name(name: &str) -> Result<String, Error> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.chars().count() > MAX_NAME_CHARS || trimmed.chars().any(char::is_control) {
        return Err(Error::InvalidName);
    }
    Ok(trimmed.to_owned())
}

fn clean_path(path: &Path) -> Result<PathBuf, Error> {
    let Some(s) = path.to_str() else { return Err(Error::InvalidPath) };
    if s.trim().is_empty() || s.chars().count() > MAX_PATH_CHARS || s.contains('\0') {
        return Err(Error::InvalidPath);
    }
    Ok(path.to_path_buf())
}

/// Проверка камеры с указанием поля при отказе. Общие правила для ввода
/// и для файла на диске; на диске отказ дополнительно означает повреждение.
fn validate_camera(camera: &CamState) -> Result<(), &'static str> {
    validate_camera_values(camera.position, camera.focal, camera.up, camera.angle)
}

fn validate_camera_values(position: [f64; 3], focal: [f64; 3], up: [f64; 3], angle: f64) -> Result<(), &'static str> {
    for (v, field) in [(position, "position"), (focal, "focal"), (up, "up")] {
        if !v.iter().all(|c| c.is_finite()) {
            return Err(field);
        }
    }
    if !angle.is_finite() || angle <= 0.0 || angle >= 180.0 {
        return Err("angle");
    }
    let offset = [position[0] - focal[0], position[1] - focal[1], position[2] - focal[2]];
    let distance = (offset[0] * offset[0] + offset[1] * offset[1] + offset[2] * offset[2]).sqrt();
    if !distance.is_finite() || distance <= 1e-9 || distance > 1e15 {
        return Err("distance");
    }
    let up_len = (up[0] * up[0] + up[1] * up[1] + up[2] * up[2]).sqrt();
    if !up_len.is_finite() || up_len <= 1e-12 {
        return Err("up");
    }
    // Базис: «верх» не должен быть параллелен взгляду (от камеры к фокусу).
    let fwd = [-offset[0] / distance, -offset[1] / distance, -offset[2] / distance];
    let up_unit = [up[0] / up_len, up[1] / up_len, up[2] / up_len];
    let cross = [
        fwd[1] * up_unit[2] - fwd[2] * up_unit[1],
        fwd[2] * up_unit[0] - fwd[0] * up_unit[2],
        fwd[0] * up_unit[1] - fwd[1] * up_unit[0],
    ];
    let cross_len = (cross[0] * cross[0] + cross[1] * cross[1] + cross[2] * cross[2]).sqrt();
    if cross_len <= 1e-9 {
        return Err("up");
    }
    Ok(())
}

fn parse_document(bytes: &[u8]) -> Result<Document, Error> {
    let root: Value = serde_json::from_slice(bytes).map_err(|_| Error::Corrupt)?;
    let root = root.as_object().ok_or(Error::Corrupt)?;
    let version = root.get("version").and_then(Value::as_u64).ok_or(Error::Corrupt)?;
    if version != FORMAT_VERSION {
        return Err(Error::UnsupportedVersion { found: version });
    }
    let entries = root.get("bookmarks").and_then(Value::as_array).ok_or(Error::Corrupt)?;
    if entries.len() > MAX_BOOKMARKS {
        return Err(Error::Corrupt);
    }
    let mut bookmarks = Vec::with_capacity(entries.len());
    let mut ids = HashSet::with_capacity(entries.len());
    for entry in entries {
        let bookmark = parse_bookmark(entry).ok_or(Error::Corrupt)?;
        if bookmark.id == 0 || !ids.insert(bookmark.id) {
            return Err(Error::Corrupt);
        }
        bookmarks.push(bookmark);
    }
    let max_id = bookmarks.iter().map(|b| b.id).max().unwrap_or(0);
    let next_id = match root.get("next_id") {
        Some(v) => v.as_u64().ok_or(Error::Corrupt)?,
        None => max_id.checked_add(1).ok_or(Error::Corrupt)?,
    };
    if next_id == 0 || next_id <= max_id {
        return Err(Error::Corrupt);
    }
    Ok(Document { next_id, bookmarks })
}

fn parse_bookmark(value: &Value) -> Option<Bookmark> {
    let obj = value.as_object()?;
    let id = obj.get("id")?.as_u64()?;
    let name = clean_name(obj.get("name")?.as_str()?).ok()?;
    let path_str = obj.get("path")?.as_str()?;
    let path = clean_path(Path::new(path_str)).ok()?;
    let cam = obj.get("camera")?.as_object()?;
    let camera = CamState {
        position: parse_v3(cam.get("position")?)?,
        focal: parse_v3(cam.get("focal")?)?,
        up: parse_v3(cam.get("up")?)?,
        angle: cam.get("angle")?.as_f64()?,
        orthographic: cam.get("orthographic")?.as_bool()?,
    };
    validate_camera(&camera).ok()?;
    Some(Bookmark { id, name, path, camera })
}

fn parse_v3(value: &Value) -> Option<[f64; 3]> {
    let arr = value.as_array()?;
    if arr.len() != 3 {
        return None;
    }
    Some([arr[0].as_f64()?, arr[1].as_f64()?, arr[2].as_f64()?])
}

fn serialize_document(doc: &Document) -> Result<Vec<u8>, Error> {
    let mut root = Map::new();
    root.insert("version".to_owned(), Value::from(FORMAT_VERSION));
    root.insert("next_id".to_owned(), Value::from(doc.next_id));
    let mut entries = Vec::with_capacity(doc.bookmarks.len());
    for b in &doc.bookmarks {
        entries.push(serialize_bookmark(b)?);
    }
    root.insert("bookmarks".to_owned(), Value::Array(entries));
    let mut text = serde_json::to_string_pretty(&Value::Object(root)).map_err(|_| Error::Corrupt)?;
    text.push('\n');
    Ok(text.into_bytes())
}

fn serialize_bookmark(b: &Bookmark) -> Result<Value, Error> {
    let path = b.path.to_str().ok_or(Error::InvalidPath)?;
    let mut cam = Map::new();
    cam.insert("position".to_owned(), v3_value(b.camera.position)?);
    cam.insert("focal".to_owned(), v3_value(b.camera.focal)?);
    cam.insert("up".to_owned(), v3_value(b.camera.up)?);
    cam.insert("angle".to_owned(), number_value(b.camera.angle)?);
    cam.insert("orthographic".to_owned(), Value::Bool(b.camera.orthographic));
    let mut obj = Map::new();
    obj.insert("id".to_owned(), Value::from(b.id));
    obj.insert("name".to_owned(), Value::String(b.name.clone()));
    obj.insert("path".to_owned(), Value::String(path.to_owned()));
    obj.insert("camera".to_owned(), Value::Object(cam));
    Ok(Value::Object(obj))
}

fn number_value(v: f64) -> Result<Value, Error> {
    serde_json::Number::from_f64(v).map(Value::Number).ok_or(Error::InvalidCamera { field: "value" })
}

fn v3_value(v: [f64; 3]) -> Result<Value, Error> {
    Ok(Value::Array(vec![number_value(v[0])?, number_value(v[1])?, number_value(v[2])?]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

    /// Временный каталог теста под системным TEMP; убирается при завершении.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let nanos =
                std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
            let path = std::env::temp_dir().join(format!(
                "faska-bookmarks-test-{}-{}-{nanos}",
                std::process::id(),
                SEQ.fetch_add(1, AtomicOrdering::Relaxed)
            ));
            std::fs::create_dir_all(&path).unwrap();
            TempDir(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }

        fn file(&self) -> PathBuf {
            self.0.join(FILE_NAME)
        }

        fn raw(&self) -> Vec<u8> {
            std::fs::read(self.file()).unwrap()
        }

        fn store(&self) -> Store {
            Store::new(self.0.clone())
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn cam() -> CamState {
        CamState {
            position: [1.0, 2.0, 10.0],
            focal: [0.0, 0.0, 0.0],
            up: [0.0, 1.0, 0.0],
            angle: 40.0,
            orthographic: false,
        }
    }

    fn other_cam() -> CamState {
        CamState {
            position: [-4.0, 3.0, 6.0],
            focal: [0.5, 0.0, -1.0],
            up: [0.0, 1.0, 0.0],
            angle: 55.0,
            orthographic: true,
        }
    }

    #[test]
    fn empty_profile_is_empty_list_and_creates_nothing() {
        let tmp = TempDir::new();
        let missing = tmp.path().join("нет-такого-профиля");
        let store = Store::new(missing.clone());
        assert!(store.list().unwrap().is_empty());
        assert!(!missing.exists(), "list не должен создавать каталог");
        assert!(tmp.store().list().unwrap().is_empty());
        assert!(!tmp.file().exists(), "list не должен создавать файл");
    }

    #[test]
    fn two_views_of_one_file_survive_restart_unicode_and_ortho() {
        let tmp = TempDir::new();
        let model = tmp.path().join("Крышка 02.glb");
        let a = tmp.store().add("Вид спереди", &model, cam()).unwrap();
        let b = tmp.store().add("  Ортографический 📐  ", &model, other_cam()).unwrap();
        assert_eq!(a.id, 1);
        assert_eq!(b.id, 2);
        assert_eq!(b.name, "Ортографический 📐", "имя обрезается по краям");

        // «Перезапуск»: новый экземпляр хранилища на тот же каталог.
        let back = tmp.store().list().unwrap();
        assert_eq!(back.len(), 2);
        assert_eq!(back[0].camera, cam());
        assert_eq!(back[0].path, model);
        assert_eq!(back[1].camera, other_cam());
        assert!(back[1].camera.orthographic);
        assert_eq!(back[1].name, "Ортографический 📐");
    }

    #[test]
    fn add_creates_nested_dir_and_ids_are_not_reused() {
        let tmp = TempDir::new();
        let dir = tmp.path().join("Faska").join("профиль");
        let store = Store::new(dir.clone());
        let model = tmp.path().join("m.glb");
        let first = store.add("раз", &model, cam()).unwrap();
        store.remove(first.id).unwrap();
        let second = store.add("два", &model, cam()).unwrap();
        assert_eq!(second.id, first.id + 1, "id не переиспользуется после удаления");
        assert_eq!(Store::new(dir).list().unwrap().len(), 1);
    }

    #[test]
    fn rename_and_remove_persist_and_report_missing() {
        let tmp = TempDir::new();
        let model = tmp.path().join("m.glb");
        let a = tmp.store().add("старое", &model, cam()).unwrap();
        let b = tmp.store().add("другое", &model, other_cam()).unwrap();

        tmp.store().rename(a.id, " новое ").unwrap();
        let list = tmp.store().list().unwrap();
        assert_eq!(list[0].name, "новое");
        assert_eq!(list[1].name, "другое", "остальные записи не тронуты");

        assert!(matches!(tmp.store().rename(999, "x"), Err(Error::NotFound { id: 999 })));
        assert!(matches!(tmp.store().remove(999), Err(Error::NotFound { id: 999 })));
        assert!(matches!(tmp.store().rename(a.id, "   "), Err(Error::InvalidName)));
        assert!(matches!(tmp.store().rename(a.id, ""), Err(Error::InvalidName)));
        assert_eq!(tmp.store().list().unwrap()[0].name, "новое", "отказ не меняет данные");

        tmp.store().remove(a.id).unwrap();
        let list = tmp.store().list().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, b.id);
    }

    #[test]
    fn invalid_name_and_path_are_rejected() {
        let tmp = TempDir::new();
        let model = tmp.path().join("m.glb");
        assert!(matches!(tmp.store().add("", &model, cam()), Err(Error::InvalidName)));
        assert!(matches!(tmp.store().add("  \t ", &model, cam()), Err(Error::InvalidName)));
        assert!(matches!(tmp.store().add("с\nпереносом", &model, cam()), Err(Error::InvalidName)));
        assert!(matches!(tmp.store().add("ок", Path::new(""), cam()), Err(Error::InvalidPath)));
        assert!(matches!(tmp.store().add("ок", Path::new("a\0b"), cam()), Err(Error::InvalidPath)));
        assert!(!tmp.file().exists(), "отклонённый ввод не создаёт файл");
    }

    #[test]
    fn degenerate_cameras_are_rejected_without_touching_file() {
        let tmp = TempDir::new();
        let model = tmp.path().join("m.glb");
        let good = tmp.store().add("хорошая", &model, cam()).unwrap();
        let before = tmp.raw();

        let cases: Vec<(&str, CamState)> = vec![
            ("angle", CamState { angle: f64::NAN, ..cam() }),
            ("angle", CamState { angle: f64::INFINITY, ..cam() }),
            ("angle", CamState { angle: 0.0, ..cam() }),
            ("angle", CamState { angle: 180.0, ..cam() }),
            ("angle", CamState { angle: -5.0, ..cam() }),
            ("position", CamState { position: [f64::INFINITY, 0.0, 0.0], ..cam() }),
            ("focal", CamState { focal: [0.0, f64::NAN, 0.0], ..cam() }),
            ("distance", CamState { position: [1.0, 1.0, 1.0], focal: [1.0, 1.0, 1.0], ..cam() }),
            ("up", CamState { up: [0.0, 0.0, 0.0], ..cam() }),
            // Камера строго на оси Z: взгляд вдоль −Z, «верх» вдоль Z — параллельны.
            ("up", CamState { position: [0.0, 0.0, 10.0], up: [0.0, 0.0, 1.0], ..cam() }),
        ];
        for (field, bad) in cases {
            let err = tmp.store().add("плохая", &model, bad).unwrap_err();
            assert!(matches!(err, Error::InvalidCamera { field: f } if f == field), "поле {field}: {err:?}");
            assert_eq!(tmp.raw(), before, "отклонённая камера не меняет файл");
        }
        let list = tmp.store().list().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, good.id);
    }

    #[test]
    fn corrupt_file_is_reported_and_never_overwritten() {
        let cases: Vec<&[u8]> = vec!["это не json".as_bytes(), b"", b"{\"version\":1,\"bookmarks\":[]} trailing"];
        for raw in cases {
            let tmp = TempDir::new();
            std::fs::write(tmp.file(), raw).unwrap();
            assert!(matches!(tmp.store().list(), Err(Error::Corrupt)), "{raw:?}");
            assert!(matches!(tmp.store().add("x", &tmp.path().join("m.glb"), cam()), Err(Error::Corrupt)));
            assert_eq!(tmp.raw(), raw, "повреждённый документ не затирается");
        }
    }

    #[test]
    fn unknown_version_is_reported_and_never_overwritten() {
        for (text, found) in [
            ("{\"version\":2,\"next_id\":1,\"bookmarks\":[]}", 2u64),
            ("{\"version\":99,\"bookmarks\":[]}", 99),
            ("{\"version\":0,\"bookmarks\":[]}", 0),
        ] {
            let tmp = TempDir::new();
            std::fs::write(tmp.file(), text).unwrap();
            assert!(matches!(tmp.store().list(), Err(Error::UnsupportedVersion { found: f }) if f == found), "{text}");
            assert!(matches!(
                tmp.store().add("x", &tmp.path().join("m.glb"), cam()),
                Err(Error::UnsupportedVersion { found: f }) if f == found
            ));
            assert_eq!(tmp.raw(), text.as_bytes());
        }
        // Версии нет вовсе — это повреждение, а не чужая версия.
        let tmp = TempDir::new();
        std::fs::write(tmp.file(), "{\"bookmarks\":[]}").unwrap();
        assert!(matches!(tmp.store().list(), Err(Error::Corrupt)));
    }

    #[test]
    fn non_numeric_and_degenerate_values_on_disk_are_corrupt() {
        let entry = |camera: &str, id: u64, next_id: u64| {
            format!(
                "{{\"version\":1,\"next_id\":{next_id},\"bookmarks\":[{{\"id\":{id},\"name\":\"n\",\"path\":\"C:\\\\m.glb\",\"camera\":{camera}}}]}}"
            )
        };
        let good_cam = |angle: &str| {
            format!(
                "{{\"position\":[0,0,10],\"focal\":[0,0,0],\"up\":[0,1,0],\"angle\":{angle},\"orthographic\":false}}"
            )
        };
        let cases: Vec<String> = vec![
            entry(&good_cam("\"40\""), 1, 2),              // угол строкой
            entry(&good_cam("1e400"), 1, 2),                // угол переполняется в бесконечность
            entry(&good_cam("0"), 1, 2),                    // вырожденный угол
            entry(&good_cam("180"), 1, 2),                  // вырожденный угол
            entry("{\"position\":[0,\"x\",10],\"focal\":[0,0,0],\"up\":[0,1,0],\"angle\":40,\"orthographic\":false}", 1, 2),
            entry("{\"position\":[0,0,10],\"focal\":[0,0,10],\"up\":[0,1,0],\"angle\":40,\"orthographic\":false}", 1, 2), // расстояние 0
            entry("{\"position\":[0,0,10],\"focal\":[0,0,0],\"up\":[0,0,0],\"angle\":40,\"orthographic\":false}", 1, 2), // верх нулевой
            entry("{\"position\":[0,0,10],\"focal\":[0,0,0],\"up\":[0,0,5],\"angle\":40,\"orthographic\":false}", 1, 2), // верх ∥ взгляду
            entry("{\"position\":[0,0,10],\"focal\":[0,0,0],\"up\":[0,1,0],\"angle\":40,\"orthographic\":\"нет\"}", 1, 2),
            entry(&good_cam("40"), 0, 1),                   // id = 0
            entry(&good_cam("40"), 5, 5),                   // next_id не больше максимального id
            // Дубли идентификаторов.
            "{\"version\":1,\"next_id\":3,\"bookmarks\":[{\"id\":1,\"name\":\"a\",\"path\":\"C:\\\\m.glb\",\"camera\":{\"position\":[0,0,10],\"focal\":[0,0,0],\"up\":[0,1,0],\"angle\":40,\"orthographic\":false}},{\"id\":1,\"name\":\"b\",\"path\":\"C:\\\\m.glb\",\"camera\":{\"position\":[0,0,10],\"focal\":[0,0,0],\"up\":[0,1,0],\"angle\":40,\"orthographic\":false}}]}".to_owned(),
        ];
        for text in cases {
            let tmp = TempDir::new();
            std::fs::write(tmp.file(), &text).unwrap();
            assert!(matches!(tmp.store().list(), Err(Error::Corrupt)), "должен быть Corrupt: {text}");
            assert!(matches!(tmp.store().remove(1), Err(Error::Corrupt)), "изменение при повреждении: {text}");
            assert_eq!(tmp.raw(), text.as_bytes());
        }
    }

    #[test]
    fn oversized_file_is_rejected_without_overwrite() {
        let tmp = TempDir::new();
        let mut text = String::from("{\"version\":1,\"next_id\":1,\"bookmarks\":[]}");
        text.push_str(&" ".repeat((MAX_FILE_BYTES + 1) as usize));
        let expected_len = text.len() as u64;
        std::fs::write(tmp.file(), &text).unwrap();
        assert!(matches!(tmp.store().list(), Err(Error::Corrupt)));
        assert_eq!(tmp.raw().len() as u64, expected_len);
    }

    #[test]
    fn two_store_instances_do_not_lose_competing_changes() {
        let tmp = TempDir::new();
        let store_a = tmp.store();
        let store_b = tmp.store();
        let model = tmp.path().join("m.glb");
        let a = store_a.add("первая", &model, cam()).unwrap();
        let b = store_b.add("вторая", &model, other_cam()).unwrap();
        assert_ne!(a.id, b.id);
        store_b.rename(a.id, "переименована второй").unwrap();
        store_a.remove(a.id).unwrap();
        let list = tmp.store().list().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, b.id);
        assert_eq!(list[0].name, "вторая");
    }

    #[test]
    fn concurrent_adds_from_threads_all_survive() {
        let tmp = TempDir::new();
        let model = tmp.path().join("m.glb");
        let store = Arc::new(tmp.store());
        let mut handles = Vec::new();
        for t in 0..8 {
            let store = Arc::clone(&store);
            let model = model.clone();
            handles.push(std::thread::spawn(move || {
                for i in 0..10 {
                    store.add(&format!("t{t}-{i}"), &model, cam()).unwrap();
                }
            }));
        }
        for h in handles {
            h.join().unwrap();
        }
        let list = tmp.store().list().unwrap();
        assert_eq!(list.len(), 80);
        let mut ids: Vec<u64> = list.iter().map(|b| b.id).collect();
        ids.sort_unstable();
        assert_eq!(ids, (1..=80).collect::<Vec<_>>(), "все id уникальны и без дырок при успешных вставках");
    }

    #[test]
    fn separate_stores_merge_concurrent_changes_on_disk() {
        let tmp = TempDir::new();
        let barrier = std::sync::Barrier::new(2);
        std::thread::scope(|threads| {
            let (tmp, barrier) = (&tmp, &barrier);
            for label in ["Лицевая", "Боковая"] {
                threads.spawn(move || {
                    let store = tmp.store();
                    barrier.wait();
                    store.add(label, &tmp.path().join("plate.glb"), cam()).unwrap();
                });
            }
        });
        let entries = tmp.store().list().unwrap();
        assert_eq!(entries.len(), 2);
        assert_ne!(entries[0].name, entries[1].name);
        assert_ne!(entries[0].id, entries[1].id);
    }

    #[test]
    fn write_failure_preserves_previous_file() {
        let tmp = TempDir::new();
        let model = tmp.path().join("m.glb");
        tmp.store().add("целая", &model, cam()).unwrap();
        let before = tmp.raw();

        // Блокировка недоступна: путь блокировки занят каталогом.
        let lock = atomic_file::lock_path_for(&tmp.file());
        let _ = std::fs::remove_file(&lock);
        std::fs::create_dir_all(&lock).unwrap();
        let err = tmp.store().add("не запишется", &model, cam()).unwrap_err();
        assert!(matches!(err, Error::Io(_)), "ожидался Io, получено {err:?}");
        assert_eq!(tmp.raw(), before, "прежний файл цел");
        assert_eq!(tmp.store().list().unwrap().len(), 1, "чтение по-прежнему работает");

        // После устранения причины запись снова доступна.
        std::fs::remove_dir_all(&lock).unwrap();
        tmp.store().add("записалась", &model, other_cam()).unwrap();
        assert_eq!(tmp.store().list().unwrap().len(), 2);
    }

    #[test]
    fn unknown_fields_are_tolerated_on_read() {
        let tmp = TempDir::new();
        std::fs::write(
            tmp.file(),
            "{\"version\":1,\"next_id\":2,\"extra\":\"x\",\"bookmarks\":[{\"id\":1,\"name\":\"n\",\"path\":\"C:\\\\m.glb\",\"note\":[1,2],\"camera\":{\"position\":[0,0,10],\"focal\":[0,0,0],\"up\":[0,1,0],\"angle\":40,\"orthographic\":true,\"zoom\":2}}]}",
        )
        .unwrap();
        let list = tmp.store().list().unwrap();
        assert_eq!(list.len(), 1);
        assert!(list[0].camera.orthographic);
    }

    #[test]
    fn no_temporary_files_are_left_behind() {
        let tmp = TempDir::new();
        let model = tmp.path().join("m.glb");
        tmp.store().add("раз", &model, cam()).unwrap();
        tmp.store().add("два", &model, cam()).unwrap();
        let mut names: Vec<String> = std::fs::read_dir(tmp.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        // Остаются только документ и пустой файл блокировки.
        assert_eq!(names, vec!["bookmarks.json".to_owned(), "bookmarks.json.lock".to_owned()]);
    }

    #[test]
    fn missing_next_id_is_derived_from_max_id() {
        let tmp = TempDir::new();
        std::fs::write(
            tmp.file(),
            "{\"version\":1,\"bookmarks\":[{\"id\":7,\"name\":\"n\",\"path\":\"C:\\\\m.glb\",\"camera\":{\"position\":[0,0,10],\"focal\":[0,0,0],\"up\":[0,1,0],\"angle\":40,\"orthographic\":false}}]}",
        )
        .unwrap();
        let added = tmp.store().add("следующая", &tmp.path().join("k.glb"), cam()).unwrap();
        assert_eq!(added.id, 8);
    }
}
