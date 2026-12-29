//! Связи геометрии, скелетов и каналов проверяются в исходной нумерации.
//! Нулевые заполнители JOINTS/WEIGHTS не увеличивают фактическую стоимость.
use crate::asset::{Asset, Channel, Finding, Matrix, Metrics, Primitive, Status, push_finding};
use std::collections::HashSet;

const WEIGHT_EPS: f64 = 0.001;
const ROTATION_EPS: f64 = 0.001;

fn issue(out: &mut Vec<Finding>, code: &str, object: &str, ru: &str, en: &str) {
    push_finding(out, Finding::new(Status::Error, code, object, ru, en));
}

fn valid_bind(m: &Matrix) -> bool {
    if !m.iter().all(|x| x.is_finite()) || [3, 7, 11].iter().any(|&i| m[i].abs() > 1e-6) || (m[15] - 1.).abs() > 1e-6 {
        return false;
    }
    let det =
        m[0] * (m[5] * m[10] - m[6] * m[9]) - m[4] * (m[1] * m[10] - m[2] * m[9]) + m[8] * (m[1] * m[6] - m[2] * m[5]);
    det.is_finite() && det != 0.
}

/// Интервалы обхода дерева позволяют за O(1) отличить потомка корня
/// скелета от кости другого дерева. Циклы уже отмечены проверкой сцены.
fn hierarchy(asset: &Asset) -> Vec<(usize, usize, usize)> {
    let n = asset.nodes.len();
    let mut ranges = vec![(0, 0, 0); n];
    let mut children = vec![Vec::<usize>::new(); n];
    let mut stack = Vec::new();
    for (i, node) in asset.nodes.iter().enumerate() {
        if let Some(p) = node.parent.and_then(|id| children.get_mut(id)) {
            p.push(i);
        } else {
            stack.push((i, i, false));
        }
    }
    let mut time = 1;
    while let Some((id, root, exit)) = stack.pop() {
        if exit {
            ranges[id].1 = time;
            continue;
        }
        ranges[id] = (time, 0, root);
        time += 1;
        stack.push((id, root, true));
        stack.extend(children[id].iter().map(|&j| (j, root, false)));
    }
    ranges
}

