use super::*;
use crate::asset::{Finding, Status::*};
use crate::compare::Pair;
use crate::resources::tests::{TestDir, glb, png_1x1};
use crate::review::{Limit, Service};
use serde_json::{Value, json};
use std::cell::Cell;
use std::fs;
use std::sync::mpsc;
use std::time::Duration;

const WAIT: Duration = Duration::from_secs(15);
const OBJ: &[u8] = b"v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n";

fn grid(root: &Path, names: &[&str]) -> Scope {
    let entries: Vec<_> = names.iter().map(|name| files::Entry { path: root.join(name), bytes: 0 }).collect();
    Scope::from_grid(root, &entries, &(0..names.len()).collect::<Vec<_>>(), false)
}

#[test]
fn all_matches_in_grid_order_without_favorites_subfolders_or_thumbnail_dependencies() {
    let td = TestDir::new("scope");
    let root = td.path();
    for name in ["Кран.glb", "кран.OBJ", "Кран.png", "Мост.fbx", "другое/Кран.stl", "data.bin"]
    {
        td.write(name, b"fixture");
    }
    let extensions = ["glb", "obj", "fbx", "stl", "png", "bin"].map(String::from).into();
    let entries = files::entries(&root.join("Кран.glb"), &extensions);
    let scope = |q, favorites| {
        let found = entries
            .iter()
            .enumerate()
            .filter_map(|(i, e)| files::matches_query(&e.path, q).then_some(i))
            .collect::<Vec<_>>();
        Scope::from_grid(root, &entries, &found, favorites)
    };
    assert_eq!((scope("", false).included(), scope("", false).excluded), (3, 1));
    assert_eq!((scope("кРАН", false).included(), scope("кран", false).excluded), (2, 1));
    assert_eq!(scope(".obj", false).paths, [root.join("кран.OBJ")]);
    assert_eq!(scope("нет", false).included(), 0);
    assert_eq!(scope("", true).included(), 0);
    let files = grid(root, &["a.gLtF", "b.STL", "c.Ply", "x.bin", "d/k.glb", "m.mtl", "x.3ds"]);
    assert_eq!((files.included(), files.excluded), (3, 4));
    let names = (0..300).map(|i| format!("{i:03}.obj")).collect::<Vec<_>>();
    let all = grid(root, &names.iter().map(String::as_str).collect::<Vec<_>>());
    assert_eq!(all.paths, names.iter().map(|name| root.join(name)).collect::<Vec<_>>());
    assert!(check(&root.join("data.bin"), &Profile::default(), &|| false).is_none());
}

fn scene(instances: usize) -> Value {
    json!({
        "asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes": (0..instances).collect::<Vec<_>>()}],
        "nodes":vec![json!({"mesh":0}); instances],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],
        "buffers":[{"byteLength":36}],
        "bufferViews":[{"buffer":0,"byteLength":36}],
        "accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,0]}]
    })
}

fn positions() -> Vec<u8> {
    [0f32, 0., 0., 1., 0., 0., 0., 1., 0.].into_iter().flat_map(f32::to_le_bytes).collect()
}

fn external(td: &TestDir, n: usize) -> PathBuf {
    let mut doc = scene(n);
    doc["buffers"][0]["uri"] = json!("mesh.bin");
    td.write("mesh.bin", &positions());
    td.write("sample.gltf", doc.to_string().as_bytes())
}

fn single(path: &Path, profile: &Profile) -> (Review, Evaluation) {
    let copy = resources::prepare(path).unwrap();
    let source = Source::new(17, path, None, Some(copy));
    let review = analyze(&source, &|| false).unwrap();
    let score = Evaluation::new(&review, profile);
    (review, score)
}

