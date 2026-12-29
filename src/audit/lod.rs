//! Стоимость LOD считается по дереву одного уровня, включая дочерние
//! экземпляры. Связи между уровнями в обход дочерних узлов не входят.
use crate::asset::{Asset, Finding, LevelCost, MAX_FINDINGS, Metrics, Status, push_finding};
use std::collections::{HashMap, HashSet};

type Address = (bool, usize);

/// Итеративный поиск обратных рёбер, отдельно для материалов и геометрии.
/// В стеке нет повторных посещений уже проверенных подграфов.
fn cycles(asset: &Asset, cancelled: &dyn Fn() -> bool) -> Result<HashSet<usize>, String> {
    let mut graph = HashMap::<Address, Vec<(Address, usize)>>::new();
    for (i, chain) in asset.lods.iter().enumerate().filter(|(_, l)| !l.inferred) {
        if cancelled() {
            return Err("cancelled".into());
        }
        for pair in chain.levels.windows(2) {
            graph.entry((chain.materials, pair[0])).or_default().push(((chain.materials, pair[1]), i));
        }
    }
    let mut closed = HashSet::new();
    let mut active = HashMap::<Address, usize>::new();
    let mut bad = HashSet::new();
    let mut work = 4_000_000usize;
    for chain in &asset.lods {
        if chain.inferred {
            continue;
        }
        let Some(&start) = chain.levels.first() else { continue };
        let root = (chain.materials, start);
        if closed.contains(&root) {
            continue;
        }
        let mut stack = vec![(root, 0usize, usize::MAX)];
        active.insert(root, 0);
        while let Some(&(key, at, _)) = stack.last() {
            if cancelled() {
                return Err("cancelled".into());
            }
            let Some(&(child, group)) = graph.get(&key).and_then(|list| list.get(at)) else {
                closed.insert(key);
                active.remove(&key);
                stack.pop();
                continue;
            };
            stack.last_mut().unwrap().1 += 1;
            if let Some(&begin) = active.get(&child) {
                bad.insert(group);
                let path = &stack[begin + 1..];
                let Some(left) = work.checked_sub(path.len()) else { return Err("limit".into()) };
                work = left;
                bad.extend(path.iter().map(|e| e.2));
            } else if !closed.contains(&child) {
                active.insert(child, stack.len());
                stack.push((child, 0, group));
            }
        }
    }
    Ok(bad)
}

