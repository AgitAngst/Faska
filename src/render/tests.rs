use super::*;
use crate::f3d::f3d_lock;
use crate::thumbs::ThumbService;
use crate::worker::{Evt, InputEvent};
use faska::compare::Comparison;
use std::ffi::c_void;
use std::fs;
use std::sync::mpsc;
use std::time::{Duration, Instant};

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentProcess() -> *mut c_void;
    fn K32GetProcessMemoryInfo(process: *mut c_void, counters: *mut u8, size: u32) -> i32;
}

#[link(name = "opengl32")]
unsafe extern "system" {
    fn glReadPixels(x: i32, y: i32, w: i32, h: i32, format: u32, kind: u32, bytes: *mut c_void);
}

fn memory_mib() -> f64 {
    // PROCESS_MEMORY_COUNTERS_EX, Win64: два DWORD и девять SIZE_T.
    let mut data = [0usize; 10];
    let size = std::mem::size_of_val(&data) as u32;
    data[0] = size as usize;
    assert_ne!(unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), data.as_mut_ptr().cast(), size) }, 0);
    data[9] as f64 / 1048576.
}

fn sample(x: i32, y: i32) -> [u8; 4] {
    let mut rgba = [0; 4];
    unsafe { glReadPixels(x, y, 1, 1, 0x1908, 0x1401, rgba.as_mut_ptr().cast()) };
    rgba
}

