//! Фоновое наблюдение за файлами зависимостей нескольких слотов.
//!
//! Контракт для вызывающего кода:
//! - `watch(token, paths)` начинает (или перезапускает) наблюдение: снимается
//!   исходный снимок отпечатков путей. Первый путь — модель, её каталог
//!   ограничивает чтение всех файлов. Повторный вызов с тем же токеном полностью
//!   заменяет набор путей и сбрасывает счётчик повторов.
//! - `try_recv()` возвращает токен слота, чьи файлы изменились. Событие приходит
//!   один раз на устойчивую смену содержимого: после серии уведомлений ждём
//!   тишины [`DEBOUNCE_MS`], затем дважды с интервалом [`VERIFY_MS`] сверяем
//!   отпечатки; изменившийся набор байтов при этом должен совпасть в обоих
//!   замерах, иначе ожидание начинается заново. Перезапись с тем же содержимым,
//!   размером и временем не даёт события.
//! - `retry(token)` — команда сбоя после неудачной перезагрузки: токен будет
//!   выдан повторно после растущей задержки (300, 600, 1200 мс), не более
//!   [`MAX_RETRIES`] раз на одну смену. Дальше слот молчит до следующего
//!   изменения файлов или повторного `watch`. Свежая смена сбрасывает бюджет.
//! - `forget(token)` отменяет наблюдение и все ожидающие повторы.
//! - `Drop` надёжно останавливает фоновый поток (поток никогда не спит дольше
//!   короткого среза ~10 мс и проверяет флаг остановки).
//!
//! Отпечаток файла — существование, длина, времена и хэш содержимого. Хэш
//! считается один раз при регистрации и только после уведомления о возможном
//! изменении (и при контрольной сверке метаданных), но не в простое: целые
//! модели на холостом ходу не читаются. Поэтому замена с теми же размером и
//! датой обнаруживается по хэшу, а пропуск уведомлений Win32 ловит
//! периодическая сверка метаданных (только `stat`, без чтения содержимого).
//! Ограничение: если уведомление потеряно и метаданные при записи в файл
//! восстановлены прежними, а содержимое изменилось, такая смена не видна до
//! следующего уведомления каталога.

use std::collections::HashMap;
#[cfg(windows)]
use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Тишина после последнего уведомления, прежде чем сверять отпечатки.
pub const DEBOUNCE_MS: u64 = 300;
/// Интервал между двумя контрольными замерами одного кандидата.
const VERIFY_MS: u64 = 50;
/// Сколько раз `retry` может повторно выдать токен на одну смену содержимого.
const MAX_RETRIES: u32 = 3;
/// Период контрольной сверки метаданных (страховка от потерянных уведомлений).
const SWEEP_MS: u64 = 500;
/// Хэш файла, который не удалось прочитать (отдельное устойчивое значение).
const HASH_UNREADABLE: u64 = 0xA5A5_5A5A_1234_9876;

fn retry_delay_ms(retries_used: u32) -> u64 {
    DEBOUNCE_MS << retries_used.min(8)
}

/// Метаданные файла (`stat` без чтения содержимого).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Stat {
    exists: bool,
    len: u64,
    modified: Option<u128>,
    created: Option<u128>,
}

/// Отпечаток одного пути: метаданные плюс хэш содержимого.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Fingerprint {
    stat: Stat,
    hash: u64,
}

impl Fingerprint {
    fn missing() -> Self {
        Fingerprint { stat: Stat::default(), hash: 0 }
    }

    /// Содержимое без времён: касание файла без записи байтов — не смена.
    fn signature(&self) -> (bool, u64, u64) {
        (self.stat.exists, self.stat.len, self.hash)
    }
}

trait Source {
    fn fingerprint(&self, path: &Path, root: &Path) -> Fingerprint;
    fn stat(&self, path: &Path) -> Stat;
}

/// Производственный источник: метаданные файловой системы и потоковый хэш.
struct FsSource(Arc<AtomicBool>);

fn time_ns(value: Result<SystemTime, std::io::Error>) -> Option<u128> {
    value.ok()?.duration_since(UNIX_EPOCH).ok().map(|d| d.as_nanos())
}

impl Source for FsSource {
    fn stat(&self, path: &Path) -> Stat {
        match fs::metadata(path) {
            Ok(meta) => Stat {
                exists: true,
                len: meta.len(),
                modified: time_ns(meta.modified()),
                created: time_ns(meta.created()),
            },
            Err(_) => Stat::default(),
        }
    }

