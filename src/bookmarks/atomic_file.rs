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

pub(crate) fn link(m: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Включая точки соединения каталогов Windows.
        m.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        m.is_symlink()
    }
}

#[cfg(windows)]
fn single_link(file: &File) -> bool {
    use std::os::windows::io::AsRawHandle;
    #[repr(C)]
    struct FileStandardInfo {
        allocated: i64,
        size: i64,
        links: u32,
        delete_pending: u8,
        directory: u8,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFileInformationByHandleEx(
            handle: *mut std::ffi::c_void,
            class: u32,
            out: *mut FileStandardInfo,
            size: u32,
        ) -> i32;
    }
    let mut info = std::mem::MaybeUninit::<FileStandardInfo>::uninit();
    unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            1,
            info.as_mut_ptr(),
            std::mem::size_of::<FileStandardInfo>() as u32,
        ) != 0
            && info.assume_init().links == 1
    }
}

#[cfg(unix)]
fn single_link(file: &File) -> bool {
    use std::os::unix::fs::MetadataExt;
    file.metadata().is_ok_and(|m| m.nlink() == 1)
}

#[cfg(not(any(unix, windows)))]
fn single_link(_: &File) -> bool {
    false
}

pub(crate) fn open_entry(path: &Path, write: bool) -> io::Result<File> {
    open_private(path, write, false)
}

fn open_private(path: &Path, write: bool, create: bool) -> io::Result<File> {
    // Не читаем документы через ссылки и не создаём блокировку в
    // перенаправленном каталоге. После открытия проверяем и сам дескриптор.
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    let dir = std::fs::symlink_metadata(parent)?;
    if !dir.is_dir() || link(&dir) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "Not a private profile directory"));
    }
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_file() && !link(&m) => {}
        Ok(_) => return Err(io::Error::new(io::ErrorKind::InvalidInput, "Not a regular profile file")),
        Err(e) if create && e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let mut opts = OpenOptions::new();
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        opts.custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(0o400000); // O_NOFOLLOW
    }
    let file = opts.read(true).write(write).create(create).truncate(false).open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || link(&meta) || !single_link(&file) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "Not a private profile file"));
    }
    Ok(file)
}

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
    let file = open_private(lock_path, true, true)?;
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
    publish(target, bytes, true, &|| true).map(|_| ())
}

/// Кэш можно восстановить. Достаточно закрыть полностью записанный файл
/// до публикации; не заставляем диск сбрасывать буферы для каждой карточки.
pub(crate) fn write_cache(target: &Path, bytes: &[u8], current: &dyn Fn() -> bool) -> io::Result<bool> {
    publish(target, bytes, false, current)
}

fn publish(target: &Path, bytes: &[u8], durable: bool, current: &dyn Fn() -> bool) -> io::Result<bool> {
    let dir = target.parent().unwrap_or_else(|| Path::new("."));
    let mut tmp = create_temp_file(dir, target)?;
    let result = (|| {
        tmp.file.write_all(bytes)?;
        if durable {
            tmp.file.sync_all()?;
        }
        drop(tmp.file);
        // Читатель мог держать целевой файл открытым (на Windows замена
        // при этом запрещена): повторяем коротко, а не падаем сразу.
        let mut last_err = None;
        for _ in 0..20 {
            if !current() {
                return Ok(false);
            }
            match std::fs::rename(&tmp.path, target) {
                Ok(()) => return Ok(true),
                Err(e) => {
                    last_err = Some(e);
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        }
        Err(last_err.unwrap())
    })();
    if !matches!(result, Ok(true)) {
        let _ = std::fs::remove_file(&tmp.path);
    } else if durable {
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