#[test]
#[ignore = "Requires a Windows desktop with WGL and F3D 3.5"]
fn five_units_on_frontmost_surface_and_capture_loss() {
    let dir = std::env::temp_dir().join(format!("faska-measure-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("plates.obj");
    fs::write(
        &path,
        "v -3 -1 0\nv 3 -1 0\nv 3 1 0\nv -3 1 0\n\
        v -3 -1 -1\nv 3 -1 -1\nv 3 1 -1\nv -3 1 -1\n\
        f 1 2 3\nf 1 3 4\nf 5 6 7\nf 5 7 8\n",
    )
    .unwrap();
    let (tx, rx) = mpsc::channel();
    let _guard = f3d_lock();
    let size = (960, 540);
    let window = GlWindow::new(0, size.0, size.1, Some(tx)).unwrap();
    window.test_capture_loss();
    assert!(matches!(rx.try_recv(), Ok(Evt::Input(InputEvent::Down { .. }))));
    assert!(matches!(rx.try_recv(), Ok(Evt::Input(InputEvent::Up))));
    let mut layer = Layer::new(&window).unwrap();
    let layout = Comparison::default().layout(size, false);
    let appearance = Appearance::default();
    layer.load(&path, 1, appearance, layout.pane(Side::A), false).unwrap();
    let mut camera = CamState::new([0., 0., 8.], [0.; 3], [0., 1., 0.], 30.);
    for ortho in [false, true] {
        camera.orthographic = ortho;
        let view = View { camera, appearance, background: [0.2; 3] };
        let scene = Composition { layers: Pair(Some(&layer), None), view, layout };
        scene.draw(&window, Guides::default()).unwrap();
        let mut line = None;
        let mut span = 0;
        for x in [-2.5, 2.5] {
            let [u, v] = layout.pane(Side::A).project(camera, [x, 0., 0.]).unwrap();
            let pick = scene.pick(u.round() as i32, v.round() as i32 - 1).unwrap();
            span = u.round() as i32 - span;
            assert!(pick[2].abs() < 0.05, "Wrong surface {pick:?}");
            faska::compare::Segment::pick(&mut line, 1, Some(1), Some(pick)).unwrap();
        }
        let length = line.unwrap().length().unwrap();
        println!("Ortho={ortho} length={length:.5}, span={span} px");
        assert!(span >= 500 && (length - 5.).abs() <= 0.05);
        assert!(scene.pick(1, 1).is_none());
        for _ in 0..3 {
            let mut view = view;
            camera.orbit(7., 5.);
            view.camera = camera;
            let rotated = Composition { layers: scene.layers, view, layout };
            rotated.draw(&window, Guides { line, accent: [0., 0., 1.], ..Default::default() }).unwrap();
            let [x, y] = layout.pane(Side::A).project(camera, line.unwrap().first).unwrap();
            let rgba = sample(x as i32, size.1 - 1 - y as i32);
            assert!(rgba[2] > 200 && rgba[0] < 20, "Marker {rgba:?} at {x}, {y}");
        }
        camera = view.camera;
    }
    drop(layer);
    fs::remove_dir_all(dir).unwrap();
}

fn pixel(frame: &Frame, x: usize, bottom: usize) -> [u8; 4] {
    let start = (bottom * frame.size.0 as usize + x) * 4;
    frame.data[start..start + 4].try_into().unwrap()
}

const SHAPE: &str = "v -3 -2 0\nv 3 -2 0\nv 3 0.6 0\nv -3 0.6 0\nv -3 2 0\nv -2 2 0\nv -2 0.6 0\n\
                     f 1 2 3 4\nf 4 7 6 5\n";

#[test]
#[ignore = "Requires a Windows desktop with WGL and F3D 3.5"]
fn comparison_contexts_thumbnails_and_capture() {
    let dir = std::env::temp_dir().join(format!("faska-pair-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let path = |name: &str| dir.join(name);
    for (name, rgb) in [("one", "1 0 0"), ("two", "0 1 0")] {
        fs::write(path(&format!("{name}.mtl")), format!("newmtl color\nKd {rgb}\n")).unwrap();
        fs::write(path(&format!("{name}.obj")), format!("mtllib {name}.mtl\nusemtl color\n{SHAPE}")).unwrap();
    }
    let (tx, rx) = mpsc::channel();
    let size = (960, 540);
    let window = GlWindow::new(0, size.0, size.1, Some(tx.clone())).unwrap();
    let mut c = Comparison { display: Display::Wipe, divider: 2500, ..Default::default() };
    let layout = c.layout(size, true);
    let guard = f3d_lock();
    let mut a = Layer::new(&window).unwrap();
    let appearance = Appearance::default();
    let mut camera = a.load(&path("one.obj"), 1, appearance, layout.pane(Side::A), false).unwrap();
    let view = View { camera, appearance, background: [0.04, 0.06, 0.08] };
    let single = Composition { layers: Pair(Some(&a), None), view, layout: c.layout(size, false) };
    let timing = |scene: &Composition| {
        let start = Instant::now();
        for i in 0..10 {
            let mut view = scene.view;
            view.camera.orbit(i as f64 * 0.3, 0.);
            let scene = Composition { layers: scene.layers, view, layout: scene.layout };
            scene.draw(&window, Guides::default()).expect("frame");
            assert!(window.present());
        }
        start.elapsed().as_secs_f64() * 100.
    };
    single.draw(&window, Guides::default()).unwrap();
    assert!(window.present());
    let one_ms = timing(&single);
    let one_mem = memory_mib();
    let mut b = Layer::new(&window).unwrap();
    b.load(&path("two.obj"), 2, appearance, layout.pane(Side::B), false).unwrap();
    let layers = Pair(Some(&a), Some(&b));
    let scene = Composition { layers, view, layout };
    scene.draw(&window, Guides::default()).unwrap();
    let two_ms = timing(&scene);
    let two_mem = memory_mib();
    println!(
        "960x540 mean frame: one={one_ms:.2}ms wipe={two_ms:.2}ms private: one={one_mem:.1}MiB pair={two_mem:.1}MiB"
    );
    drop(guard);
    let thumbs = ThumbService::spawn(tx, "test".into(), None);
    thumbs.queue(11, [0.; 3], vec![path("two.obj"), path("one.obj")]);
    thumbs.show(11, vec![path("two.obj"), path("one.obj")]);
    let guard = f3d_lock();
    window.test_input();
    for display in [Display::Wipe, Display::Beside, Display::Full(Side::B), Display::Full(Side::A)] {
        c.display = display;
        let layout = c.layout(size, true);
        let scene = Composition { layers, view, layout };
        scene.draw(&window, Guides::default()).unwrap();
        let (left, right) = if display == Display::Wipe { (200, 480) } else { (240, 720) };
        let p = sample(left, 220);
        let q = sample(right, 220);
        println!("{display:?} left={p:?} right={q:?}");
        if !matches!(display, Display::Full(_)) {
            assert!(p[0] > p[1].saturating_add(12) && q[1] > q[0].saturating_add(12));
        }
        assert!(window.present());
        for alpha in [false, true] {
            let (frame, png) = scene.snapshot(alpha).unwrap();
            let output = path("Кадр 01.png");
            crate::capture::Target::File(output.clone()).write(0, &frame, &png).unwrap();
            assert_eq!(fs::read(&output).unwrap(), png);
            // В этой сборке путь чтения PNG через f3d_image_new_path — ANSI.
            let ascii = path("capture.png");
            fs::rename(output, &ascii).unwrap();
            let decoded = a.engine().unwrap().decode_png(&ascii, size).unwrap();
            fs::remove_file(ascii).unwrap();
            assert_eq!(decoded.channels, 4);
            assert!(decoded.data == frame.data, "PNG flipped or changed channels");
            assert_eq!(pixel(&decoded, 0, 539)[3], if alpha { 0 } else { 255 });
            if !alpha {
                assert_eq!(pixel(&decoded, left as usize, 220)[..3], p[..3]);
                assert_eq!(pixel(&decoded, right as usize, 220)[..3], q[..3]);
            }
            if display == Display::Wipe {
                assert_eq!(pixel(&decoded, 239, 220)[3], 255);
                let red = pixel(&decoded, 239, 220);
                let green = pixel(&decoded, 240, 220);
                assert!(red[0] > red[1] && green[1] > green[0]);
                let low = pixel(&decoded, 480, 180);
                let high = pixel(&decoded, 480, 400);
                assert!(low[1] > low[0] && high[0].abs_diff(high[1]) < 12, "Vertical orientation: {low:?} {high:?}");
            }
        }
    }
    drop(guard);
    let mut input = false;
    let mut pending = std::collections::HashSet::from([path("one.obj"), path("two.obj")]);
    let mut complete = false;
    // После последней видимой карточки поток отправляет итог по поколению.
    // Проверяем его до остановки, чтобы отличить оставшееся событие от утечки отправителя.
    while !input || !complete {
        match rx.recv_timeout(Duration::from_secs(10)).unwrap() {
            Evt::Input(InputEvent::DoubleClick { x: 12, y: 10 }) => input = true,
            Evt::Thumbnail { generation: 11, path, raw: Some(_) } => assert!(pending.remove(&path)),
            Evt::Thumbnails(progress) => {
                assert_eq!((progress.generation, progress.total), (11, 2));
                if pending.is_empty() {
                    assert_eq!((progress.done, progress.rendered, progress.hits), (2, 2, 0));
                    complete = true;
                }
            }
            other => panic!("{other:?}"),
        }
    }
    thumbs.request_stop();
    drop(thumbs);
    let guard = f3d_lock();
    b.load(&path("one.obj"), 3, appearance, layout.pane(Side::B), false).unwrap();
    let layers = Pair(Some(&a), Some(&b));
    for ortho in [false, true] {
        camera.orthographic = ortho;
        let view = View { camera, ..view };
        let scene = Composition { layers, view, layout };
        let (same, _) = scene.snapshot(false).unwrap();
        let (reference, _) = Composition { layers, view, layout: c.layout(size, false) }.snapshot(false).unwrap();
        assert!(reference.data == same.data, "Coincident models must line up");
        let world = scene.pick(570, 315).unwrap();
        let pane = layout.pane(Side::B);
        let mut zoomed = camera;
        zoomed.zoom_at_point(world, 1.2);
        let [x, y] = pane.project(zoomed, world).unwrap();
        assert!((x - 570.).abs() < 1. && (y - 316.).abs() < 1., "{x}, {y}");
    }
    drop(b);
    single.draw(&window, Guides::default()).unwrap();
    assert!(window.present());
    drop(a);
    drop(guard);
    drop(window);
    assert!(rx.recv_timeout(Duration::from_secs(5)).is_err_and(|e| e == mpsc::RecvTimeoutError::Disconnected));
    fs::remove_dir_all(dir).unwrap();
}