#[test]
fn six_formats_agree_with_individual_checks_and_leave_originals_untouched() {
    let td = TestDir::new("mixed");
    let glb = td.write("panel.GLB", &glb(&scene(1000).to_string(), &positions()));
    let gltf = external(&td, 1001);
    let obj = td.write("Кран.OBJ", &[&b"mtllib part.mtl\nusemtl paint\n"[..], OBJ].concat());
    let mtl = td.write("part.mtl", b"newmtl paint\nmap_Kd textures/missing.png\n");
    let png = td.write("textures/missing.png", &png_1x1());
    let stl = td.write("plate.stl", b"solid s\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 1 0 0\nvertex 0 1 0\nendloop\nendfacet\nendsolid s\n");
    let ply = td.write("sheet.ply", b"ply\nformat ascii 1.0\nelement vertex 3\nproperty float x\nproperty float y\nproperty float z\nelement face 1\nproperty list uchar int vertex_indices\nend_header\n0 0 0\n1 0 0\n0 1 0\n3 0 1 2\n");
    let fbx = td.write("rig.fbx", crate::fbx::sample::ASCII_FBX.as_bytes());
    let mut profile = Profile::default();
    profile.set(Limit::Triangles, "1000").unwrap();
    profile.set(Limit::Bones, "0").unwrap();
    let paths = [glb, gltf, obj, stl, ply, fbx, mtl, png, td.path().join("mesh.bin")];
    let bytes = || paths.each_ref().map(|p| fs::read(p).unwrap());
    let before = bytes();
    for (i, path) in paths[..6].iter().enumerate() {
        let (review, e) = single(path, &profile);
        let r = check(path, &profile, &|| false).unwrap();
        assert_eq!((r.status, r.errors, r.warnings, r.skipped), (e.status(), e.errors, e.warnings, e.skipped));
        assert!(r.fingerprint.is_some() && review.available, "{path:?}");
        let m = r.metrics.unwrap();
        let orig = &review.report.metrics;
        assert_eq!(
            (m.instance_triangles, m.texture_memory, m.estimated),
            (orig.instance_triangles, orig.texture_memory, orig.estimated)
        );
        assert_eq!(r.complete(), e.skipped == 0);
        if i < 2 {
            assert_eq!(m.instance_triangles, 1000 + i as u64);
            assert_eq!(
                e.rows.iter().find(|f| f.code == "budget.triangles").unwrap().status,
                if i == 0 { Passed } else { Warning }
            );
            assert_eq!(r.warnings, check(path, &Profile::default(), &|| false).unwrap().warnings + i);
        }
        if i == 2 {
            assert_eq!(m.texture_memory, 4);
        }
        if i == 3 {
            assert_eq!(e.rows.iter().find(|f| f.code == "budget.bones").unwrap().status, NotApplicable);
            assert!(r.complete());
        }
    }
    assert_eq!(before, bytes());
}

#[test]
fn errors_keep_only_available_metrics_and_drop_full_and_partial_copies() {
    let td = TestDir::new("partial");
    let profile = Profile::default();
    let path = td.path().join("model.obj");
    for (p, code) in [(&path, "load.missing"), (&td.write("bad.glb", b"bad"), "load.invalid")] {
        let row = check(p, &profile, &|| false).unwrap();
        assert_eq!(row.issue.unwrap().code, code);
        assert!(row.errors > 0 && row.skipped > 0 && row.metrics.is_none());
    }
    let obj = td.write("model.obj", &[&b"mtllib paint.mtl\nusemtl paint\n"[..], OBJ].concat());
    td.write("paint.mtl", b"newmtl paint\nmap_Kd lost.png\n");
    let row = check(&obj, &profile, &|| false).unwrap();
    assert_eq!(row.issue.unwrap().code, "load.missing");
    assert!(row.fingerprint.is_none() && row.skipped != 0 && row.errors != 0);
    assert_eq!(row.metrics.unwrap().instance_triangles, 1);
    for ready in [false, true] {
        let (failure, snapshot) = if ready {
            td.write("lost.png", &png_1x1());
            (None, resources::prepare(&obj).unwrap())
        } else {
            (Some(Failure::Missing), resources::prepare_for_view(&obj, || false).unwrap_err().partial.unwrap())
        };
        let copy = snapshot.path().parent().unwrap().to_owned();
        let row = evaluate(Source::new(0, &obj, failure, Some(snapshot)), &profile, &|| false).unwrap();
        assert_eq!(row.fingerprint.is_some(), ready);
        assert!(!copy.exists());
    }
    for reference in ["../unrelated.png", "https://example.invalid/never.png", "//host/map.png"] {
        let mut doc = scene(1);
        doc["buffers"][0]["uri"] = json!("vertices.bin");
        doc["images"] = json!([{"uri":reference}]);
        td.write("vertices.bin", &positions());
        let file = td.write("ref.gltf", doc.to_string().as_bytes());
        let row = check(&file, &profile, &|| false).unwrap();
        assert!(!row.complete() && row.fingerprint.is_none());
        assert_eq!(row.issue.unwrap().code, "load.access");
        assert_eq!(row.metrics.unwrap().instance_triangles, 1);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        let _locked = fs::OpenOptions::new().read(true).share_mode(0).open(&obj).unwrap();
        let row = check(&obj, &profile, &|| false).unwrap();
        assert_eq!(row.issue.unwrap().code, "load.access");
        assert!(row.metrics.is_none());
    }
}