    fn fingerprint(&self, path: &Path, root: &Path) -> Fingerprint {
        let stat = self.stat(path);
        if !stat.exists {
            return Fingerprint::missing();
        }
        if stat.len > crate::resources::MAX_FILE_BYTES {
            return Fingerprint { stat, hash: HASH_UNREADABLE };
        }
        let mut file = match crate::resources::open_source(path, root) {
            Ok(file) => file.take(stat.len.saturating_add(1)),
            Err(_) => return Fingerprint { stat, hash: HASH_UNREADABLE },
        };
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        let mut buf = [0u8; 65536];
        loop {
            if self.0.load(Ordering::Relaxed) {
                return Fingerprint { stat, hash: HASH_UNREADABLE };
            }
            match file.read(&mut buf) {
                Ok(0) => break,
                Ok(read) => {
                    for &byte in &buf[..read] {
                        hash ^= u64::from(byte);
                        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
                    }
                }
                Err(_) => return Fingerprint { stat, hash: HASH_UNREADABLE },
            }
        }
        hash ^= stat.len.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        Fingerprint { stat, hash }
    }
}

/// Ключ родительского каталога для сопоставления уведомлений с путями.
fn dir_key_of(path: &Path) -> String {
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty());
    let text = match parent {
        Some(parent) => parent.to_string_lossy(),
        None => ".".into(),
    };
    let trimmed = text.trim_end_matches(['/', '\\']);
    let trimmed = if trimmed.is_empty() { "." } else { trimmed };
    trimmed.replace('\\', "/").to_lowercase()
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Stage {
    /// Наблюдаем, изменений не ожидается.
    Idle,
    /// Уведомления идут: ждём тишины до `at`.
    Debounce { at: u64 },
    /// Кандидат взят в момент `at`: ещё раз сверим на `at + VERIFY_MS`.
    Verify { at: u64, candidate: Vec<Fingerprint> },
    /// Запланирована повторная выдача по команде сбоя.
    Retry { at: u64 },
    /// Токен уже выдан; ждём решения потребителя (успех, `retry`, новое изменение).
    Notified,
    /// Бюджет повторов исчерпан; молчим до свежей смены или повторного `watch`.
    Suspended,
}

struct Slot {
    root: PathBuf,
    paths: Vec<PathBuf>,
    baseline: Vec<Fingerprint>,
    stage: Stage,
    retries_used: u32,
}

/// Чистое ядро наблюдения: виртуальное время в миллисекундах передаёт
/// вызывающий, поэтому тесты времени детерминированы без усыпления потоков.
struct Engine<S: Source> {
    source: S,
    slots: HashMap<u64, Slot>,
}

impl<S: Source> Engine<S> {
    fn new(source: S) -> Self {
        Engine { source, slots: HashMap::new() }
    }

    fn register(&mut self, token: u64, paths: Vec<PathBuf>) {
        let root = paths.first().and_then(|p| p.parent()).and_then(|p| p.canonicalize().ok()).unwrap_or_default();
        let baseline = paths.iter().map(|p| self.source.fingerprint(p, &root)).collect();
        self.slots.insert(token, Slot { root, paths, baseline, stage: Stage::Idle, retries_used: 0 });
    }

    fn forget(&mut self, token: u64) {
        self.slots.remove(&token);
    }

    fn all_tokens(&self) -> Vec<u64> {
        self.slots.keys().copied().collect()
    }

    /// Уведомление о возможной смене: (пере)запускает ожидание тишины и
    /// сбрасывает бюджет повторов — это новая смена, а не повтор старой.
    fn on_event(&mut self, token: u64, now: u64) {
        if let Some(slot) = self.slots.get_mut(&token) {
            slot.stage = Stage::Debounce { at: now + DEBOUNCE_MS };
            slot.retries_used = 0;
        }
    }

    /// Уведомления каталога: имена — нижний регистр; `overflow` означает потерю
    /// событий, тогда подозреваются все пути этого каталога.
    #[cfg(any(windows, test))]
    fn on_dir_event(&mut self, dir_key: &str, names: &[String], overflow: bool, now: u64) {
        let mut hit: Vec<u64> = Vec::new();
        for (token, slot) in &self.slots {
            let matched = slot.paths.iter().any(|p| {
                dir_key_of(p) == dir_key
                    && (overflow
                        || p.file_name()
                            .map(|n| names.iter().any(|name| name == &n.to_string_lossy().to_lowercase()))
                            .unwrap_or(false))
            });
            if matched {
                hit.push(*token);
            }
        }
        for token in hit {
            self.on_event(token, now);
        }
    }

    /// Контрольная сверка метаданных: расхождение со снимком — подозрение на
    /// смену даже без уведомления. Содержимое здесь не читается.
    fn sweep(&mut self, now: u64) {
        let mut tokens: Vec<u64> = Vec::new();
        for token in self.all_tokens() {
            let Some(slot) = self.slots.get(&token) else { continue };
            if !matches!(slot.stage, Stage::Idle | Stage::Notified | Stage::Suspended) {
                continue;
            }
            let suspect = slot.paths.iter().zip(slot.baseline.iter()).any(|(p, base)| self.source.stat(p) != base.stat);
            if suspect {
                tokens.push(token);
            }
        }
        for token in tokens {
            self.on_event(token, now);
        }
    }

