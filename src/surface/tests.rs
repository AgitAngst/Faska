use super::*;
use crate::asset::{Channel, Clip, IDENTITY, Influence, Local, Mesh, Morph, Node, Skin, UvTransform};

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
    for t in [1., 2., 3.] {
        assert_eq!(s.build(settings, &[0], t, &|| false).unwrap().vertices[0].xyz, [t as f32, 1., 0.]);
    }
    data.nodes[2].parent = Some(1);
    let bad = Source::new(data, None, &|| false).unwrap();
    assert_eq!(bad.build(settings, &[0], 1., &|| false).unwrap_err(), Error::Pose);
}
