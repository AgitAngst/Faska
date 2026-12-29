//! Перенос индексов в общую модель проверки. Угол OBJ адресует позицию,
//! нормаль и текстурную координату независимо. У STL нормаль общая на грань.
use super::{Group, Mesh, check, load_until, read_bytes};
use crate::asset::{self, Alpha, Asset, Finding, Map, Material, Mode, Node, Primitive, Status, Texture, push_finding};
use crate::resources::{local_dependency, map_options, split_tokens};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

pub fn read(path: &Path, cancelled: &dyn Fn() -> bool) -> Result<Asset, String> {
    let mut source = load_until(path, cancelled)?;
    let format = path.extension().unwrap_or_default().to_string_lossy().to_ascii_uppercase();
    let mut asset = Asset { format, ..Asset::default() };
    if source.vertices.len() > asset::MAX_VERTICES
        || source.faces.iter().map(|f| f.corners.len()).sum::<usize>() > asset::MAX_INDICES
    {
        return Err("meshes: analysis limit".into());
    }
    let material_ids = materials(path, &source, &mut asset, cancelled)?;
    if source.groups.is_empty() {
        source.groups.push(Group { name: String::new(), face: 0, line: 0, point: 0 });
    }
    source.groups.push(Group {
        name: String::new(),
        face: source.faces.len(),
        line: source.lines.len(),
        point: source.points.len(),
    });
    let mut remaining = asset::MAX_VERTICES;
    let mut used = vec![false; source.vertices.len()];
    for pair in source.groups.windows(2) {
        check(cancelled)?;
        let (group, end) = (&pair[0], &pair[1]);
        let mut mesh = asset::Mesh { name: group.name.clone(), ..Default::default() };
        if group.face < end.face {
            let faces = &source.faces[group.face..end.face];
            let mut prim = Primitive { per_corner: true, ..Default::default() };
            let mut remap = HashMap::new();
            let mut has_uv = false;
            let mut has_normal = false;
            let mut mixed_uv = false;
            let mut mixed_normal = false;
            if faces.iter().any(|f| f.corners.len() != 3) {
                prim.mode = Mode::Polygons;
            }
            for (offset, face) in faces.iter().enumerate() {
                if offset % 4096 == 0 {
                    check(cancelled)?;
                }
                let index = group.face + offset;
                if prim.mode == Mode::Polygons {
                    prim.face_sizes.push(face.corners.len());
                }
                if !source.face_materials.is_empty() {
                    prim.face_materials.push(source.face_materials[index].and_then(|n| material_ids[n]));
                }
                for c in &face.corners {
                    used[c.vertex] = true;
                    let local = *remap.entry(c.vertex).or_insert_with(|| {
                        prim.positions.push(source.vertices[c.vertex]);
                        prim.positions.len() - 1
                    });
                    prim.indices.push(local);
                    if !source.normals.is_empty() {
                        has_normal |= c.normal.is_some();
                        mixed_normal |= c.normal.is_none();
                        prim.normals.push(c.normal.map(|i| source.normals[i]).unwrap_or([f64::NAN; 3]));
                    }
                    if !source.uvs.is_empty() {
                        has_uv |= c.uv.is_some();
                        mixed_uv |= c.uv.is_none();
                        if prim.uvs.is_empty() {
                            prim.uvs.push(Vec::new());
                        }
                        prim.uvs[0].push(c.uv.map(|i| source.uvs[i]).unwrap_or([f64::NAN; 2]));
                    }
                    if !source.colors.is_empty() || !source.face_colors.is_empty() {
                        let mut color = source.colors.get(c.vertex).copied().unwrap_or([1.; 4]);
                        if let Some(tint) = source.face_colors.get(index) {
                            for (v, mul) in color.iter_mut().zip(tint) {
                                *v *= mul;
                            }
                        }
                        prim.colors.push(color);
                    }
                }
            }
            if !has_normal {
                prim.normals.clear();
            }
            if !has_uv {
                prim.uvs.clear();
            }
            if (has_uv && mixed_uv) || (has_normal && mixed_normal) {
                push_finding(
                    &mut asset.findings,
                    Finding::new(
                        Status::Warning,
                        "obj.partial_attribute",
                        format!("mesh[{}]", asset.meshes.len()),
                        "Часть углов без UV или нормалей. Проверьте индексы всех граней.",
                        "Some corners lack UVs or normals. Check indices on every face.",
                    ),
                );
            }
            if let Some(Some(first)) = prim.face_materials.first().copied()
                && prim.face_materials.iter().all(|id| *id == Some(first))
            {
                prim.material = Some(first);
                prim.face_materials.clear();
            }
            mesh.primitives.push(prim);
        }
        if group.line < end.line {
            let mut lines = Primitive { mode: Mode::Lines, ..Default::default() };
            let mut remap = HashMap::new();
            for line in &source.lines[group.line..end.line] {
                check(cancelled)?;
                for &index in line.windows(2).flatten() {
                    if lines.indices.len() >= asset::MAX_INDICES {
                        return Err("meshes: line limit".into());
                    }
                    used[index] = true;
                    let i = *remap.entry(index).or_insert_with(|| {
                        lines.positions.push(source.vertices[index]);
                        if let Some(c) = source.colors.get(index) {
                            lines.colors.push(*c);
                        }
                        lines.positions.len() - 1
                    });
                    lines.indices.push(i);
                }
            }
            mesh.primitives.push(lines);
        }
        if source.point_cloud {
            let mut points = Primitive {
                mode: Mode::Points,
                positions: std::mem::take(&mut source.vertices),
                normals: std::mem::take(&mut source.normals),
                colors: std::mem::take(&mut source.colors),
                ..Default::default()
            };
            if !source.uvs.is_empty() {
                points.uvs.push(std::mem::take(&mut source.uvs));
            }
            used.fill(true);
            mesh.primitives.push(points);
        } else if group.point < end.point {
            let mut points = Primitive { mode: Mode::Points, ..Default::default() };
            for &i in &source.points[group.point..end.point] {
                used[i] = true;
                points.positions.push(source.vertices[i]);
                if let Some(c) = source.colors.get(i) {
                    points.colors.push(*c);
                }
            }
            mesh.primitives.push(points);
        }
        for p in &mesh.primitives {
            remaining = remaining.checked_sub(p.positions.len()).ok_or("meshes: vertex limit")?;
        }
        asset.nodes.push(Node { name: group.name.clone(), mesh: Some(asset.meshes.len()), ..Default::default() });
        asset.meshes.push(mesh);
    }
    let unused = used.iter().filter(|v| !**v).count();
    if unused > 0 {
        push_finding(
            &mut asset.findings,
            Finding::new(
                Status::Warning,
                "geometry.unused_vertices",
                "scene",
                "На эти позиции нет ссылок. Удалите лишние вершины перед экспортом.",
                "No references to these positions. Remove unused vertices before export.",
            )
            .with_value(unused, "vertices"),
        );
    }
    check(cancelled)?;
    asset.infer_lods();
    Ok(asset)
}