#[test]
fn changed_buffer_during_final_verification_is_not_a_stable_version() {
    let td = TestDir::new("changing");
    let path = external(&td, 1);
    let steps = Cell::new(0);
    let count = || {
        steps.set(steps.get() + 1);
        false
    };
    drop(resources::prepare_for_view(&path, count).unwrap());
    // Последние три точки: два чтения короткого буфера (данные, EOF) и передача копии.
    let change_at = steps.replace(0) - 2;
    let row = check(&path, &Profile::default(), &|| {
        count();
        if steps.get() == change_at {
            td.write("mesh.bin", &[0; 36]);
        }
        false
    })
    .unwrap();
    assert_eq!(row.issue.unwrap().code, "load.invalid");
    assert!(row.skipped > 0 && row.fingerprint.is_none() && row.metrics.is_none());
    assert!(check(&path, &Profile::default(), &|| true).is_none());
}

#[test]
fn overlap_budget_marks_an_incomplete_evaluation_without_losing_the_geometry() {
    let td = TestDir::new("uv");
    let obj = format!("v 0 0 0\nv 1 0 0\nv 0 1 0\nvt 0 0\nvt 1 0\nvt 0 1\n{}", "f 1/1 2/2 3/3\n".repeat(1416));
    let path = td.write("overlap.obj", obj.as_bytes());
    let row = check(&path, &Profile::default(), &|| false).unwrap();
    assert!(row.skipped > 0);
    assert_eq!(row.metrics.unwrap().instance_triangles, 1416);
    let (_, e) = single(&path, &Profile::default());
    assert!(e.rows.iter().any(|f| f.status == Skipped && f.code == "surface.uv_overlap_skipped"));
    assert_eq!(row.skipped, e.skipped);
}

fn outcome(statuses: &[Status]) -> Outcome {
    let mut r = Review { available: true, ..Default::default() };
    r.report.metrics.estimated = true;
    for (i, &s) in statuses.iter().enumerate() {
        r.report.findings.push(Finding::new(
            s,
            format!("check.{i}"),
            "scene",
            format!("Причина {i}"),
            format!("Reason {i}"),
        ));
    }
    Outcome::from_review(&r, &Profile::default(), Some(123456789))
}

