use super::*;
use crate::f3d::Frame;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use faska::surface::{Error, Mode, Settings, Source};
use serde_json::{Value, json};

fn patchwork(path: &Path, png: Vec<u8>) {
    motion::slider(path, "node", &[]);
    let mut doc: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    let buf = &mut doc["buffers"][0];
    let mut data = STANDARD.decode(buf["uri"].as_str().unwrap().split_once(',').unwrap().1).unwrap();
    // У двух соседних треугольников обратная нормаль на общей вершине.
    for i in [2, 3] {
        let at = 72 + i * 12 + 8;
        data[at..at + 4].copy_from_slice(&(-1f32).to_le_bytes());
    }
    let start = data.len();
    data.extend([255, 255, 255, 128].repeat(6));
    buf["uri"] = json!(format!("data:application/octet-stream;base64,{}", STANDARD.encode(&data)));
    buf["byteLength"] = json!(data.len());
    doc["bufferViews"].as_array_mut().unwrap().push(json!({"buffer":0,"byteOffset":start,"byteLength":24}));
    doc["accessors"]
        .as_array_mut()
        .unwrap()
        .push(json!({"bufferView":4,"componentType":5121,"normalized":true,"count":6,"type":"VEC4"}));
    doc["images"] = json!([{"uri":format!("data:image/png;base64,{}",STANDARD.encode(png))}]);
    doc["textures"] = json!([{"source":0,"sampler":0}]);
    doc["samplers"] = json!([{"magFilter":9728,"minFilter":9728}]);
    doc["scenes"][0]["nodes"] = json!([0, 1, 2, 3, 4, 5]);
    doc["nodes"] = json!([]);
    doc["materials"] = json!([]);
    doc["meshes"] = json!([]);
    for (i, alpha) in ["OPAQUE", "MASK", "BLEND", "BLEND", "OPAQUE", "OPAQUE"].iter().enumerate() {
        let mut color = if i == 5 { [0.02, 0.02, 1., 1.] } else { [1., 0.02, 0.02, 1.] };
        if i == 2 {
            color[3] = 0.8;
        }
        let mut material = json!({"doubleSided":true,"alphaMode":alpha,"pbrMetallicRoughness":{"baseColorFactor":color,"metallicFactor":0.,"roughnessFactor":1.}});
        if i == 1 {
            material["alphaCutoff"] = json!(0.4);
        }
        if i <= 2 {
            material["pbrMetallicRoughness"]["baseColorTexture"] = json!({"index":0});
        }
        doc["materials"].as_array_mut().unwrap().push(material);
        doc["nodes"].as_array_mut().unwrap().push(json!({"mesh":i,
            "translation":[(i as i32).min(4)-2,0,if i==5 {-0.1} else {0.}]}));
        let mut attrs = json!({"POSITION":0,"NORMAL":1,"TEXCOORD_0":2,"TEXCOORD_1":3});
        if i < 4 {
            attrs["COLOR_0"] = json!(4);
        }
        if i == 3 {
            attrs.as_object_mut().unwrap().remove("NORMAL");
        }
        doc["meshes"].as_array_mut().unwrap().push(json!({"primitives":[{"attributes":attrs,"material":i}]}));
    }
    fs::write(path, doc.to_string()).unwrap();
}

fn pixel(frame: &Frame, x: usize, y: usize) -> [u8; 4] {
    let off = (x + y * frame.size.0 as usize) * frame.channels;
    frame.data[off..off + 4].try_into().unwrap()
}

fn count(frame: &Frame, test: impl Fn(&[u8]) -> bool) -> usize {
    frame.data.as_chunks::<4>().0.iter().filter(|p| test(*p)).count()
}

