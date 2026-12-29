//! Поток рендера владеет окном, контекстом, движком и активной сценой.
//! Нативные объекты не покидают поток. Пока F3D читает файл, интерфейс может
//! заменить запрос; предыдущая успешная сцена запоминается до показа новой.

use crate::camera::CamState;
use crate::f3d::{Api, Engine};
use crate::inspect::Appearance;
use crate::wgl::GlWindow;
use std::fs::File;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

#[derive(Debug)]
pub struct Request {
    pub seq: u64,
    pub path: PathBuf,
    pub view: LoadView,
    pub appearance: Appearance,
    pub start: Instant,
}

#[derive(Debug, Clone, Copy)]
pub enum LoadView {
    Open {
        pin: Option<CamState>,
        orthographic: bool,
    },
    /// Снимок из интерфейса: последняя команда камеры могла ещё не попасть в кадр.
    RestoreMaterial(CamState),
}

#[derive(Debug, Clone)]
pub struct Scene {
    pub path: PathBuf,
    pub bytes: u64,
    pub state: CamState,
    pub home: CamState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadError {
    Missing,
    Unavailable,
    Unsupported,
    Damaged,
    Render,
}

#[derive(Debug)]
pub enum Cmd {
    Load(Request),
    Fit { seq: u64, revision: u64 },
    Camera { seq: u64, state: CamState },
    Resize { x: i32, y: i32, w: i32, h: i32 },
    SetVisible(bool),
    SetBackground([f64; 3]),
    Appearance(Appearance),
    Pick { seq: u64, revision: u64, x: i32, y: i32, size: (i32, i32) },
    Shutdown,
}

#[derive(Debug)]
pub enum Evt {
    Readers(Vec<String>),
    Version(String),
    Loaded {
        seq: u64,
        scene: Scene,
        restored_material: bool,
    },
    Fitted {
        seq: u64,
        revision: u64,
        state: CamState,
    },
    Failed {
        seq: u64,
        path: PathBuf,
        error: LoadError,
        retained: Option<Scene>,
        appearance: Appearance,
    },
    Picked {
        seq: u64,
        revision: u64,
        point: Option<[f64; 3]>,
    },
    /// Миниатюра из фонового потока: `raw` — RGBA сверху вниз, `None` — не построилась.
    Thumbnail {
        generation: u64,
        path: PathBuf,
        raw: Option<(u32, u32, Vec<u8>)>,
    },
    Dropped(PathBuf),
    Input(InputEvent),
    Fatal(String),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MouseButton {
    Left,
    Middle,
}

#[derive(Debug, Clone, Copy)]
pub enum InputEvent {
    Down { button: MouseButton, x: i32, y: i32, shift: bool },
    Move { x: i32, y: i32, middle: bool, shift: bool },
    Up,
    DoubleClick { x: i32, y: i32 },
    Wheel { delta: i16, x: i32, y: i32 },
}

const STOP: u64 = u64::MAX;

#[derive(Clone, Default)]
struct Latest(Arc<AtomicU64>);

impl Latest {
    fn request(&self, seq: u64) {
        self.0.fetch_max(seq, Ordering::Release);
    }

    fn is(&self, seq: u64) -> bool {
        self.0.load(Ordering::Acquire) == seq
    }

    /// Общая последняя проверка и для SwapBuffers, и для событий результата.
    fn publish<T>(&self, seq: u64, action: impl FnOnce() -> T) -> Option<T> {
        self.is(seq).then(action)
    }
}

pub struct WorkerHandle {
    pub cmd: Sender<Cmd>,
    latest: Latest,
    events: Option<Receiver<Evt>>,
    /// Клон отправителя для потока миниатюр. При закрытии окна отпускается
    /// (`release_event_sender`): иначе канал никогда не отключится.
    event_sender: Option<Sender<Evt>>,
    join: Option<std::thread::JoinHandle<()>>,
}

impl WorkerHandle {
    pub fn spawn(parent: isize) -> Self {
        let (cmd, rx) = mpsc::channel();
        let (tx, events) = mpsc::channel();
        let event_sender = tx.clone();
        let latest = Latest::default();
        let gate = latest.clone();
        let join = std::thread::Builder::new()
            .name("f3d-render".into())
            .spawn(move || {
                if let Err(error) = thread_main(parent, rx, &tx, gate) {
                    let _ = tx.send(Evt::Fatal(error));
                }
            })
            .expect("render thread");
        Self { cmd, latest, events: Some(events), event_sender: Some(event_sender), join: Some(join) }
    }

    pub fn take_events(&mut self) -> Option<Receiver<Evt>> {
        self.events.take()
    }

    /// Клон отправителя событий: второму потоку (миниатюры) нужен тот же канал.
    pub fn event_sender(&self) -> Sender<Evt> {
        self.event_sender.clone().expect("event sender released only on shutdown")
    }