fn materials(
    path: &Path,
    source: &Mesh,
    asset: &mut Asset,
    cancelled: &dyn Fn() -> bool,
) -> Result<Vec<Option<usize>>, String> {
    let root = path.parent().unwrap_or_else(|| Path::new("."));
    let mut names = HashMap::new();
    let mut textures = HashMap::<PathBuf, usize>::new();
    let mut loaded = HashSet::new();
    let mut left = 256 * 1024 * 1024;
    let mut text_left = 64 * 1024 * 1024;
    let mut map_count = 0;
    for (lib_idx, name) in source.libraries.iter().enumerate() {
        check(cancelled)?;
        let file = local_dependency(root, root, name);
        if let Some(f) = &file
            && !loaded.insert(f.clone())
        {
            continue;
        }
        let Some((file, bytes)) =
            file.and_then(|file| read_bytes(&file, text_left, cancelled).ok().map(|bytes| (file, bytes)))
        else {
            push_finding(
                &mut asset.findings,
                Finding::new(
                    Status::Error,
                    "obj.mtl",
                    format!("library[{lib_idx}]"),
                    "Не удалось прочитать MTL. Проверьте размер и путь внутри папки модели.",
                    "Could not read MTL. Check its size and path inside the model folder.",
                ),
            );
            continue;
        };
        text_left -= bytes.len();
        let mut current: Option<usize> = None;
        let text = String::from_utf8_lossy(&bytes);
        for (line_idx, line) in text.trim_start_matches('\u{feff}').lines().enumerate() {
            check(cancelled)?;
            if line.len() > 1024 * 1024 {
                return Err("meshes: MTL line limit".into());
            }
            let fields = split_tokens(line);
            let Some(key) = fields.first().map(|k| k.to_ascii_lowercase()) else {
                continue;
            };
            let object = || format!("library[{lib_idx}].line[{}]", line_idx + 1);
            if key == "newmtl" {
                if asset.materials.len() >= 65536 {
                    return Err("meshes: material limit".into());
                }
                let id = asset.materials.len();
                let name = fields[1..].join(" ");
                if name.is_empty() || names.insert(name.clone(), id).is_some() {
                    push_finding(
                        &mut asset.findings,
                        Finding::new(
                            Status::Warning,
                            "obj.material_name",
                            object(),
                            "Пустое или повторное имя материала. Задайте уникальные имена.",
                            "Missing or duplicate material name. Assign unique names.",
                        ),
                    );
                }
                asset.materials.push(Material { name, ..Default::default() });
                current = Some(id);
                continue;
            }
            let Some(id) = current else {
                continue;
            };
            let mat = &mut asset.materials[id];
            let number = |i: usize| fields.get(i).and_then(|v| v.parse::<f64>().ok()).unwrap_or(f64::NAN);
            let (usage, channels) = match key.as_str() {
                "kd" => {
                    for (i, channel) in mat.color[..3].iter_mut().enumerate() {
                        *channel = number(i + 1);
                    }
                    continue;
                }
                "d" | "tr" => {
                    let d = if key == "tr" {
                        1. - number(1)
                    } else {
                        number(1 + usize::from(fields.get(1).is_some_and(|s| s == "-halo")))
                    };
                    mat.color[3] = d;
                    if d != 1. {
                        mat.alpha = Alpha::Blend;
                    }
                    continue;
                }
                "map_kd" => ("baseColor", "RGBA"),
                "map_d" | "map_tr" => {
                    mat.alpha = Alpha::Blend;
                    (if key == "map_tr" { "transparency" } else { "opacity" }, "R")
                }
                "map_bump" | "bump" | "norm" | "map_normal" => ("normal", "RGB"),
                "map_ka" => ("ambient", "RGB"),
                "map_ks" => ("specular", "RGB"),
                "map_ke" => ("emissive", "RGB"),
                "map_pr" => ("roughness", "R"),
                "map_pm" => ("metallic", "R"),
                "disp" | "refl" | "decal" => (key.as_str(), "RGB"),
                k if k.starts_with("map_") => ("other", "RGB"),
                _ => continue,
            };
            let Some((name, transform, channel)) = map_options(&fields) else {
                push_finding(
                    &mut asset.findings,
                    Finding::new(
                        Status::Error,
                        "obj.map",
                        object(),
                        "Неразборчивая ссылка на карту. Проверьте параметры MTL.",
                        "Unreadable map reference. Check the MTL options.",
                    ),
                );
                continue;
            };
            if map_count >= 65536 {
                return Err("meshes: map limit".into());
            }
            map_count += 1;
            let resolved = local_dependency(root, file.parent().unwrap_or(root), &name);
            let texture = if let Some(i) = resolved.as_ref().and_then(|p| textures.get(p)) {
                *i
            } else {
                let i = asset.textures.len();
                let mut tex = Texture {
                    key: format!("image-{i}"),
                    name: name.rsplit(['\\', '/']).next().unwrap_or("").to_string(),
                    ..Default::default()
                };
                if let Some(file) = resolved {
                    textures.insert(file.clone(), i);
                    if let Ok(data) = read_bytes(&file, left.min(asset::MAX_TEXTURE_BYTES), cancelled) {
                        left -= data.len();
                        tex.bytes = data.len() as u64;
                        if let Some((w, h)) = crate::game_gltf::image_dimensions(&data) {
                            tex.width = w;
                            tex.height = h;
                            tex.channels = crate::game_gltf::png_channels(&data);
                        } else {
                            tex.damaged = true;
                        }
                        tex.data = data.into();
                    } else {
                        push_finding(
                            &mut asset.findings,
                            Finding::new(
                                Status::Skipped,
                                "obj.texture_limit",
                                object(),
                                "Карта недоступна или слишком велика. Проверьте права и объём.",
                                "Map is inaccessible or too large. Check permissions and size.",
                            ),
                        );
                    }
                } else {
                    tex.missing = true;
                }
                asset.textures.push(tex);
                i
            };
            mat.maps.push(Map {
                texture,
                usage: usage.into(),
                channels: if channel.is_empty() { channels.into() } else { channel },
                uv: 0,
                transform,
            });
        }
    }
    Ok(source
        .materials
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let id = names.get(name).copied();
            if id.is_none() {
                push_finding(
                    &mut asset.findings,
                    Finding::new(
                        Status::Error,
                        "obj.usemtl",
                        format!("usemtl[{i}]"),
                        "Материал не объявлен. Сверьте usemtl и newmtl.",
                        "Undeclared material. Check usemtl against newmtl.",
                    ),
                );
            }
            id
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resources::prepare;
    use std::fs;

    #[test]
    fn obj_groups_independent_indices_materials_and_maps() {
        use base64::Engine as _;
        let dir = std::env::temp_dir().join(format!("faska-obj-groups-{}", std::process::id()));
        fs::create_dir_all(dir.join("mats")).unwrap();
        fs::write(
            dir.join("blue ink.png"),
            base64::engine::general_purpose::STANDARD
                .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8Xw8AAwMCAO+ip1sAAAAASUVORK5CYII=")
                .unwrap(),
        )
        .unwrap();
        fs::write(dir.join("mats/a file.mtl"), "newmtl a\nmap_Kd -s 2 4 -o -1 0 1 ../blue ink.png\n").unwrap();
        fs::write(dir.join("b.mtl"), "newmtl b\nTr 0.25\nmap_d -imfchan r \"blue ink.png\"\n").unwrap();
        let file = dir.join("quad.obj");
        fs::write(&file,"mtllib \"mats/a file.mtl\" b.mtl\no test\nv 0 0 0 1 0 0 0.5\nv 2 0 0\nv 2 1 0\nv 0 1 0\nvt 1 0\nvt 0 0\nvn 0 0 1\ng top\nusemtl a\nf -4/2/1 -3/1/1 -2/2/1 -1/1/1\ng bottom\nusemtl b\nf 3 2 1\n").unwrap();
        let snap = prepare(&file).unwrap();
        assert_eq!(snap.sources().len(), 4);
        fs::remove_dir_all(&dir).unwrap();
        let data = read(snap.path(), &|| false).unwrap();
        assert_eq!(data.nodes[0].name, "test / top");
        assert_eq!(data.meshes.len(), 2);
        let top = &data.meshes[0].primitives[0];
        assert_eq!(top.face_sizes, [4]);
        assert_eq!(top.uvs[0][0], [0., 0.]);
        assert_eq!(top.colors[0][3], 0.5);
        assert_eq!(top.normals[2], [0., 0., 1.]);
        assert_eq!(top.material, Some(0));
        assert_eq!(data.meshes[1].primitives[0].material, Some(1));
        assert!(data.meshes[1].primitives[0].uvs.is_empty());
        assert_eq!(data.textures.len(), 1);
        let tr = data.materials[0].maps[0].transform.unwrap();
        assert_eq!((tr.offset, tr.scale), ([-1., 0.], [2., 4.]));
        assert_eq!(data.materials[1].color[3], 0.75);
        let report = crate::audit::check(&data, &|| false).unwrap();
        assert_eq!(report.metrics.texture_memory, 4);
        assert_eq!(report.metrics.missing_uv, 1);
        assert_eq!(report.metrics.instance_triangles, 3);
        assert!(read(snap.path(), &|| true).is_err());
    }

    #[test]
    fn ply_corner_uvs_unrelated_lists_and_cloud_colors() {
        let dir = std::env::temp_dir().join(format!("faska-ply-groups-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("shape.ply");
        let header = "ply\nformat ascii 1.0\nelement vertex 3\nproperty uchar red\nproperty double z\nproperty double y\nproperty double x\nproperty uchar alpha\n";
        let body = "255 0 0 0 0\n100 0 0 1 128\n0 0 1 0 255\n";
        fs::write(&path, format!("{header}end_header\n{body}")).unwrap();
        let data = read(&path, &|| false).unwrap();
        let p = &data.meshes[0].primitives[0];
        assert_eq!(p.mode, Mode::Points);
        assert_eq!(p.colors[1][3], 128. / 255.);
        fs::write(&path,format!("{header}element face 1\nproperty list uchar float texcoord\nproperty list int ushort misc\nproperty list uint int vertex_indices\nend_header\n{body}6 0 0 1 0 0 1 2 4 8 3 1 2 0\n")).unwrap();
        let data = read(&path, &|| false).unwrap();
        let p = &data.meshes[0].primitives[0];
        assert_eq!(p.uvs[0], [[0., 0.], [1., 0.], [0., 1.]]);
        assert_eq!(p.colors[2][3], 0.);
        assert_eq!(p.positions[0], [1., 0., 0.]);
        fs::remove_dir_all(dir).unwrap();
    }
}