#[test]
fn priority_and_intersecting_counts_are_independent_of_search_and_selection() {
    let mut run = mock(&["Кран.OBJ", "b.ply", "c.gltf", "d.stl", "e.fbx"]);
    run.replace(0, outcome(&[Skipped, Warning, Error, Error]));
    run.replace(1, outcome(&[Warning]));
    run.replace(2, outcome(&[Skipped]));
    run.replace(3, outcome(&[NotApplicable]));
    let row = run.models[0].result.as_ref().unwrap();
    assert_eq!((row.status, row.complete(), row.errors), (Error, false, 2));
    let issue = row.issue.as_ref().unwrap();
    assert_eq!((issue.code.as_str(), issue.reason(true), issue.reason(false)), ("check.2", "Причина 2", "Reason 2"));
    assert_eq!(row.metrics, Some(Metrics { instance_triangles: 0, texture_memory: 0, estimated: true }));
    let counts = Counts { processed: 4, errors: 1, warnings: 2, skipped: 2, passed: 1 };
    for (filter, expected) in
        Filter::ALL.into_iter().zip([vec![0, 1, 2, 3, 4], vec![0], vec![0, 1], vec![0, 2], vec![3], vec![4]])
    {
        run.show(filter, String::new());
        assert_eq!(run.visible(), expected);
        assert_eq!(run.counts(), counts);
        assert_eq!(run.remaining(), 1);
    }
    for query in ["кРаН", ".obj"] {
        run.show(Filter::Warnings, query.into());
        assert_eq!(run.visible(), [0]);
        run.show(Filter::Passed, query.into());
        assert!(run.visible().is_empty() && run.selected().is_none());
    }
    run.show(Filter::Warnings, String::new());
    run.replace(0, outcome(&[]));
    assert_eq!(run.selected(), Some(1));
    run.replace(1, outcome(&[Error]));
    assert_eq!(run.selected(), None);
    assert_eq!(run.counts(), Counts { processed: 4, errors: 1, warnings: 0, skipped: 1, passed: 2 });
}

#[test]
fn editing_the_last_matching_row_keeps_the_preceding_row_and_zero_counts() {
    let mut run = mock(&["first.obj", "skipped.ply", "last.obj"]);
    run.replace(0, outcome(&[Warning, Skipped]));
    run.replace(1, outcome(&[Skipped, NotApplicable]));
    run.replace(2, outcome(&[Warning, Error]));
    run.show(Filter::Warnings, ".obj".into());
    run.select(2);
    run.replace(2, outcome(&[Passed]));
    assert_eq!(run.selected(), Some(0));
    assert_eq!(run.visible(), [0]);
    assert_eq!(run.counts(), Counts { processed: 3, errors: 0, warnings: 1, skipped: 2, passed: 1 });
    let warning = run.models[0].result.as_ref().unwrap();
    assert_eq!(warning.status, Warning);
    assert!(!warning.complete());
    assert_eq!(warning.issue.as_ref().unwrap().reason(false), "Reason 0");
    assert_eq!(run.models[1].result.as_ref().unwrap().status, Skipped);
}

fn mock(names: &[&str]) -> Run {
    let root = Path::new("samples");
    Run::new(1, root.to_owned(), "private search".into(), grid(root, names), None)
}

fn wait(run: &mut Run, service: &Service) {
    let reply = service.folder_done.recv_timeout(WAIT).unwrap();
    run.accept(reply, service);
    assert_eq!(run.counts.processed + run.remaining(), run.models.len());
}

#[test]
fn launch_freezes_paths_and_profile_but_opens_each_file_at_its_turn() {
    let td = TestDir::new("frozen");
    let root = td.path().to_owned();
    let p = td.write("a.glb", &glb(&scene(1000).to_string(), &positions()));
    td.write("b.glb", b"replaced before its turn");
    td.write("other/b.glb", b"not in the list");
    let mut profile = Profile::default();
    profile.set(Limit::Triangles, "1000").unwrap();
    let service = Service::start().unwrap();
    let list = grid(&root, &["a.glb", "missing.obj", "b.glb"]);
    let mut run = Run::start(&service, 31, root.clone(), "".into(), list, Some(profile)).unwrap();
    wait(&mut run, &service);
    profile.set(Limit::Triangles, "1001").unwrap();
    fs::remove_file(p).unwrap();
    td.write("c.obj", OBJ);
    td.write("b.glb", &glb(&scene(1001).to_string(), &positions()));
    wait(&mut run, &service);
    wait(&mut run, &service);
    assert_eq!(run.current(), None);
    assert_eq!(run.models.len(), 3);
    assert_eq!(run.models[1].result.as_ref().unwrap().issue.as_ref().unwrap().code, "load.missing");
    let a = run.models[0].result.as_ref().unwrap();
    let b = run.models[2].result.as_ref().unwrap();
    assert_eq!(a.warnings + 1, b.warnings);
    assert_eq!(run.profile.limits[0], Some(1000));
    assert_ne!(run.profile, profile);
    assert_eq!(b.metrics.unwrap().instance_triangles, 1001);
}