pub(super) fn check(
    asset: &Asset,
    metrics: &mut Metrics,
    out: &mut Vec<Finding>,
    cancelled: &dyn Fn() -> bool,
) -> Result<(), String> {
    let mut binding = vec![None::<(usize, usize)>; asset.meshes.len()];
    let mut used = vec![false; asset.skins.len()];
    for (ni, node) in asset.nodes.iter().enumerate() {
        if cancelled() {
            return Err("cancelled".into());
        }
        let Some(si) = node.skin else {
            continue;
        };
        let Some(skin) = asset.skins.get(si) else {
            push_finding(
                out,
                Finding::new(
                    Status::Error,
                    "skin.reference",
                    format!("node[{ni}]"),
                    "Нет указанного скина. Проверьте ссылку узла.",
                    "Missing skin. Check the node reference.",
                )
                .with_value(si, "skin"),
            );
            continue;
        };
        let Some(slot) = node.mesh.and_then(|i| binding.get_mut(i)) else {
            issue(
                out,
                "skin.no_mesh",
                &format!("node[{ni}]"),
                "Скин без сетки. Проверьте привязку узла.",
                "Skin without mesh. Check node binding.",
            );
            continue;
        };
        used[si] = true;
        // Минимальная длина ловит выход за границы при любом из экземпляров.
        let count = skin.joints.len();
        if slot.is_none_or(|(_, old)| old > count) {
            *slot = Some((si, count));
        }
    }
    if !asset.skins.is_empty() {
        let ranges = hierarchy(asset);
        for (id, skin) in asset.skins.iter().enumerate() {
            let object = format!("skin[{id}]");
            if skin.joints.is_empty() {
                issue(
                    out,
                    "skin.empty",
                    &object,
                    "Список суставов пуст. Проверьте экспорт скелета.",
                    "No joints. Check skeleton export.",
                );
            }
            if !used[id] {
                push_finding(
                    out,
                    Finding::new(
                        Status::Warning,
                        "skin.unused",
                        &object,
                        "Скин не связан с сеткой. Проверьте узлы.",
                        "Unused skin. Check mesh nodes.",
                    ),
                );
            }
            if skin.root.is_some_and(|i| i >= asset.nodes.len()) {
                issue(
                    out,
                    "skin.root",
                    &object,
                    "Корень скелета не найден. Проверьте ссылку.",
                    "Missing skeleton root. Check its reference.",
                );
            }
            if !skin.inverse_bind.is_empty() && skin.inverse_bind.len() != skin.joints.len() {
                push_finding(
                    out,
                    Finding::new(
                        Status::Error,
                        "skin.bind_count",
                        &object,
                        "Число матриц не совпадает с числом суставов. Проверьте привязку.",
                        "Matrix count differs from joint count. Verify the bind pose.",
                    )
                    .with_value(skin.inverse_bind.len(), "matrices"),
                );
            }
            let mut joints = HashSet::new();
            let mut tree = None;
            for (local, &node) in skin.joints.iter().enumerate() {
                if local % 4096 == 0 && cancelled() {
                    return Err("cancelled".into());
                }
                let addr = || format!("{object}.joint[{local}]");
                if let Some(&(start, _, root)) = ranges.get(node) {
                    if !joints.insert(node) {
                        issue(
                            out,
                            "skin.duplicate",
                            &addr(),
                            "Повтор узла в списке суставов. Проверьте индексы.",
                            "Repeated joint node. Check indices.",
                        );
                    }
                    if start == 0
                        || *tree.get_or_insert(root) != root
                        || skin.root.and_then(|i| ranges.get(i)).is_some_and(|&(a, b, _)| start < a || start >= b)
                    {
                        issue(
                            out,
                            "skin.hierarchy",
                            &addr(),
                            "Сустав вне дерева скелета. Проверьте родителя.",
                            "Joint is outside its skeleton tree. Check the parent.",
                        );
                    }
                } else {
                    push_finding(
                        out,
                        Finding::new(
                            Status::Error,
                            "skin.joint",
                            addr(),
                            "Нет узла сустава. Проверьте список костей.",
                            "Missing joint node. Check the bone list.",
                        )
                        .with_value(node, "node"),
                    );
                }
                if skin.inverse_bind.get(local).is_some_and(|m| !valid_bind(m)) {
                    issue(
                        out,
                        "skin.bind",
                        &addr(),
                        "Некорректная обратная матрица привязки. Проверьте масштаб и позу.",
                        "Invalid inverse bind matrix. Check scale and bind pose.",
                    );
                }
            }
        }
    }
    for (mi, mesh) in asset.meshes.iter().enumerate() {
        let count = mesh.primitives.first().map_or(0, |p| p.morphs.len());
        for (pi, p) in mesh.primitives.iter().enumerate() {
            if cancelled() {
                return Err("cancelled".into());
            }
            let object = format!("mesh[{mi}].primitive[{pi}]");
            if !p.incomplete && p.morphs.len() != count {
                issue(
                    out,
                    "morph.count",
                    &object,
                    "Разное число морфов в примитивах сетки. Сверьте список целей.",
                    "Primitives in a mesh have different morph counts. Check the target list.",
                );
            }
            for (i, m) in p.morphs.iter().enumerate() {
                let addr = format!("{object}.morph[{i}]");
                if m.positions.is_empty() && m.normals.is_empty() && m.tangents.is_empty() {
                    issue(
                        out,
                        "morph.empty",
                        &addr,
                        "Цель пуста. Проверьте атрибуты морфа.",
                        "Empty target. Check the morph attributes.",
                    );
                }
                for (part, values, base) in [
                    ("position", &m.positions, true),
                    ("normal", &m.normals, !p.normals.is_empty()),
                    ("tangent", &m.tangents, !p.tangents.is_empty()),
                ] {
                    if values.is_empty() {
                        continue;
                    }
                    if values.len() != p.positions.len() || !base {
                        push_finding(out,Finding::new(Status::Error,"morph.length",format!("{addr}.{part}"),
                            "Нет базового атрибута или число значений морфа не совпадает с числом позиций. Сверьте сетки.",
                            "Missing base attribute or morph length differs from vertex count. Check both meshes.").with_value(values.len(),"values"));
                    }
                    for chunk in values.chunks(8192) {
                        if cancelled() {
                            return Err("cancelled".into());
                        }
                        if chunk.iter().flatten().any(|v| !v.is_finite()) {
                            issue(
                                out,
                                "morph.nonfinite",
                                &format!("{addr}.{part}"),
                                "Проверьте NaN и бесконечности в морфе.",
                                "Check for NaN and infinity in morph data.",
                            );
                            break;
                        }
                    }
                }
            }
            weights(p, binding[mi], &object, metrics, out, cancelled)?;
        }
    }
    for (ci, clip) in asset.clips.iter().enumerate() {
        if cancelled() {
            return Err("cancelled".into());
        }
        let object = format!("clip[{ci}]");
        if clip.end < clip.start || !(clip.end - clip.start).is_finite() {
            issue(
                out,
                "animation.duration",
                &object,
                "Некорректные границы клипа. Проверьте начало и конец.",
                "Invalid clip duration. Check the start and end.",
            );
        }
        if clip.channels.is_empty() {
            issue(
                out,
                "animation.empty",
                &object,
                "Клип без каналов. Проверьте экспорт движения.",
                "No channels. Check animation export.",
            );
        }
        let mut targets = HashSet::new();
        for (j, ch) in clip.channels.iter().enumerate() {
            let address = format!("{object}.channel[{j}]");
            if asset.format != "FBX" && !targets.insert((ch.node, &ch.path)) {
                issue(
                    out,
                    "animation.duplicate",
                    &address,
                    "Повтор цели в клипе. Проверьте каналы узла.",
                    "Repeated target in clip. Check node channels.",
                );
            }
            animation(asset, ch, &address, out, cancelled)?;
        }
    }
    Ok(())
}

