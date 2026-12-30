use super::*;
use faska::compare::{Display, Segment};
use std::fs;
use std::path::Path;

mod highlights;
mod motion;
mod surface;

/// Простая пластина с изменяемой правой кромкой, без внешних файлов.
fn plate(right: f32) -> Vec<u8> {
    let json = serde_json::json!({
        "asset":{"version":"2.0"}, "scene":0, "scenes":[{"nodes":[0]}],
        "nodes":[{"mesh":0}], "meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],
        "buffers":[{"byteLength":72}], "bufferViews":[{"buffer":0,"byteLength":72}],
        "accessors":[{"bufferView":0,"componentType":5126,"type":"VEC3","count":6,
            "min":[-1,-1,0],"max":[right,1,0]}]
    });
    let mut header = json.to_string().into_bytes();
    while !header.len().is_multiple_of(4) {
        header.push(b' ');
    }
    let mut file = b"glTF\x02\0\0\0".to_vec();
    file.extend(((header.len() + 28 + 72) as u32).to_le_bytes());
    file.extend((header.len() as u32).to_le_bytes());
    file.extend(b"JSON");
    file.extend(header);
    file.extend(72u32.to_le_bytes());
    file.extend(b"BIN\0");
    for (x, y) in [(-1., -1.), (right, -1.), (right, 1.), (right, 1.), (-1., 1.), (-1., -1.)] {
        for v in [x, y, 0.] {
            file.extend(v.to_le_bytes());
        }
    }
    file
}