    /// Команда сбоя перезагрузки: повторно выдать токен после растущей
    /// задержки, не более `MAX_RETRIES` раз на смену. Вызов в промежуточном
    /// состоянии (уже запланирована выдача) игнорируется.
    fn retry(&mut self, token: u64, now: u64) {
        if let Some(slot) = self.slots.get_mut(&token) {
            if slot.paths.is_empty() {
                return;
            }
            match slot.stage {
                Stage::Idle | Stage::Notified => {
                    if slot.retries_used >= MAX_RETRIES {
                        slot.stage = Stage::Suspended;
                    } else {
                        slot.stage = Stage::Retry { at: now + retry_delay_ms(slot.retries_used) };
                        slot.retries_used += 1;
                    }
                }
                _ => {}
            }
        }
    }

    fn wanted_dirs(&self) -> HashMap<String, PathBuf> {
        let mut wanted: HashMap<String, PathBuf> = HashMap::new();
        for slot in self.slots.values() {
            for path in &slot.paths {
                let dir = path
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| PathBuf::from("."));
                wanted.entry(dir_key_of(path)).or_insert(dir);
            }
        }
        wanted
    }

    /// Продвинуть автоматы до `now`; вернуть токены, готовые к выдаче.
    fn tick(&mut self, now: u64) -> Vec<u64> {
        let mut emitted: Vec<u64> = Vec::new();
        for (token, slot) in &mut self.slots {
            for _ in 0..3 {
                let stage = std::mem::replace(&mut slot.stage, Stage::Idle);
                match stage {
                    Stage::Debounce { at } if now >= at => {
                        let candidate: Vec<Fingerprint> =
                            slot.paths.iter().map(|p| self.source.fingerprint(p, &slot.root)).collect();
                        slot.stage = Stage::Verify { at: at + VERIFY_MS, candidate };
                    }
                    Stage::Verify { at, candidate } if now >= at => {
                        let again: Vec<Fingerprint> =
                            slot.paths.iter().map(|p| self.source.fingerprint(p, &slot.root)).collect();
                        if again != candidate {
                            // Запись ещё идёт: начинаем ожидание тишины заново.
                            slot.stage = Stage::Debounce { at: now + DEBOUNCE_MS };
                        } else {
                            let changed = candidate
                                .iter()
                                .zip(slot.baseline.iter())
                                .any(|(new, old)| new.signature() != old.signature());
                            slot.baseline = candidate;
                            if changed {
                                slot.retries_used = 0;
                                slot.stage = Stage::Notified;
                                emitted.push(*token);
                            }
                            break;
                        }
                    }
                    Stage::Retry { at } if now >= at => {
                        slot.stage = Stage::Notified;
                        emitted.push(*token);
                        break;
                    }
                    other => {
                        slot.stage = other;
                        break;
                    }
                }
            }
        }
        emitted
    }
}

enum Cmd {
    Watch(u64, Vec<PathBuf>),
    Forget(u64),
    Retry(u64),
    #[cfg(test)]
    Barrier(mpsc::Sender<()>),
    Shutdown,
}

/// Наблюдатель файлов: фоновая нить, очередь выданных токенов.
/// Все методы безопасно вызывать с любого потока (`&self`).
pub struct Watcher {
    cmd: Mutex<mpsc::Sender<Cmd>>,
    out: Mutex<mpsc::Receiver<u64>>,
    stop: Arc<AtomicBool>,
    handle: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl Watcher {
    pub fn new() -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (out_tx, out_rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let handle = std::thread::Builder::new()
            .name("faska-watch".to_string())
            .spawn(move || run_loop(cmd_rx, out_tx, thread_stop));
        Watcher { cmd: Mutex::new(cmd_tx), out: Mutex::new(out_rx), stop, handle: Mutex::new(handle.ok()) }
    }

    /// Начать или заменить наблюдение за путями слота `token`.
    pub fn watch(&self, token: u64, paths: Vec<PathBuf>) {
        self.send(Cmd::Watch(token, paths));
    }

    /// Отменить наблюдение слота и его ожидающие повторы.
    pub fn forget(&self, token: u64) {
        self.send(Cmd::Forget(token));
    }

    /// Сообщить о неудачной перезагрузке: токен повторится после растущей
    /// задержки, ограниченное число раз на смену (см. документацию модуля).
    pub fn retry(&self, token: u64) {
        self.send(Cmd::Retry(token));
    }

    /// Следующий готовый токен, если есть.
    pub fn try_recv(&self) -> Option<u64> {
        match self.out.lock() {
            Ok(rx) => rx.try_recv().ok(),
            Err(_) => None,
        }
    }

    fn send(&self, cmd: Cmd) {
        if let Ok(sender) = self.cmd.lock() {
            let _ = sender.send(cmd);
        }
    }

    /// Дождаться обработки предыдущих команд: снятия исходных отпечатков
    /// и подписки на каталог либо прекращения наблюдения.
    #[cfg(test)]
    fn sync(&self) {
        let (tx, rx) = mpsc::channel();
        self.send(Cmd::Barrier(tx));
        rx.recv_timeout(Duration::from_secs(30)).expect("watcher command was not processed");
    }
}

impl Default for Watcher {
    fn default() -> Self {
        Watcher::new()
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.send(Cmd::Shutdown);
        if let Ok(mut handle) = self.handle.lock()
            && let Some(handle) = handle.take()
        {
            let _ = handle.join();
        }
    }
}

fn now_ms(start: Instant) -> u64 {
    u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX)
}