fn weights(
    p: &Primitive,
    skin: Option<(usize, usize)>,
    object: &str,
    metrics: &mut Metrics,
    out: &mut Vec<Finding>,
    cancelled: &dyn Fn() -> bool,
) -> Result<(), String> {
    if p.influences.is_empty() && (skin.is_none() || p.incomplete) {
        return Ok(());
    }
    if skin.is_none() {
        issue(
            out,
            "skin.unbound",
            object,
            "Веса без скина. Проверьте привязку сетки к скелету.",
            "Weights without a skin. Check skeleton binding.",
        );
    }
    if p.influences.len() != p.attribute_count() {
        push_finding(
            out,
            Finding::new(
                Status::Error,
                "skin.weight_count",
                object,
                "Число строк весов не совпадает с числом вершин или углов. Проверьте привязку.",
                "Weight row count differs from vertex or corner count. Verify skinning.",
            )
            .with_value(p.influences.len(), "rows"),
        );
    }
    let mut reported = [false; 5];
    let mut distinct = HashSet::new();
    for (i, row) in p.influences.iter().enumerate() {
        if i % 4096 == 0 && cancelled() {
            return Err("cancelled".into());
        }
        let vertex = if p.per_corner { p.position_index(i).unwrap_or(i) } else { i };
        let mut message = |n: usize, code: &str, value: f64, unit: &str, ru: &str, en: &str| {
            if !reported[n] {
                reported[n] = true;
                push_finding(
                    out,
                    Finding::new(Status::Error, code, format!("{object}.vertex[{vertex}]"), ru, en)
                        .with_value(value, unit),
                );
            }
        };
        let mut sum = 0.;
        let mut positive = 0;
        distinct.clear();
        for (j, w) in row.iter().enumerate() {
            if j > 0 && j % 8192 == 0 && cancelled() {
                return Err("cancelled".into());
            }
            if let Some((id, count)) = skin
                && w.joint >= count
            {
                message(
                    0,
                    "skin.joint_index",
                    w.joint as f64,
                    "joint",
                    &format!("Индекс вне skin[{id}]. Сверьте JOINTS со списком костей."),
                    &format!("Index outside skin[{id}]. Check JOINTS against the bone list."),
                );
            }
            if !w.weight.is_finite() || !(0.0..=1.0).contains(&w.weight) {
                message(
                    1,
                    "skin.weight",
                    w.weight,
                    "weight",
                    "Вес вне 0–1. Проверьте исходное значение.",
                    "Weight outside 0–1. Check the source value.",
                );
            }
            if w.weight > 0. {
                positive += 1;
                if !distinct.insert(w.joint) {
                    message(
                        2,
                        "skin.duplicate_influence",
                        w.joint as f64,
                        "joint",
                        "Повтор влияния одного сустава. Объедините веса.",
                        "Repeated influence for the same joint. Merge the weights.",
                    );
                }
            }
            sum += w.weight;
        }
        metrics.max_influences = metrics.max_influences.max(positive);
        if positive == 0 {
            message(
                3,
                "skin.no_influence",
                0.,
                "influences",
                "Нет ненулевых влияний. Назначьте веса.",
                "No active influences. Assign weights.",
            );
        }
        if !sum.is_finite() || (sum - 1.).abs() > WEIGHT_EPS {
            message(
                4,
                "skin.sum",
                sum,
                "weight",
                "Сумма исходных весов отличается от 1. Нормализуйте веса при экспорте.",
                "Source weights do not sum to 1. Normalize them on export.",
            );
        }
    }
    Ok(())
}