    /// Отпустить клон отправителя при закрытии: канал отключится, когда
    /// отпустит свой клон и поток миниатюр.
    pub fn release_event_sender(&mut self) {
        self.event_sender = None;
    }

    pub fn send(&self, cmd: Cmd) {
        match &cmd {
            Cmd::Load(req) => self.latest.request(req.seq),
            Cmd::Shutdown => self.latest.request(STOP),
            _ => {}
        }
        let _ = self.cmd.send(cmd);
    }

    pub fn stopped(&self) -> bool {
        self.join.as_ref().is_none_or(|thread| thread.is_finished())
    }

    /// Вызывается только после отключения канала событий: владелец HWND
    /// продолжает обрабатывать оконные сообщения во время завершения F3D.
    pub fn join(&mut self) {
        if let Some(thread) = self.join.take()
            && thread.join().is_err()
        {
            eprintln!("Render thread panicked");
        }
    }
}

impl Drop for WorkerHandle {
    fn drop(&mut self) {
        self.send(Cmd::Shutdown);
        if self.stopped() {
            self.join();
        }
    }
}

fn inspect(path: &Path, engine: &Engine) -> Result<u64, LoadError> {
    let file = File::open(path).map_err(|e| match e.kind() {
        ErrorKind::NotFound => LoadError::Missing,
        _ => LoadError::Unavailable,
    })?;
    let meta = file.metadata().map_err(|_| LoadError::Unavailable)?;
    if !meta.is_file() {
        return Err(LoadError::Unavailable);
    }
    if !engine.supports(path) {
        return Err(LoadError::Unsupported);
    }
    Ok(meta.len())
}

/// До вызова present загруженная модель остаётся кандидатом. Даже если
/// следующая загрузка не удастся, возвращаться надо к показанной модели.
fn prepare(engine: &Engine, req: &Request, resident: &mut bool, shown: Option<&Scene>) -> Result<Scene, LoadError> {
    let mut load = || {
        let bytes = inspect(&req.path, engine)?;
        *resident = false;
        if !engine.load_model(&req.path, req.appearance) {
            return Err(LoadError::Damaged);
        }
        Ok(bytes)
    };
    let (bytes, home, state) = match req.view {
        LoadView::Open { pin, orthographic } => {
            let bytes = load()?;
            let home = engine.home(orthographic);
            (bytes, home, home.for_file(pin))
        }
        LoadView::RestoreMaterial(state) => {
            // Проверяем, что восстанавливаем показанный файл, до очистки сцены.
            let scene = shown.filter(|s| s.path == req.path).ok_or(LoadError::Unavailable)?;
            (load()?, scene.home, state)
        }
    };
    engine.apply_state(&state);
    Ok(Scene { path: req.path.clone(), bytes, state, home })
}

fn restore(engine: &Engine, scene: &mut Scene, appearance: Appearance) -> bool {
    // При откате файл читается заново: его размер мог измениться на диске.
    let Ok(bytes) = inspect(&scene.path, engine) else { return false };
    if !engine.load_model(&scene.path, appearance) {
        return false;
    }
    scene.bytes = bytes;
    engine.apply_state(&scene.state);
    true
}

/// При включённой диагностике записываем отметки показа, включая простой
/// между ними. Расчёт p95 только для непрерывного вращения — в bench.rs.
struct Trace {
    file: Option<File>,
    start: Instant,
    frames: u64,
}

impl Trace {
    fn new() -> Self {
        let file = std::env::var_os("F3D_UI_PERF").and_then(|path| {
            // Никогда не перезаписываем существующий файл, даже по ошибочному пути.
            File::create_new(path).map_err(|e| eprintln!("Cannot create performance log: {e}")).ok()
        });
        Self { file, start: Instant::now(), frames: 0 }
    }

    fn log(&mut self, event: &str, seq: u64, detail: std::fmt::Arguments<'_>) {
        if let Some(file) = &mut self.file {
            let _ = writeln!(
                file,
                "us={} event={event} seq={seq} frames={} {detail}",
                self.start.elapsed().as_micros(),
                self.frames
            );
        }
    }

