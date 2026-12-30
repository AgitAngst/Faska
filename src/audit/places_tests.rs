use super::*;
use crate::asset::{MAX_FINDINGS, Mesh, Node};
use crate::compare::Pair;
use crate::review::{Evaluation, Policy, Profile, Review, export, selected_text};
use std::sync::Arc;

fn model(p: Primitive) -> Asset {
    Asset {
        meshes: vec![Mesh { primitives: vec![p], ..Default::default() }],
        nodes: vec![Node { mesh: Some(0), ..Default::default() }],
        ..Default::default()
    }
}

fn places<'a>(report: &'a Report, code: &str) -> &'a Places {
    let row = report.findings.iter().find(|f| f.code == code).unwrap_or_else(|| panic!("{code}"));
    let result = row.places.as_deref().unwrap();
    assert_eq!(row.value, result.total.to_string());
    result
}

fn examples(p: &Places) -> Vec<(u32, u32)> {
    p.examples.iter().map(|e| (e.triangle, e.other)).collect()
}

#[test]
fn numbers_precede_filtering_and_preserve_original_corners() {
    for (mode, indices, sizes, expected) in [
        (Mode::Triangles, vec![9, 0, 2, 1, 1, 2], vec![], (1, [3, 4, 5])),
        (Mode::TriangleStrip, vec![9, 0, 1, 0], vec![], (1, [2, 1, 3])),
        (Mode::TriangleFan, vec![0, 9, 1, 0], vec![], (1, [0, 2, 3])),
        (Mode::Polygons, vec![0, 9, 1, 0], vec![4], (0, [0, 2, 3])),
    ] {
        let p = Primitive {
            mode,
            indices,
            face_sizes: sizes,
            positions: vec![[0.; 3], [1., 0., 0.], [0., 1., 0.]],
            ..Default::default()
        };
        let a = model(p);
        let r = check(&a, &|| false).unwrap();
        let place = places(&r, "geometry.degenerate_face");
        assert_eq!(examples(place), [(1, 0)]);
        assert_eq!(a.meshes[0].primitives[0].triangles().nth(place.examples[0].triangle as usize), Some(expected));
    }
}

#[test]
fn welded_positions_keep_first_face_and_edge_for_each_rule() {
    let p = Primitive {
        positions: vec![[0.; 3], [1., 0., 0.], [0., 1., 0.], [-0., 0., 0.], [1., 1., 0.]],
        indices: vec![0, 1, 2, 3, 1, 2, 2, 1, 3, 0, 2, 4, 4, 0, 1],
        normals: vec![[0., 0., -1.]; 5],
        ..Default::default()
    };
    let r = check(&model(p), &|| false).unwrap();
    assert_eq!(examples(places(&r, "geometry.duplicate_face")), [(0, 1), (0, 2)]);
    assert_eq!(examples(places(&r, "surface.normals_inverted")), [(0, 0), (1, 0), (4, 0)]);
    assert_eq!(examples(places(&r, "topology.nonmanifold_edge")), [(0, 0), (0, 1), (0, 2)]);
    assert_eq!(examples(places(&r, "topology.winding")), [(3, 2)]);
    assert_eq!(examples(places(&r, "topology.open_edge")), [(3, 1), (4, 2)]);
}

#[test]
fn eighty_edges_have_sixty_four_stable_addresses_and_a_complete_total() {
    let mut p = Primitive::default();
    for i in 0..20 {
        let x = 2. * i as f64;
        p.positions.extend([[x, 0., 0.], [x + 1., 0., 0.], [x + 1., 1., 0.], [x, 1., 0.]]);
        p.indices.extend([0, 1, 2, 0, 2, 3].map(|n| 4 * i + n));
    }
    let a = model(p);
    let expected: Vec<_> = (0..16).flat_map(|n| [(2 * n, 0), (2 * n, 1), (2 * n + 1, 1), (2 * n + 1, 2)]).collect();
    assert_eq!(size_of::<Example>(), 8);
    for _ in 0..5 {
        let report = check(&a, &|| false).unwrap();
        let edges = places(&report, "topology.open_edge");
        assert_eq!((edges.total, edges.target), (80, Target::Edge));
        assert_eq!(examples(edges), expected);
        assert!(!report.findings.iter().any(|f| f.status == Status::Skipped));
        let row = report.findings.iter().find(|f| f.code == "topology.open_edge").unwrap();
        assert!(selected_text([row], true).contains("\t80\tedges\t"));
    }
}