#[test]
fn cancelled_prefix_recheck_and_late_replies_do_not_cross_runs() {
    let td = TestDir::new("cancel");
    let service = Service::start().unwrap();
    let root = td.path();
    for i in 0..10 {
        if i != 3 {
            td.write(&format!("{i}.obj"), OBJ);
        }
    }
    let mut profile = Profile::default();
    profile.set(Limit::Triangles, "0").unwrap();
    let list = grid(root, &["0.obj", "1.obj", "2.obj", "3.obj", "4.obj", "5.obj", "6.obj", "7.obj", "8.obj", "9.obj"]);
    let mut run = Run::start(&service, 15, root.into(), ".obj".into(), list, Some(profile)).unwrap();
    for _ in 0..7 {
        wait(&mut run, &service);
    }
    assert!(run.export(true).is_none() && !run.recheck(0, &service));
    let late = service.folder_done.recv_timeout(WAIT).unwrap();
    run.cancel(&service);
    assert!(run.stopping());
    run.accept(late, &service);
    assert!(!run.stopping() && !run.interrupted());
    assert_eq!((run.remaining(), run.counts.processed, run.counts.errors), (3, 7, 1));
    assert!(!run.recheck(7, &service));
    let before = run.export(false).unwrap().json();
    td.write("3.obj", OBJ);
    assert!(run.recheck(3, &service));
    let late = service.folder_done.recv_timeout(WAIT).unwrap();
    let old = late.ticket;
    run.cancel(&service);
    run.accept(late, &service);
    assert_eq!(before, run.export(false).unwrap().json());
    assert!(run.recheck(3, &service));
    run.accept(Reply { ticket: old, result: None }, &service);
    assert_eq!(run.current(), Some(3));
    wait(&mut run, &service);
    assert_eq!(run.counts.errors, 0);
    assert_eq!(
        run.models[3].result,
        run.models[0].result.as_ref().map(|_| check(&root.join("3.obj"), &profile, &|| false).unwrap())
    );
    fs::remove_file(root.join("3.obj")).unwrap();
    assert!(run.recheck(3, &service));
    wait(&mut run, &service);
    assert_eq!(before, run.export(false).unwrap().json());
    let mut new = Run::start(&service, 16, root.into(), "".into(), grid(root, &["0.obj"]), None).unwrap();
    new.accept(Reply { ticket: old, result: Some(outcome(&[Error])) }, &service);
    assert_eq!(new.current(), Some(0));
    wait(&mut new, &service);
    new.cancel(&service);
    assert_eq!((new.remaining(), new.counts.errors), (0, 0));
}

#[test]
fn foreground_priority_and_cancellation_are_independent_at_file_boundaries() {
    let (gate, blocked) = mpsc::channel();
    let (sent, events) = mpsc::channel();
    let (entered, calls) = mpsc::channel();
    let id = std::thread::current().id();
    let service = Service::spawn(
        move || {
            sent.send(std::thread::current().id()).unwrap();
            blocked.recv_timeout(WAIT).unwrap();
        },
        move |job, cancelled| {
            entered.send((job.ticket.index, std::thread::current().id())).unwrap();
            assert!(!cancelled());
            Reply { ticket: job.ticket, result: Some(outcome(&[])) }
        },
    )
    .unwrap();
    let root = Path::new("samples");
    let mut run = Run::start(&service, 1, root.into(), "".into(), grid(root, &["a.obj", "b.obj"]), None).unwrap();
    let thread = events.recv_timeout(WAIT).unwrap();
    assert_ne!(thread, id);
    assert_eq!(calls.recv_timeout(WAIT).unwrap(), (0, thread));
    run.receive(&service);
    assert_eq!(run.current(), Some(1));
    let input = |version| Some(Source::new(version, Path::new("displayed.obj"), Some(Failure::Missing), None));
    service.submit(Pair(input(1), None));
    service.cancel();
    service.submit(Pair(input(2), None));
    service.submit(Pair(input(3), input(4)));
    gate.send(()).unwrap();
    assert_eq!(events.recv_timeout(WAIT).unwrap(), thread);
    let pair = service.receive().unwrap();
    assert_eq!((pair.0.unwrap().version, pair.1.unwrap().version), (3, 4));
    assert!(calls.try_recv().is_err());
    gate.send(()).unwrap();
    assert_eq!(events.recv_timeout(WAIT).unwrap(), thread);
    assert_eq!(calls.recv_timeout(WAIT).unwrap(), (1, thread));
    run.receive(&service);
    assert_eq!(run.remaining(), 0);
    assert!(run.recheck(0, &service));
    service.submit(Pair(input(5), None));
    run.cancel(&service);
    assert!(run.current().is_none());
    gate.send(()).unwrap();
    events.recv_timeout(WAIT).unwrap();
    assert_eq!(service.receive().unwrap().0.unwrap().version, 5);
    gate.send(()).unwrap();
}