    fn frame(&mut self, seq: u64, size: (i32, i32), state: CamState) {
        self.frames += 1;
        self.log("frame", seq, format_args!("width={} height={} camera={state:?}", size.0, size.1));
    }
}

fn thread_main(parent: isize, rx: Receiver<Cmd>, tx: &Sender<Evt>, latest: Latest) -> Result<(), String> {
    if parent == 0 {
        return Err("GPUI window handle missing".into());
    }
    let mut trace = Trace::new();
    // Обратный порядок удаления: сначала движок и DLL, затем текущий контекст.
    let window = GlWindow::new(parent, 16, 16, Some(tx.clone()))?;
    let engine = {
        let _guard = crate::f3d::f3d_lock();
        let engine = Engine::create_external_wgl(Api::load()?).ok_or("Cannot create F3D engine with external WGL")?;
        let _ = tx.send(Evt::Version(engine.version()));
        let _ = tx.send(Evt::Readers(engine.reader_extensions()));
        engine
    };
    trace.log("ready", 0, format_args!("{}", window.driver()));

    let mut shown: Option<Scene> = None;
    let mut waiting: Option<Request> = None;
    let mut resident = false;
    let mut active = 0;
    let mut appearance = Appearance::default();
    let mut size = (0, 0);
    let mut rect = [0; 4];
    let mut visible = true;
    let mut dirty = false;
    let debug = std::env::var_os("F3D_UI_DEBUG").is_some();
    'render: loop {
        dirty |= window.pump();
        let first = match rx.recv_timeout(Duration::from_millis(8)) {
            Ok(cmd) => Some(cmd),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        // Последовательности вызовов движка в этом потоке и в потоке
        // миниатюр не должны пересекаться (см. f3d::F3D_LOCK). Ожидание
        // команд замка не держит: ждём только обработки полученной пачки.
        let _guard = crate::f3d::f3d_lock();
        // Все ожидающие движения применяем к одному кадру. Новая загрузка
        // замещает предыдущую и не ждёт команд камеры от старой модели.
        for cmd in first.into_iter().chain(rx.try_iter()) {
            match cmd {
                Cmd::Shutdown => break 'render,
                Cmd::Load(req) => {
                    if latest.is(req.seq) {
                        waiting = Some(req);
                    }
                }
                Cmd::Resize { x, y, w, h } => {
                    rect = [x, y, w, h];
                    if size != (w, h) {
                        size = (w, h);
                        engine.set_size(w, h);
                        dirty = true;
                    }
                }
                Cmd::SetVisible(show) => visible = show,
                Cmd::SetBackground(rgb) => {
                    engine.set_background(rgb);
                    dirty = true;
                }
                Cmd::Appearance(next) => {
                    engine.apply_appearance(next);
                    appearance = next;
                    trace.log("appearance", active, format_args!("{appearance:?}"));
                    dirty = true;
                }
                Cmd::Camera { seq, state } if seq == active => {
                    if let Some(scene) = &mut shown {
                        // Камера нужна и при откате новой загрузки, если запрос
                        // пришёл в одной пачке с последним движением.
                        scene.state = state;
                        if resident {
                            engine.apply_state(&state);
                            dirty = true;
                        }
                    }
                }
                Cmd::Fit { seq, revision } if seq == active && latest.is(seq) => {
                    if let Some(scene) = &mut shown {
                        let state = engine.fit(&scene.state);
                        engine.apply_state(&state);
                        scene.state = state;
                        dirty = true;
                        latest.publish(seq, || {
                            let _ = tx.send(Evt::Fitted { seq, revision, state });
                        });
                    }
                }
                Cmd::Pick { seq, revision, x, y, size: requested }
                    if seq == active && latest.is(seq) && shown.is_some() && size == requested =>
                {
                    let point = engine.pick_surface(x, size.1 - 1 - y);
                    trace.log("pick", seq, format_args!("x={x} y={y} point={point:?}"));
                    if debug {
                        eprintln!("pick seq={seq} x={x} y={y} point={point:?}");
                    }
                    latest.publish(seq, || {
                        let _ = tx.send(Evt::Picked { seq, revision, point });
                    });
                    dirty = true;
                }
                _ => {}
            }
        }
        if latest.is(STOP) {
            break;
        }
        let on_screen = window.sync(rect, visible && shown.is_some());
        if size.0 < 2 || size.1 < 2 {
            continue;
        }
        if let Some(req) = waiting.take() {
            let seq = req.seq;
            if !latest.is(seq) {
                continue;
            }
            let restored_material = matches!(req.view, LoadView::RestoreMaterial(_));
            trace.log("load", seq, format_args!("restore_material={restored_material} {:?}", req.appearance));
            let candidate = prepare(&engine, &req, &mut resident, shown.as_ref());
            if !latest.is(seq) {
                trace.log("discard", seq, format_args!(""));
                continue;
            }
            let error = match candidate {
                Ok(scene) if engine.render() => {
                    // Запрос мог измениться и во время первого рендера.
                    match latest.publish(seq, || window.present()) {
                        None => continue,
                        Some(true) => {
                            active = seq;
                            appearance = req.appearance;
                            resident = true;
                            dirty = false;
                            trace.frame(seq, size, scene.state);
                            trace.log("loaded", seq, format_args!("elapsed_us={}", req.start.elapsed().as_micros()));
                            shown = Some(scene.clone());
                            latest.publish(seq, || {
                                let _ = tx.send(Evt::Loaded { seq, scene, restored_material });
                            });
                            continue;
                        }
                        Some(false) => LoadError::Render,
                    }
                }
                Ok(_) => LoadError::Render,
                Err(error) => error,
            };
            if !resident && let Some(scene) = &mut shown {
                resident = restore(&engine, scene, appearance);
                if !resident {
                    shown = None;
                }
                dirty = true;
            }
            if !latest.is(seq) {
                continue;
            }
            active = seq;
            trace.log("failed", seq, format_args!("error={error:?} retained={resident}"));
            latest.publish(seq, || {
                let _ = tx.send(Evt::Failed { seq, path: req.path, error, retained: shown.clone(), appearance });
            });
        }
        if dirty
            && on_screen
            && resident
            && latest.is(active)
            && let Some(scene) = &shown
        {
            if !engine.render() {
                return Err("F3D failed to render the model".into());
            }
            match latest.publish(active, || window.present()) {
                Some(true) => {
                    trace.frame(active, size, scene.state);
                    dirty = false;
                }
                Some(false) => return Err("SwapBuffers failed".into()),
                None => {}
            }
        }
    }
    let _guard = crate::f3d::f3d_lock();
    drop(engine);
    drop(window);
    trace.log("stopped", active, format_args!(""));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "Requires a Windows desktop with WGL and F3D 3.5"]
    fn material_reload_keeps_the_resident_scene_on_missing_file() {
        let _guard = crate::f3d::f3d_lock();
        let dir = std::env::temp_dir().join(format!("f3d-ui-reload-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("plate.obj");
        let model = "v -1 -1 0\nv 1 -1 0\nv 1 1 0\nv -1 1 0\nf 1 2 3 4\n";
        std::fs::write(&path, model).unwrap();
        let window = GlWindow::new(0, 320, 180, None).unwrap();
        let engine = Engine::create_external_wgl(Api::load().unwrap()).unwrap();
        engine.set_size(320, 180);
        let clay = Appearance { clay: true, edges: true, light: 0.75, ..Appearance::default() };
        let mut req = Request {
            seq: 1,
            path: path.clone(),
            view: LoadView::Open { pin: None, orthographic: false },
            appearance: clay,
            start: Instant::now(),
        };
        let mut resident = false;
        let mut scene = prepare(&engine, &req, &mut resident, None).unwrap();
        scene.state.orbit(18.0, -11.0);
        engine.apply_state(&scene.state);
        let frame = || engine.render_rgba(320, 180).unwrap().2;
        let before = frame();
        resident = true;

        // Имитируем исчезновение только созданной для этого теста модели.
        std::fs::remove_file(&path).unwrap();
        req.view = LoadView::RestoreMaterial(scene.state);
        req.appearance = Appearance::default();
        assert_eq!(prepare(&engine, &req, &mut resident, Some(&scene)).unwrap_err(), LoadError::Missing);
        assert!(resident);
        assert!(frame() == before, "A failed preflight must leave the displayed frame intact");

        // После возврата файла сохраняются оба ракурса. Откат к глине
        // восстанавливает кадр и обновляет сведения о перечитанном файле.
        let replacement = format!("{model}# updated\n");
        std::fs::write(&path, &replacement).unwrap();
        let original = prepare(&engine, &req, &mut resident, Some(&scene)).unwrap();
        assert_eq!(original.home, scene.home);
        assert_eq!(original.state, scene.state);
        assert!(frame() != before);
        assert!(restore(&engine, &mut scene, clay));
        assert_eq!(scene.bytes, replacement.len() as u64);
        assert!(frame() == before, "Rollback must restore the previous camera and material");
        drop(engine);
        drop(window);
        assert_eq!(std::fs::read_to_string(path).unwrap(), replacement);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_latest_load_can_publish_a_frame_or_error() {
        let latest = Latest::default();
        let mut frames = Vec::new();
        let mut errors = Vec::new();
        latest.request(1);
        latest.publish(1, || frames.push('A'));
        latest.request(2);
        assert!(latest.is(2));
        let next = latest.clone();
        std::thread::spawn(move || next.request(3)).join().unwrap();
        latest.publish(2, || frames.push('B'));
        latest.publish(2, || errors.push('B'));
        latest.publish(3, || frames.push('C'));
        latest.publish(2, || errors.push('B'));
        assert_eq!(frames, ['A', 'C']);
        assert!(errors.is_empty());
    }

    #[test]
    fn shutdown_cancels_pending_results() {
        let latest = Latest::default();
        latest.request(1);
        latest.request(STOP);
        latest.request(2);
        assert!(latest.is(STOP));
        assert_eq!(latest.publish(1, || true), None);
        assert_eq!(latest.publish(2, || true), None);
    }
}
