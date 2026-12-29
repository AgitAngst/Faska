use super::*;
use base64::Engine as _;
use serde_json::json;

#[path = "../../../fbx/sample.rs"]
mod sample;

/// Красная пластина едет вдоль неподвижной синей рейки. Три способа
/// задать одно движение позволяют проверить по пикселям разные каналы.
pub(super) fn slider(path: &Path, kind: &str, clips: &[(&str, f32, f32)]) {
    let mut data = Vec::<u8>::new();
    let mut doc = json!({
        "asset":{"version":"2.0"}, "scene":0, "scenes":[{"nodes":[0,1]}],
        "nodes":[{"mesh":0}, {"mesh":1,"translation":[0,-0.8,0],"scale":[7,0.15,1]}],
        "meshes":[], "accessors":[], "bufferViews":[], "materials":[]
    });
    fn floats(doc: &mut serde_json::Value, data: &mut Vec<u8>, kind: &str, width: usize, values: &[f32]) -> usize {
        let id = doc["accessors"].as_array().unwrap().len();
        doc["bufferViews"].as_array_mut().unwrap().push(json!({
            "buffer":0,"byteOffset":data.len(),"byteLength":values.len()*4
        }));
        data.extend(values.iter().flat_map(|v| v.to_le_bytes()));
        let mut a = json!({"bufferView":id,"componentType":5126,"type":kind,"count":values.len()/width});
        if matches!(kind, "VEC3" | "SCALAR") {
            let limits = |op: fn(f32, f32) -> f32| -> Vec<f32> {
                (0..width).map(|i| values[i..].iter().copied().step_by(width).reduce(op).unwrap()).collect()
            };
            a["min"] = json!(limits(f32::min));
            a["max"] = json!(limits(f32::max));
        }
        doc["accessors"].as_array_mut().unwrap().push(a);
        id
    }
    floats(
        &mut doc,
        &mut data,
        "VEC3",
        3,
        &[-0.3, -0.3, 0., 0.3, -0.3, 0., 0.3, 0.3, 0., 0.3, 0.3, 0., -0.3, 0.3, 0., -0.3, -0.3, 0.],
    );
    floats(&mut doc, &mut data, "VEC3", 3, &[0., 0., 1.].repeat(6));
    floats(&mut doc, &mut data, "VEC2", 2, &[0., 0., 1., 0., 1., 1., 1., 1., 0., 1., 0., 0.]);
    floats(&mut doc, &mut data, "VEC2", 2, &[0., 0., 1.5, 0., 1.5, 0.5, 1.5, 0.5, 0., 0.5, 0., 0.]);
    for (i, color) in [[1., 0.07, 0.03, 1.], [0.03, 0.15, 1., 1.]].iter().enumerate() {
        doc["materials"].as_array_mut().unwrap().push(json!({"doubleSided":true,
            "pbrMetallicRoughness":{"baseColorFactor":color,"metallicFactor":0.,"roughnessFactor":1.}}));
        doc["meshes"].as_array_mut().unwrap().push(json!({"primitives":[{
            "material":i,"attributes":{"POSITION":0,"NORMAL":1,"TEXCOORD_0":2,"TEXCOORD_1":3}
        }]}));
    }
    if kind == "skin" {
        doc["nodes"].as_array_mut().unwrap().push(json!({"name":"Pivot"}));
        doc["scenes"][0]["nodes"] = json!([0, 1, 2]);
        doc["nodes"][0]["skin"] = json!(0);
        let inv = floats(&mut doc, &mut data, "MAT4", 16, &faska::asset::IDENTITY.map(|v| v as f32));
        doc["skins"] = json!([{"joints":[2],"inverseBindMatrices":inv}]);
        let weights = floats(&mut doc, &mut data, "VEC4", 4, &[1., 0., 0., 0.].repeat(6));
        let joints = floats(&mut doc, &mut data, "VEC4", 4, &[0.; 24]);
        doc["accessors"][joints]["componentType"] = json!(5121);
        let attrs = &mut doc["meshes"][0]["primitives"][0]["attributes"];
        attrs["WEIGHTS_0"] = json!(weights);
        attrs["JOINTS_0"] = json!(joints);
    }
    if kind == "morph" {
        let delta = floats(&mut doc, &mut data, "VEC3", 3, &[1.5, 0., 0.].repeat(6));
        doc["meshes"][0]["weights"] = json!([0.]);
        doc["meshes"][0]["primitives"][0]["targets"] = json!([{"POSITION":delta}]);
    }
    if !clips.is_empty() {
        doc["animations"] = json!([]);
    }
    for &(name, a, b) in clips {
        let input = floats(&mut doc, &mut data, "SCALAR", 1, &[a, a + (b - a) * 0.25, b]);
        let output = if kind == "morph" {
            floats(&mut doc, &mut data, "SCALAR", 1, &[0., 0.25, 1.])
        } else {
            let values = match name {
                "Base" => [0., -0.8, 0., 0.25, -0.8, 0., 1., -0.8, 0.],
                "Lift" => [0., 0., 0., 0., 0.25, 0., 0., 1., 0.],
                _ => [-1., 0., 0., -0.5, 0., 0., 1., 0., 0.],
            };
            floats(&mut doc, &mut data, "VEC3", 3, &values)
        };
        let node = if name == "Base" {
            1
        } else if kind == "skin" {
            2
        } else {
            0
        };
        let target = if kind == "morph" { "weights" } else { "translation" };
        doc["animations"].as_array_mut().unwrap().push(json!({
            "name":name,"samplers":[{"input":input,"output":output,"interpolation":"LINEAR"}],
            "channels":[{"sampler":0,"target":{"node":node,"path":target}}]
        }));
    }
    doc["buffers"] = json!([{"byteLength":data.len()}]);
    if path.extension().unwrap() == "gltf" {
        let content = base64::engine::general_purpose::STANDARD.encode(&data);
        doc["buffers"][0]["uri"] = json!(format!("data:application/octet-stream;base64,{content}"));
        fs::write(path, doc.to_string()).unwrap();
    } else {
        let mut header = doc.to_string().into_bytes();
        header.resize(header.len().next_multiple_of(4), b' ');
        let mut file = b"glTF\x02\0\0\0".to_vec();
        file.extend(((header.len() + 28 + data.len()) as u32).to_le_bytes());
        file.extend((header.len() as u32).to_le_bytes());
        file.extend(b"JSON");
        file.extend(header);
        file.extend((data.len() as u32).to_le_bytes());
        file.extend(b"BIN\0");
        file.extend(data);
        fs::write(path, file).unwrap();
    }
}

