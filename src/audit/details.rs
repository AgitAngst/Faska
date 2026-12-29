//! Справочные строки идут после ошибок. В отчёт попадают индексы и числа,
//! без содержимого строк источника: даже имя материала может быть полным путём.

use crate::asset::{Alpha, Asset, Finding, MAX_FINDINGS, Metrics, Status, push_finding};
use std::collections::BTreeSet;

fn token(s: &str) -> &str {
    if s.len() <= 40 && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-' | ' ')) {
        s
    } else {
        "?"
    }
}

pub(super) fn append(
    asset: &Asset,
    totals: &[(u64, u64)],
    m: &Metrics,
    out: &mut Vec<Finding>,
    cancelled: &dyn Fn() -> bool,
) -> Result<(), String> {
    let row = |code: &str, object: String, ru: String, en: String| Finding::new(Status::Passed, code, object, ru, en);
    let tri = if m.estimated { "≈" } else { "" };
    push_finding(
        out,
        row(
            "geometry.source",
            "scene".into(),
            format!(
                "Сеток: {} · примитивов: {} · вершин: {} · граней: {} · треугольников: {tri}{}",
                m.meshes, m.primitives, m.vertices, m.faces, m.triangles
            ),
            format!(
                "Meshes: {} · primitives: {} · vertices: {} · faces: {} · triangles: {tri}{}",
                m.meshes, m.primitives, m.vertices, m.faces, m.triangles
            ),
        ),
    );
    push_finding(
        out,
        row(
            "geometry.instances",
            "scene".into(),
            format!(
                "Узлов: {} · экземпляров: {} · вершин: {} · треугольников: {tri}{}",
                m.nodes, m.instances, m.instance_vertices, m.instance_triangles
            ),
            format!(
                "Nodes: {} · instances: {} · vertices: {} · triangles: {tri}{}",
                m.nodes, m.instances, m.instance_vertices, m.instance_triangles
            ),
        ),
    );
    if let Some([lo, hi]) = m.bounds {
        let size = format!("{:.5} × {:.5} × {:.5}", hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]);
        push_finding(
            out,
            row(
                "geometry.bounds",
                "scene".into(),
                format!("Мировые габариты: {size} в единицах сцены."),
                format!("World bounds: {size} in scene units."),
            ),
        );
    }
    for (applicable, code, ru, en) in [
        (
            m.faces != 0,
            "topology.none",
            "У линий и точек нет поверхности для проверки граней.",
            "No surface faces to check on lines or points.",
        ),
        (m.materials != 0, "material.none", "Нет материалов.", "No materials."),
        (m.textures != 0, "texture.none", "Нет карт.", "No textures."),
        (!asset.skins.is_empty(), "skin.none", "Нет скелетной привязки.", "No skin binding."),
        (m.morphs != 0, "morph.none", "Нет морфов.", "No morphs."),
        (m.clips != 0, "animation.none", "Нет клипов.", "No animation clips."),
    ] {
        if !applicable {
            push_finding(out, Finding::new(Status::NotApplicable, code, "scene", ru, en));
        }
    }
    if m.textures != 0 {
        push_finding(
            out,
            row(
                "texture.memory",
                "scene".into(),
                format!(
                    "Карт: {} · привязок: {} · в файлах: {} Б. Оценка RGBA8 без мип-уровней.",
                    m.textures, m.map_bindings, m.texture_bytes
                ),
                format!(
                    "Textures: {} · bindings: {} · encoded: {} B. Estimate: RGBA8 without mipmaps.",
                    m.textures, m.map_bindings, m.texture_bytes
                ),
            )
            .with_value(m.texture_memory, "bytes"),
        );
    }
    if !asset.skins.is_empty() {
        push_finding(
            out,
            row(
                "skin.influences",
                "scene".into(),
                format!("Костей: {} · максимум ненулевых влияний на вершину: {}.", m.bones, m.max_influences),
                format!("Bones: {} · maximum active influences per vertex: {}.", m.bones, m.max_influences),
            ),
        );
    }
    for (id, mat) in asset.materials.iter().enumerate() {
        if cancelled() {
            return Err("cancelled".into());
        }
        if out.len() > MAX_FINDINGS {
            return Ok(());
        }
        let mode = match mat.alpha {
            Alpha::Opaque => "OPAQUE".to_string(),
            Alpha::Mask => format!("MASK ≥ {}", mat.cutoff),
            Alpha::Blend => "BLEND".to_string(),
        };
        let (ru, en) = if mat.double_sided {
            ("обе стороны", "double-sided")
        } else {
            ("одна сторона", "single-sided")
        };
        push_finding(
            out,
            row(
                "material.mode",
                format!("material[{id}]"),
                format!("{mode} · α {} · {ru} · карт: {}", mat.color[3], mat.maps.len()),
                format!("{mode} · α {} · {en} · maps: {}", mat.color[3], mat.maps.len()),
            ),
        );
        for (i, map) in mat.maps.iter().enumerate() {
            if out.len() > MAX_FINDINGS {
                return Ok(());
            }
            let detail =
                format!("{} → texture[{}] · UV {} · {}", token(&map.usage), map.texture, map.uv, token(&map.channels));
            let known = asset.textures.get(map.texture);
            let (status, ru, en) = match known {
                None | Some(crate::asset::Texture { missing: true, .. }) => {
                    (Status::Error, "Нет карты. Проверьте ссылку.", "Missing texture. Check the reference.")
                }
                Some(t) if t.damaged => {
                    (Status::Error, "Карта повреждена. Проверьте файл.", "Damaged texture. Check the file.")
                }
                _ => (Status::Passed, "", ""),
            };
            push_finding(
                out,
                Finding::new(
                    status,
                    "material.binding",
                    format!("material[{id}].map[{i}]"),
                    format!("{detail} {ru}").trim_end(),
                    format!("{detail} {en}").trim_end(),
                ),
            );
        }
    }
    for (id, t) in asset.textures.iter().enumerate() {
        if out.len() > MAX_FINDINGS {
            return Ok(());
        }
        if t.damaged || t.missing {
            continue;
        }
        let channels = if t.channels == 0 { "?".into() } else { t.channels.to_string() };
        push_finding(
            out,
            row(
                "texture.size",
                format!("texture[{id}]"),
                format!("{} × {} пикс. · каналов: {channels}", t.width, t.height),
                format!("{} × {} px · channels: {channels}", t.width, t.height),
            )
            .with_value(t.bytes, "bytes"),
        );
    }
    for (id, skin) in asset.skins.iter().enumerate() {
        if out.len() > MAX_FINDINGS {
            return Ok(());
        }
        push_finding(
            out,
            row(
                "skin.binding",
                format!("skin[{id}]"),
                format!("Суставов: {} · матриц: {}", skin.joints.len(), skin.inverse_bind.len()),
                format!("Joints: {} · matrices: {}", skin.joints.len(), skin.inverse_bind.len()),
            ),
        );
        for (i, target) in skin.joints.iter().enumerate() {
            if out.len() > MAX_FINDINGS {
                return Ok(());
            }
            let link = format!("node[{target}]");
            push_finding(
                out,
                row(
                    "skin.node",
                    format!("skin[{id}].joint[{i}]"),
                    format!("Узел сустава: {link}"),
                    format!("Joint node: {link}"),
                ),
            );
        }
    }
    for (id, clip) in asset.clips.iter().enumerate() {
        if cancelled() {
            return Err("cancelled".into());
        }
        if out.len() > MAX_FINDINGS {
            return Ok(());
        }
        push_finding(
            out,
            row(
                "animation.clip",
                format!("clip[{id}]"),
                format!("{}–{} с · каналов: {}", clip.start, clip.end, clip.channels.len()),
                format!("{}–{} s · channels: {}", clip.start, clip.end, clip.channels.len()),
            )
            .with_value(clip.end - clip.start, "s"),
        );
        for (j, ch) in clip.channels.iter().enumerate() {
            if out.len() > MAX_FINDINGS {
                return Ok(());
            }
            let target = ch.node.map_or_else(|| "—".to_string(), |node| format!("node[{node}]"));
            let desc = format!("{target} · {} · {}", token(&ch.path), token(&ch.interpolation));
            push_finding(
                out,
                row(
                    "animation.channel",
                    format!("clip[{id}].channel[{j}]"),
                    format!("{desc} · ключей: {}", ch.times.len()),
                    format!("{desc} · keys: {}", ch.times.len()),
                ),
            );
        }
    }
    for (mi, mesh) in asset.meshes.iter().enumerate() {
        for (pi, p) in mesh.primitives.iter().enumerate() {
            if out.len() > MAX_FINDINGS {
                return Ok(());
            }
            if cancelled() {
                return Err("cancelled".into());
            }
            if p.incomplete {
                continue;
            }
            let mut ids = BTreeSet::new();
            for (j, id) in p.material.iter().chain(p.face_materials.iter().flatten()).enumerate() {
                if j % 8192 == 0 && cancelled() {
                    return Err("cancelled".into());
                }
                ids.insert(*id);
                if ids.len() > 16 {
                    break;
                }
            }
            let mut materials = ids.iter().take(16).map(usize::to_string).collect::<Vec<_>>().join(", ");
            if ids.len() > 16 {
                materials.push_str(", …");
            }
            if materials.is_empty() {
                materials.push('—');
            }
            let sets = p
                .uvs
                .iter()
                .enumerate()
                .filter(|(_, s)| !s.is_empty())
                .map(|(i, _)| i.to_string())
                .collect::<Vec<_>>()
                .join(", ");
            let sets = if sets.is_empty() { "—" } else { sets.as_str() };
            push_finding(
                out,
                row(
                    "mesh.attributes",
                    format!("mesh[{mi}].primitive[{pi}]"),
                    format!(
                        "Позиций: {} · нормалей: {} · касательных: {} · UV: {sets} · морфов: {} · материалы: {materials}",
                        p.positions.len(),
                        p.normals.len(),
                        p.tangents.len(),
                        p.morphs.len()
                    ),
                    format!(
                        "Positions: {} · normals: {} · tangents: {} · UV: {sets} · morphs: {} · materials: {materials}",
                        p.positions.len(),
                        p.normals.len(),
                        p.tangents.len(),
                        p.morphs.len()
                    ),
                ),
            );
        }
    }
    for (id, node) in asset.nodes.iter().enumerate() {
        if cancelled() {
            return Err("cancelled".into());
        }
        if out.len() > MAX_FINDINGS {
            return Ok(());
        }
        let Some(mesh) = node.mesh else {
            continue;
        };
        let Some((_, triangles)) = totals.get(mesh) else {
            continue;
        };
        let binding = node.skin.map_or_else(String::new, |i| format!(" · skin[{i}]"));
        let (ru, en) = if node.active { ("активен", "active") } else { ("неактивен", "inactive") };
        push_finding(
            out,
            row(
                "node.mesh",
                format!("node[{id}]"),
                format!("mesh[{mesh}]{binding} · {ru} · треугольников: {tri}{triangles}"),
                format!("mesh[{mesh}]{binding} · {en} · triangles: {tri}{triangles}"),
            ),
        );
    }
    Ok(())
}
