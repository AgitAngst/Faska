//! Переиспользуемые примитивы атомарного изменения файла профиля:
//! эксклюзивная межпроцессная блокировка и замена через временный файл.
//! Не зависят от формата закладок: пригодятся избранному и прочим
//! локальным списям профиля.

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Путь файла блокировки для `target`: рядом, с суффиксом `.lock`.
pub(crate) fn lock_path_for(target: &Path) -> PathBuf {
    let mut name = target.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(".lock");
    target.with_file_name(name)
}

/// Держит эксклюзивную блокировку до конца жизни; снятие — при закрытии файла.
pub(crate) struct LockGuard {
    file: File,
}

impl Drop for LockGuard {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

/// Открыть (создать при необходимости) файл блокировки и захватить его.
/// Короткий опрос: операция изменения файла длится миллисекунды, поэтому
/// ждём до `timeout`, а потом возвращаем `WouldBlock` — вызывающий код
/// превращает это в свою локализуемую ошибку конфликта.
/// Файл блокировки остаётся на диске пустым: удалять его опасно — другой
/// процесс мог открыть именно его и ждать.
pub(crate) fn acquire_exclusive_lock(lock_path: &Path, timeout: Duration) -> io::Result<LockGuard> {
    let file = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(lock_path)?;
    let deadline = Instant::now() + timeout;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(LockGuard { file }),
            Err(TryLockError::WouldBlock) => {
                if Instant::now() >= deadline {
                    return Err(io::Error::new(io::ErrorKind::WouldBlock, "profile file is locked by another process"));
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(TryLockError::Error(e)) => return Err(e),
        }
    }
}

/// Записать `bytes` во временный файл в том же каталоге, сбросить на диск
/// (`sync_all`) и атомарно заменить им `target`. При ошибке временный файл
/// убирается, прежнее содержимое `target` не затрагивается.
pub(crate) fn write_atomic(target: &Path, bytes: &[u8]) -> io::Result<()> {
    let dir = target.parent().unwrap_or_else(|| Path::new("."));
    let mut tmp = create_temp_file(dir, target)?;
    let result = (|| {
        tmp.file.write_all(bytes)?;
        tmp.file.sync_all()?;
        drop(tmp.file);
        // Читатель мог держать целевой файл открытым (на Windows замена
        // при этом запрещена): повторяем коротко, а не падаем сразу.
        let mut last_err = None;
        for _ in 0..20 {
            match std::fs::rename(&tmp.path, target) {
                Ok(()) => return Ok(()),
                Err(e) => {
                    last_err = Some(e);
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        }
        Err(last_err.unwrap())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp.path);
    } else {
        sync_parent_dir(dir);
    }
    result
}

struct TempFile {
    path: PathBuf,
    file: File,
}

/// Уникальное имя временного файла: процесс, счётчик и время — коллизий
/// между процессами и запусками не ожидается, создание через `create_new`
/// дополнительно гарантирует это.
fn create_temp_file(dir: &Path, target: &Path) -> io::Result<TempFile> {
    let stem = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "profile".to_owned());
    for _ in 0..64 {
        let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let path = dir.join(format!(".{stem}.tmp-{}-{seq}-{nanos}", std::process::id()));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok(TempFile { path, file }),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(io::ErrorKind::AlreadyExists, "could not create a unique temporary file"))
}

/// Сброс каталога после замены файла — только там, где каталог открывается
/// как файл (Unix); на Windows прочности достаточно `sync_all` файла.
#[cfg(unix)]
fn sync_parent_dir(dir: &Path) {
    if let Ok(d) = File::open(dir) {
        let _ = d.sync_all();
    }
}

#[cfg(not(unix))]
fn sync_parent_dir(_dir: &Path) {}