#[test]
fn stop_active_worker_and_cancel_before_first_result_do_not_require_another_job() {
    for close in [false, true] {
        let (entered, started) = mpsc::channel();
        let (signal, events) = mpsc::channel();
        let service = Service::spawn(
            move || {
                let _ = signal.send(());
            },
            move |job, cancelled| {
                entered.send(()).unwrap();
                let start = std::time::Instant::now();
                while !cancelled() {
                    assert!(start.elapsed() < WAIT);
                    std::thread::yield_now();
                }
                Reply { ticket: job.ticket, result: None }
            },
        )
        .unwrap();
        let root = Path::new("samples");
        let begin = || Run::start(&service, 1, root.into(), "".into(), grid(root, &["test.obj"]), None);
        let mut run = begin().unwrap();
        started.recv_timeout(WAIT).unwrap();
        if close {
            service.request_stop();
            assert!(begin().is_none());
        } else {
            run.cancel(&service);
            assert!(run.stopping());
        }
        events.recv_timeout(WAIT).unwrap();
        run.receive(&service);
        assert_eq!(run.current(), None);
        assert_eq!(run.remaining(), 1);
        assert_eq!(run.interrupted(), close);
        drop(service);
    }
}

#[test]
fn a_missing_worker_unblocks_the_summary_and_preserves_accepted_rows() {
    let (notify, events) = mpsc::channel();
    let service = Service::spawn(
        move || {
            let _ = notify.send(());
        },
        |job, _| {
            // Проверяем Drop канала при аварийном завершении рабочего потока.
            assert_eq!(job.ticket.index, 0, "simulated worker failure");
            Reply { ticket: job.ticket, result: Some(outcome(&[Passed])) }
        },
    )
    .unwrap();
    let root = Path::new("samples");
    let start = |id| Run::start(&service, id, root.into(), "".into(), grid(root, &["one.obj", "two.obj"]), None);
    let mut run = start(1).unwrap();
    events.recv_timeout(WAIT).unwrap();
    run.receive(&service);
    events.recv_timeout(WAIT).unwrap();
    run.receive(&service);
    assert!(run.interrupted() && service.stopped() && run.current().is_none());
    assert_eq!(run.counts().passed, 1);
    assert_eq!(run.remaining(), 1);
    assert!(start(2).is_none());
    assert!(!service.submit(Pair::default()));
    let export = run.export(false).unwrap();
    let fresh = Service::start().unwrap();
    assert!(!run.recheck(0, &fresh));
    let doc: Value = serde_json::from_slice(&export.json()).unwrap();
    assert_eq!(doc["models"][0]["result"]["status"], "passed");
    assert_eq!(doc["models"][1]["result"], Value::Null);
    assert!(run.recheck(0, &fresh));
    wait(&mut run, &fresh);
    assert!(!run.interrupted());
    assert_eq!(run.counts().processed, 1);
    assert_eq!(run.remaining(), 1);
}