#[test]
#[ignore = "Requires a Windows desktop with WGL and F3D 3.5"]
fn diagnostic_pixels_uv_alpha_normals_and_recovery() {
    let dir = std::env::temp_dir().join(format!("faska-diagnostic-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let (tx, _rx) = mpsc::channel();
    let window = GlWindow::new(0, 640, 320, None).unwrap();
    let mut deck = Deck::new(&window, &tx).unwrap();
    deck.size = (640, 320);
    let gate = Latest::default();
    let path = dir.join("panels.gltf");
    let distance = 1.6 / (15f64.to_radians().tan());
    let front = CamState::new([0., 0., distance], [0.; 3], [0., 1., 0.], 30.);
    let open = |d: &mut Deck, path: &Path| {
        let seq = gate.current() + 1;
        gate.request(Side::A, seq);
        let item = Prepared {
            request: Request {
                seq,
                side: Side::A,
                path: path.into(),
                view: LoadView::Open { pin: Some(front), orthographic: false, keep_pair: false },
                appearance: Appearance::default(),
                start: Instant::now(),
            },
            data: Ok(Some(resources::prepare(path).unwrap())),
        };
        let _guard = f3d_lock();
        assert!(d.commit(item, &gate, &mut Trace::new()));
    };
    let png = {
        let _guard = f3d_lock();
        let image = Frame { size: (2, 1), channels: 4, data: vec![255, 255, 255, 51, 255, 255, 255, 255] };
        deck.first.as_ref().unwrap().engine().unwrap().encode_png(&image).unwrap()
    };
    patchwork(&path, png);
    open(&mut deck, &path);
    let original = fs::read(&path).unwrap();
    let frame = |d: &Deck| d.capture(&gate, gate.current(), d.stamp(), true).unwrap().0;
    let pick = |d: &Deck| {
        let _guard = f3d_lock();
        d.composition().pick(520, 160).unwrap()
    };
    let switch = |d: &mut Deck, s: Settings| {
        let model = &d.models.0.as_ref().unwrap().scene;
        let prepared = s.mode.derived().then(|| {
            let src = Arc::new(Source::load(&model.source, &|| false).unwrap());
            Box::new(SurfaceData::prepare(src, s, &d.motion.player, &|| false).unwrap())
        });
        let req = SurfaceRequest { id: 1, version: model.version, settings: s, prepared };
        let _guard = f3d_lock();
        d.switch_surface(req, &gate, &mut Trace::new())
    };
    let mode = |mode| Settings { mode, ..Default::default() };
    let first = frame(&deck);
    let origin = pick(&deck);
    assert!(switch(&mut deck, mode(Mode::Alpha)));
    let a = frame(&deck);
    let values = [105, 135, 205, 235, 305, 335, 405, 435].map(|x| pixel(&a, x, 160));
    println!("Alpha panels: {values:?}");
    for (pixel, expected) in values.into_iter().zip([255u8, 255, 0, 255, 20, 102, 128, 128]) {
        assert!(pixel[..3].iter().all(|c| c.abs_diff(expected) <= 2), "{pixel:?} expected {expected}");
        assert_eq!(pixel[3], 255);
    }
    assert!(switch(&mut deck, mode(Mode::Normals)));
    let normal = frame(&deck);
    for rotated in [false, true] {
        if rotated {
            deck.view.camera.orbit(39., -21.);
        }
        let image = frame(&deck);
        let up = count(&image, |p| p[2] > 215 && p[0].abs_diff(128) < 3 && p[3] == 255);
        let inverse = count(&image, |p| p[2] < 64 && p[0].abs_diff(128) < 3 && p[3] == 255);
        println!("Normals rotated={rotated} +Z={up}, -Z={inverse}");
        assert!(up > 100 && inverse > 20);
        if rotated {
            assert!(image.data != normal.data);
        }
    }
    deck.view.camera = front;
    assert_eq!(pick(&deck), origin);
    let uv = |mode, index| Settings { mode, set: Some(index), ..Default::default() };
    let check = [0, 1].map(|index| {
        assert!(switch(&mut deck, uv(Mode::Checker, index)));
        frame(&deck)
    });
    assert!(check[0].data != check[1].data);
    let changes =
        |f: &Frame| (92..347).filter(|x| pixel(f, *x, 157)[0].abs_diff(pixel(f, *x + 1, 157)[0]) > 100).count();
    println!("Checker transitions {} / {}", changes(&check[0]), changes(&check[1]));
    assert!(changes(&check[1]) > changes(&check[0]));
    let flat = [0, 1].map(|index| {
        assert!(switch(&mut deck, uv(Mode::Flat, index)));
        frame(&deck)
    });
    assert!(flat[0].data != flat[1].data);
    assert!(count(&flat[1], |p| p[0] > 190 && p[2] < 80) > 300);
    let island = pixel(&flat[1], 525, 100);
    assert!(island[2] > 200 && island[0] < 150, "outside island: {island:?}");
    let mut settings = uv(Mode::Flat, 1);
    settings.flat.zoom_at(2., [320., 160.], deck.size);
    assert!(switch(&mut deck, settings));
    assert!(frame(&deck).data != flat[1].data);
    assert_eq!(deck.view.camera, front);
    let source = Arc::new(Source::load(&deck.models.0.as_ref().unwrap().scene.source, &|| false).unwrap());
    assert_eq!(
        SurfaceData::prepare(source, uv(Mode::Checker, 3), &deck.motion.player, &|| false).unwrap_err(),
        Error::Uv
    );
    deck.size = (0, 0);
    assert!(!switch(&mut deck, mode(Mode::Model)));
    assert_eq!(deck.stamp().surface, settings);
    deck.size = (640, 320);
    assert!(switch(&mut deck, mode(Mode::Opacity)));
    let opacity = frame(&deck);
    let layered = pixel(&opacity, 520, 160);
    let (opaque, bytes) = deck.capture(&gate, gate.current(), deck.stamp(), false).unwrap();
    assert_eq!(opaque.channels, 4);
    assert_eq!(pixel(&opaque, 520, 160)[3], 255);
    let output = dir.join("opacity.png");
    capture::Target::File(output.clone()).write(0, &opaque, &bytes).unwrap();
    assert_eq!(fs::read(output).unwrap(), bytes);
    assert_eq!(pixel(&first, 520, 160)[3], 255);
    assert!(layered[3].abs_diff(178) <= 2); // Два слоя: 1 − 0,55².
    assert_eq!(pick(&deck), origin);
    fs::remove_file(&path).unwrap();
    assert!(switch(&mut deck, mode(Mode::Model)));
    assert!(frame(&deck).data == first.data);
    // Сравниваем одинаковую непрозрачность с синей деталью и без неё.
    // Для фона с нулевой альфой яркость пикселя также зависит от покрытия.
    let mut single: Value = serde_json::from_slice(&original).unwrap();
    single["scenes"][0]["nodes"] = json!([0, 1, 2, 3, 4]);
    fs::write(&path, single.to_string()).unwrap();
    open(&mut deck, &path);
    assert_eq!(pixel(&frame(&deck), 520, 160), pixel(&first, 520, 160));
    assert!(switch(&mut deck, mode(Mode::Opacity)));
    let front_only = pixel(&frame(&deck), 520, 160);
    println!("45% front alone / over blue: {front_only:?} / {layered:?}");
    assert!(front_only[3].abs_diff(115) <= 2);
    assert!(layered[2] > front_only[2].saturating_add(10));
    assert!(layered[2] - front_only[2] > layered[1].saturating_sub(front_only[1]));
    for kind in ["node", "skin", "morph"] {
        motion::slider(&path, kind, &[("Slide", 1., 3.)]);
        open(&mut deck, &path);
        let seek = |d: &mut Deck, t| {
            let _guard = f3d_lock();
            assert!(d.playback(Some(Action::Seek(t)), Duration::ZERO, &gate, None, &mut Trace::new()));
        };
        seek(&mut deck, 2.);
        let before = frame(&deck);
        assert!(switch(&mut deck, mode(Mode::Checker)));
        let at_two = frame(&deck);
        seek(&mut deck, 3.);
        assert!(frame(&deck).data != at_two.data);
        seek(&mut deck, 2.);
        assert!(frame(&deck).data == at_two.data);
        assert!(switch(&mut deck, mode(Mode::Opacity)));
        assert!(switch(&mut deck, mode(Mode::Model)));
        assert_eq!(deck.motion.player.time(Side::A), 2.);
        assert_eq!(deck.view.camera, front);
        assert!(frame(&deck).data == before.data);
    }
    drop(deck);
    fs::remove_dir_all(dir).unwrap();
}