fn seam() -> Primitive {
    let first = [[0., 0.], [1., 0.], [0., 1.]];
    let touch = [[1., 0.], [1., 1.], [0., 1.]];
    let mirror = [first[1], first[0], first[2]];
    let partial = [[-0.5, 0.], [0.5, 0.], [-0.5, 1.]];
    Primitive {
        positions: vec![[0.; 3], [1., 0., 0.], [0., 1., 0.]],
        indices: [vec![0, 0, 1], [0, 1, 2].repeat(6)].concat(),
        uvs: vec![vec![], [first, first, [[0.; 2]; 3], mirror, touch, partial, first].concat()],
        per_corner: true,
        ..Default::default()
    }
}

#[test]
fn uv_addresses_survive_both_filters_and_partial_overlap_scan() {
    let p = seam();
    let r = check(&model(p.clone()), &|| false).unwrap();
    for (code, i) in [("surface.uv_degenerate", 2), ("surface.uv_mirrored", 3), ("surface.uv_outside", 5)] {
        let address = places(&r, code);
        assert_eq!(address.set, Some(1));
        assert_eq!(examples(address), [(i, 0)]);
    }
    let all = places(&r, "surface.uv_overlap");
    assert_eq!(examples(all), [(5, 1), (5, 3), (5, 6), (1, 3), (1, 6), (3, 6)]);
    let mut findings = Vec::new();
    let mut metrics = Metrics::default();
    // Из первых четырёх сравнений одно — с соседним островом без общей площади.
    check_primitive(&p, 1, 2, &mut metrics, &mut findings, &mut false, &mut 4, &|| false, &mut 0).unwrap();
    let r = Report { findings, metrics, ..Default::default() };
    let partial = places(&r, "surface.uv_overlap");
    assert_eq!((partial.mesh, partial.primitive, partial.set, partial.total), (1, 2, Some(1), 3));
    assert_eq!(examples(partial), examples(all)[..3]);
    assert_eq!(r.metrics.uv_overlaps, 3);
    assert!(r.findings.iter().any(|f| f.code == "surface.uv_overlap_skipped" && f.places.is_none()));
}

#[test]
fn rescoring_shares_locations_and_keeps_export_and_clipboard_unchanged() {
    let mut a = model(seam());
    a.meshes[0].primitives[0].uvs.swap(0, 1);
    a.meshes[0].primitives.push(seam());
    let review = Review { report: check(&a, &|| false).unwrap(), available: true, ..Default::default() };
    let mut profile = Profile::default();
    let first = Evaluation::new(&review, &profile);
    profile.policies[Policy::NoOverlap as usize] = true;
    let after = Evaluation::new(&review, &profile);
    for (i, old) in first.rows.iter().filter(|f| f.code == "surface.uv_overlap").enumerate() {
        let row = after.rows.iter().find(|f| f.code == old.code && f.object == old.object).unwrap();
        let place = row.places.as_ref().unwrap();
        assert!(Arc::ptr_eq(old.places.as_ref().unwrap(), place));
        assert_eq!((place.primitive, place.set), (i, Some(i)));
        assert_eq!((old.status, row.status), (Status::Passed, Status::Warning));
    }
    assert!(after.rows.iter().any(|f| f.code.starts_with("budget.") && f.places.is_none()));
    let mut plain = review.clone();
    for f in &mut plain.report.findings {
        f.places = None;
    }
    for ru in [false, true] {
        let json = |r: &Review| export(&Pair(Some(Arc::new(r.clone())), None), &profile, ru);
        assert_eq!(json(&review), json(&plain));
        assert_eq!(
            selected_text(after.rows.iter(), ru),
            selected_text(Evaluation::new(&plain, &profile).rows.iter(), ru)
        );
    }
    a.findings = vec![Finding::new(Status::Passed, "x", "mesh", "", ""); MAX_FINDINGS];
    let r = check(&a, &|| false).unwrap();
    assert_eq!(r.findings.len(), MAX_FINDINGS + 1);
    assert_eq!(r.findings.last().unwrap().code, "report.limit");
    assert!(r.findings.iter().all(|f| f.places.is_none()));
}
