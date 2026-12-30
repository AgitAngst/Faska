//! От исходного номера проверки до пикселя в окне. Все модели создаёт сам тест.
use super::*;
use crate::f3d::Frame;
use crate::render::Raster;
use faska::asset::Places;
use faska::surface::highlight::Choice;
use faska::surface::{Mode, Settings, Source};

fn finding(snapshot: &Snapshot, code: &str) -> Arc<Places> {
    let asset = faska::review::read(snapshot, &|| false).unwrap();
    faska::audit::check(&asset, &|| false)
        .unwrap()
        .findings
        .into_iter()
        .find(|r| r.code == code && r.places.as_ref().is_some_and(|a| a.mesh == 0))
        .unwrap_or_else(|| panic!("missing {code}"))
        .places
        .unwrap()
}

#[test]
fn glb_and_gltf_keep_the_original_edge_and_uv_in_each_pose() {
    let dir = std::env::temp_dir().join(format!("faska-locations-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    for ext in ["glb", "gltf"] {
        for kind in ["node", "skin", "morph"] {
            let file = dir.join(format!("{kind}.{ext}"));
            motion::slider(&file, kind, &[("Slide", 4., 8.)]);
            let copy = resources::prepare(&file).unwrap();
            fs::remove_file(file).unwrap();
            let source = Source::load(&copy, &|| false).unwrap();
            let edges = finding(&copy, "topology.open_edge");
            let islands = finding(&copy, "surface.uv_outside");
            assert_eq!(islands.set, Some(1));
            assert_eq!(edges.total, 4);
            for time in [4., 6., 8.] {
                let h = source.highlight(edges.clone(), &[0], time, &|| false).unwrap();
                let origin = if kind == "morph" { (time - 4.) * 0.375 } else { (time - 6.) * 0.5 };
                let first = h.mark(Choice::default()).unwrap().primary;
                assert_eq!(h.locations[0].edge, Some([0, 1]));
                assert_eq!(h.locations[2].face.number, 1);
                assert!((first[0][0] - origin + 0.3).abs() < 1e-5 && (first[1][0] - origin - 0.3).abs() < 1e-5);
                let h = source.highlight(islands.clone(), &[0], time, &|| false).unwrap();
                assert_eq!(
                    h.mark(Choice { uv: true, ..Default::default() }).unwrap().primary,
                    [[0.; 3], [1.5, 0., 0.], [1.5, 0.5, 0.]]
                );
            }
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

// Координаты для считывания WGL, начало в левом нижнем углу.
fn pixel(f: &Frame, x: usize, y: usize) -> [u8; 4] {
    f.data.as_chunks::<4>().0[y * f.size.0 as usize + x]
}

fn yellow(p: [u8; 4]) -> bool {
    p[0] >= 250 && p[1].abs_diff(194) < 3 && p[2] < 36 && p[3] == 255
}

fn cyan(p: [u8; 4]) -> bool {
    p[0] < 40 && p[1] >= 225 && p[2] == 255 && p[3] == 255
}

fn count(f: &Frame, test: fn([u8; 4]) -> bool) -> usize {
    f.data.as_chunks::<4>().0.iter().filter(|&&p| test(p)).count()
}

#[test]
#[ignore = "Requires a Windows desktop with WGL and F3D 3.5"]
fn highlight_pixels_depth_collapse_uv_pair_and_rotation() {
    let dir = std::env::temp_dir().join(format!("faska-mark-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("plate.obj");
    // Две разнесённые грани с общей развёрткой за пределами 0–1;
    // узкая пластина ближе к наблюдателю закрывает середину первого ребра.
    let model = "\
v -1 0 0\nv 1 0 0\nv 0 1 0\n\
v 2 0 0\nv 4 0 0\nv 3 1 0\n\
v -0.45 -0.4 0.4\nv 0.45 -0.4 0.4\nv 0.45 0.4 0.4\nv -0.45 0.4 0.4\n\
v 0 -1 0\nv -1 -0.7 0\nv 1 -0.7 0\n\
vt 2 1\nvt 3 1\nvt 2 2\nvt 0 0\nvt 1 0\nvt 1 1\nvt 0 1\n\
vn 0 0 -1\nvn 0 0 1\n\
f 1/1/1 2/2/1 3/3/1\nf 4/1/2 5/2/2 6/3/2\n\
f 7/4/2 8/5/2 9/6/2 10/7/2\n\
f 11/4/2 11/4/2 11/4/2\nf 12/4/2 13/4/2 13/4/2\n";
    fs::write(&path, model).unwrap();
    let copy = resources::prepare(&path).unwrap();
    let src = Source::load(&copy, &|| false).unwrap();
    let build = |code| src.highlight(finding(&copy, code), &[], 0., &|| false).unwrap();
    let size = (640, 320);
    let window = GlWindow::new(0, size.0, size.1, None).unwrap();
    let raster = Raster::new(&window, Mode::Model, &Default::default()).unwrap();
    let mut cam = CamState::new([0., 0., 1.6 / 15f64.to_radians().tan()], [0.; 3], [0., 1., 0.], 30.);
    cam.orthographic = true;
    let base = Focus { camera: cam, choice: Choice::default(), atlas: Default::default() };
    let draw = |h: &Highlight, focus| {
        raster.highlight(h, focus, size, [0.12; 3], true, 1.).unwrap();
        raster.read(size).unwrap()
    };
    let edge = build("topology.open_edge");
    assert_eq!(edge.locations[0].edge, Some([0, 1]));
    let frame = draw(&edge, base);
    let spans = |lo, hi| (lo..hi).filter(|&x| (158..=161).any(|y| yellow(pixel(&frame, x, y)))).count();
    assert_eq!(spans(230, 265), 35);
    assert_eq!(spans(375, 410), 35);
    let hidden = spans(280, 360);
    assert!((27..=53).contains(&hidden), "hidden span: {hidden}/80");
    assert_eq!(spans(510, 640), 0);
    let faces = build("surface.normals_inverted");
    let front = draw(&faces, base);
    assert!(count(&front, yellow) > 790 && yellow(pixel(&front, 320, 259)));
    let mut rotated = base;
    rotated.camera.orthographic = false;
    rotated.camera.orbit(51., -31.);
    let tilted = draw(&faces, rotated);
    assert!(tilted.data != front.data && count(&tilted, yellow) > 600);
    for point in [[-0.5, 0.5, 0.], [0.5, 0.5, 0.], [0., 1., 0.]] {
        let (x, y) = rotated.camera.project(point, 2.).unwrap();
        let (x, y) = ((x * 640.) as usize, ((1. - y) * 320.) as usize);
        assert!((x - 3..=x + 3).any(|u| (y - 3..=y + 3).any(|v| yellow(pixel(&tilted, u, v)))));
    }
    let mut side = base;
    crate::camera::standard_view(&mut side.camera, "right");
    let line = draw(&faces, side);
    assert!((162..257).any(|y| yellow(pixel(&line, 320, y))));
    let collapsed = build("geometry.degenerate_face");
    let point = draw(&collapsed, base);
    assert!(yellow(pixel(&point, 320, 60)) && (50..=150).contains(&count(&point, yellow)));
    let segment = draw(&collapsed, Focus { choice: Choice { place: 1, ..base.choice }, ..base });
    assert!((220..420).all(|x| yellow(pixel(&segment, x, 90))));
    let overlap = build("surface.uv_overlap");
    assert_eq!(overlap.places.total, 1);
    let selected = overlap.focus(Choice::default(), cam, size).unwrap();
    let other = overlap.focus(Choice { second: true, ..Default::default() }, cam, size).unwrap();
    assert_eq!((selected.camera.focal[0] - other.camera.focal[0]).abs(), 3.);
    let a = draw(&overlap, selected);
    let b = draw(&overlap, other);
    assert!(a.data != b.data && count(&a, yellow) > 550 && count(&b, yellow) > 550);
    let mut atlas = selected;
    atlas.choice.uv = true;
    let uv = draw(&overlap, atlas);
    assert!(count(&uv, yellow) > 700 && count(&uv, cyan) > 700);
    assert_eq!(pixel(&uv, 0, 0)[3], 0);
    atlas.choice.second = true;
    assert!(uv.data == draw(&overlap, atlas).data);
    atlas.atlas.zoom_at(1.4, [320., 160.], size);
    atlas.atlas.pan([50., -40.], size);
    assert!(uv.data != draw(&overlap, atlas).data);
    assert!(a.data == draw(&overlap, selected).data);
    assert_eq!(fs::read_to_string(path).unwrap(), model);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "Requires a Windows desktop with WGL and F3D 3.5"]
fn highlight_publication_is_atomic_across_pause_capture_failure_and_return() {
    let dir = std::env::temp_dir().join(format!("faska-freeze-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let (tx, rx) = mpsc::channel();
    let window = GlWindow::new(0, 640, 320, None).unwrap();
    let mut deck = Deck::new(&window, &tx).unwrap();
    deck.size = (640, 320);
    let mut trace = Trace::new();
    let gate = Latest::default();
    let camera = CamState::new([0., 0., 8.], [0.; 3], [0., 1., 0.], 30.);
    let load = |deck: &mut Deck, side, path: &Path, seq, trace: &mut Trace| {
        let item = Prepared {
            request: Request {
                seq,
                side,
                path: path.to_owned(),
                appearance: Appearance::default(),
                start: Instant::now(),
                view: LoadView::Open { pin: Some(camera), keep_pair: true, orthographic: false },
            },
            data: Ok(Some(resources::prepare(path).unwrap())),
        };
        gate.request(side, seq);
        let _guard = f3d_lock();
        assert!(deck.commit(item, &gate, trace));
    };
    let a = dir.join("a.glb");
    let b = dir.join("b.gltf");
    motion::slider(&a, "node", &[("Slide", 1., 3.)]);
    motion::slider(&b, "skin", &[("Slide", 4., 8.)]);
    load(&mut deck, Side::A, &a, 1, &mut trace);
    let original = |d: &Deck| d.capture(&gate, gate.current(), d.stamp(), true).unwrap().0.data;
    let settings = Settings { mode: Mode::Normals, ..Default::default() };
    let source = Arc::new(Source::load(&deck.models.0.as_ref().unwrap().scene.source, &|| false).unwrap());
    let prepared = SurfaceData::prepare(source, settings, &deck.motion.player, &|| false).unwrap();
    {
        let _guard = f3d_lock();
        assert!(deck.switch_surface(
            SurfaceRequest { id: 1, version: 1, settings, prepared: Some(Box::new(prepared)) },
            &gate,
            &mut trace
        ));
    }
    for side in Side::BOTH {
        if side == Side::B {
            deck.clear_surface();
            deck.compare(Some(Comparison { display: Display::Wipe, divider: 7500, selected: Side::A }));
            load(&mut deck, Side::B, &b, 2, &mut trace);
        }
        {
            let _guard = f3d_lock();
            deck.playback(Some(Action::Phase(0.5)), Duration::ZERO, &gate, None, &mut trace);
            deck.playback(Some(Action::Play(true)), Duration::ZERO, &gate, None, &mut trace);
        }
        let seq = gate.current();
        let ticket = Ticket { id: seq, report: 10, seq, side, versions: deck.stamp().versions };
        assert!(deck.motion.player.playing);
        gate.highlight(Some((ticket, 0)));
        deck.freeze(ticket, &gate, &mut trace);
        let frozen = rx
            .try_iter()
            .find_map(|event| match event {
                Evt::Frozen { ticket: t, motion } if t == ticket => Some(motion),
                _ => None,
            })
            .unwrap();
        assert!(!frozen.player.playing);
        assert_eq!(frozen.player.time(side), if side == Side::A { 2. } else { 6. });
        let base = deck.stamp();
        assert_eq!(base.pose, Some(frozen.pose));
        if side == Side::B {
            assert_eq!(base.layout.split, 480);
        } else {
            assert_eq!(base.surface, settings);
        }
        // Пока поза готовится, снимок обычного кадра не должен выдаваться
        // за подсветку. После отказа подготовки обычный кадр снова доступен.
        assert!(matches!(deck.capture(&gate, seq, base, true), Err(capture::Error::Changed)));
        gate.highlight(None);
        let before = original(&deck);
        let snapshot = &deck.models[side].as_ref().unwrap().scene.source;
        let places = finding(snapshot, "topology.open_edge");
        let src = Source::load(snapshot, &|| false).unwrap();
        let h = Arc::new(
            src.highlight(places, &frozen.player.tracks[side].selected, frozen.player.time(side), &|| false).unwrap(),
        );
        assert!((h.vertices[0].xyz[0] + 0.3).abs() < 0.0001);
        let weak = Arc::downgrade(&h);
        let size = deck.size;
        let request = |revision, place| HighlightRequest {
            start: Instant::now(),
            stamp: HighlightStamp { ticket, pose: frozen.pose, revision },
            focus: h.focus(Choice { place, ..Default::default() }, camera, size).unwrap(),
            data: h.clone(),
        };
        let show = |d: &mut Deck, req: HighlightRequest, success, trace: &mut Trace| {
            gate.highlight(Some((ticket, req.stamp.revision)));
            let _guard = f3d_lock();
            d.show_highlight(req, &gate, trace, || success && window.present())
        };
        let mut stale = request(1, 0);
        stale.stamp.pose += 1;
        assert!(!show(&mut deck, stale, true, &mut trace));
        assert!(!show(&mut deck, request(2, 0), false, &mut trace));
        assert_eq!(base, deck.stamp());
        assert!(before == original(&deck));
        assert!(show(&mut deck, request(3, 0), true, &mut trace));
        let confirmed = deck.stamp();
        let (clear, png) = deck.capture(&gate, seq, confirmed, true).unwrap();
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert!(count(&clear, yellow) > 400 && pixel(&clear, 0, 0)[3] == 0);
        let (opaque, _) = deck.capture(&gate, seq, confirmed, false).unwrap();
        assert_eq!(opaque.data.len(), clear.data.len());
        assert!(opaque.data.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
        assert_eq!(count(&clear, yellow), count(&opaque, yellow));
        deck.guides.aim = Some((310, 210));
        deck.guides.accent = [1., 0., 0.];
        assert!(original(&deck) == clear.data);
        gate.highlight(Some((ticket, 4)));
        assert!(matches!(deck.capture(&gate, seq, confirmed, true), Err(capture::Error::Changed)));
        assert!(!show(&mut deck, request(4, 1), false, &mut trace));
        assert_eq!(confirmed, deck.stamp());
        assert!(original(&deck) == clear.data);
        assert!(show(&mut deck, request(5, 1), true, &mut trace));
        assert!(original(&deck) != clear.data);
        assert!(matches!(deck.capture(&gate, seq, confirmed, true), Err(capture::Error::Changed)));
        for next in [
            None,
            Some((Ticket { report: 11, ..ticket }, 6)),
            Some((Ticket { side: side.other(), ..ticket }, 6)),
            Some((Ticket { id: ticket.id + 1, ..ticket }, 6)),
            Some((ticket, 7)),
        ] {
            gate.highlight(next);
            let _guard = f3d_lock();
            assert!(!deck.show_highlight(request(6, 0), &gate, &mut trace, || panic!("stale highlight")));
        }
        gate.highlight(None);
        assert!(deck.end_highlight(&mut trace, seq));
        assert_eq!(deck.stamp(), base);
        assert_eq!(deck.view.camera, camera);
        assert_eq!(deck.guides.aim, Some((310, 210)));
        assert!(before == original(&deck));
        assert!(!deck.motion.player.playing);
        assert!(rx.try_iter().filter(|event| matches!(event, Evt::Highlighted { result: Ok(_), .. })).count() == 2);
        drop(h);
        assert!(weak.upgrade().is_none());
    }
    drop(deck);
    fs::remove_dir_all(dir).unwrap();
}
