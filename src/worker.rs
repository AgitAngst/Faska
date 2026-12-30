//! Один поток владеет окном и всеми контекстами показа. Файловый поток
//! готовит снимки вне замка F3D. У каждой стороны своё поколение запросов.

use crate::camera::CamState;
use crate::capture;
use crate::f3d::f3d_lock;
use crate::inspect::Appearance;
use crate::render::{Composition, Guides, Layer, View};
use crate::wgl::GlWindow;
use faska::animation::{Action, Player, Problem, Track};
use faska::compare::{Comparison, Layout, Pair, Side};
use faska::resources::{self, Snapshot};
pub use faska::review::Failure as LoadError;
use faska::surface;
use faska::surface::highlight::{Failure as HighlightFailure, Focus, Highlight};
use std::fs::File;
use std::io::Write;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Debug)]
pub struct Request {
    pub seq: u64,
    pub side: Side,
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
        keep_pair: bool,
    },
    Reload {
        automatic: bool,
    },
    /// Снимок из интерфейса: последняя команда камеры могла ещё не попасть в кадр.
    RestoreMaterial(CamState),
}

#[derive(Debug, Clone)]
pub struct Scene {
    pub version: u64,
    pub path: PathBuf,
    pub bytes: u64,
    pub source: Snapshot,
    pub state: CamState,
    pub home: CamState,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stamp {
    pub versions: Pair<Option<u64>>,
    pub layout: Layout,
    pub view: View,
    /// Во время воспроизведения снимаем последний показанный кадр.
    pub pose: Option<u64>,
    pub surface: surface::Settings,
    pub highlight: Option<HighlightStamp>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ticket {
    pub id: u64,
    pub report: u64,
    pub seq: u64,
    pub side: Side,
    pub versions: Pair<Option<u64>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HighlightStamp {
    pub ticket: Ticket,
    pub pose: u64,
    pub revision: u64,
}

#[derive(Debug, Clone)]
pub struct HighlightRequest {
    pub stamp: HighlightStamp,
    pub focus: Focus,
    pub data: Arc<Highlight>,
    pub start: Instant,
}

#[derive(Debug)]
pub struct SurfaceData {
    pub source: Arc<surface::Source>,
    indices: Arc<[usize]>,
    time: f64,
    geometry: surface::Geometry,
    maps: surface::Images,
}

impl SurfaceData {
    pub fn prepare(
        source: Arc<surface::Source>,
        settings: surface::Settings,
        player: &Player,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Self, surface::Error> {
        let indices = player.tracks.0.selected.clone();
        let time = player.time(Side::A);
        let geometry = source.build(settings, &indices, time, cancelled)?;
        let maps = source.images(&geometry, crate::wic::rgba, cancelled)?;
        Ok(Self { source, indices, time, geometry, maps })
    }
}

#[derive(Debug)]
pub struct SurfaceRequest {
    pub id: u64,
    pub version: u64,
    pub settings: surface::Settings,
    pub prepared: Option<Box<SurfaceData>>,
}

#[derive(Debug)]
pub struct Prepared {
    request: Request,
    data: Result<Option<Snapshot>, (LoadError, PathBuf, Option<Snapshot>)>,
}

#[derive(Debug)]
pub struct ResultView {
    pub seq: u64,
    pub side: Side,
    pub scenes: Pair<Option<Scene>>,
    pub appearance: Appearance,
    pub motion: Motion,
    pub error: Option<(LoadError, PathBuf)>,
    pub rejected: Option<Snapshot>,
}

#[derive(Debug, Clone, Default)]
pub struct Motion {
    pub player: Player,
    pub pose: u64,
}

#[derive(Debug)]
pub enum Cmd {
    Freeze(Ticket),
    Highlight(Box<HighlightRequest>),
    EndHighlight,
    Thumbnails(crate::thumbs::Progress),
    Surface(SurfaceRequest),
    ClearSurface,
    Load(Request),
    Prepared(Box<Prepared>),
    Cancel { side: Side, seq: u64 },
    Swap,
    Compare(Option<Comparison>),
    Guides(Guides),
    Playback { versions: Pair<Option<u64>>, seek: Option<u64>, action: Action },
    Capture { seq: u64, stamp: Box<Stamp>, target: capture::Target, alpha: bool },
    Fit { seq: u64, revision: u64 },
    Camera { seq: u64, state: CamState },
    Resize { x: i32, y: i32, w: i32, h: i32 },
    SetVisible(bool),
    SetBackground([f64; 3]),
    Appearance(Appearance),
    Pick { seq: u64, revision: u64, x: i32, y: i32, layout: Layout },
    Shutdown,
}

#[derive(Debug)]
pub enum Evt {
    Frozen {
        ticket: Ticket,
        motion: Box<Motion>,
    },
    Highlighted {
        stamp: HighlightStamp,
        result: Result<Focus, HighlightFailure>,
    },
    Thumbnails(crate::thumbs::Progress),
    Surface {
        id: u64,
        version: u64,
        settings: surface::Settings,
        result: Result<surface::Info, surface::Error>,
    },
    Readers(Vec<String>),
    Version(String),
    Result(Box<ResultView>),
    Playback {
        versions: Pair<Option<u64>>,
        motion: Box<Motion>,
    },
    Captured(Result<(), capture::Error>),
    ReviewReady,
    Fitted {
        seq: u64,
        revision: u64,
        state: CamState,
    },
    Picked {
        seq: u64,
        revision: u64,
        version: Option<u64>,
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

type Selection = (Ticket, u64);

#[derive(Default)]
struct Loads {
    requested: Pair<u64>,
    published: Pair<u64>,
}

#[derive(Clone, Default)]
struct Latest {
    loads: Arc<Mutex<Loads>>,
    seek: Arc<Mutex<u64>>,
    selection: Arc<Mutex<Option<Selection>>>,
}

impl Latest {
    fn highlight(&self, value: Option<Selection>) {
        *self.selection.lock().unwrap_or_else(|e| e.into_inner()) = value;
    }

    fn publish_highlight<T>(&self, ticket: Ticket, revision: u64, action: impl FnOnce() -> T) -> Option<T> {
        let active = self.selection.lock().unwrap_or_else(|e| e.into_inner());
        (*active == Some((ticket, revision)) && self.current() == ticket.seq && ticket.seq != STOP).then(action)
    }

    fn matches_capture(&self, seq: u64, stamp: Stamp) -> bool {
        let active = self.selection.lock().unwrap_or_else(|e| e.into_inner());
        *active == stamp.highlight.map(|s| (s.ticket, s.revision)) && self.current() == seq
    }

    fn seek(&self, id: u64) {
        *self.seek.lock().unwrap_or_else(|e| e.into_inner()) = id;
    }

    fn if_current<T>(&self, seek: Option<u64>, action: impl FnOnce() -> T) -> Option<T> {
        let Some(id) = seek else { return Some(action()) };
        let value = self.seek.lock().unwrap_or_else(|e| e.into_inner());
        (*value == id).then(action)
    }

    fn request(&self, side: Side, seq: u64) {
        let mut ids = self.loads.lock().unwrap_or_else(|e| e.into_inner());
        ids.requested[side] = ids.requested[side].max(seq);
    }

    /// После показа кадра окно обязано принять смену сцены, даже если
    /// пользователь успел уйти из отчёта до разбора сообщения.
    fn cancel_unpublished(&self, side: Side, seq: u64, next: u64) -> bool {
        let mut ids = self.loads.lock().unwrap_or_else(|e| e.into_inner());
        if ids.requested[side] != seq || ids.published[side] == seq {
            return false;
        }
        ids.requested[side] = next;
        true
    }

    fn is(&self, side: Side, seq: u64) -> bool {
        self.loads.lock().unwrap_or_else(|e| e.into_inner()).requested[side] == seq
    }

    fn current(&self) -> u64 {
        let ids = self.loads.lock().unwrap_or_else(|e| e.into_inner());
        ids.requested.0.max(ids.requested.1)
    }

    /// Сериализуем регистрацию запроса с последней проверкой и показом.
    /// Чтение файлов, рендер и разрушение движков всегда вне этого участка.
    fn publish<T>(&self, side: Side, seq: u64, action: impl FnOnce() -> T) -> Option<T> {
        let mut ids = self.loads.lock().unwrap_or_else(|e| e.into_inner());
        if ids.requested[side] != seq || ids.requested.0 == STOP || ids.requested.1 == STOP {
            return None;
        }
        let result = action();
        ids.published[side] = seq;
        Some(result)
    }
}

pub struct WorkerHandle {
    pub cmd: Sender<Cmd>,
    reader: Sender<Request>,
    latest: Latest,
    events: Option<Receiver<Evt>>,
    /// Клон отправителя для потока миниатюр. При закрытии окна отпускается
    /// (`release_event_sender`): иначе канал никогда не отключится.
    event_sender: Option<Sender<Evt>>,
    join: Option<std::thread::JoinHandle<()>>,
}

impl WorkerHandle {
    pub fn cancel_unpublished(&self, side: Side, seq: u64, next: u64) -> bool {
        if !self.latest.cancel_unpublished(side, seq, next) {
            return false;
        }
        self.send(Cmd::Cancel { side, seq: next });
        true
    }

    pub fn spawn(parent: isize) -> Self {
        let (cmd, rx) = mpsc::channel();
        let (reader, requests) = mpsc::channel();
        let (tx, events) = mpsc::channel();
        let event_sender = tx.clone();
        let latest = Latest::default();
        let reader_gate = latest.clone();
        let ready = cmd.clone();
        let alive = tx.clone();
        std::thread::Builder::new()
            .name("faska-files".into())
            .spawn(move || {
                read_files(requests, ready, reader_gate);
                drop(alive);
            })
            .expect("source file thread");
        let gate = latest.clone();
        let join = std::thread::Builder::new()
            .name("f3d-render".into())
            .spawn(move || {
                if let Err(error) = thread_main(parent, rx, &tx, gate) {
                    let _ = tx.send(Evt::Fatal(error));
                }
            })
            .expect("render thread");
        Self { cmd, reader, latest, events: Some(events), event_sender: Some(event_sender), join: Some(join) }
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
            Cmd::Freeze(ticket) => self.latest.highlight(Some((*ticket, 0))),
            Cmd::Highlight(request) => {
                let s = request.stamp;
                self.latest.highlight(Some((s.ticket, s.revision)));
            }
            Cmd::EndHighlight
            | Cmd::Load(_)
            | Cmd::Cancel { .. }
            | Cmd::Swap
            | Cmd::Compare(_)
            | Cmd::Playback { .. }
            | Cmd::Shutdown => self.latest.highlight(None),
            _ => {}
        }
        match cmd {
            Cmd::Load(req) => {
                self.latest.request(req.side, req.seq);
                let _ = self.reader.send(req);
                return;
            }
            Cmd::Cancel { side, seq } => self.latest.request(side, seq),
            Cmd::Playback { seek: Some(id), .. } => self.latest.seek(id),
            Cmd::Shutdown => {
                for side in Side::BOTH {
                    self.latest.request(side, STOP);
                }
            }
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

fn read_files(requests: Receiver<Request>, ready: Sender<Cmd>, latest: Latest) {
    while latest.current() != STOP {
        let request = match requests.recv_timeout(Duration::from_millis(50)) {
            Ok(req) => req,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        if !latest.is(request.side, request.seq) {
            continue;
        }
        let data = if matches!(request.view, LoadView::RestoreMaterial(_)) {
            File::open(&request.path).map(|_| None).map_err(|e| (LoadError::from(e.kind()), request.path.clone(), None))
        } else {
            resources::prepare_for_view(&request.path, || !latest.is(request.side, request.seq))
                .map(Some)
                .map_err(|e| (LoadError::from(e.kind), e.path, e.partial))
        };
        if latest.is(request.side, request.seq)
            && ready.send(Cmd::Prepared(Box::new(Prepared { request, data }))).is_err()
        {
            return;
        }
    }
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

mod deck;
use deck::Deck;

fn thread_main(parent: isize, rx: Receiver<Cmd>, tx: &Sender<Evt>, latest: Latest) -> Result<(), String> {
    if parent == 0 {
        return Err("GPUI window handle missing".into());
    }
    let mut trace = Trace::new();
    let window = GlWindow::new(parent, 16, 16, Some(tx.clone()))?;
    let mut deck = Deck::new(&window, tx)?;
    trace.log("ready", 0, format_args!("{}", window.driver()));
    let mut waiting: Pair<Option<Box<Prepared>>> = Pair::default();
    let mut rect = [0; 4];
    let mut visible = true;
    let mut dirty = false;
    let mut clock = PlaybackClock::default();
    'render: loop {
        dirty |= window.pump();
        let first = match rx.recv_timeout(Duration::from_millis(8)) {
            Ok(cmd) => Some(cmd),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        if latest.current() == STOP {
            break;
        }
        for cmd in first.into_iter().chain(rx.try_iter()) {
            match cmd {
                Cmd::Shutdown => break 'render,
                Cmd::Freeze(ticket) => {
                    deck.freeze(ticket, &latest, &mut trace);
                    clock.reset();
                }
                Cmd::Highlight(request) => {
                    let _guard = f3d_lock();
                    if deck.show_highlight(*request, &latest, &mut trace, || window.present()) {
                        dirty = false;
                    }
                }
                Cmd::EndHighlight => {
                    let _guard = f3d_lock();
                    dirty |= deck.end_highlight(&mut trace, latest.current());
                }
                Cmd::Thumbnails(p) => trace.log(
                    "thumbnails",
                    p.generation,
                    format_args!(
                        "done={} total={} hits={} rendered={} unavailable={}",
                        p.done, p.total, p.hits, p.rendered, p.unavailable
                    ),
                ),
                Cmd::Prepared(item) => {
                    let side = item.request.side;
                    if latest.is(side, item.request.seq) {
                        waiting[side] = Some(item);
                    }
                }
                Cmd::Cancel { side, .. } => waiting[side] = None,
                Cmd::Resize { x, y, w, h } => {
                    rect = [x, y, w, h];
                    if deck.size != (w, h) {
                        deck.size = (w, h);
                        dirty = true;
                    }
                }
                Cmd::SetVisible(show) => {
                    dirty |= show && !visible;
                    visible = show;
                }
                Cmd::Compare(compare) => {
                    dirty |= deck.comparison != compare;
                    deck.compare(compare);
                }
                Cmd::ClearSurface => {
                    let _guard = f3d_lock();
                    dirty |= deck.clear_surface();
                }
                Cmd::Surface(req) => {
                    let _guard = f3d_lock();
                    if deck.switch_surface(req, &latest, &mut trace) {
                        dirty = false;
                    }
                    clock.reset();
                }
                Cmd::Playback { versions, seek, action } => {
                    if versions == deck.stamp().versions && latest.if_current(seek, || ()).is_some() {
                        let _guard = f3d_lock();
                        if deck.playback(Some(action), Duration::ZERO, &latest, seek, &mut trace) {
                            dirty = false;
                        }
                        clock.reset();
                    }
                }
                Cmd::Guides(next) => {
                    dirty |= deck.guides != next;
                    deck.guides = next;
                }
                Cmd::Swap => {
                    deck.swap();
                    trace.log("swap", latest.current(), format_args!(""));
                    dirty = true;
                }
                Cmd::SetBackground(rgb) => {
                    deck.view.background = rgb;
                    dirty = true;
                }
                Cmd::Appearance(next) => {
                    deck.view.appearance = next;
                    trace.log("appearance", latest.current(), format_args!("{next:?}"));
                    dirty = true;
                }
                Cmd::Camera { seq, state } if seq == latest.current() => {
                    deck.view.camera = state;
                    dirty = true;
                }
                Cmd::Fit { seq, revision } if seq == latest.current() => {
                    let _guard = f3d_lock();
                    if let Some(state) = deck.fit() {
                        let _ = tx.send(Evt::Fitted { seq, revision, state });
                        // Интерфейс применит ответ только при совпадении ревизии.
                        dirty = true;
                    }
                }
                Cmd::Pick { seq, revision, x, y, layout } if seq == latest.current() => {
                    let _guard = f3d_lock();
                    let scene = deck.composition();
                    if layout == scene.layout {
                        let version = layout.hit(x, y).and_then(|(side, _, _)| scene.layers[side].map(|l| l.version));
                        let point = scene.pick(x, y);
                        trace.log("pick", seq, format_args!("x={x} y={y} point={point:?}"));
                        let _ = tx.send(Evt::Picked { seq, revision, version, point });
                    } else {
                        let _ = tx.send(Evt::Picked { seq, revision, version: None, point: None });
                    }
                }
                Cmd::Capture { seq, stamp, target, alpha } => {
                    let result = deck.capture(&latest, seq, *stamp, alpha);
                    let sender = tx.clone();
                    std::thread::spawn(move || {
                        let done = result.and_then(|(frame, png)| target.write(parent, &frame, &png));
                        let _ = sender.send(Evt::Captured(done));
                    });
                }
                _ => {}
            }
        }
        let on_screen = window.sync(rect, visible && deck.has_model());
        if deck.size.0 < 2 || deck.size.1 < 2 {
            clock.reset();
            continue;
        }
        for side in Side::BOTH {
            if let Some(prepared) = waiting[side].take()
                && latest.is(side, prepared.request.seq)
            {
                let _guard = f3d_lock();
                if deck.commit(*prepared, &latest, &mut trace) {
                    dirty = false;
                }
                clock.reset();
            }
        }
        if let Some(elapsed) = clock.elapsed(Instant::now(), on_screen && deck.motion.player.playing) {
            let _guard = f3d_lock();
            if deck.playback(None, elapsed, &latest, None, &mut trace) {
                dirty = false;
            }
        }
        if dirty && on_screen && deck.has_model() && latest.current() != STOP {
            let _guard = f3d_lock();
            if deck.highlighted() {
                deck.redraw_highlight(&latest, &mut trace);
                dirty = false;
                continue;
            }
            if deck.draw_with(&deck.motion.player, deck.guides).is_none() {
                if !deck.clear_surface() || deck.draw_with(&deck.motion.player, deck.guides).is_none() {
                    return Err("F3D failed to render the model".into());
                }
                let _ = tx.send(Evt::Surface {
                    id: 0,
                    version: deck.stamp().versions.0.unwrap_or(0),
                    settings: Default::default(),
                    result: Err(surface::Error::Render),
                });
            }
            if !window.present() {
                return Err("SwapBuffers failed".into());
            }
            trace.frame(latest.current(), deck.size, deck.view.camera);
            dirty = false;
        }
    }
    drop(deck);
    drop(window);
    trace.log("stopped", latest.current(), format_args!(""));
    Ok(())
}

#[derive(Default)]
struct PlaybackClock(Option<Instant>);

impl PlaybackClock {
    fn reset(&mut self) {
        self.0 = None;
    }

    fn elapsed(&mut self, now: Instant, visible_and_playing: bool) -> Option<Duration> {
        if !visible_and_playing {
            self.reset();
            return None;
        }
        let previous = *self.0.get_or_insert(now);
        let dt = now.saturating_duration_since(previous);
        if dt < Duration::from_micros(16_000) {
            return None;
        }
        self.0 = Some(now);
        Some(dt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playback_clock_excludes_hidden_and_paused_time() {
        let mut clock = PlaybackClock::default();
        let mut now = Instant::now();
        assert_eq!(clock.elapsed(now, true), None);
        for _ in 0..2 {
            now += Duration::from_millis(20);
            assert_eq!(clock.elapsed(now, true), Some(Duration::from_millis(20)));
            for _ in 0..1000 {
                now += Duration::from_millis(10);
                assert_eq!(clock.elapsed(now, false), None);
            }
            assert_eq!(clock.elapsed(now, true), None);
        }
    }

    #[test]
    fn only_latest_load_can_publish_a_frame_or_error() {
        let latest = Latest::default();
        let mut frames = Vec::new();
        let mut errors = Vec::new();
        latest.request(Side::A, 1);
        latest.publish(Side::A, 1, || frames.push('A'));
        latest.request(Side::B, 2);
        assert!(latest.is(Side::B, 2));
        let next = latest.clone();
        std::thread::spawn(move || next.request(Side::B, 3)).join().unwrap();
        latest.publish(Side::B, 2, || frames.push('B'));
        latest.publish(Side::B, 2, || errors.push('B'));
        latest.publish(Side::B, 3, || frames.push('C'));
        latest.publish(Side::B, 2, || errors.push('B'));
        assert!(latest.is(Side::A, 1));
        assert_eq!(frames, ['A', 'C']);
        assert!(errors.is_empty());
    }

    #[test]
    fn leaving_a_folder_report_cancels_only_an_unpublished_request() {
        let latest = Latest::default();
        latest.request(Side::A, 1);
        assert!(latest.cancel_unpublished(Side::A, 1, 2));
        assert_eq!(latest.publish(Side::A, 1, || ()), None);
        latest.request(Side::A, 3);
        assert!(!latest.cancel_unpublished(Side::A, 1, 4));
        assert_eq!(latest.publish(Side::A, 3, || ()), Some(()));
        assert!(!latest.cancel_unpublished(Side::A, 3, 4));
        assert_eq!(latest.current(), 3);
    }

    #[test]
    fn shutdown_cancels_pending_results() {
        let latest = Latest::default();
        latest.request(Side::A, 1);
        latest.request(Side::A, STOP);
        latest.request(Side::B, 2);
        assert_eq!(latest.current(), STOP);
        assert_eq!(latest.publish(Side::A, 1, || true), None);
        assert_eq!(latest.publish(Side::B, 2, || true), None);
    }
}
