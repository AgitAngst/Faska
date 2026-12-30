use super::*;
use crate::asset::{Channel, Clip, IDENTITY, Influence, Local, Mesh, Morph, Node, Skin, UvTransform};
use highlight::{Choice, Failure};

fn triangle() -> Asset {
    let prim = Primitive {
        positions: vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]],
        normals: vec![[0., 0., 1.], [0., 0., -1.], [0., 0., 1.]],
        uvs: vec![vec![[0., 0.], [1., 0.], [0., 1.]], Vec::new(), vec![[-1., 0.], [1.5, 0.], [0., 0.5]]],
        material: Some(0),
        ..Default::default()
    };
    Asset {
        format: "GLB".into(),
        meshes: vec![Mesh { primitives: vec![prim], ..Default::default() }],
        nodes: vec![Node { mesh: Some(0), ..Default::default() }],
        locals: vec![Local::default()],
        materials: vec![Material::default()],
        ..Default::default()
    }
}

fn geometry(data: Asset, mode: Mode) -> Geometry {
    Source::new(data, None, &|| false)
        .unwrap()
        .build(Settings { mode, ..Default::default() }, &[], 0., &|| false)
        .unwrap()
}

#[test]
fn original_reversed_and_calculated_normals_are_distinct() {
    let mut data = triangle();
    let g = geometry(data.clone(), Mode::Normals);
    assert!(g.info.original && !g.info.calculated);
    assert_eq!(g.vertices[0].color, [0.5, 0.5, 1., 1.]);
    assert_eq!(g.vertices[1].color, [0.5, 0.5, 0., 1.]);
    data.nodes[0].world[0] = -1.;
    data.meshes[0].primitives[0].normals[1] = [0.; 3];
    let g = geometry(data.clone(), Mode::Normals);
    assert!(g.info.original && g.info.calculated);
    assert_eq!(g.vertices[0].color[2], 1.);
    assert_eq!(g.vertices[1].extra[0], -1.);
    data.meshes[0].primitives[0].normals.clear();
    let g = geometry(data, Mode::Normals);
    assert!(!g.info.original && g.info.calculated);
    assert!(g.vertices.iter().all(|v| v.color[2] == 0.));
}

#[test]
fn uv_sets_can_have_gaps_and_outside_islands() {
    let mut data = triangle();
    let p = &mut data.meshes[0].primitives[0];
    p.per_corner = true;
    p.indices = vec![2, 1, 0];
    let source = Source::new(data, None, &|| false).unwrap();
    assert_eq!(source.info.uv_sets().collect::<Vec<_>>(), [0, 2]);
    let settings = Settings { mode: Mode::Flat, set: Some(2), ..Default::default() };
    let g = source.build(settings, &[], 0., &|| false).unwrap();
    assert_eq!(g.bounds, [[-1., 0.], [1.5, 1.]]);
    assert_eq!(g.vertices[0].xyz, [-1., 0., 0.]);
    let check = source.build(Settings { mode: Mode::Checker, ..settings }, &[], 0., &|| false).unwrap();
    assert_eq!(check.vertices[0].xyz, [0., 1., 0.]);
    assert_eq!(check.vertices[0].uv, g.vertices[0].uv);
    assert_eq!(source.build(Settings { set: Some(1), ..settings }, &[], 0., &|| false).unwrap_err(), Error::Uv);
    let mut flat = Atlas::default();
    flat.pan([5., 15.], (600, 200));
    flat.zoom_at(2., [350., 120.], (600, 200));
    assert!((flat.offset[0] + 0.2).abs() < 1e-6 && (flat.offset[1] + 0.05).abs() < 1e-6);
}

#[test]
fn base_alpha_threshold_transform_and_vertex_factor_use_the_requested_channel() {
    let mut data = triangle();
    data.meshes[0].primitives[0].colors = vec![[0., 0., 0., 0.5]; 3];
    data.materials[0].color[3] = 0.75;
    data.materials[0].maps.push(Map {
        usage: "baseColor".into(),
        texture: 0,
        uv: 2,
        transform: Some(UvTransform { offset: [1., 0.], scale: [0.5, 1.], rotation: 0. }),
        ..Default::default()
    });
    data.textures.push(Texture { width: 2, height: 1, ..Default::default() });
    let g = geometry(data.clone(), Mode::Alpha);
    assert_eq!(g.vertices[0].color[3], 1.);
    assert_eq!(g.batches[0].paint, Paint::default());
    data.materials[0].alpha = Alpha::Mask;
    data.materials[0].cutoff = 0.25;
    let g = geometry(data.clone(), Mode::Alpha);
    assert_eq!(g.vertices[0].color[3], 0.375);
    assert_eq!(g.vertices[0].uv, [0.5, 0.]);
    assert_eq!(g.batches[0].paint.mask, Some(0.25));
    let source = Source::new(data.clone(), None, &|| false).unwrap();
    let planes = source.images(&g, |_| Some(vec![255, 255, 255, 128, 0, 0, 0, 245]), &|| false).unwrap();
    assert_eq!(planes.values().next().unwrap().plane, [128, 245]);
    assert_eq!(source.images(&g, |_| Some(vec![0; 4]), &|| false).unwrap_err(), Error::Map);
    data.materials[0].alpha = Alpha::Blend;
    let g = geometry(data.clone(), Mode::Alpha);
    assert_eq!(g.batches[0].paint.mask, None);
    data.format = "OBJ".into();
    data.materials[0].maps.push(Map { usage: "transparency".into(), ..Default::default() });
    let g = geometry(data, Mode::Alpha);
    assert_eq!(g.batches[0].paint.planes[1], Some(Plane { texture: 0, channel: 0, invert: true }));
}

