//! Фоновые миниатюры: отдельный поток со своим скрытым окном и движком F3D.
//! Основной поток рендера и показанная сцена не участвуют: долгое чтение
//! очередного файла не останавливает навигацию. Пакет заданий помечен
//! поколением; новая папка отменяет остаток старого пакета.

use crate::f3d::{Api, Engine};
use crate::wgl::GlWindow;
use crate::worker::Evt;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::time::Duration;

pub const THUMB_W: i32 = 320;
pub const THUMB_H: i32 = 180;
/// Сколько миниатюр строится для одной папки: остальные карточки остаются
/// с заглушкой, но открываются как обычно.
pub const MAX_THUMBS: usize = 256;

#[derive(Debug)]
pub struct ThumbJob {
    pub generation: u64,
    pub bg: [f64; 3],
    pub paths: Vec<PathBuf>,
}

pub struct ThumbService {
    tx: Sender<ThumbJob>,
    latest: Arc<AtomicU64>,
    /// Поток выходит по этому флагу: иначе его отправитель событий не даст
    /// каналу интерфейса отключиться при закрытии окна.
    stop: Arc<AtomicBool>,
}

impl ThumbService {
    pub fn spawn(events: Sender<Evt>) -> Self {
        let (tx, rx) = channel();
        let latest = Arc::new(AtomicU64::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let gate = latest.clone();
        let halt = stop.clone();
        std::thread::Builder::new()
            .name("f3d-thumbs".into())
            .spawn(move || thread_main(rx, events, gate, halt))
            .expect("thumbnail thread");
        Self { tx, latest, stop }
    }

    pub fn queue(&self, generation: u64, bg: [f64; 3], paths: Vec<PathBuf>) {
        self.latest.store(generation, Ordering::Release);
        let _ = self.tx.send(ThumbJob { generation, bg, paths });
    }

    /// Запросить остановку потока (закрытие окна): отправитель событий
    /// должен отпустить канал, чтобы интерфейс дождался отключения.
    pub fn request_stop(&self) {
        self.stop.store(true, Ordering::Release);
    }

    #[cfg(test)]
    fn is_current(&self, generation: u64) -> bool {
        self.latest.load(Ordering::Acquire) == generation
    }
}

/// Из очереди заданий берём только последнее: промежуточные папки уже не нужны.
fn drain_latest(rx: &Receiver<ThumbJob>, first: ThumbJob) -> ThumbJob {
    let mut job = first;
    loop {
        match rx.try_recv() {
            Ok(next) => job = next,
            Err(TryRecvError::Empty | TryRecvError::Disconnected) => return job,
        }
    }
}

fn render_one(engine: &Engine, bg: [f64; 3], path: &std::path::Path) -> Option<(u32, u32, Vec<u8>)> {
    engine.set_background(bg);
    engine.set_size(THUMB_W, THUMB_H);
    engine.clear_scene();
    if !engine.supports(path) || !engine.add_file(path) {
        return None;
    }
    let home = engine.home(false);
    engine.apply_state(&home);
    engine.render_rgba(THUMB_W, THUMB_H)
}

fn thread_main(rx: Receiver<ThumbJob>, events: Sender<Evt>, latest: Arc<AtomicU64>, stop: Arc<AtomicBool>) {
    let Ok(window) = GlWindow::new(0, THUMB_W, THUMB_H, None) else {
        return;
    };
    let Ok(api) = Api::load() else {
        return;
    };
    let engine = {
        let _guard = crate::f3d::f3d_lock();
        Engine::create_external_wgl(api).inspect(|engine| engine.set_light_intensity(1.25))
    };
    let Some(engine) = engine else {
        return;
    };
    run(rx, events, latest, stop, &window, &engine);
    let _guard = crate::f3d::f3d_lock();
    drop(engine);
}

fn run(
    rx: Receiver<ThumbJob>,
    events: Sender<Evt>,
    latest: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    window: &GlWindow,
    engine: &Engine,
) {
    let mut job = loop {
        if stop.load(Ordering::Acquire) {
            return;
        }
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(first) => break drain_latest(&rx, first),
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return,
        }
    };
    loop {
        for path in &job.paths {
            if stop.load(Ordering::Acquire) || latest.load(Ordering::Acquire) != job.generation {
                break;
            }
            window.pump();
            let source = faska::resources::prepare_until(path, || {
                stop.load(Ordering::Acquire) || latest.load(Ordering::Acquire) != job.generation
            });
            if stop.load(Ordering::Acquire) || latest.load(Ordering::Acquire) != job.generation {
                break;
            }
            let raw = source.ok().and_then(|source| {
                let _guard = crate::f3d::f3d_lock();
                let frame = render_one(engine, job.bg, source.path());
                engine.clear_scene();
                frame
            });
            if stop.load(Ordering::Acquire) || latest.load(Ordering::Acquire) != job.generation {
                break;
            }
            if events.send(Evt::Thumbnail { generation: job.generation, path: path.clone(), raw }).is_err() {
                return;
            }
        }
        job = loop {
            if stop.load(Ordering::Acquire) {
                return;
            }
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(next) => break drain_latest(&rx, next),
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drain_keeps_only_latest_job() {
        let (tx, rx) = channel();
        for generation in 1..=3 {
            tx.send(ThumbJob { generation, bg: [0.0; 3], paths: Vec::new() }).unwrap();
        }
        let first = rx.recv().unwrap();
        let job = drain_latest(&rx, first);
        assert_eq!(job.generation, 3);
    }

    #[test]
    fn queue_marks_generation_current() {
        let (tx, _rx) = channel();
        let service = ThumbService { tx, latest: Arc::new(AtomicU64::new(0)), stop: Arc::new(AtomicBool::new(false)) };
        service.queue(7, [0.0; 3], Vec::new());
        assert!(service.is_current(7));
        assert!(!service.is_current(6));
    }

    #[test]
    #[ignore = "Requires a Windows desktop with WGL and F3D 3.5"]
    fn thumbnail_orientation_and_alpha() {
        let _guard = crate::f3d::f3d_lock();
        // «Буква Г»: нижняя перекладина во всю ширину и левый столбец вверх.
        // Камера «спереди» смотрит вдоль +Z, вверх — +Y: в миниатюре правый
        // нижний угол светлый (перекладина), правый верхний — фон.
        let dir = std::env::temp_dir().join(format!("faska-thumb-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let fixture = dir.join("угол.obj");
        std::fs::write(
            &fixture,
            "v -2 -1 0\nv 2 -1 0\nv 2 -0.3 0\nv -2 -0.3 0\n\
             v -2 -0.3 0\nv -1.2 -0.3 0\nv -1.2 1.5 0\nv -2 1.5 0\n\
             f 1 2 3 4\nf 5 6 7 8\n",
        )
        .unwrap();
        let window = GlWindow::new(0, THUMB_W, THUMB_H, None).unwrap();
        let engine = Engine::create_external_wgl(Api::load().unwrap()).unwrap();
        engine.set_light_intensity(1.25);
        let raw = render_one(&engine, [0.0, 0.0, 0.0], &fixture).expect("thumbnail pixels");
        drop(engine);
        drop(window);
        let (w, h, rgba) = raw;
        assert_eq!((w, h), (THUMB_W as u32, THUMB_H as u32));
        assert_eq!(rgba.len(), (w * h * 4) as usize);
        assert!(rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
        let bright = |x: u32, y_from_top: u32| rgba[((y_from_top * w + x) * 4) as usize] > 40;
        assert!(bright(w * 3 / 4, h - 18), "нижняя перекладина справа");
        assert!(!bright(w * 3 / 4, 12), "верх справа — фон");
        assert!(bright(56, 18), "левый столбец сверху");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