fn animation(
    asset: &Asset,
    ch: &Channel,
    addr: &str,
    out: &mut Vec<Finding>,
    cancelled: &dyn Fn() -> bool,
) -> Result<(), String> {
    if cancelled() {
        return Err("cancelled".into());
    }
    let fbx = asset.format == "FBX";
    let target = ch.node.and_then(|i| asset.nodes.get(i));
    let path = ch.path.as_str();
    let size = match path {
        "rotation" => 4,
        "translation" | "scale" => 3,
        "rotation_euler_deg" if fbx => 3,
        "weights" if !fbx => target
            .and_then(|n| asset.meshes.get(n.mesh?))
            .and_then(|m| m.primitives.first())
            .map_or(0, |p| p.morphs.len()),
        "weights" | "visibility" if fbx => 1,
        _ if fbx && ["translation.", "rotation_euler_deg.", "scale."].iter().any(|p| path.starts_with(p)) => 1,
        _ => {
            push_finding(
                out,
                Finding::new(
                    Status::Skipped,
                    "animation.path",
                    addr,
                    "Свойство канала не поддерживается. Проверьте цель в исходном редакторе.",
                    "Unsupported property. Check the target in the source editor.",
                ),
            );
            ch.components
        }
    };
    if target.is_none() {
        if fbx && ch.node.is_none() || path == "pointer" {
            push_finding(
                out,
                Finding::new(
                    Status::Skipped,
                    "animation.non_node",
                    addr,
                    "Не удалось установить связь с узлом. Проверьте целевой объект канала.",
                    "Node binding unavailable. Check this channel's target object.",
                ),
            );
        } else {
            issue(
                out,
                "animation.target",
                addr,
                "Нет целевого узла. Проверьте индекс канала.",
                "Target node missing. Check the channel index.",
            );
        }
    }
    if ch.components == 0 || ch.components != size {
        push_finding(
            out,
            Finding::new(
                Status::Error,
                "animation.components",
                addr,
                "Размерность канала не совпадает с целью. Сверьте компоненты или морфы.",
                "Channel shape does not match its target. Check components or morph targets.",
            )
            .with_value(ch.components, "components"),
        );
    }
    let cubic = ch.interpolation == "CUBICSPLINE";
    if !(cubic
        || matches!(ch.interpolation.as_str(), "LINEAR" | "STEP")
        || fbx && matches!(ch.interpolation.as_str(), "FBX_CUBIC" | "FBX_MIXED"))
    {
        issue(
            out,
            "animation.interpolation",
            addr,
            "Неизвестная интерполяция. Проверьте режим ключей.",
            "Unknown interpolation. Check key mode.",
        );
    }
    if ch.times.is_empty() {
        issue(out, "animation.keys", addr, "Нет ключей. Проверьте вход канала.", "No keys. Check the channel input.");
    }
    for (i, &time) in ch.times.iter().enumerate() {
        if i % 4096 == 0 && cancelled() {
            return Err("cancelled".into());
        }
        if !time.is_finite() || (!fbx && time < 0.) || (i != 0 && ch.times[i - 1] >= time) {
            push_finding(
                out,
                Finding::new(
                    Status::Error,
                    "animation.time",
                    format!("{addr}.key[{i}]"),
                    "Некорректное время или порядок ключей. Нужен строго возрастающий ряд.",
                    "Invalid key time or order. Times must increase strictly.",
                )
                .with_value(time, "s"),
            );
            break;
        }
    }
    let rows = if cubic { 3 } else { 1 };
    let width = ch.components.checked_mul(rows);
    if width.and_then(|w| ch.times.len().checked_mul(w)) != Some(ch.values.len()) || (cubic && ch.times.len() < 2) {
        push_finding(
            out,
            Finding::new(
                Status::Error,
                "animation.length",
                addr,
                "Сверьте число ключей и значений. Для CUBICSPLINE нужны обе касательные на каждом ключе.",
                "Check key and value counts. CUBICSPLINE needs both tangents per key.",
            )
            .with_value(ch.values.len(), "values"),
        );
    }
    if ch.components == 0 {
        return Ok(());
    }
    let mut reported = [false; 3];
    for (i, values) in ch.values.chunks_exact(ch.components).enumerate() {
        if i % 4096 == 0 && cancelled() {
            return Err("cancelled".into());
        }
        let tangent = cubic && i % 3 != 1;
        let bad = values.iter().any(|v| !v.is_finite());
        let key = || format!("{addr}.key[{}]", i / rows);
        let n = usize::from(tangent);
        if bad && !reported[n] {
            reported[n] = true;
            if tangent {
                issue(
                    out,
                    "animation.tangents",
                    &key(),
                    "Проверьте касательные ключа: NaN или бесконечность.",
                    "Check key tangents for NaN or infinity.",
                );
            } else {
                issue(
                    out,
                    "animation.value",
                    &key(),
                    "Проверьте значение ключа: NaN или бесконечность.",
                    "Check key values for NaN or infinity.",
                );
            }
        }
        if !tangent && path == "rotation" && !reported[2] {
            let length = values.iter().map(|q| q * q).sum::<f64>().sqrt();
            if bad || (length - 1.).abs() > ROTATION_EPS {
                reported[2] = true;
                push_finding(
                    out,
                    Finding::new(
                        Status::Error,
                        "animation.quaternion",
                        key(),
                        "Кватернион не единичный. Проверьте вращение ключа.",
                        "Non-unit quaternion. Verify key rotation.",
                    )
                    .with_value(length, "length"),
                );
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::asset::{Clip, IDENTITY, Influence, Mesh, Morph, Node, Skin};
    fn rig() -> Asset {
        let p = Primitive {
            positions: vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]],
            influences: vec![vec![Influence { joint: 0, weight: 1. }, Influence::default()]; 3],
            morphs: vec![Morph { positions: vec![[0.; 3]; 3], ..Default::default() }],
            ..Default::default()
        };
        Asset {
            format: "GLB".into(),
            nodes: vec![Node { mesh: Some(0), skin: Some(0), ..Default::default() }, Node::default()],
            meshes: vec![Mesh { primitives: vec![p], ..Default::default() }],
            skins: vec![Skin { root: Some(1), joints: vec![1], inverse_bind: vec![IDENTITY], ..Default::default() }],
            clips: vec![Clip {
                end: 2.,
                channels: vec![Channel {
                    node: Some(1),
                    path: "rotation".into(),
                    times: vec![0., 2.],
                    components: 4,
                    interpolation: "CUBICSPLINE".into(),
                    values: [0., 2., 0., 0., 0., 0., 0., 1., 0., 0., 0., 0.].repeat(2),
                }],
                ..Default::default()
            }],
            ..Default::default()
        }
    }
    #[test]
    fn tangents_are_not_quaternions_and_zero_padding_is_free() {
        let r = crate::audit::check(&rig(), &|| false).unwrap();
        assert_eq!(r.metrics.max_influences, 1);
        assert!(r.findings.iter().all(|f| f.status != Status::Error), "{:?}", r.findings);
    }
    #[test]
    fn raw_weights_binds_morphs_and_damaged_keys_are_independent() {
        let mut a = rig();
        a.skins[0].joints.push(8);
        a.skins[0].inverse_bind[0][0] = 0.;
        let p = &mut a.meshes[0].primitives[0];
        p.influences[0][0].weight = 0.6;
        p.influences[1][0].joint = 3;
        p.influences.pop();
        p.morphs[0].positions.pop();
        let c = &mut a.clips[0].channels[0];
        c.times.reverse();
        c.values[7] = 0.;
        c.values[12] = f64::NAN;
        c.values.pop();
        let r = crate::audit::check(&a, &|| false).unwrap();
        for code in [
            "skin.joint",
            "skin.bind",
            "skin.joint_index",
            "skin.weight_count",
            "morph.length",
            "animation.time",
            "animation.length",
            "animation.quaternion",
            "animation.tangents",
        ] {
            assert!(r.findings.iter().any(|f| f.code == code), "{code}: {:?}", r.findings);
        }
        let sum = r.findings.iter().find(|f| f.code == "skin.sum").unwrap();
        assert!(sum.object.ends_with(".vertex[0]"));
        assert_eq!(sum.value, "0.6");
    }
}