#[test]
fn skinned_and_morphed_geometry_follows_animated_joint_and_parent() {
    let mut data = triangle();
    data.nodes[0].skin = Some(0);
    data.nodes.extend([Node { parent: Some(2), ..Default::default() }, Node::default()]);
    let mut matrix = IDENTITY;
    matrix[12] = 2.;
    data.locals.extend([Local::default(), Local { matrix, ..Default::default() }]);
    data.skins.push(Skin { joints: vec![1], inverse_bind: vec![IDENTITY], ..Default::default() });
    let p = &mut data.meshes[0].primitives[0];
    p.influences = vec![vec![Influence { joint: 0, weight: 1. }]; 3];
    p.morphs.push(Morph { positions: vec![[0., 2., 0.]; 3], ..Default::default() });
    data.mesh_weights.push(vec![0.5]);
    data.clips.push(Clip {
        channels: vec![Channel {
            node: Some(1),
            path: "translation".into(),
            interpolation: "LINEAR".into(),
            components: 3,
            times: vec![1., 3.],
            values: vec![-1., 0., 0., 1., 0., 0.],
        }],
        ..Default::default()
    });
    let s = Source::new(data.clone(), None, &|| false).unwrap();
    let settings = Settings { mode: Mode::Normals, ..Default::default() };
    let edges = location(&data, "topology.open_edge");
    for t in [1., 2., 3.] {
        assert_eq!(s.build(settings, &[0], t, &|| false).unwrap().vertices[0].xyz, [t as f32, 1., 0.]);
        let h = s.highlight(edges.clone(), &[0], t, &|| false).unwrap();
        assert_eq!(h.mark(Choice::default()).unwrap().primary[0], [t, 1., 0.]);
    }
    data.nodes[2].parent = Some(1);
    let bad = Source::new(data, None, &|| false).unwrap();
    assert_eq!(bad.build(settings, &[0], 1., &|| false).unwrap_err(), Error::Pose);
}

fn location(asset: &Asset, code: &str) -> std::sync::Arc<crate::asset::Places> {
    crate::audit::check(asset, &|| false)
        .unwrap()
        .findings
        .into_iter()
        .find(|r| r.code == code)
        .unwrap_or_else(|| panic!("{code}"))
        .places
        .unwrap()
}

#[test]
fn active_nodes_use_the_same_local_edge_and_untransformed_uvs() {
    let mut a = triangle();
    a.nodes.push(Node { active: false, mesh: Some(0), ..Default::default() });
    let mut reflected = a.nodes[0].clone();
    reflected.world[0] = -1.;
    reflected.world[12] = 4.;
    a.nodes.push(reflected);
    let p = &mut a.meshes[0].primitives[0];
    p.per_corner = true;
    p.indices = vec![2, 1, 0];
    let s = Source::new(a, None, &|| false).unwrap();
    let edges = location(&s.asset, "topology.open_edge");
    let h = s.highlight(edges.clone(), &[], 0., &|| false).unwrap();
    assert_eq!(h.instances.iter().map(|i| i.node).collect::<Vec<_>>(), [0, 2]);
    assert_eq!(h.locations[1].edge, Some([1, 2]));
    let mut choice = Choice { place: 1, ..Default::default() };
    assert_eq!(h.mark(choice).unwrap().primary[..2], [[1., 0., 0.], [0.; 3]]);
    choice.instance = 1;
    assert_eq!(h.mark(choice).unwrap().primary[..2], [[3., 0., 0.], [4., 0., 0.]]);
    let uv = location(&s.asset, "surface.uv_outside");
    assert_eq!(uv.set, Some(2));
    let h = s.highlight(uv, &[], 0., &|| false).unwrap();
    assert_eq!(h.uv.len(), 3);
    let mut choice = Choice { instance: 1, ..Default::default() };
    assert_eq!(h.mark(choice).unwrap().primary[0], [4., 1., 0.]);
    choice.uv = true;
    assert_eq!(h.mark(choice).unwrap().primary, [[-1., 0., 0.], [1.5, 0., 0.], [0., 0.5, 0.]]);
    assert_eq!(s.highlight(edges, &[], 0., &|| true).unwrap_err(), Failure::Surface(Error::Cancelled));
}