#[test]
#[ignore = "Requires a Windows desktop with WGL and F3D 3.5"]
fn pair_survives_stale_requests_replacement_and_bad_exports() {
    let dir = std::env::temp_dir().join(format!("faska-deck-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::create_dir(dir.join("second")).unwrap();
    let a = dir.join("plate.glb");
    let b = dir.join("second/plate.glb");
    let first = plate(1.);
    fs::write(&a, &first).unwrap();
    fs::write(&b, &first).unwrap();
    let (tx, rx) = mpsc::channel();
    let window = GlWindow::new(0, 720, 480, None).unwrap();
    let mut deck = Deck::new(&window, &tx).unwrap();
    deck.size = (720, 480);
    deck.comparison = Some(Comparison { display: Display::Wipe, ..Default::default() });
    let gate = Latest::default();
    let mut trace = Trace { file: None, start: Instant::now(), frames: 0 };
    let prepare = |side: Side, path: &Path, seq, view| {
        gate.request(side, seq);
        Prepared {
            data: resources::prepare_for_view(path, || false)
                .map(Some)
                .map_err(|e| (LoadError::from(e.kind), e.path, e.partial)),
            request: Request {
                seq,
                side,
                path: path.to_path_buf(),
                view,
                appearance: Appearance::default(),
                start: Instant::now(),
            },
        }
    };
    let open = |pin| LoadView::Open { pin, keep_pair: true, orthographic: false };
    let reload = LoadView::Reload { automatic: true };
    let commit = |deck: &mut Deck, item: Prepared, trace: &mut Trace| {
        let _guard = f3d_lock();
        deck.commit(item, &gate, trace)
    };
    let result = |id| {
        loop {
            if let Evt::Result(data) = rx.recv_timeout(Duration::from_secs(1)).unwrap() {
                assert_eq!(id, data.seq);
                return data;
            }
        }
    };
    assert!(commit(&mut deck, prepare(Side::A, &a, 1, open(None)), &mut trace));
    let copy_a = result(1).scenes.0.as_ref().unwrap().source.path().to_path_buf();
    assert!(copy_a.is_file());
    let mut camera = deck.view.camera;
    camera.orbit(5., 0.);
    deck.view.camera = camera;
    assert!(commit(&mut deck, prepare(Side::B, &b, 2, open(Some(camera))), &mut trace));
    let old_b = result(2).scenes.1.as_ref().unwrap().source.path().to_path_buf();
    let frame = |d: &Deck| {
        let _guard = f3d_lock();
        d.composition().snapshot(true).unwrap().0.data
    };
    let original = frame(&deck);
    for side in Side::BOTH {
        deck.comparison.as_mut().unwrap().display = Display::Full(side);
        assert!(frame(&deck) == original, "Wipe should match either identical source");
    }
    for display in [Display::Beside, Display::Wipe] {
        deck.comparison.as_mut().unwrap().display = display;
        for x in if display == Display::Beside { [160, 520] } else { [330, 390] } {
            let _guard = f3d_lock();
            let side = if x < 360 { Side::A } else { Side::B };
            let pane = deck.composition().layout.pane(side);
            let anchor = deck.composition().pick(x, 220).unwrap();
            let mut zoom = camera;
            zoom.zoom_at_point(anchor, 1.45);
            let [a, b] = pane.project(camera, anchor).unwrap();
            let [c, d] = pane.project(zoom, anchor).unwrap();
            assert!((a - c).hypot(b - d) < 0.01);
            deck.view.camera = zoom;
            let hit = deck.composition().pick(x, 220).unwrap();
            let [u, v] = pane.project(zoom, hit).unwrap();
            assert!((a - u).hypot(b - v) < 1., "zoom {a},{b} -> {u},{v}");
            deck.view.camera = camera;
        }
    }
    let initial = deck.stamp();
    let stale = prepare(Side::B, &b, 3, open(None));
    assert!(matches!(deck.capture(&gate, 2, initial, true), Err(capture::Error::Changed)));
    // Замена на диске при двух работающих движках.
    fs::rename(&b, dir.join("saved.glb")).unwrap();
    fs::write(&b, b"glTF").unwrap();
    let bad = prepare(Side::B, &b, 4, reload);
    assert!(!commit(&mut deck, stale, &mut trace));
    assert!(!commit(&mut deck, bad, &mut trace));
    let failed = result(4);
    assert_eq!(failed.error, Some((LoadError::Invalid, b.clone())));
    assert_eq!(fs::read(failed.rejected.as_ref().unwrap().path()).unwrap(), b"glTF");
    assert_eq!(failed.scenes.1.as_ref().unwrap().version, 2);
    drop(failed);
    assert_eq!(deck.stamp(), initial);
    assert!(frame(&deck) == original);
    fs::write(&b, plate(0.25)).unwrap();
    assert!(commit(&mut deck, prepare(Side::B, &b, 5, reload), &mut trace));
    assert!(result(5).error.is_none());
    assert_eq!(deck.stamp().versions, Pair(Some(1), Some(5)));
    assert!(matches!(deck.capture(&gate, 5, initial, true), Err(capture::Error::Changed)));
    assert_eq!(deck.view.camera, camera);
    assert!(!old_b.exists());
    let (image, png) = deck.capture(&gate, 5, deck.stamp(), true).unwrap();
    assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
    let updated = image.data;
    let mut changed = [0_usize; 2];
    for (i, (old, new)) in original.as_chunks::<4>().0.iter().zip(updated.as_chunks::<4>().0).enumerate() {
        changed[usize::from(i % 720 >= 360)] += usize::from(old != new);
    }
    assert!(changed[0] == 0 && changed[1] > 500, "{changed:?}");
    let point = |d: &Deck, x| {
        let _guard = f3d_lock();
        d.composition().pick(x, 240)
    };
    let mut line = None;
    Segment::pick(&mut line, 1, Some(1), point(&deck, 300)).unwrap();
    assert!(Segment::pick(&mut line, 5, Some(5), point(&deck, 365)).is_err());
    Segment::pick(&mut line, 1, Some(1), point(&deck, 340)).unwrap();
    let length = line.unwrap().length().unwrap();
    assert!(length > 0. && length < 1.);
    deck.swap();
    assert_eq!(deck.stamp().versions, Pair(Some(5), Some(1)));
    assert_eq!(deck.view.camera, camera);
    assert_eq!(deck.models.1.as_ref().unwrap().scene.path, a);
    let new_a = deck.models.0.as_ref().unwrap().scene.source.path().to_path_buf();
    // Пропавший файл не уничтожает рабочие материалы пары.
    fs::remove_file(&b).unwrap();
    deck.view.appearance.clay = true;
    let clay = deck.stamp();
    let mut missing = prepare(Side::A, &b, 6, LoadView::RestoreMaterial(camera));
    missing.request.appearance.clay = false;
    assert!(!commit(&mut deck, missing, &mut trace));
    assert_eq!(result(6).error, Some((LoadError::Missing, b.clone())));
    assert_eq!(deck.stamp(), clay);
    fs::write(&b, &first).unwrap();
    assert!(commit(&mut deck, prepare(Side::A, &b, 7, LoadView::RestoreMaterial(camera)), &mut trace));
    assert!(result(7).error.is_none());
    assert_eq!(deck.view.camera, camera);
    assert!(!deck.view.appearance.clay);
    assert_eq!(deck.stamp().versions, Pair(Some(5), Some(1)));
    deck.swap();
    assert!(frame(&deck) == updated, "Restoring materials must keep the displayed geometry");
    assert_eq!(fs::read(&a).unwrap(), first);
    drop(deck);
    assert!(!new_a.exists() && !copy_a.exists());
    fs::remove_dir_all(dir).unwrap();
}