#[test]
fn export_is_private_ordered_independent_of_filters_and_distinguishes_unknown_from_zero() {
    let mut run = mock(&["Кран.obj", "b.stl", "c.obj", "d.fbx", "e.glb", "f.gltf", "g.obj", "h.obj", "i.obj", "j.obj"]);
    let export = |run: &Run, ru| serde_json::from_slice::<Value>(&run.export(ru).unwrap().json()).unwrap();
    let empty = export(&run, true);
    assert_eq!(empty["state"], "cancelled");
    assert_eq!(empty["counts"]["unprocessed"], 10);
    assert!(empty["models"].as_array().unwrap().iter().all(|m| m["result"].is_null()));
    let mut empty_en = export(&run, false);
    empty_en["language"] = json!("ru");
    assert_eq!(empty, empty_en);
    run.replace(0, outcome(&[Error, Skipped, Warning]));
    run.replace(1, outcome(&[Warning]));
    let mut damaged = Review::default();
    damaged.report.findings.push(Finding::new(
        Skipped,
        "reader.failed",
        "private object",
        r"C:\private\model",
        "/private/model",
    ));
    run.replace(2, Outcome::from_review(&damaged, &run.profile, None));
    for i in 3..7 {
        run.replace(i, outcome(&[Passed]));
    }
    run.show(Filter::Errors, "КРАН".into());
    let en = export(&run, false);
    assert_eq!(en["models"][0]["result"]["issue"]["reason"], "Reason 0");
    assert_eq!(en["models"][2]["result"]["issue"]["reason"], "…");
    assert_eq!(
        en["counts"],
        json!({"total":10,"processed":7,"unprocessed":3,"passed":4,"withErrors":1,"withWarnings":2,"withSkipped":2})
    );
    let bytes = run.export(true).unwrap().json();
    run.show(Filter::All, String::new());
    assert_eq!(bytes, run.export(true).unwrap().json());
    let ru = export(&run, true);
    assert_eq!(ru["schema"], "faska.folder-review");
    assert_eq!(ru["version"], 1);
    assert_eq!(ru["profileFallback"], true);
    assert_eq!(ru["profile"], Profile::default().json());
    assert_eq!(ru["models"][0]["file"], "Кран.obj");
    assert_eq!(ru["models"][0]["result"]["issue"]["reason"], "Причина 0");
    assert_eq!(
        ru["models"][0]["result"]["metrics"],
        json!({"instanceTriangles":0,"textureRgba8Bytes":0,"estimatedTriangles":true})
    );
    assert_eq!(ru["models"][2]["result"]["metrics"], Value::Null);
    assert_eq!(ru["models"][3]["result"]["issue"], Value::Null);
    assert_eq!(ru["models"][7]["result"], Value::Null);
    for text in [ru.to_string(), en.to_string()] {
        for private in ["private", "samples", "123456789", "fingerprint", "operation", "places", "КРАН"] {
            assert!(!text.contains(private));
        }
    }
    for i in 7..10 {
        run.replace(i, outcome(&[]));
    }
    let full = export(&run, false);
    assert_eq!(full["state"], "completed");
    assert_eq!(full["counts"]["processed"], 10);
    assert_eq!(full["models"][9]["file"], "j.obj");
    let full_ru = export(&run, true);
    assert_eq!(full_ru["counts"], full["counts"]);
    assert_eq!(full_ru["state"], full["state"]);
    assert_eq!(full_ru["models"][0]["result"]["issue"]["reason"], "Причина 0");
    assert_eq!(full["models"][0]["result"]["issue"]["reason"], "Reason 0");
    let mut named = mock(&["A.obj", "B\n.glb"]);
    Arc::get_mut(&mut named.models).unwrap()[0].path = r"source\private\A.obj".into();
    named.profile.set(Limit::Triangles, "0").unwrap();
    named.fallback = false;
    let doc = export(&named, true);
    assert_eq!(doc["models"], json!([{"file":"A.obj","result":null},{"file":"B.glb","result":null}]));
    assert_eq!(doc["profile"]["limits"]["triangles"], 0);
    assert_eq!(doc["profileFallback"], false);
}