#[test]
fn unavailable_instance_index_coordinate_set_and_pose_are_distinct() {
    let mut s = Source::new(triangle(), None, &|| false).unwrap();
    let places = location(&s.asset, "surface.uv_outside");
    let reason = |s: &Source| s.highlight(places.clone(), &[], 0., &|| false).unwrap_err();
    assert_eq!(s.highlight(places.clone(), &[1], 0., &|| false).unwrap_err(), Failure::Surface(Error::Pose));
    s.asset.meshes[0].primitives[0].uvs.clear();
    assert_eq!(reason(&s), Failure::Surface(Error::Uv));
    s.asset.meshes[0].primitives[0].positions[0][0] = f64::NAN;
    assert_eq!(reason(&s), Failure::Coordinate);
    s.asset.meshes[0].primitives[0].indices = vec![9, 0, 1];
    assert_eq!(reason(&s), Failure::Index);
    s.asset.nodes[0].active = false;
    assert_eq!(reason(&s), Failure::Instance);
    assert_eq!(Source::new(s.asset, None, &|| false).unwrap_err(), Error::Geometry);
}

#[test]
fn focus_fits_a_point_an_edge_and_a_face_without_changing_projection_or_direction() {
    use crate::camera::CamState;
    for factor in [0.0001, 100_000.] {
        for code in ["geometry.degenerate_face", "topology.open_edge", "surface.normals_inverted"] {
            let mut a = triangle();
            let p = &mut a.meshes[0].primitives[0];
            for v in &mut p.positions {
                *v = scale(*v, factor);
            }
            p.indices = vec![0, 1, 2, 2, 2, 2];
            let places = location(&a, code);
            let h = Source::new(a, None, &|| false).unwrap().highlight(places, &[], 0., &|| false).unwrap();
            let points = h.mark(Choice::default()).unwrap().primary;
            for size in [(1080, 240), (240, 1080)] {
                for orthographic in [false, true] {
                    let mut original = CamState::new([8., 4., 5.], [0.; 3], [0., 1., 0.], 33.);
                    original.orthographic = orthographic;
                    let cam = h.focus(Choice::default(), original, size).unwrap().camera;
                    assert_eq!(cam.orthographic, orthographic);
                    assert!(dot(cam.forward(), original.forward()) > 0.9999999);
                    for p in points {
                        let (x, y) = cam.project(p, f64::from(size.0) / f64::from(size.1)).unwrap();
                        assert!((0.09..0.91).contains(&x) && (0.09..0.91).contains(&y));
                    }
                }
            }
        }
    }
}

#[test]
fn snapshots_keep_source_faces_edges_and_corner_uvs_after_original_is_removed() {
    let dir = std::env::temp_dir().join(format!("faska-highlight-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    for (name, text) in [
        ("edge.obj", "v 0 0 0\nv 2 0 0\nv 0 1 0\nvt 0 0\nvt 2 0\nvt 0 1\nf 1/2 2/1 3/3\n"),
        (
            "edge.stl",
            "solid plate\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 2 0 0\nvertex 0 1 0\nendloop\nendfacet\nendsolid plate\n",
        ),
        (
            "edge.ply",
            "ply\nformat ascii 1.0\nelement vertex 3\nproperty float x\nproperty float y\nproperty float z\nelement face 1\nproperty list uchar int vertex_indices\nproperty list uchar float texcoord\nend_header\n0 0 0\n2 0 0\n0 1 0\n3 0 1 2 6 2 0 0 0 0 1\n",
        ),
    ] {
        let file = dir.join(name);
        std::fs::write(&file, text).unwrap();
        let snapshot = crate::resources::prepare(&file).unwrap();
        std::fs::remove_file(&file).unwrap();
        let s = Source::load(&snapshot, &|| false).unwrap();
        let h = s.highlight(location(&s.asset, "topology.open_edge"), &[], 0., &|| false).unwrap();
        assert_eq!(h.locations[0].face.number, 0);
        assert_eq!(h.locations[0].edge, Some([0, 1]));
        assert_eq!(h.mark(Choice::default()).unwrap().primary[..2], [[0.; 3], [2., 0., 0.]]);
        if !name.ends_with(".stl") {
            let h = s.highlight(location(&s.asset, "surface.uv_outside"), &[], 0., &|| false).unwrap();
            assert_eq!(h.uv, [[2., 0.], [0., 0.], [0., 1.]]);
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}