fn run_loop(cmd_rx: mpsc::Receiver<Cmd>, out_tx: mpsc::Sender<u64>, stop: Arc<AtomicBool>) {
    let mut engine = Engine::new(FsSource(stop.clone()));
    let mut host = DirHost::new();
    let start = Instant::now();
    let mut last_sweep: u64 = 0;
    loop {
        match cmd_rx.recv_timeout(Duration::from_millis(10)) {
            Ok(Cmd::Watch(token, paths)) => {
                engine.register(token, paths);
                host.sync(&engine.wanted_dirs());
            }
            Ok(Cmd::Forget(token)) => {
                engine.forget(token);
                host.sync(&engine.wanted_dirs());
            }
            Ok(Cmd::Retry(token)) => engine.retry(token, now_ms(start)),
            #[cfg(test)]
            Ok(Cmd::Barrier(tx)) => {
                let _ = tx.send(());
            }
            Ok(Cmd::Shutdown) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let now = now_ms(start);
        host.poll(&mut engine, now);
        for token in engine.tick(now) {
            let _ = out_tx.send(token);
        }
        if now >= last_sweep + SWEEP_MS {
            engine.sweep(now);
            host.sync(&engine.wanted_dirs());
            last_sweep = now;
        }
    }
}

/// Хост уведомлений каталогов. На Windows — `ReadDirectoryChangesW`,
/// в остальных системах уведомлений нет, и смену ловит только сверка
/// метаданных ядра.
#[cfg(windows)]
struct DirHost {
    // Box обязателен: ядро держит указатель на overlapped внутри WinDir,
    // перемещение структуры после постановки чтения было бы UB.
    dirs: HashMap<String, Box<WinDir>>,
}

#[cfg(not(windows))]
struct DirHost;

impl DirHost {
    #[cfg(windows)]
    fn new() -> Self {
        DirHost { dirs: HashMap::new() }
    }

    #[cfg(not(windows))]
    fn new() -> Self {
        DirHost
    }

    #[cfg(windows)]
    fn sync(&mut self, wanted: &HashMap<String, PathBuf>) {
        self.dirs.retain(|key, _| wanted.contains_key(key));
        let mut have: HashSet<String> = self.dirs.keys().cloned().collect();
        for (key, dir) in wanted {
            if !have.contains(key)
                && let Some(watch) = WinDir::open(dir)
            {
                self.dirs.insert(key.clone(), watch);
                have.insert(key.clone());
            }
        }
    }

    #[cfg(not(windows))]
    fn sync(&mut self, _wanted: &HashMap<String, PathBuf>) {}

    #[cfg(windows)]
    fn poll<S: Source>(&mut self, engine: &mut Engine<S>, now: u64) {
        for (key, watch) in &mut self.dirs {
            if let Some((names, overflow)) = watch.poll() {
                engine.on_dir_event(key, &names, overflow, now);
            }
        }
    }

    #[cfg(not(windows))]
    fn poll<S: Source>(&mut self, _engine: &mut Engine<S>, _now: u64) {}
}

#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    pub(crate) type Handle = *mut c_void;
    pub(crate) const INVALID: Handle = -1_isize as Handle;

    #[repr(C)]
    pub(crate) struct Overlapped {
        internal: usize,
        internal_high: usize,
        offset: u32,
        offset_high: u32,
        event: Handle,
    }

    impl Overlapped {
        pub(crate) fn new(event: Handle) -> Self {
            Overlapped { internal: 0, internal_high: 0, offset: 0, offset_high: 0, event }
        }
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        pub(crate) fn CreateFileW(
            name: *const u16,
            access: u32,
            share: u32,
            security: *const c_void,
            creation: u32,
            flags: u32,
            template: Handle,
        ) -> Handle;
        pub(crate) fn CreateEventW(
            attributes: *const c_void,
            manual_reset: i32,
            initial_state: i32,
            name: *const u16,
        ) -> Handle;
        pub(crate) fn ReadDirectoryChangesW(
            handle: Handle,
            buffer: *mut c_void,
            length: u32,
            watch_subtree: i32,
            filter: u32,
            returned: *mut u32,
            overlapped: *mut Overlapped,
            completion: *const c_void,
        ) -> i32;
        pub(crate) fn GetOverlappedResult(
            handle: Handle,
            overlapped: *const Overlapped,
            transferred: *mut u32,
            wait: i32,
        ) -> i32;
        pub(crate) fn WaitForSingleObject(handle: Handle, milliseconds: u32) -> u32;
        pub(crate) fn CancelIoEx(handle: Handle, overlapped: *const Overlapped) -> i32;
        pub(crate) fn CloseHandle(handle: Handle) -> i32;
    }

    pub(crate) fn wide(path: &Path) -> Vec<u16> {
        let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
        wide.push(0);
        wide
    }
}

