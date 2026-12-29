use super::*;
use faska::library::{BUILDER_VERSION, PutOutcome, ThumbCache, ThumbKey};
use faska::resources::{Snapshot, prepare_until};
use queue::{Queue, Request};

type Pixels = (u32, u32, Vec<u8>);

/// Окно, контекст и движок появляются только при первом промахе кэша.
/// Движок должен освободиться раньше окна и под общим замком F3D.
struct Renderer {
    engine: Option<Engine>,
    window: GlWindow,
}

impl Renderer {
    fn new() -> Option<Self> {
        let window = GlWindow::new(0, THUMB_W, THUMB_H, None).ok()?;
        let api = Api::load().ok()?;
        let _guard = crate::f3d::f3d_lock();
        let engine = Engine::create_external_wgl(api)?;
        engine.set_light_intensity(1.25);
        Some(Self { engine: Some(engine), window })
    }

    fn draw(&self, bg: [f64; 3], path: &Path, current: &dyn Fn() -> bool) -> Option<Pixels> {
        self.window.pump();
        let _guard = crate::f3d::f3d_lock();
        if !current() {
            return None;
        }
        let engine = self.engine.as_ref()?;
        let frame = render_one(engine, bg, path);
        engine.clear_scene();
        frame
    }
}

impl Drop for Renderer {
    fn drop(&mut self) {
        let _guard = crate::f3d::f3d_lock();
        self.engine = None;
    }
}

struct Builder {
    cache: Option<ThumbCache>,
    runtime: String,
    renderer: Option<Renderer>,
}

impl Builder {
    fn get(&mut self, source: &Snapshot, q: &mut Queue, visible: bool, current: &dyn Fn() -> bool) -> Option<Pixels> {
        // У прямых импортёров нет снимка всех зависимостей. Для них нельзя
        // гарантировать актуальность дисковой записи.
        let safe = q.progress.total != 0 && source.sources().first().is_some_and(|p| p != source.path());
        let key = safe
            .then(|| {
                ThumbKey::for_snapshot(source, THUMB_W as u32, THUMB_H as u32, q.bg, BUILDER_VERSION, &self.runtime)
                    .ok()
            })
            .flatten();
        let storage = self.cache.as_ref().zip(key.as_ref());
        if let Some((cache, key)) = storage {
            match cache.get(key) {
                Ok(Some(item)) => {
                    q.progress.hits += 1;
                    return Some((item.width, item.height, item.rgba));
                }
                Ok(None) => {}
                Err(_) => q.progress.unavailable = true,
            }
        } else if safe {
            q.progress.unavailable = true;
        }
        if (!visible && storage.is_none()) || !current() {
            return None;
        }
        if self.renderer.is_none() {
            self.renderer = Renderer::new();
        }
        q.progress.rendered += 1;
        let frame = self.renderer.as_ref()?.draw(q.bg, source.path(), current)?;
        if let Some((cache, key)) = storage {
            match cache.put(key, &frame.2, current) {
                Ok(PutOutcome::Stored) => {}
                Ok(PutOutcome::StaleGeneration) => return None,
                Err(_) | Ok(PutOutcome::ExceedsLimit) => q.progress.unavailable = true,
            }
        }
        Some(frame)
    }
}

pub(super) fn run(
    rx: Receiver<Request>,
    events: Sender<Evt>,
    latest: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    cache: Option<ThumbCache>,
    runtime: String,
) {
    let mut builder = Builder { cache, runtime, renderer: None };
    let mut q = Queue::default();
    let mut notified = false;
    while !stop.load(Ordering::Acquire) {
        for req in rx.try_iter() {
            if matches!(req, Request::Start(_)) {
                notified = false;
            }
            q.update(req);
        }
        let Some((path, visible)) = q.next() else {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(req) => {
                    if matches!(req, Request::Start(_)) {
                        notified = false;
                    }
                    q.update(req);
                    continue;
                }
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => break,
            }
        };
        let generation = q.progress.generation;
        let current = || !stop.load(Ordering::Acquire) && latest.load(Ordering::Acquire) == generation;
        if !current() {
            continue;
        }
        let raw = if visible || (builder.cache.is_some() && !q.progress.unavailable) {
            prepare_until(&path, || !current())
                .ok()
                .and_then(|snapshot| builder.get(&snapshot, &mut q, visible, &current))
        } else {
            None
        };
        if !current() {
            continue;
        }
        let report = q.complete(&path, visible);
        if visible && events.send(Evt::Thumbnail { generation, path, raw }).is_err() {
            return;
        }
        if report || (q.progress.unavailable && !notified) {
            notified = q.progress.unavailable;
            if events.send(Evt::Thumbnails(q.progress)).is_err() {
                return;
            }
        }
    }
}