fn red_x(frame: &crate::f3d::Frame, x0: usize, x1: usize) -> f64 {
    let (mut sum, mut count) = (0, 0);
    for (i, c) in frame.data.chunks_exact(frame.channels).enumerate() {
        let x = i % frame.size.0 as usize;
        if (x0..x1).contains(&x) && c[0] > c[1].saturating_add(30) && c[0] > c[2].saturating_add(30) {
            sum += x - x0;
            count += 1;
        }
    }
    assert!(count > 100);
    sum as f64 / count as f64
}

#[test]
#[ignore = "Requires a Windows desktop with WGL and F3D 3.5"]
fn fbx_node_joint_and_morph_pixels() {
    use faska::animation::ChannelLimit;
    use faska::surface::{Mode, Settings, Source};
    let dir = std::env::temp_dir().join(format!("faska-pose-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let (tx, _rx) = mpsc::channel();
    let window = GlWindow::new(0, 300, 200, None).unwrap();
    let mut deck = Deck::new(&window, &tx).unwrap();
    deck.size = (300, 200);
    let gate = Latest::default();
    let camera = CamState::new([0., 0., 9.], [0.; 3], [0., 1., 0.], 30.);
    let mut trace = Trace::new();
    for kind in ["node", "skin", "morph"] {
        let ascii = sample::animated(kind);
        for binary in [false, true] {
            let path = dir.join(format!("{kind}-{binary}.fbx"));
            let bytes = if binary { sample::binary(&ascii) } else { ascii.as_bytes().to_vec() };
            fs::write(&path, &bytes).unwrap();
            let seq = gate.current() + 1;
            gate.request(Side::A, seq);
            let item = Prepared {
                data: Ok(Some(resources::prepare(&path).unwrap())),
                request: Request {
                    seq,
                    side: Side::A,
                    path: path.clone(),
                    view: LoadView::Open { pin: Some(camera), orthographic: false, keep_pair: false },
                    appearance: Appearance::default(),
                    start: Instant::now(),
                },
            };
            {
                let _guard = f3d_lock();
                assert!(deck.commit(item, &gate, &mut trace));
            }
            assert_eq!(deck.view.camera, camera);
            let track = deck.motion.player.active();
            println!("FBX {kind}, binary={binary}: {track:?}");
            assert_eq!(track.named(0), Some("Walk"));
            assert_eq!((track.start, track.end), (0., 1.));
            assert_eq!(track.selected_limit(), (kind == "morph").then_some((0, ChannelLimit::FbxMorph)));
            for mode in [Mode::Model, Mode::Alpha] {
                if mode == Mode::Alpha {
                    let settings = Settings { mode, ..Default::default() };
                    let model = &deck.models.0.as_ref().unwrap().scene;
                    let src = Arc::new(Source::load(&model.source, &|| false).unwrap());
                    let data = SurfaceData::prepare(src, settings, &deck.motion.player, &|| false).unwrap();
                    let req =
                        SurfaceRequest { id: seq, version: model.version, settings, prepared: Some(Box::new(data)) };
                    let _guard = f3d_lock();
                    assert!(deck.switch_surface(req, &gate, &mut trace));
                }
                let x = [0., 0.5, 1.].map(|phase| {
                    {
                        let _guard = f3d_lock();
                        deck.playback(Some(Action::Phase(phase)), Duration::ZERO, &gate, None, &mut trace);
                    }
                    assert_eq!(deck.motion.player.time(Side::A), phase);
                    let frame = deck.capture(&gate, seq, deck.stamp(), true).unwrap().0;
                    assert_eq!(frame.channels, 4);
                    let xs = frame
                        .data
                        .chunks_exact(frame.channels)
                        .enumerate()
                        .filter_map(|(i, rgba)| (rgba[3] > 127).then_some(i % 300));
                    let left = xs.clone().min().unwrap();
                    let right = xs.max().unwrap();
                    assert!(right > left + 35 && right < left + 45, "{left}..{right}");
                    (left + right) as f64 / 2.
                });
                println!("FBX {kind}, binary={binary} {mode:?} at 0, 0.5, 1 s: {x:?}");
                // Assimp в F3D 3.5 не меняет вес формы на этом образце.
                // При том же времени независимая выборка ufbx должна его менять.
                let stationary = kind == "morph" && mode == Mode::Model;
                let expected = if stationary { [170.; 3] } else { [170., 186., 201.5] };
                for (actual, expected) in x.into_iter().zip(expected) {
                    assert!((actual - expected).abs() < 2., "{kind} {binary} {mode:?}: {x:?}");
                }
            }
            assert_eq!(fs::read(&path).unwrap(), bytes);
        }
    }
    drop(deck);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "Requires a Windows desktop with WGL and F3D 3.5"]
fn motion_clips_pixels_reloads_and_atomic_frames() {
    let dir = std::env::temp_dir().join(format!("faska-motion-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let (tx, _rx) = mpsc::channel();
    let window = GlWindow::new(0, 600, 200, None).unwrap();
    let mut deck = Deck::new(&window, &tx).unwrap();
    deck.size = (600, 200);
    let gate = Latest::default();
    let camera = CamState::new([0., 0., 9.], [0.; 3], [0., 1., 0.], 30.);
    let open = LoadView::Open { pin: Some(camera), orthographic: false, keep_pair: true };
    let reload = LoadView::Reload { automatic: false };
    let load = |d: &mut Deck, file: &Path, side, view| {
        let seq = gate.current() + 1;
        gate.request(side, seq);
        let item = Prepared {
            request: Request {
                seq,
                side,
                path: file.to_owned(),
                view,
                appearance: Appearance::default(),
                start: Instant::now(),
            },
            data: Ok(Some(resources::prepare(file).unwrap())),
        };
        let _guard = f3d_lock();
        assert!(d.commit(item, &gate, &mut Trace::new()));
        assert_eq!(d.view.camera, camera);
    };
    let play = |d: &mut Deck, a, seek| {
        let _guard = f3d_lock();
        d.playback(Some(a), Duration::ZERO, &gate, seek, &mut Trace::new())
    };
    let frame = |d: &Deck| d.capture(&gate, gate.current(), d.stamp(), true).unwrap().0;
    let clips = [("Slide", 1., 3.), ("Lift", 4., 8.), ("Base", 1., 5.)];
    for ext in ["glb", "gltf"] {
        for kind in ["node", "skin", "morph"] {
            let path = dir.join(format!("{kind}.{ext}"));
            slider(&path, kind, &clips[..1]);
            load(&mut deck, &path, Side::A, open);
            let track = deck.motion.player.active();
            assert_eq!(track.named(0), Some("Slide"));
            assert_eq!((track.start, track.end), (1., 3.));
            let x = [0., 0.5, 1.].map(|phase| {
                play(&mut deck, Action::Phase(phase), None);
                red_x(&frame(&deck), 0, 600)
            });
            println!("{kind}.{ext} at 1,2,3 s: {x:?}");
            let expected = if kind == "morph" { [299.5, 330.5, 361.5] } else { [258., 299.5, 341.] };
            for (u, v) in x.into_iter().zip(expected) {
                assert!((u - v).abs() < 2.);
            }
        }
    }
    let a = dir.join("slider.glb");
    let b = dir.join("second.glb");
    slider(&a, "node", &clips);
    slider(&b, "skin", &[("Slide", 4., 8.)]);
    deck.compare(Some(Comparison::default()));
    load(&mut deck, &a, Side::A, open);
    for (ids, min, max) in [(vec![1], 4., 8.), (vec![0, 2], 1., 5.), (vec![0, 1, 2], 1., 8.), (vec![0], 1., 3.)] {
        assert!(play(&mut deck, Action::Select(Side::A, ids.clone()), None));
        let t = deck.motion.player.active();
        assert_eq!(t.selected.as_ref(), &ids);
        assert_eq!((t.start, t.end), (min, max));
    }
    load(&mut deck, &b, Side::B, open);
    assert!(play(&mut deck, Action::Seek(2.), None));
    let mid = frame(&deck);
    let player = &deck.motion.player;
    assert_eq!((player.time(Side::A), player.time(Side::B)), (2., 6.));
    assert!((red_x(&mid, 0, 300) - 149.5).abs() < 2.);
    assert!((red_x(&mid, 300, 600) - 149.5).abs() < 2.);
    deck.swap();
    assert_eq!(deck.motion.player.time(Side::B), 2.);
    assert_eq!(deck.motion.player.time(Side::A), 6.);
    deck.swap();
    gate.seek(12);
    assert!(!play(&mut deck, Action::Phase(0.2), Some(11)));
    assert!(frame(&deck).data == mid.data);
    assert!(!play(&mut deck, Action::Select(Side::A, vec![12]), None));
    assert_eq!(deck.motion.player.problem, Some(Problem::Selection));
    assert!(frame(&deck).data == mid.data);
    deck.size = (0, 0);
    assert!(!play(&mut deck, Action::Phase(0.75), None));
    assert_eq!(deck.motion.player.problem, Some(Problem::Frame));
    assert!(!deck.motion.player.playing);
    deck.size = (600, 200);
    assert!(frame(&deck).data == mid.data);
    deck.view.appearance.clay = true;
    let clay = frame(&deck);
    assert!(clay.data != mid.data);
    load(&mut deck, &a, Side::A, LoadView::RestoreMaterial(camera));
    assert!(frame(&deck).data == mid.data);
    slider(&a, "node", &[clips[1], clips[0]]);
    load(&mut deck, &a, Side::A, reload);
    assert_eq!(deck.motion.player.active().selected.as_ref(), &[1]);
    assert!(frame(&deck).data == mid.data);
    slider(&a, "node", &clips[1..]);
    load(&mut deck, &a, Side::A, reload);
    assert_eq!(deck.motion.player.problem, Some(Problem::Removed));
    assert_eq!(deck.motion.player.time(Side::A), 4.);
    slider(&b, "node", &[]);
    load(&mut deck, &b, Side::B, open);
    assert_eq!(deck.motion.player.tracks.1, Track::default());
    let still = frame(&deck);
    deck.guides.line = Some(Segment { version: 1, first: [0.; 3], last: None });
    assert!(play(&mut deck, Action::Phase(1.), None));
    assert!(deck.guides.line.is_none());
    let end = frame(&deck);
    assert!(still.data != end.data);
    for (p, q) in still.data.as_chunks::<2400>().0.iter().zip(end.data.as_chunks::<2400>().0) {
        assert!(p[1200..] == q[1200..]);
    }
    drop(deck);
    fs::remove_dir_all(dir).unwrap();
}