#[cfg(windows)]
struct WinDir {
    handle: win::Handle,
    event: win::Handle,
    overlapped: win::Overlapped,
    buffer: Vec<u8>,
    armed: bool,
}

#[cfg(windows)]
impl WinDir {
    fn open(dir: &Path) -> Option<Box<Self>> {
        const FILE_LIST_DIRECTORY: u32 = 0x0001;
        const FILE_SHARE_ALL: u32 = 0x1 | 0x2 | 0x4;
        const OPEN_EXISTING: u32 = 3;
        const BACKUP_SEMANTICS: u32 = 0x0200_0000;
        const OVERLAPPED: u32 = 0x4000_0000;
        let wide = win::wide(dir);
        let event = unsafe { win::CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
        if event.is_null() || event == win::INVALID {
            return None;
        }
        let handle = unsafe {
            win::CreateFileW(
                wide.as_ptr(),
                FILE_LIST_DIRECTORY,
                FILE_SHARE_ALL,
                std::ptr::null(),
                OPEN_EXISTING,
                BACKUP_SEMANTICS | OVERLAPPED,
                std::ptr::null_mut(),
            )
        };
        if handle.is_null() || handle == win::INVALID {
            unsafe { win::CloseHandle(event) };
            return None;
        }
        let mut watch = Box::new(WinDir {
            handle,
            event,
            overlapped: win::Overlapped::new(event),
            buffer: vec![0u8; 16384],
            armed: false,
        });
        watch.arm();
        Some(watch)
    }

    fn arm(&mut self) -> bool {
        const FILTER: u32 = 0x0001 | 0x0002 | 0x0004 | 0x0008 | 0x0010;
        self.overlapped = win::Overlapped::new(self.event);
        let mut returned: u32 = 0;
        let ok = unsafe {
            win::ReadDirectoryChangesW(
                self.handle,
                self.buffer.as_mut_ptr().cast(),
                u32::try_from(self.buffer.len()).unwrap_or(u32::MAX),
                0,
                FILTER,
                &mut returned,
                &mut self.overlapped,
                std::ptr::null(),
            )
        };
        self.armed = ok != 0;
        self.armed
    }

    /// `Some((имена, переполнение))`, если с прошлого опроса пришло уведомление.
    fn poll(&mut self) -> Option<(Vec<String>, bool)> {
        const WAIT_OBJECT_0: u32 = 0;
        if !self.armed && !self.arm() {
            return None;
        }
        let state = unsafe { win::WaitForSingleObject(self.event, 0) };
        if state != WAIT_OBJECT_0 {
            return None;
        }
        let mut transferred: u32 = 0;
        let ok = unsafe { win::GetOverlappedResult(self.handle, &self.overlapped, &mut transferred, 0) };
        self.armed = false;
        let bytes = transferred as usize;
        let result = if ok == 0 || bytes == 0 {
            Some((Vec::new(), true))
        } else {
            Some((parse_names(&self.buffer, bytes.min(self.buffer.len())), false))
        };
        self.arm();
        result
    }
}

#[cfg(windows)]
impl Drop for WinDir {
    fn drop(&mut self) {
        unsafe {
            // Отмена асинхронна: буфер и OVERLAPPED нужны ядру до завершения
            // запроса, даже если его отмена уже принята.
            if self.armed {
                win::CancelIoEx(self.handle, &self.overlapped);
                let mut transferred = 0;
                win::GetOverlappedResult(self.handle, &self.overlapped, &mut transferred, 1);
            }
            win::CloseHandle(self.handle);
            win::CloseHandle(self.event);
        }
    }
}

#[cfg(windows)]
fn parse_names(buffer: &[u8], bytes: usize) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    let mut offset: usize = 0;
    loop {
        if offset + 12 > bytes {
            break;
        }
        let next =
            u32::from_le_bytes([buffer[offset], buffer[offset + 1], buffer[offset + 2], buffer[offset + 3]]) as usize;
        let name_len =
            u32::from_le_bytes([buffer[offset + 8], buffer[offset + 9], buffer[offset + 10], buffer[offset + 11]])
                as usize;
        let start = offset + 12;
        let end = (start + name_len).min(bytes);
        if end >= start && name_len.is_multiple_of(2) {
            let units: Vec<u16> =
                buffer[start..end].as_chunks::<2>().0.iter().map(|pair| u16::from_le_bytes(*pair)).collect();
            names.push(String::from_utf16_lossy(&units).to_lowercase());
        }
        if next == 0 {
            break;
        }
        offset += next;
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex as StdMutex;

    /// Подделываемый источник: отпечаток задаётся тестом напрямую, время —
    /// виртуально, поэтому проверки детерминированы без усыпления потоков.
    struct FakeSource {
        map: StdMutex<HashMap<PathBuf, Fingerprint>>,
    }

    impl FakeSource {
        fn new() -> Self {
            FakeSource { map: StdMutex::new(HashMap::new()) }
        }

        fn set(&self, path: &Path, fingerprint: Fingerprint) {
            self.map.lock().unwrap().insert(path.to_path_buf(), fingerprint);
        }
    }

    impl Source for FakeSource {
        fn fingerprint(&self, path: &Path, _root: &Path) -> Fingerprint {
            self.map.lock().unwrap().get(path).cloned().unwrap_or_else(Fingerprint::missing)
        }

        fn stat(&self, path: &Path) -> Stat {
            self.fingerprint(path, Path::new("")).stat
        }
    }

    fn fp(hash: u64, len: u64, modified: u128) -> Fingerprint {
        Fingerprint { stat: Stat { exists: true, len, modified: Some(modified), created: Some(modified) }, hash }
    }

    fn make_engine(entries: &[(&str, Fingerprint)], token: u64, paths: &[&str]) -> Engine<FakeSource> {
        let source = FakeSource::new();
        for (path, fingerprint) in entries {
            source.set(Path::new(path), fingerprint.clone());
        }
        let mut engine = Engine::new(source);
        engine.register(token, paths.iter().map(PathBuf::from).collect());
        engine
    }

    fn set_fp(engine: &Engine<FakeSource>, path: &str, fingerprint: Fingerprint) {
        engine.source.set(Path::new(path), fingerprint);
    }

    #[test]
    fn debounce_coalesces_series_and_delays_emission() {
        let path = "a/model.glb";
        let mut engine = make_engine(&[(path, fp(1, 4, 100))], 7, &[path]);
        set_fp(&engine, path, fp(2, 4, 200));
        engine.on_event(7, 100);
        engine.on_event(7, 200);
        assert!(engine.tick(499).is_empty());
        // 200 + 300: взят кандидат, выдача — только после контрольного замера.
        assert!(engine.tick(500).is_empty());
        assert!(engine.tick(549).is_empty());
        assert_eq!(engine.tick(550), vec![7]);
        assert!(engine.tick(5000).is_empty());
    }

    #[test]
    fn same_size_and_date_with_different_bytes_emits() {
        let path = "a/model.glb";
        let mut engine = make_engine(&[(path, fp(11, 4, 100))], 1, &[path]);
        set_fp(&engine, path, fp(22, 4, 100));
        engine.on_event(1, 0);
        assert_eq!(engine.tick(350), vec![1]);
    }

    #[test]
    fn identical_rewrite_and_touch_do_not_emit() {
        let path = "a/model.glb";
        let mut engine = make_engine(&[(path, fp(11, 4, 100))], 1, &[path]);
        // Те же байты, размер и дата.
        engine.on_event(1, 0);
        assert!(engine.tick(350).is_empty());
        assert!(engine.tick(10_000).is_empty());
        // Только дата изменилась (касание): содержимое то же — выдачи нет.
        set_fp(&engine, path, fp(11, 4, 999));
        engine.sweep(20_000);
        assert!(engine.tick(20_350).is_empty());
        // Снимок освежился: повторная сверка не плодит подозрений.
        engine.sweep(21_000);
        assert!(engine.tick(21_400).is_empty());
    }

    #[test]
    fn partial_write_restarts_wait() {
        let path = "a/model.glb";
        let mut engine = make_engine(&[(path, fp(1, 4, 100))], 3, &[path]);
        set_fp(&engine, path, fp(2, 4, 200));
        engine.on_event(3, 0);
        assert!(engine.tick(300).is_empty()); // кандидат взят, контроль через 50 мс
        set_fp(&engine, path, fp(3, 5, 300)); // писатель ещё работает
        assert!(engine.tick(350).is_empty()); // расхождение замеров: заново
        assert!(engine.tick(649).is_empty());
        assert!(engine.tick(650).is_empty()); // новый кандидат
        assert_eq!(engine.tick(700), vec![3]); // стабилен — выдача
    }

    #[test]
    fn deletion_and_restore_emit() {
        let path = "a/model.glb";
        let mut engine = make_engine(&[(path, fp(1, 4, 100))], 5, &[path]);
        engine.source.map.lock().unwrap().remove(Path::new(path));
        engine.on_event(5, 0);
        assert_eq!(engine.tick(350), vec![5]);
        set_fp(&engine, path, fp(1, 4, 100));
        engine.on_event(5, 1000);
        assert_eq!(engine.tick(1350), vec![5]);
    }

    #[test]
    fn retry_backoff_is_limited_then_new_change_resets() {
        let path = "a/model.glb";
        let mut engine = make_engine(&[(path, fp(1, 4, 100))], 9, &[path]);
        set_fp(&engine, path, fp(2, 4, 200));
        engine.on_event(9, 0);
        assert_eq!(engine.tick(350), vec![9]);

        engine.retry(9, 350);
        assert!(engine.tick(649).is_empty());
        assert_eq!(engine.tick(650), vec![9]); // +300

        engine.retry(9, 650);
        assert!(engine.tick(1249).is_empty());
        assert_eq!(engine.tick(1250), vec![9]); // +600

        engine.retry(9, 1250);
        assert!(engine.tick(2449).is_empty());
        assert_eq!(engine.tick(2450), vec![9]); // +1200

        // Бюджет (3 повтора) исчерпан: четвёртая команда игнорируется.
        engine.retry(9, 2450);
        assert_eq!(engine.slots[&9].stage, Stage::Suspended);
        engine.retry(9, 3000);
        assert!(engine.tick(100_000).is_empty());

        // Новая смена сбрасывает бюджет и снова выдаёт токен.
        set_fp(&engine, path, fp(3, 4, 400));
        engine.on_event(9, 100_000);
        assert_eq!(engine.tick(100_350), vec![9]);
    }

    #[test]
    fn retry_from_idle_issues_once_after_debounce() {
        let path = "a/model.glb";
        let mut engine = make_engine(&[(path, fp(1, 4, 100))], 4, &[path]);
        engine.retry(4, 0);
        assert!(engine.tick(299).is_empty());
        assert_eq!(engine.tick(300), vec![4]);
    }

    #[test]
    fn forget_cancels_pending_and_retries() {
        let path = "a/model.glb";
        let mut engine = make_engine(&[(path, fp(1, 4, 100))], 2, &[path]);
        set_fp(&engine, path, fp(2, 4, 200));
        engine.on_event(2, 0);
        engine.forget(2);
        assert!(engine.tick(10_000).is_empty());
        engine.retry(2, 20_000);
        assert!(engine.tick(30_000).is_empty());
        engine.forget(999); // неизвестный токен — без паники
    }

    #[test]
    fn several_tokens_are_isolated_by_name() {
        let one = "a/one.bin";
        let two = "a/two.bin";
        let mut engine = Engine::new(FakeSource::new());
        engine.source.set(Path::new(one), fp(1, 1, 10));
        engine.source.set(Path::new(two), fp(2, 1, 10));
        engine.register(1, vec![PathBuf::from(one)]);
        engine.register(2, vec![PathBuf::from(two)]);

        engine.source.set(Path::new(two), fp(3, 1, 20));
        engine.on_dir_event("a", &["two.bin".to_string()], false, 0);
        assert_eq!(engine.tick(350), vec![2]);

        // Переполнение очереди: подозреваются все пути каталога.
        engine.source.set(Path::new(one), fp(4, 1, 30));
        engine.on_dir_event("a", &[], true, 1000);
        let mut got = engine.tick(1350);
        got.sort_unstable();
        assert_eq!(got, vec![1]);
    }

    #[test]
    fn reregister_replaces_paths_and_baseline() {
        let old_path = "a/old.bin";
        let new_path = "b/new.bin";
        let mut engine = make_engine(&[(old_path, fp(1, 1, 10)), (new_path, fp(2, 1, 10))], 8, &[old_path]);
        engine.register(8, vec![PathBuf::from(new_path)]);
        // Старый путь больше не отслеживается.
        engine.source.set(Path::new(old_path), fp(9, 1, 20));
        engine.on_event(8, 0);
        assert!(engine.tick(350).is_empty());
        // Новый путь отслеживается от свежего снимка.
        engine.source.set(Path::new(new_path), fp(3, 1, 20));
        engine.on_event(8, 1000);
        assert_eq!(engine.tick(1350), vec![8]);
    }

    #[test]
    fn sweep_detects_missed_event_by_metadata() {
        let path = "a/model.glb";
        let mut engine = make_engine(&[(path, fp(1, 4, 100))], 6, &[path]);
        set_fp(&engine, path, fp(2, 4, 500)); // уведомление потеряно
        engine.sweep(1000);
        assert!(engine.tick(1299).is_empty());
        assert_eq!(engine.tick(1350), vec![6]);
    }

    fn wait_token(watcher: &Watcher, timeout: Duration) -> Option<u64> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(token) = watcher.try_recv() {
                return Some(token);
            }
            if Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn unique_temp_dir(tag: &str) -> PathBuf {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("faska-watch-{tag}-{}-{stamp}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Вернуть прежнее время модификации после перезаписи тем же размером:
    /// детектирование обязано сработать по содержимому, а не по дате.
    #[cfg(windows)]
    fn restore_mtime(path: &Path, when: SystemTime) {
        use std::ffi::c_void;
        use std::os::windows::ffi::OsStrExt;

        #[repr(C)]
        struct FileTime {
            low: u32,
            high: u32,
        }

        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn CreateFileW(
                name: *const u16,
                access: u32,
                share: u32,
                security: *const c_void,
                creation: u32,
                flags: u32,
                template: *mut c_void,
            ) -> *mut c_void;
            fn SetFileTime(
                handle: *mut c_void,
                creation: *const FileTime,
                access: *const FileTime,
                write: *const FileTime,
            ) -> i32;
            fn CloseHandle(handle: *mut c_void) -> i32;
        }

        let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
        wide.push(0);
        let handle = unsafe {
            CreateFileW(wide.as_ptr(), 0x4000_0000, 0x1 | 0x2 | 0x4, std::ptr::null(), 3, 0x80, std::ptr::null_mut())
        };
        if handle.is_null() || handle == (-1_isize as *mut c_void) {
            return;
        }
        let nanos = when.duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let ticks = (nanos / 100 + 116_444_736_000_000_000) as u64;
        let filetime = FileTime { low: (ticks & 0xffff_ffff) as u32, high: (ticks >> 32) as u32 };
        unsafe {
            SetFileTime(handle, &filetime, &filetime, &filetime);
            CloseHandle(handle);
        }
    }

    #[test]
    fn integration_replace_same_size_and_mtime() {
        let dir = unique_temp_dir("replace");
        let path = dir.join("model.bin");
        fs::write(&path, b"aaaa").unwrap();

        let watcher = Watcher::new();
        watcher.watch(7, vec![path.clone()]);
        watcher.sync();
        assert_eq!(watcher.try_recv(), None);

        // Замена другим содержимым того же размера с прежней датой.
        #[cfg(windows)]
        let original_mtime = fs::metadata(&path).unwrap().modified().unwrap();
        let started = Instant::now();
        fs::write(&path, b"bbbb").unwrap();
        #[cfg(windows)]
        restore_mtime(&path, original_mtime);
        assert_eq!(wait_token(&watcher, Duration::from_secs(5)), Some(7));
        // Раньше ~300 мс после записи токен прийти не может (debounce).
        assert!(started.elapsed() >= Duration::from_millis(250));

        // Перезапись теми же байтами — без выдачи.
        fs::write(&path, b"bbbb").unwrap();
        #[cfg(windows)]
        restore_mtime(&path, original_mtime);
        std::thread::sleep(Duration::from_millis(900));
        assert_eq!(watcher.try_recv(), None);

        // Удаление и восстановление — смена состояния файла.
        fs::remove_file(&path).unwrap();
        assert_eq!(wait_token(&watcher, Duration::from_secs(5)), Some(7));
        fs::write(&path, b"cccc").unwrap();
        assert_eq!(wait_token(&watcher, Duration::from_secs(5)), Some(7));

        // После forget изменений больше не замечаем.
        watcher.forget(7);
        watcher.sync();
        fs::write(&path, b"dddd").unwrap();
        std::thread::sleep(Duration::from_millis(900));
        assert_eq!(watcher.try_recv(), None);

        drop(watcher);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn integration_drop_stops_promptly_with_pending_change() {
        let dir = unique_temp_dir("drop");
        let path = dir.join("model.bin");
        fs::write(&path, b"aaaa").unwrap();
        let watcher = Watcher::new();
        watcher.watch(1, vec![path.clone()]);
        fs::write(&path, b"bbbb").unwrap();
        let started = Instant::now();
        drop(watcher);
        assert!(started.elapsed() < Duration::from_secs(2));
        let _ = fs::remove_dir_all(&dir);
    }
}