pub(super) fn check(
    asset: &Asset,
    totals: &[(u64, u64)],
    metrics: &mut Metrics,
    findings: &mut Vec<Finding>,
    cancelled: &dyn Fn() -> bool,
) -> Result<Vec<LevelCost>, String> {
    let mut levels = Vec::new();
    let limit = |f: &mut Vec<Finding>| {
        push_finding(
            f,
            Finding::new(
                Status::Skipped,
                "lod.limit",
                "scene",
                "Превышен предел обхода уровней. Разделите группы LOD.",
                "Level traversal limit reached. Split LOD groups.",
            ),
        )
    };
    if asset.lods.is_empty() {
        push_finding(
            findings,
            Finding::new(
                Status::NotApplicable,
                "lod.none",
                "scene",
                "Уровни детализации не обнаружены.",
                "No levels of detail found.",
            ),
        );
        return Ok(levels);
    }
    let cyclic = match cycles(asset, cancelled) {
        Ok(v) => v,
        Err(error) if error == "limit" => {
            limit(findings);
            return Ok(levels);
        }
        Err(error) => return Err(error),
    };
    let mut children = vec![Vec::new(); asset.nodes.len()];
    for (i, node) in asset.nodes.iter().enumerate() {
        if let Some(parent) = node.parent.and_then(|p| children.get_mut(p)) {
            parent.push(i);
        }
    }
    let mut steps = 4_000_000usize;
    let mut marks = vec![0usize; children.len()];
    let mut stamp = 0usize;
    for (group, lod) in asset.lods.iter().enumerate() {
        if cancelled() {
            return Err("cancelled".into());
        }
        let label = format!("lod[{group}]");
        let mut usable = !lod.inferred && !lod.materials && lod.levels.len() > 1;
        if cyclic.contains(&group) {
            usable = false;
            push_finding(
                findings,
                Finding::new(
                    Status::Error,
                    "lod.cycle",
                    &label,
                    "Цикл в ссылках LOD. Уберите возврат к предыдущему уровню.",
                    "Cyclic LOD links. Remove the reference to a previous level.",
                ),
            );
        }
        if lod.levels.len() < 2 {
            push_finding(
                findings,
                Finding::new(
                    Status::Warning,
                    "lod.short",
                    &label,
                    "В группе нет сменного уровня. Проверьте связи.",
                    "No replacement level in the group. Check links.",
                ),
            );
        }
        let mut previous = None;
        let mut last_number = None;
        let mut seen = HashSet::new();
        for (index, &target) in lod.levels.iter().enumerate() {
            if levels.len() >= MAX_FINDINGS || steps == 0 {
                limit(findings);
                return Ok(levels);
            }
            steps -= 1;
            let address = format!("{label}.level[{index}]");
            let kind = if lod.materials { "material" } else { "node" };
            let exists = if lod.materials { target < asset.materials.len() } else { target < asset.nodes.len() };
            if !exists || !seen.insert(target) {
                usable = false;
                let (code, ru, en) = if exists {
                    (
                        "lod.repeated",
                        "Уровень ссылается на уже использованную цель. Проверьте цепочку.",
                        "Repeated target. Check the level chain.",
                    )
                } else {
                    (
                        "lod.target",
                        "Цель уровня отсутствует. Исправьте ссылку.",
                        "Missing level target. Repair the link.",
                    )
                };
                push_finding(findings, Finding::new(Status::Error, code, &address, ru, en).with_value(target, kind));
                previous = None;
                continue;
            }
            let number = if lod.materials { index } else { asset.lod_label(target).map_or(index, |p| p.1) };
            if number != last_number.map_or(0, |n: usize| n + 1) {
                push_finding(
                    findings,
                    Finding::new(
                        Status::Warning,
                        "lod.gap",
                        &address,
                        "Нумерация LOD непоследовательна. Проверьте пропуск, порядок или повтор номера.",
                        "Non-sequential LOD numbers. Check for a gap, wrong order or duplicate.",
                    )
                    .with_value(number, "level"),
                );
            }
            last_number = Some(number);
            let mut mats = HashSet::new();
            let mut cost = 0u64;
            let mut meshes = 0usize;
            if lod.materials {
                mats.insert(target);
            } else {
                stamp += 1;
                let mut stack = vec![target];
                while let Some(id) = stack.pop() {
                    if cancelled() {
                        return Err("cancelled".into());
                    }
                    if steps == 0 {
                        limit(findings);
                        return Ok(levels);
                    }
                    steps -= 1;
                    if marks[id] == stamp {
                        usable = false;
                        push_finding(
                            findings,
                            Finding::new(
                                Status::Error,
                                "lod.hierarchy_cycle",
                                &address,
                                "Цикл в дочерних узлах. Исправьте иерархию уровня.",
                                "Cycle in child nodes. Fix the level hierarchy.",
                            ),
                        );
                        break;
                    }
                    marks[id] = stamp;
                    stack.extend(&children[id]);
                    let node = &asset.nodes[id];
                    let Some(mi) = node.mesh else {
                        continue;
                    };
                    let Some(&(_, triangles)) = totals.get(mi) else {
                        usable = false;
                        continue;
                    };
                    cost = cost.saturating_add(triangles);
                    meshes += 1;
                    if !node.materials.is_empty() {
                        let Some(left) = steps.checked_sub(node.materials.len()) else {
                            limit(findings);
                            return Ok(levels);
                        };
                        steps = left;
                        mats.extend(node.materials.iter().copied().filter(|&m| m < asset.materials.len()));
                    } else {
                        for p in &asset.meshes[mi].primitives {
                            let Some(left) = steps.checked_sub(p.face_materials.len() + 1) else {
                                limit(findings);
                                return Ok(levels);
                            };
                            steps = left;
                            mats.extend(
                                p.material
                                    .into_iter()
                                    .chain(p.face_materials.iter().flatten().copied())
                                    .filter(|&m| m < asset.materials.len()),
                            );
                        }
                    }
                }
                if meshes == 0 {
                    usable = false;
                    push_finding(
                        findings,
                        Finding::new(
                            Status::Warning,
                            "lod.empty",
                            &address,
                            "Уровень без сеток. Проверьте привязку дочерних узлов.",
                            "No meshes in this level. Check child node bindings.",
                        ),
                    );
                }
            }
            let triangles = (!lod.materials).then_some(cost);
            let delta = previous.map(|old: u64| cost as i64 - old as i64);
            previous = triangles;
            let materials = mats.len() as u64;
            levels.push(LevelCost {
                group,
                level: number,
                target,
                inferred: lod.inferred,
                material_only: lod.materials,
                triangles,
                materials,
                delta,
            });
            let (ru, en) = if lod.inferred {
                ("По имени, предположение", "Inferred from name")
            } else {
                ("Явная связь", "Explicit link")
            };
            let change = delta.map_or(String::new(), |v| format!(" · Δ {v:+}"));
            let growth = delta.is_some_and(|v| v > 0);
            let (why_ru, why_en) = if growth {
                (" Нагрузка растёт. Проверьте порядок.", " Cost increases. Check the order.")
            } else {
                ("", "")
            };
            let item = Finding::new(
                if growth { Status::Warning } else { Status::Passed },
                if growth {
                    "lod.growth"
                } else if lod.inferred {
                    "lod.inferred"
                } else {
                    "lod.level"
                },
                address,
                format!("{ru}: LOD{number} → {kind}[{target}] · материалов: {materials}{change}.{why_ru}"),
                format!("{en}: LOD{number} → {kind}[{target}] · materials: {materials}{change}.{why_en}"),
            );
            push_finding(
                findings,
                if let Some(n) = triangles {
                    item.with_value(n, "triangles")
                } else {
                    item.with_value(materials, "materials")
                },
            );
        }
        if usable {
            metrics.lod_chains += 1;
        }
    }
    Ok(levels)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::asset::{Lod, Material, Mesh, Node, Primitive};
    #[test]
    fn chains_are_bounded_and_separate_from_name_hints() {
        let mesh = |count: usize| Mesh {
            primitives: vec![Primitive {
                material: Some(0),
                positions: vec![[0.; 3]; count * 3],
                ..Default::default()
            }],
            ..Default::default()
        };
        let nodes = ["high", "low", "mark_LOD0", "mark_LOD2", "single_LOD1", "branch"].map(|name| Node {
            name: name.into(),
            mesh: Some(0),
            ..Default::default()
        });
        let mut model = Asset {
            nodes: nodes.into(),
            materials: vec![Material::default(); 2],
            meshes: vec![mesh(2), mesh(4)],
            ..Default::default()
        };
        model.nodes[1].mesh = Some(1);
        model.nodes[5].parent = Some(1);
        model.lods.push(Lod { levels: vec![0, 1], ..Default::default() });
        model.lods.push(Lod { levels: vec![1, 0, 90], ..Default::default() });
        model.lods.push(Lod { levels: vec![0, 1], materials: true, ..Default::default() });
        model.infer_lods();
        let r = crate::audit::check(&model, &|| false).unwrap();
        assert_eq!(r.metrics.lod_chains, 0);
        assert_eq!(r.levels.len(), 8);
        assert_eq!((r.levels[1].triangles, r.levels[1].materials, r.levels[1].delta), (Some(6), 1, Some(4)));
        assert_eq!(r.levels[4].triangles, None);
        assert!(r.levels[7].inferred && r.levels[7].level == 2);
        for code in ["lod.growth", "lod.target", "lod.cycle", "lod.inferred", "lod.gap"] {
            assert!(r.findings.iter().any(|f| f.code == code), "{code}");
        }
        model.lods.remove(1);
        assert_eq!(crate::audit::check(&model, &|| false).unwrap().metrics.lod_chains, 1);
    }
}
