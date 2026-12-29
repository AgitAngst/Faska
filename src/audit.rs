//! Проверка игровых данных модели: затраты, топология, поверхность, UV и карты.
//!
//! Проверка детерминирована, не читает диск и не оценивает лимиты профиля:
//! числа попадают в [`crate::asset::Metrics`], проблемы — в список
//! [`crate::asset::Finding`] (исходные находки читателя сохраняются первыми).
//! Допуски и метод оценок описаны в отчёте этапа; здесь только ключевые
//! константы, чтобы поведение было воспроизводимым.

use crate::asset::{push_finding, Alpha, Asset, Finding, Matrix, Metrics, Mode, Primitive, Report, Status};
use std::collections::{HashMap, HashSet};

/// Относительный порог вырождения треугольника: `|cross| / (|e1|*|e2|)`.
const DEGENERATE_REL: f64 = 1e-12;
/// Допуск выхода UV за единичный квадрат.
const UV_OUTSIDE_TOL: f64 = 1e-6;
/// Допустимое отклонение длины нормали/касательной от единицы.
const UNIT_TOLERANCE: f64 = 0.01;
/// Бюджет попарных сравнений треугольников UV на всю проверку.
const MAX_UV_PAIR_TESTS: usize = 1_000_000;

type CoordKey = [u64; 3];

fn coord_key(p: [f64; 3]) -> CoordKey {
    p.map(|v| {
        let v = if v == 0.0 { 0.0 } else { v };
        v.to_bits()
    })
}

fn len3(v: [f64; 3]) -> f64 {
    (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt()
}

fn cross3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn sub3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn finite3(p: [f64; 3]) -> bool {
    p.iter().all(|v| v.is_finite())
}

fn transform_point(m: &Matrix, p: [f64; 3]) -> [f64; 3] {
    [
        m[0] * p[0] + m[4] * p[1] + m[8] * p[2] + m[12],
        m[1] * p[0] + m[5] * p[1] + m[9] * p[2] + m[13],
        m[2] * p[0] + m[6] * p[1] + m[10] * p[2] + m[14],
    ]
}

struct TriGeom {
    corners: [usize; 3],
    positions: [usize; 3],
}

struct PrimInfo {
    faces: u64,
    triangles: u64,
}

fn poll_cancelled(cancelled: &dyn Fn() -> bool, counter: &mut u64) -> bool {
    *counter = counter.wrapping_add(1);
    (*counter).is_multiple_of(4096) && cancelled()
}

/// Проверка актива: задачи 3.1–3.3 (затраты и топология, нормали/касательные/UV,
/// материалы и карты). LOD, скиннинг, морфы и анимация здесь не проверяются:
/// их числа отражаются в `Metrics`, содержательные проверки — отдельные задачи.
pub fn check(asset: &Asset, cancelled: &dyn Fn() -> bool) -> Result<Report, String> {
    if cancelled() {
        return Err("cancelled".to_string());
    }
    let mut findings: Vec<Finding> = Vec::new();
    for f in &asset.findings {
        push_finding(&mut findings, f.clone());
    }
    let mut metrics = Metrics::default();
    let mut estimated = false;
    let mut mesh_totals: Vec<(u64, u64)> = Vec::with_capacity(asset.meshes.len());
    let mut counter: u64 = 0;
    let mut uv_pair_budget = MAX_UV_PAIR_TESTS;

    metrics.nodes = asset.nodes.len() as u64;
    metrics.meshes = asset.meshes.len() as u64;
    metrics.materials = asset.materials.len() as u64;
    metrics.textures = asset.textures.len() as u64;
    metrics.clips = asset.clips.len() as u64;
    metrics.lod_groups = asset.lods.iter().filter(|l| !l.inferred).count() as u64;
    {
        let mut bones: HashSet<usize> = HashSet::new();
        for skin in &asset.skins {
            bones.extend(skin.joints.iter().copied());
        }
        metrics.bones = bones.len() as u64;
    }

    // --- Примитивы: геометрия, топология, поверхность и UV (3.1, 3.2). ---
    for (mi, mesh) in asset.meshes.iter().enumerate() {
        let mut mesh_vertices: u64 = 0;
        let mut mesh_triangles: u64 = 0;
        for (pi, prim) in mesh.primitives.iter().enumerate() {
            if poll_cancelled(cancelled, &mut counter) {
                return Err("cancelled".to_string());
            }
            metrics.primitives += 1;
            metrics.vertices += prim.positions.len() as u64;
            metrics.morphs += prim.morphs.len() as u64;
            for inf in &prim.influences {
                metrics.max_influences = metrics.max_influences.max(inf.len() as u64);
            }
            mesh_vertices += prim.positions.len() as u64;
            let info = check_primitive(
                prim,
                mi,
                pi,
                &mut metrics,
                &mut findings,
                &mut estimated,
                &mut uv_pair_budget,
                cancelled,
                &mut counter,
            )?;
            mesh_triangles += info.triangles;
            metrics.faces += info.faces;
            metrics.triangles += info.triangles;
        }
        mesh_totals.push((mesh_vertices, mesh_triangles));
    }

    // --- Иерархия, экземпляры, матрицы, габариты (3.1). ---
    check_hierarchy(asset, &mesh_totals, &mut metrics, &mut findings, cancelled, &mut counter)?;

    // --- Материалы и карты (3.3). ---
    check_materials(asset, &mut metrics, &mut findings);

    metrics.estimated = estimated;
    Ok(Report { metrics, findings })
}

#[allow(clippy::too_many_arguments)]
fn check_primitive(
    prim: &Primitive,
    mi: usize,
    pi: usize,
    metrics: &mut Metrics,
    findings: &mut Vec<Finding>,
    estimated: &mut bool,
    uv_pair_budget: &mut usize,
    cancelled: &dyn Fn() -> bool,
    counter: &mut u64,
) -> Result<PrimInfo, String> {
    let object = format!("mesh[{mi}].primitive[{pi}]");
    let err = |findings: &mut Vec<Finding>, code: &str, value: u64, unit: &str, ru: String, en: String| {
        push_finding(findings, Finding::new(Status::Error, code, object.clone(), ru, en).with_value(value, unit));
    };
    let warn = |findings: &mut Vec<Finding>, code: &str, value: u64, unit: &str, ru: String, en: String| {
        push_finding(findings, Finding::new(Status::Warning, code, object.clone(), ru, en).with_value(value, unit));
    };

    if prim.incomplete {
        *estimated = true;
        push_finding(
            findings,
            Finding::new(
                Status::Skipped,
                "geometry.incomplete",
                object.clone(),
                "Читатель не получил часть координат примитива; связанные проверки пропущены, числа помечены оценочными.",
                "The reader did not obtain all primitive coordinates; dependent checks are skipped and counts are marked estimated.",
            ),
        );
    }
    if matches!(prim.mode, Mode::Polygons) {
        *estimated = true;
    }

    let corner_count = if prim.indices.is_empty() { prim.positions.len() } else { prim.indices.len() };
    let pos_of = |corner: usize| -> Option<usize> {
        let idx = if prim.indices.is_empty() { corner } else { *prim.indices.get(corner)? };
        (idx < prim.positions.len()).then_some(idx)
    };
    let attr_index = |corner: usize, pos: usize| if prim.per_corner { corner } else { pos };
    let expected_len = if prim.per_corner { corner_count } else { prim.positions.len() };

    // Индексы и конечность координат.
    if !prim.indices.is_empty() {
        let bad = prim.indices.iter().filter(|&&i| i >= prim.positions.len()).count() as u64;
        if bad > 0 {
            err(
                findings,
                "geometry.index_out_of_range",
                bad,
                "indices",
                "Индексы примитива выходят за массив позиций; геометрия этих углов не проверена.".into(),
                "Primitive indices exceed the position array; geometry of those corners was not checked.".into(),
            );
        }
    }
    let nonfinite_pos = prim.positions.iter().filter(|p| !finite3(**p)).count() as u64;
    if nonfinite_pos > 0 {
        err(
            findings,
            "geometry.nonfinite_position",
            nonfinite_pos,
            "vertices",
            "Координаты позиций недостижимы (NaN или бесконечность); такие вершины исключены из расчётов.".into(),
            "Position coordinates are not finite (NaN or infinity); those vertices are excluded from calculations."
                .into(),
        );
    }
    if prim.positions.is_empty() && corner_count > 0 {
        err(
            findings,
            "geometry.empty_positions",
            corner_count as u64,
            "corners",
            "Примитив ссылается на углы, но не содержит позиций.".into(),
            "The primitive references corners but contains no positions.".into(),
        );
    }

    // Длины параллельных массивов атрибутов (3.2). influences — задача 3.5, здесь не проверяются.
    let normals_len_ok = prim.normals.is_empty() || prim.normals.len() == expected_len;
    let tangents_len_ok = prim.tangents.is_empty() || prim.tangents.len() == expected_len;
    let colors_len_ok = prim.colors.is_empty() || prim.colors.len() == expected_len;
    if !prim.normals.is_empty() && !normals_len_ok {
        err(
            findings,
            "surface.normals_length",
            prim.normals.len() as u64,
            "values",
            format!(
                "Число нормалей не совпадает с числом {} (ожидалось {}); нормали не проверены.",
                if prim.per_corner { "углов" } else { "позиций" },
                expected_len
            ),
            format!(
                "Normal count does not match the {} count (expected {}); normals were not checked.",
                if prim.per_corner { "corners" } else { "positions" },
                expected_len
            ),
        );
    }
    if !prim.tangents.is_empty() && !tangents_len_ok {
        err(
            findings,
            "surface.tangents_length",
            prim.tangents.len() as u64,
            "values",
            "Число касательных не совпадает с ожидаемым; касательные не проверены.".into(),
            "Tangent count does not match the expected count; tangents were not checked.".into(),
        );
    }
    if !prim.colors.is_empty() && !colors_len_ok {
        err(
            findings,
            "surface.colors_length",
            prim.colors.len() as u64,
            "values",
            "Число вершинных цветов не совпадает с ожидаемым; цвета не проверены.".into(),
            "Vertex color count does not match the expected count; colors were not checked.".into(),
        );
    }

    // Грани и треугольники по режиму примитива.
    let has_faces = matches!(prim.mode, Mode::Triangles | Mode::TriangleStrip | Mode::TriangleFan | Mode::Polygons);
    let mut tris: Vec<[usize; 3]> = Vec::new(); // номера углов
    let mut faces_metric: u64 = 0;
    match prim.mode {
        Mode::Triangles => {
            if corner_count % 3 != 0 {
                err(
                    findings,
                    "geometry.incomplete_face",
                    (corner_count % 3) as u64,
                    "corners",
                    "Число углов треугольного примитива не кратно трём; остаток не образует грани.".into(),
                    "Triangle primitive corner count is not a multiple of three; the remainder forms no face.".into(),
                );
            }
            for c in (0..corner_count).step_by(3) {
                if c + 2 < corner_count {
                    tris.push([c, c + 1, c + 2]);
                    faces_metric += 1;
                }
            }
        }
        Mode::TriangleStrip => {
            for i in 0..corner_count.saturating_sub(2) {
                tris.push(if i % 2 == 0 { [i, i + 1, i + 2] } else { [i + 1, i, i + 2] });
                faces_metric += 1;
            }
        }
        Mode::TriangleFan => {
            for i in 1..corner_count.saturating_sub(1) {
                tris.push([0, i, i + 1]);
                faces_metric += 1;
            }
        }
        Mode::Polygons => {
            let sizes: Vec<usize> = if prim.face_sizes.is_empty() {
                let mut v = Vec::new();
                let mut rest = corner_count;
                while rest > 0 {
                    let s = rest.min(3);
                    v.push(s);
                    rest -= s;
                }
                v
            } else {
                prim.face_sizes.clone()
            };
            let total: usize = sizes.iter().sum();
            if total != corner_count {
                err(
                    findings,
                    "geometry.face_sizes_length",
                    total as u64,
                    "corners",
                    format!("Сумма размерностей многоугольников ({}) не равна числу углов ({}).", total, corner_count),
                    format!("Polygon face sizes sum ({}) does not equal the corner count ({}).", total, corner_count),
                );
            }
            let mut start = 0usize;
            for &size in &sizes {
                faces_metric += 1;
                let avail = size.min(corner_count.saturating_sub(start));
                for k in 1..avail.saturating_sub(1) {
                    tris.push([start, start + k, start + k + 1]);
                }
                start += size;
                if start >= corner_count {
                    break;
                }
            }
        }
        _ => {}
    }
    let triangles_metric = tris.len() as u64;

    // Геометрия треугольников, рёбра, дубли граней, обратные нормали.
    let mut tri_geoms: Vec<TriGeom> = Vec::new();
    let mut degenerate: u64 = 0;
    let mut inverted_normals: u64 = 0;
    let mut duplicate_faces: u64 = 0;
    let mut seen_faces: HashSet<[CoordKey; 3]> = HashSet::new();
    // undirected edge -> (faces, forward along (min,max))
    let mut edges: HashMap<(CoordKey, CoordKey), (u64, u64)> = HashMap::new();

    for (ti, tri) in tris.iter().enumerate() {
        if ti % 4096 == 0 && poll_cancelled(cancelled, counter) {
            return Err("cancelled".to_string());
        }
        let mut pos_idx = [0usize; 3];
        let mut pts = [[0.0; 3]; 3];
        let mut valid = true;
        for k in 0..3 {
            match pos_of(tri[k]) {
                Some(p) if finite3(prim.positions[p]) => {
                    pos_idx[k] = p;
                    pts[k] = prim.positions[p];
                }
                _ => valid = false,
            }
        }
        if !valid {
            continue;
        }
        let keys: [CoordKey; 3] = [coord_key(pts[0]), coord_key(pts[1]), coord_key(pts[2])];
        let e1 = sub3(pts[1], pts[0]);
        let e2 = sub3(pts[2], pts[0]);
        let cr = cross3(e1, e2);
        let cross_mag = len3(cr);
        let denom = len3(e1) * len3(e2);
        let is_degenerate = pos_idx[0] == pos_idx[1]
            || pos_idx[1] == pos_idx[2]
            || pos_idx[0] == pos_idx[2]
            || keys[0] == keys[1]
            || keys[1] == keys[2]
            || keys[0] == keys[2]
            || denom == 0.0
            || cross_mag <= DEGENERATE_REL * denom;
        if is_degenerate {
            degenerate += 1;
            continue;
        }
        tri_geoms.push(TriGeom { corners: *tri, positions: pos_idx });

        let mut sorted = keys;
        sorted.sort_unstable();
        if !seen_faces.insert(sorted) {
            duplicate_faces += 1;
        }
        for &(a, b) in &[(keys[0], keys[1]), (keys[1], keys[2]), (keys[2], keys[0])] {
            let (lo, hi, forward) = if a <= b { (a, b, true) } else { (b, a, false) };
            let entry = edges.entry((lo, hi)).or_insert((0, 0));
            entry.0 += 1;
            if forward {
                entry.1 += 1;
            }
        }

        if normals_len_ok && !prim.normals.is_empty() {
            let mut avg = [0.0; 3];
            let mut usable = true;
            for k in 0..3 {
                let ai = attr_index(tri[k], pos_idx[k]);
                let n = prim.normals[ai];
                if finite3(n) {
                    avg = [avg[0] + n[0], avg[1] + n[1], avg[2] + n[2]];
                } else {
                    usable = false;
                }
            }
            if usable && len3(avg) > 0.0 && avg[0] * cr[0] + avg[1] * cr[1] + avg[2] * cr[2] < 0.0 {
                inverted_normals += 1;
            }
        }
    }

    if degenerate > 0 {
        err(
            findings,
            "geometry.degenerate_face",
            degenerate,
            "faces",
            "Треугольники с нулевой площадью (совпадающие или коллинеарные вершины).".into(),
            "Triangles with zero area (coincident or collinear vertices).".into(),
        );
    }
    if duplicate_faces > 0 {
        warn(
            findings,
            "geometry.duplicate_face",
            duplicate_faces,
            "faces",
            "Повторяющиеся грани с тем же набором вершин; проверьте дублирование поверхности.".into(),
            "Repeated faces with the same vertex set; check for duplicated surface.".into(),
        );
    }
    if inverted_normals > 0 {
        warn(
            findings,
            "surface.normals_inverted",
            inverted_normals,
            "faces",
            "Сохранённые нормали противоположны геометрическим нормалям граней.".into(),
            "Stored normals oppose the geometric face normals.".into(),
        );
    }
    if has_faces {
        let mut open: u64 = 0;
        let mut nonmanifold: u64 = 0;
        let mut winding: u64 = 0;
        for &(count, forward) in edges.values() {
            if count == 1 {
                open += 1;
            } else if count > 2 {
                nonmanifold += 1;
            } else if forward != 1 {
                // Две грани идут по ребру в одну сторону: обход несогласован.
                winding += 1;
            }
        }
        if open > 0 {
            warn(
                findings,
                "topology.open_edge",
                open,
                "edges",
                "Рёбра, принадлежащие только одной грани: поверхность разомкнута.".into(),
                "Edges belonging to a single face: the surface is open.".into(),
            );
        }
        if nonmanifold > 0 {
            err(
                findings,
                "topology.nonmanifold_edge",
                nonmanifold,
                "edges",
                "Рёбра с более чем двумя гранями: поверхность не является многообразием.".into(),
                "Edges shared by more than two faces: the surface is not a manifold.".into(),
            );
        }
        if winding > 0 {
            err(
                findings,
                "topology.winding",
                winding,
                "edges",
                "Соседние грани проходят по общему ребру в одну сторону: обход несогласован.".into(),
                "Adjacent faces traverse their shared edge in the same direction: winding is inconsistent.".into(),
            );
        }
    }

    // Неиспользуемые позиции (включая дубли строк, на которые никто не ссылается).
    if !prim.indices.is_empty() && !prim.positions.is_empty() {
        let mut used = vec![false; prim.positions.len()];
        for corner in 0..corner_count {
            if let Some(p) = pos_of(corner) {
                used[p] = true;
            }
        }
        let unused = used.iter().filter(|&&u| !u).count() as u64;
        if unused > 0 {
            warn(
                findings,
                "geometry.unused_vertices",
                unused,
                "vertices",
                "Позиции, не используемые ни одним углом (бесполезные или продублированные строки вершин); совпадающие вершины швов и жёстких граней не считаются ошибкой.".into(),
                "Positions referenced by no corner (useless or duplicated vertex rows); coincident seam/hard-edge vertices are not flagged.".into(),
            );
        }
    }

    // Содержимое нормалей, касательных и цветов.
    let face_modes = has_faces;
    if face_modes && prim.normals.is_empty() {
        warn(
            findings,
            "surface.normals_missing",
            triangles_metric.max(faces_metric),
            "faces",
            "У примитива с гранями отсутствуют нормали.".into(),
            "A faced primitive has no normals.".into(),
        );
    }
    if normals_len_ok && !prim.normals.is_empty() {
        let mut bad: u64 = 0;
        let mut nonunit: u64 = 0;
        for n in &prim.normals {
            if !finite3(*n) || len3(*n) == 0.0 {
                bad += 1;
            } else if (len3(*n) - 1.0).abs() > UNIT_TOLERANCE {
                nonunit += 1;
            }
        }
        if bad > 0 {
            err(
                findings,
                "surface.normals_invalid",
                bad,
                "values",
                "Нормали нулевые или недостижимые (NaN/бесконечность).".into(),
                "Normals are zero or not finite (NaN/infinity).".into(),
            );
        }
        if nonunit > 0 {
            warn(
                findings,
                "surface.normals_nonunit",
                nonunit,
                "values",
                "Длина нормалей заметно отличается от единицы (допуск 0,01).".into(),
                "Normal lengths deviate noticeably from one (tolerance 0.01).".into(),
            );
        }
    }
    if tangents_len_ok && !prim.tangents.is_empty() {
        let mut bad: u64 = 0;
        for t in &prim.tangents {
            let xyz = [t[0], t[1], t[2]];
            if !finite3(xyz) || !t[3].is_finite() || len3(xyz) == 0.0 || (t[3].abs() - 1.0).abs() > UNIT_TOLERANCE {
                bad += 1;
            }
        }
        if bad > 0 {
            err(
                findings,
                "surface.tangents_invalid",
                bad,
                "values",
                "Касательные нулевые, недостижимые или с четвёртым компонентом не ±1.".into(),
                "Tangents are zero, not finite, or their fourth component is not ±1.".into(),
            );
        }
    }
    if colors_len_ok && !prim.colors.is_empty() {
        let bad = prim.colors.iter().filter(|c| c.iter().any(|v| !v.is_finite())).count() as u64;
        if bad > 0 {
            err(
                findings,
                "surface.colors_invalid",
                bad,
                "values",
                "Вершинные цвета содержат недостижимые значения.".into(),
                "Vertex colors contain non-finite values.".into(),
            );
        }
    }

    // --- UV-наборы (3.2). ---
    metrics.uv_sets += prim.uvs.len() as u64;
    for (si, set) in prim.uvs.iter().enumerate() {
        let set_object = format!("mesh[{mi}].primitive[{pi}].uv[{si}]");
        if set.len() != expected_len {
            push_finding(
                findings,
                Finding::new(
                    Status::Error,
                    "surface.uv_length",
                    set_object.clone(),
                    format!(
                        "Число координат набора UV ({}) не совпадает с ожидаемым ({}); набор не проверен.",
                        set.len(),
                        expected_len
                    ),
                    format!(
                        "UV set size ({}) does not match the expected size ({}); the set was not checked.",
                        set.len(),
                        expected_len
                    ),
                )
                .with_value(set.len() as u64, "values"),
            );
            continue;
        }
        let nonfinite = set.iter().filter(|uv| !(uv[0].is_finite() && uv[1].is_finite())).count() as u64;
        if nonfinite > 0 {
            push_finding(
                findings,
                Finding::new(
                    Status::Error,
                    "surface.uv_nonfinite",
                    set_object.clone(),
                    "Набор UV содержит недостижимые координаты.",
                    "The UV set contains non-finite coordinates.",
                )
                .with_value(nonfinite, "values"),
            );
            continue;
        }

        let mut outside: u64 = 0;
        let mut mirrored: u64 = 0;
        let mut degenerate_uv: u64 = 0;
        let mut uv_tris: Vec<[[f64; 2]; 3]> = Vec::new();
        for tg in &tri_geoms {
            let mut uvs = [[0.0; 2]; 3];
            for k in 0..3 {
                uvs[k] = set[attr_index(tg.corners[k], tg.positions[k])];
            }
            if uvs.iter().any(|uv| {
                uv[0] < -UV_OUTSIDE_TOL
                    || uv[0] > 1.0 + UV_OUTSIDE_TOL
                    || uv[1] < -UV_OUTSIDE_TOL
                    || uv[1] > 1.0 + UV_OUTSIDE_TOL
            }) {
                outside += 1;
            }
            let a = [uvs[1][0] - uvs[0][0], uvs[1][1] - uvs[0][1]];
            let b = [uvs[2][0] - uvs[0][0], uvs[2][1] - uvs[0][1]];
            let cross2 = a[0] * b[1] - a[1] * b[0];
            let denom = (a[0] * a[0] + a[1] * a[1]).sqrt() * (b[0] * b[0] + b[1] * b[1]).sqrt();
            if denom == 0.0 || cross2.abs() <= DEGENERATE_REL * denom {
                degenerate_uv += 1;
                continue;
            }
            if cross2 < 0.0 {
                // Отрицательная ориентированная площадь UV при виде с лицевой
                // стороны грани — признак зеркального острова (метрика профиля).
                mirrored += 1;
            }
            uv_tris.push(uvs);
        }
        metrics.uv_outside += outside;
        metrics.uv_mirrored += mirrored;
        if degenerate_uv > 0 {
            push_finding(
                findings,
                Finding::new(
                    Status::Warning,
                    "surface.uv_degenerate",
                    set_object.clone(),
                    "Острова UV с нулевой площадью при невырожденных гранях геометрии.",
                    "UV islands with zero area on non-degenerate geometry faces.",
                )
                .with_value(degenerate_uv, "faces"),
            );
        }
        let (pairs, skipped) = count_uv_overlaps(&uv_tris, uv_pair_budget, cancelled, counter)?;
        metrics.uv_overlaps += pairs;
        if skipped {
            push_finding(
                findings,
                Finding::new(
                    Status::Skipped,
                    "surface.uv_overlap_skipped",
                    set_object.clone(),
                    "Исчерпан бюджет сравнений пересечений UV; часть пар не проверена.",
                    "The UV overlap comparison budget is exhausted; some pairs were not checked.",
                ),
            );
        }
    }

    Ok(PrimInfo { faces: faces_metric, triangles: triangles_metric })
}

/// Пересечения треугольников UV с площадью больше допуска. Общая граница
/// даёт площадь пересечения ноль и не считается. Возвращает число пар
/// и признак пропуска из-за исчерпанного бюджета сравнений.
fn count_uv_overlaps(
    tris: &[[[f64; 2]; 3]],
    budget: &mut usize,
    cancelled: &dyn Fn() -> bool,
    counter: &mut u64,
) -> Result<(u64, bool), String> {
    let n = tris.len();
    if n < 2 || *budget == 0 {
        return Ok((0, n >= 2 && *budget == 0));
    }
    // Координаты и размеры для равномерной сетки кандидатов.
    let mut min = [f64::INFINITY, f64::INFINITY];
    let mut max = [f64::NEG_INFINITY, f64::NEG_INFINITY];
    let mut boxes: Vec<[[f64; 2]; 2]> = Vec::with_capacity(n);
    for t in tris {
        let lo = [
            t.iter().map(|p| p[0]).fold(f64::INFINITY, f64::min),
            t.iter().map(|p| p[1]).fold(f64::INFINITY, f64::min),
        ];
        let hi = [
            t.iter().map(|p| p[0]).fold(f64::NEG_INFINITY, f64::max),
            t.iter().map(|p| p[1]).fold(f64::NEG_INFINITY, f64::max),
        ];
        min = [min[0].min(lo[0]), min[1].min(lo[1])];
        max = [max[0].max(hi[0]), max[1].max(hi[1])];
        boxes.push([lo, hi]);
    }
    let side = (n as f64).sqrt().ceil().max(1.0);
    let cell_w = ((max[0] - min[0]) / side).max(1e-12);
    let cell_h = ((max[1] - min[1]) / side).max(1e-12);
    let cell_of = |x: f64, y: f64| -> (i64, i64) {
        (((x - min[0]) / cell_w).floor() as i64, (((y - min[1]) / cell_h).floor() as i64))
    };
    let mut grid: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
    for (i, b) in boxes.iter().enumerate() {
        let (x0, y0) = cell_of(b[0][0], b[0][1]);
        let (x1, y1) = cell_of(b[1][0], b[1][1]);
        // Огромные треугольники не распускаем по тысячам ячеек: они кандидаты
        // ко многим, но бюджет сравнений ниже всё ограничит.
        let span_x = (x1 - x0).clamp(0, 64);
        let span_y = (y1 - y0).clamp(0, 64);
        for cx in x0..=x0 + span_x {
            for cy in y0..=y0 + span_y {
                grid.entry((cx, cy)).or_default().push(i);
            }
        }
    }

    let mut pairs: u64 = 0;
    let mut skipped = false;
    let mut stamped = vec![0u32; n];
    let mut stamp: u32 = 0;
    'outer: for i in 0..n {
        if poll_cancelled(cancelled, counter) {
            return Err("cancelled".to_string());
        }
        stamp = stamp.wrapping_add(1);
        let b = boxes[i];
        let (x0, y0) = cell_of(b[0][0], b[0][1]);
        let (x1, y1) = cell_of(b[1][0], b[1][1]);
        let span_x = (x1 - x0).clamp(0, 64);
        let span_y = (y1 - y0).clamp(0, 64);
        for cx in x0..=x0 + span_x {
            for cy in y0..=y0 + span_y {
                let Some(cell) = grid.get(&(cx, cy)) else { continue };
                for &j in cell {
                    if j <= i || stamped[j] == stamp {
                        continue;
                    }
                    stamped[j] = stamp;
                    if *budget == 0 {
                        skipped = true;
                        break 'outer;
                    }
                    *budget -= 1;
                    // Быстрый отказ по ограничивающим прямоугольникам.
                    let ob = boxes[j];
                    if ob[1][0] < b[0][0] || b[1][0] < ob[0][0] || ob[1][1] < b[0][1] || b[1][1] < ob[0][1] {
                        continue;
                    }
                    if triangles_overlap_area(tris[i], tris[j]) {
                        pairs += 1;
                    }
                }
            }
        }
    }
    if *budget == 0 && !skipped {
        // Бюджет мог закончиться точно на последнем сравнении: это не пропуск.
    }
    Ok((pairs, skipped))
}

fn signed_area2(t: [[f64; 2]; 3]) -> f64 {
    (t[1][0] - t[0][0]) * (t[2][1] - t[0][1]) - (t[1][1] - t[0][1]) * (t[2][0] - t[0][0])
}

/// Площадь пересечения строго больше допуска (общая граница не пересечение).
fn triangles_overlap_area(a: [[f64; 2]; 3], b: [[f64; 2]; 3]) -> bool {
    let area_clip = signed_area2(b).abs();
    if area_clip == 0.0 || signed_area2(a).abs() == 0.0 {
        return false;
    }
    // Нормализуем клип к CCW и режем сохраняя левую полуплоскость каждого ребра.
    let mut clip = b;
    if signed_area2(clip) < 0.0 {
        clip.swap(1, 2);
    }
    let mut poly: Vec<[f64; 2]> = a.to_vec();
    for e in 0..3 {
        if poly.is_empty() {
            return false;
        }
        let p0 = clip[e];
        let p1 = clip[(e + 1) % 3];
        let edge = [p1[0] - p0[0], p1[1] - p0[1]];
        let inside = |p: [f64; 2]| edge[0] * (p[1] - p0[1]) - edge[1] * (p[0] - p0[0]) >= 0.0;
        let intersect = |p: [f64; 2], q: [f64; 2]| -> [f64; 2] {
            let dp = edge[0] * (p[1] - p0[1]) - edge[1] * (p[0] - p0[0]);
            let dq = edge[0] * (q[1] - p0[1]) - edge[1] * (q[0] - p0[0]);
            let t = dp / (dp - dq);
            [p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t]
        };
        let mut out: Vec<[f64; 2]> = Vec::with_capacity(poly.len() + 1);
        let mut prev = poly[poly.len() - 1];
        let mut prev_in = inside(prev);
        for &cur in &poly {
            let cur_in = inside(cur);
            if cur_in {
                if !prev_in {
                    out.push(intersect(prev, cur));
                }
                out.push(cur);
            } else if prev_in {
                out.push(intersect(prev, cur));
            }
            prev = cur;
            prev_in = cur_in;
        }
        poly = out;
    }
    if poly.len() < 3 {
        return false;
    }
    let mut twice: f64 = 0.0;
    for i in 0..poly.len() {
        let p = poly[i];
        let q = poly[(i + 1) % poly.len()];
        twice += p[0] * q[1] - q[0] * p[1];
    }
    let area = twice.abs() * 0.5;
    let min_area = signed_area2(a).abs().min(area_clip) * 0.5;
    area > 1e-12 && area > 1e-9 * min_area
}

fn check_hierarchy(
    asset: &Asset,
    mesh_totals: &[(u64, u64)],
    metrics: &mut Metrics,
    findings: &mut Vec<Finding>,
    cancelled: &dyn Fn() -> bool,
    counter: &mut u64,
) -> Result<(), String> {
    // Матрицы узлов: конечность, нулевая колонка, отражение.
    for (ni, node) in asset.nodes.iter().enumerate() {
        if poll_cancelled(cancelled, counter) {
            return Err("cancelled".to_string());
        }
        let object = format!("node[{ni}]");
        let m = &node.world;
        if m.iter().any(|v| !v.is_finite()) {
            push_finding(
                findings,
                Finding::new(
                    Status::Error,
                    "geometry.node_matrix_nonfinite",
                    object.clone(),
                    "Мировая матрица узла содержит недостижимые значения.",
                    "The node world matrix contains non-finite values.",
                ),
            );
            continue;
        }
        let cols: [[f64; 3]; 3] = [[m[0], m[1], m[2]], [m[4], m[5], m[6]], [m[8], m[9], m[10]]];
        if cols.iter().any(|c| len3(*c) == 0.0) {
            push_finding(
                findings,
                Finding::new(
                    Status::Error,
                    "geometry.node_scale_zero",
                    object.clone(),
                    "Мировая матрица узла вырождена: нулевой масштаб по одной из осей.",
                    "The node world matrix is degenerate: zero scale on one axis.",
                ),
            );
            continue;
        }
        let det = cols[0][0] * (cols[1][1] * cols[2][2] - cols[1][2] * cols[2][1])
            - cols[0][1] * (cols[1][0] * cols[2][2] - cols[1][2] * cols[2][0])
            + cols[0][2] * (cols[1][0] * cols[2][1] - cols[1][1] * cols[2][0]);
        if det < 0.0 {
            push_finding(
                findings,
                Finding::new(
                    Status::Warning,
                    "geometry.node_reflection",
                    object.clone(),
                    "Отрицательный определитель мировой матрицы: узел зеркалит геометрию.",
                    "Negative world-matrix determinant: the node mirrors the geometry.",
                )
                .with_value(det, "determinant"),
            );
        }
    }

    // Родители и дерево сцены.
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); asset.nodes.len()];
    let mut roots: Vec<usize> = Vec::new();
    for (ni, node) in asset.nodes.iter().enumerate() {
        match node.parent {
            None => roots.push(ni),
            Some(parent) => {
                if parent >= asset.nodes.len() || parent == ni {
                    push_finding(
                        findings,
                        Finding::new(
                            Status::Error,
                            "hierarchy.parent_out_of_range",
                            format!("node[{ni}]"),
                            "Ссылка узла на родителя недопустима; узел считается корневым.",
                            "The node parent reference is invalid; the node is treated as a root.",
                        )
                        .with_value(parent as u64, "node"),
                    );
                    roots.push(ni);
                } else {
                    children[parent].push(ni);
                }
            }
        }
    }

    let mut visited = vec![false; asset.nodes.len()];
    let mut bounds: Option<[[f64; 3]; 2]> = None;
    let mut stack: Vec<(usize, bool)> = roots.iter().map(|&r| (r, true)).collect();
    while let Some((ni, ancestor_active)) = stack.pop() {
        if poll_cancelled(cancelled, counter) {
            return Err("cancelled".to_string());
        }
        if visited[ni] {
            push_finding(
                findings,
                Finding::new(
                    Status::Error,
                    "hierarchy.cycle",
                    format!("node[{ni}]"),
                    "Цикл в иерархии узлов; обход завершён без повторного входа.",
                    "A cycle in the node hierarchy; traversal stopped without re-entry.",
                ),
            );
            continue;
        }
        visited[ni] = true;
        let node = &asset.nodes[ni];
        let effective = ancestor_active && node.active;
        if let Some(mi) = node.mesh {
            if mi >= asset.meshes.len() {
                push_finding(
                    findings,
                    Finding::new(
                        Status::Error,
                        "hierarchy.mesh_out_of_range",
                        format!("node[{ni}]"),
                        format!("Узел ссылается на сетку mesh[{mi}], которой нет."),
                        format!("The node references mesh[{mi}], which does not exist."),
                    )
                    .with_value(mi as u64, "mesh"),
                );
            } else if effective {
                metrics.instances += 1;
                let (verts, tris) = mesh_totals[mi];
                metrics.instance_vertices += verts;
                metrics.instance_triangles += tris;
                if node.world.iter().all(|v| v.is_finite()) {
                    for prim in &asset.meshes[mi].primitives {
                        for p in &prim.positions {
                            if finite3(*p) {
                                let w = transform_point(&node.world, *p);
                                if finite3(w) {
                                    match &mut bounds {
                                        None => bounds = Some([w, w]),
                                        Some(b) => {
                                            for k in 0..3 {
                                                b[0][k] = b[0][k].min(w[k]);
                                                b[1][k] = b[1][k].max(w[k]);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        for &child in children[ni].iter().rev() {
            stack.push((child, effective));
        }
    }
    let unreachable = visited.iter().filter(|&&v| !v).count() as u64;
    if unreachable > 0 && !asset.nodes.is_empty() {
        push_finding(
            findings,
            Finding::new(
                Status::Error,
                "hierarchy.unreachable",
                "scene",
                "Узлы недостижимы из корней сцены (вероятный цикл родительских ссылок); их экземпляры не учтены.",
                "Nodes are unreachable from scene roots (probable parent cycle); their instances are not counted.",
            )
            .with_value(unreachable, "nodes"),
        );
    }

    if bounds.is_none() {
        // Запасной вариант: локальные габариты уникальных сеток.
        for mesh in &asset.meshes {
            for prim in &mesh.primitives {
                for p in &prim.positions {
                    if finite3(*p) {
                        match &mut bounds {
                            None => bounds = Some([*p, *p]),
                            Some(b) => {
                                for k in 0..3 {
                                    b[0][k] = b[0][k].min(p[k]);
                                    b[1][k] = b[1][k].max(p[k]);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    if let Some(b) = bounds {
        let origin_outside = (0..3).any(|k| 0.0 < b[0][k] || 0.0 > b[1][k]);
        if origin_outside {
            let mut dist2 = 0.0;
            for (&lo, &hi) in b[0].iter().zip(b[1].iter()) {
                let d = if 0.0 < lo {
                    lo
                } else if 0.0 > hi {
                    hi
                } else {
                    0.0
                };
                dist2 += d * d;
            }
            push_finding(
                findings,
                Finding::new(
                    Status::Warning,
                    "geometry.origin_outside",
                    "scene",
                    "Начало координат находится вне мировых габаритов модели.",
                    "The origin lies outside the model's world bounds.",
                )
                .with_value(dist2.sqrt(), "units"),
            );
        }
    }
    metrics.bounds = bounds;
    Ok(())
}

fn check_materials(asset: &Asset, metrics: &mut Metrics, findings: &mut Vec<Finding>) {
    let mut texture_referenced = vec![false; asset.textures.len()];
    for (ti, tex) in asset.textures.iter().enumerate() {
        let object = format!("texture[{ti}]");
        if tex.missing {
            push_finding(
                findings,
                Finding::new(
                    Status::Error,
                    "texture.missing",
                    object.clone(),
                    "Карта недоступна: файл отсутствует или не разрешён к чтению.",
                    "The map is unavailable: the file is missing or not readable.",
                ),
            );
        } else if tex.damaged {
            push_finding(
                findings,
                Finding::new(
                    Status::Error,
                    "texture.damaged",
                    object.clone(),
                    "Карта повреждена: размеры или данные не удалось прочитать.",
                    "The map is damaged: its dimensions or data could not be read.",
                ),
            );
        }
        if tex.channels > 4 {
            push_finding(
                findings,
                Finding::new(
                    Status::Warning,
                    "texture.channels",
                    object.clone(),
                    "У карты указано больше четырёх каналов.",
                    "The map declares more than four channels.",
                )
                .with_value(tex.channels as u64, "channels"),
            );
        }
    }

    for (mi, mat) in asset.materials.iter().enumerate() {
        let object = format!("material[{mi}]");
        if !mat.cutoff.is_finite() || mat.color.iter().any(|v| !v.is_finite()) {
            push_finding(
                findings,
                Finding::new(
                    Status::Error,
                    "material.invalid_values",
                    object.clone(),
                    "Параметры материала содержат недостижимые значения (порог альфы или цвет).",
                    "Material parameters contain non-finite values (alpha cutoff or color).",
                ),
            );
        }
        if mat.alpha == Alpha::Mask && mat.cutoff.is_finite() && !(0.0..=1.0).contains(&mat.cutoff) {
            push_finding(
                findings,
                Finding::new(
                    Status::Error,
                    "material.cutoff_out_of_range",
                    object.clone(),
                    "Порог отсечения маски-альфы вне диапазона [0, 1].",
                    "The alpha-mask cutoff is outside [0, 1].",
                )
                .with_value(mat.cutoff, "cutoff"),
            );
        }
        metrics.map_bindings += mat.maps.len() as u64;
        for (bi, map) in mat.maps.iter().enumerate() {
            let map_object = format!("material[{mi}].map[{bi}]");
            if map.texture >= asset.textures.len() {
                push_finding(
                    findings,
                    Finding::new(
                        Status::Error,
                        "material.texture_out_of_range",
                        map_object.clone(),
                        format!("Привязка карты ссылается на текстуру texture[{}], которой нет.", map.texture),
                        format!("The map binding references texture[{}], which does not exist.", map.texture),
                    )
                    .with_value(map.texture as u64, "texture"),
                );
            } else {
                texture_referenced[map.texture] = true;
            }
            if let Some(tr) = &map.transform {
                let bad = !tr.offset.iter().all(|v| v.is_finite())
                    || !tr.scale.iter().all(|v| v.is_finite())
                    || !tr.rotation.is_finite()
                    || tr.scale.contains(&0.0);
                if bad {
                    push_finding(
                        findings,
                        Finding::new(
                            Status::Error,
                            "material.uv_transform_invalid",
                            map_object.clone(),
                            "Преобразование UV карты недостижимо или имеет нулевой масштаб.",
                            "The map UV transform is not finite or has zero scale.",
                        ),
                    );
                }
            }
            let usage = map.usage.to_ascii_lowercase();
            if mat.alpha == Alpha::Opaque && (usage.contains("opacity") || usage.contains("alpha")) {
                push_finding(
                    findings,
                    Finding::new(
                        Status::Warning,
                        "material.alpha_mode_mismatch",
                        map_object.clone(),
                        "Карта прозрачности привязана к материалу с непрозрачным режимом альфы.",
                        "An opacity map is bound to a material in opaque alpha mode.",
                    ),
                );
            }
        }
    }

    // Память карт: каждая уникальная карта один раз (ключ текстовой ссылки),
    // размер на диске — поле bytes, оценка памяти — RGBA8 без мипов.
    let mut seen_keys: HashSet<String> = HashSet::new();
    for (ti, tex) in asset.textures.iter().enumerate() {
        let key = if tex.key.is_empty() { format!("\u{0}{ti}") } else { tex.key.clone() };
        if seen_keys.insert(key) {
            metrics.texture_bytes = metrics.texture_bytes.saturating_add(tex.bytes);
            let px = (tex.width as u64).saturating_mul(tex.height as u64);
            metrics.texture_memory = metrics.texture_memory.saturating_add(px.saturating_mul(4));
        }
        metrics.max_texture_size = metrics.max_texture_size.max(tex.width.max(tex.height) as u64);
        if texture_referenced[ti] && !tex.missing && !tex.damaged && (tex.width == 0 || tex.height == 0) {
            push_finding(
                findings,
                Finding::new(
                    Status::Warning,
                    "texture.size_unknown",
                    format!("texture[{ti}]"),
                    "У используемой карты неизвестны размеры; оценка памяти по ней равна нулю.",
                    "A used map has unknown dimensions; its memory estimate is zero.",
                ),
            );
        }
        if !texture_referenced[ti] {
            push_finding(
                findings,
                Finding::new(
                    Status::Warning,
                    "texture.unused",
                    format!("texture[{ti}]"),
                    "Карта не привязана ни к одному материалу.",
                    "The map is bound to no material.",
                ),
            );
        }
    }

    // Использование материалов примитивами и требования карт к UV.
    let mut material_referenced = vec![false; asset.materials.len()];
    let validate_id = |id: usize, object: &str, findings: &mut Vec<Finding>| -> bool {
        if id >= asset.materials.len() {
            push_finding(
                findings,
                Finding::new(
                    Status::Error,
                    "material.out_of_range",
                    object.to_string(),
                    format!("Ссылка на material[{id}], которого нет."),
                    format!("Reference to material[{id}], which does not exist."),
                )
                .with_value(id as u64, "material"),
            );
            false
        } else {
            true
        }
    };

    for node in asset.nodes.iter() {
        for &id in &node.materials {
            if validate_id(id, "node.materials", findings) {
                material_referenced[id] = true;
            }
        }
    }

    for (mi, mesh) in asset.meshes.iter().enumerate() {
        let prim_count = mesh.primitives.len();
        for (pi, prim) in mesh.primitives.iter().enumerate() {
            let object = format!("mesh[{mi}].primitive[{pi}]");
            let mut used_here: Vec<usize> = Vec::new();
            let mut push_used = |id: usize, used: &mut Vec<usize>| {
                if validate_id(id, &object, findings) {
                    material_referenced[id] = true;
                    if !used.contains(&id) {
                        used.push(id);
                    }
                }
            };
            if let Some(id) = prim.material {
                push_used(id, &mut used_here);
            }
            if !prim.face_materials.is_empty() {
                // Ожидаемая длина — по граням; точное число знает только примитив,
                // поэтому здесь только диапазон.
                for &entry in &prim.face_materials {
                    if let Some(id) = entry {
                        push_used(id, &mut used_here);
                    }
                }
            }
            // Переопределения узла выровнены по примитивам только при равной длине.
            for node in asset.nodes.iter().filter(|n| n.mesh == Some(mi)) {
                if node.materials.len() == prim_count && !node.materials.is_empty() {
                    push_used(node.materials[pi], &mut used_here);
                }
            }
            for &id in &used_here {
                for map in &asset.materials[id].maps {
                    if map.uv >= prim.uvs.len() {
                        metrics.missing_uv += 1;
                        push_finding(
                            findings,
                            Finding::new(
                                Status::Error,
                                "material.uv_missing",
                                object.clone(),
                                format!(
                                    "Материал material[{id}] требует набор UV {}, а у примитива их {}.",
                                    map.uv,
                                    prim.uvs.len()
                                ),
                                format!(
                                    "Material material[{id}] requires UV set {}, but the primitive has {}.",
                                    map.uv,
                                    prim.uvs.len()
                                ),
                            )
                            .with_value(map.uv as u64, "uv_set"),
                        );
                    }
                }
            }
        }
    }

    for (mi, _) in asset.materials.iter().enumerate() {
        if !material_referenced[mi] {
            push_finding(
                findings,
                Finding::new(
                    Status::Warning,
                    "material.unused",
                    format!("material[{mi}]"),
                    "Материал не используется ни одним примитивом или экземпляром.",
                    "The material is used by no primitive or instance.",
                ),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::asset::{Map, Material, Mesh, Node, Texture};

    fn no_cancel() -> &'static dyn Fn() -> bool {
        &|| false
    }

    fn tri_prim(positions: Vec<[f64; 3]>, indices: Vec<usize>) -> Primitive {
        Primitive { mode: Mode::Triangles, positions, indices, ..Default::default() }
    }

    fn codes(report: &Report) -> Vec<&str> {
        report.findings.iter().map(|f| f.code.as_str()).collect()
    }

    fn has(report: &Report, code: &str) -> bool {
        codes(report).contains(&code)
    }

    /// Единичный куб: 8 вершин, 12 треугольников, наружные нормали по вершинам.
    fn cube_mesh() -> Mesh {
        let positions = vec![
            [0., 0., 0.],
            [1., 0., 0.],
            [1., 1., 0.],
            [0., 1., 0.],
            [0., 0., 1.],
            [1., 0., 1.],
            [1., 1., 1.],
            [0., 1., 1.],
        ];
        let normals: Vec<[f64; 3]> = positions
            .iter()
            .map(|p| {
                let d = [p[0] - 0.5, p[1] - 0.5, p[2] - 0.5];
                let l = len3(d);
                [d[0] / l, d[1] / l, d[2] / l]
            })
            .collect();
        let indices = vec![
            0, 2, 1, 0, 3, 2, // низ
            4, 5, 6, 4, 6, 7, // верх
            0, 1, 5, 0, 5, 4, // фронт
            3, 7, 6, 3, 6, 2, // зад
            0, 7, 3, 0, 4, 7, // лево
            1, 2, 6, 1, 6, 5, // право
        ];
        Mesh { name: "cube".into(), primitives: vec![Primitive { normals, ..tri_prim(positions, indices) }] }
    }

    #[test]
    fn cube_counts_instances_and_reflection() {
        let mirror = Node {
            mesh: Some(0),
            world: [-1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.],
            ..Default::default()
        };
        let plain = Node { mesh: Some(0), ..Default::default() };
        let asset = Asset { meshes: vec![cube_mesh()], nodes: vec![plain, mirror], ..Default::default() };
        let report = check(&asset, no_cancel()).unwrap();
        assert_eq!(report.metrics.triangles, 12);
        assert_eq!(report.metrics.instance_triangles, 24);
        assert_eq!(report.metrics.vertices, 8);
        assert_eq!(report.metrics.instance_vertices, 16);
        assert_eq!(report.metrics.instances, 2);
        assert!(has(&report, "geometry.node_reflection"));
        for code in [
            "topology.open_edge",
            "topology.nonmanifold_edge",
            "topology.winding",
            "geometry.degenerate_face",
            "surface.normals_inverted",
        ] {
            assert!(!has(&report, code), "unexpected {code}: {:?}", codes(&report));
        }
        assert!(report.metrics.bounds.is_some());
    }

    #[test]
    fn topology_defects_are_distinguished() {
        // Открытый треугольник.
        let open = Mesh {
            name: "open".into(),
            primitives: vec![tri_prim(vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]], vec![0, 1, 2])],
        };
        // Три грани по одному ребру.
        let fan = Mesh {
            name: "fan".into(),
            primitives: vec![tri_prim(
                vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.], [1., 1., 0.], [1., -1., 0.]],
                vec![0, 1, 2, 1, 0, 3, 0, 1, 4],
            )],
        };
        // Несогласованный обход общего ребра.
        let winding = Mesh {
            name: "winding".into(),
            primitives: vec![tri_prim(
                vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.], [1., 1., 0.]],
                vec![0, 1, 2, 0, 1, 3],
            )],
        };
        // Вырожденный и продублированная грань.
        let degen = Mesh {
            name: "degen".into(),
            primitives: vec![Primitive {
                face_sizes: vec![],
                ..tri_prim(
                    vec![[0., 0., 0.], [1., 0., 0.], [2., 0., 0.], [0., 1., 0.]],
                    vec![0, 1, 2, 1, 3, 0, 1, 3, 0],
                )
            }],
        };
        let asset = Asset { meshes: vec![open, fan, winding, degen], ..Default::default() };
        let report = check(&asset, no_cancel()).unwrap();
        assert!(has(&report, "topology.open_edge"));
        assert!(has(&report, "topology.nonmanifold_edge"));
        assert!(has(&report, "topology.winding"));
        assert!(has(&report, "geometry.degenerate_face"));
        assert!(has(&report, "geometry.duplicate_face"));
    }

    #[test]
    fn invalid_index_and_nonfinite_position() {
        let prim = tri_prim(vec![[0., 0., 0.], [1., f64::NAN, 0.], [0., 1., 0.]], vec![0, 1, 9]);
        let asset = Asset { meshes: vec![Mesh { name: "bad".into(), primitives: vec![prim] }], ..Default::default() };
        let report = check(&asset, no_cancel()).unwrap();
        assert!(has(&report, "geometry.index_out_of_range"));
        assert!(has(&report, "geometry.nonfinite_position"));
    }

    #[test]
    fn normals_missing_zero_and_inverted() {
        let missing = Mesh {
            name: "missing".into(),
            primitives: vec![tri_prim(vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]], vec![0, 1, 2])],
        };
        let mut zero_prim = tri_prim(vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]], vec![0, 1, 2]);
        zero_prim.normals = vec![[0., 0., 0.]; 3];
        let zero = Mesh { name: "zero".into(), primitives: vec![zero_prim] };
        let mut inv_prim = tri_prim(vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]], vec![0, 1, 2]);
        inv_prim.normals = vec![[0., 0., -1.]; 3];
        let inverted = Mesh { name: "inv".into(), primitives: vec![inv_prim] };
        let asset = Asset { meshes: vec![missing, zero, inverted], ..Default::default() };
        let report = check(&asset, no_cancel()).unwrap();
        assert!(has(&report, "surface.normals_missing"));
        assert!(has(&report, "surface.normals_invalid"));
        assert!(has(&report, "surface.normals_inverted"));
    }

    fn square_asset(uvs: Vec<[f64; 2]>, extra_indices: &[usize]) -> Asset {
        let mut indices = vec![0, 1, 2, 0, 2, 3];
        indices.extend_from_slice(extra_indices);
        let normals = vec![[0., 0., 1.]; 4];
        Asset {
            meshes: vec![Mesh {
                name: "square".into(),
                primitives: vec![Primitive {
                    uvs: vec![uvs],
                    normals,
                    ..tri_prim(vec![[0., 0., 0.], [1., 0., 0.], [1., 1., 0.], [0., 1., 0.]], indices)
                }],
            }],
            nodes: vec![Node { mesh: Some(0), ..Default::default() }],
            ..Default::default()
        }
    }

    #[test]
    fn uv_outside_mirrored_degenerate_and_overlap() {
        // Выход за единичный квадрат — только метрика.
        let outside = square_asset(vec![[0., 0.], [2., 0.], [2., 2.], [0., 2.]], &[]);
        let r = check(&outside, no_cancel()).unwrap();
        assert_eq!(r.metrics.uv_outside, 2);
        assert!(!has(&r, "surface.uv_degenerate"));

        // Зеркальные острова: u/v инвертированы относительно CCW-грани.
        let mirrored = square_asset(vec![[1., 0.], [0., 0.], [0., 1.], [1., 1.]], &[]);
        let r = check(&mirrored, no_cancel()).unwrap();
        assert_eq!(r.metrics.uv_mirrored, 2);

        // Вырожденный остров: все U равны.
        let degen = square_asset(vec![[0., 0.], [0., 0.], [0., 1.], [0., 1.]], &[]);
        let r = check(&degen, no_cancel()).unwrap();
        assert!(has(&r, "surface.uv_degenerate"));

        // Перекрытие по площади: третья грань повторяет UV первой.
        // Общая граница квадрата (диагональ) перекрытием не считается.
        let overlap = square_asset(vec![[0., 0.], [1., 0.], [1., 1.], [0., 1.]], &[0, 1, 2]);
        let r = check(&overlap, no_cancel()).unwrap();
        assert!(r.metrics.uv_overlaps >= 1, "overlaps={}", r.metrics.uv_overlaps);
    }

    #[test]
    fn uv_shared_edge_is_not_overlap() {
        let clean = square_asset(vec![[0., 0.], [1., 0.], [1., 1.], [0., 1.]], &[]);
        let r = check(&clean, no_cancel()).unwrap();
        assert_eq!(r.metrics.uv_overlaps, 0);
        assert_eq!(r.metrics.uv_mirrored, 0);
        assert_eq!(r.metrics.uv_outside, 0);
    }

    #[test]
    fn polygons_and_incomplete_are_estimated() {
        let mut prim = tri_prim(vec![[0., 0., 0.], [1., 0., 0.], [1., 1., 0.], [0., 1., 0.]], vec![0, 1, 2, 3]);
        prim.mode = Mode::Polygons;
        prim.face_sizes = vec![4];
        prim.normals = vec![[0., 0., 1.]; 4];
        let poly = Asset { meshes: vec![Mesh { name: "quad".into(), primitives: vec![prim] }], ..Default::default() };
        let r = check(&poly, no_cancel()).unwrap();
        assert_eq!(r.metrics.faces, 1);
        assert_eq!(r.metrics.triangles, 2);
        assert!(r.metrics.estimated);

        let mut inc = tri_prim(vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]], vec![0, 1, 2]);
        inc.incomplete = true;
        let asset = Asset { meshes: vec![Mesh { name: "inc".into(), primitives: vec![inc] }], ..Default::default() };
        let r = check(&asset, no_cancel()).unwrap();
        assert!(has(&r, "geometry.incomplete"));
        assert!(r.metrics.estimated);
    }

    #[test]
    fn materials_maps_and_texture_memory() {
        let tex = |w: u32, h: u32, bytes: u64, key: &str| Texture {
            width: w,
            height: h,
            bytes,
            key: key.into(),
            ..Default::default()
        };
        let textures = vec![
            tex(64, 32, 1000, "shared"),
            Texture { missing: true, ..tex(16, 16, 10, "gone") },
            tex(8, 8, 5, "extra"),
        ];
        let mat0 = Material {
            maps: vec![Map {
                usage: "baseColor".into(),
                texture: 0,
                uv: 1, // у примитива только набор 0
                channels: "RGBA".into(),
                transform: None,
            }],
            ..Default::default()
        };
        let mat1 = Material {
            maps: vec![
                Map { usage: "baseColor".into(), texture: 0, uv: 0, channels: "RGBA".into(), transform: None },
                Map { usage: "normal".into(), texture: 1, uv: 0, channels: "RGB".into(), transform: None },
            ],
            ..Default::default()
        };
        let mut prim = tri_prim(vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]], vec![0, 1, 2]);
        prim.material = Some(0);
        prim.uvs = vec![vec![[0., 0.], [1., 0.], [0., 1.]]];
        prim.normals = vec![[0., 0., 1.]; 3];
        let asset = Asset {
            meshes: vec![Mesh { name: "m".into(), primitives: vec![prim] }],
            materials: vec![mat0, mat1],
            textures,
            nodes: vec![Node { mesh: Some(0), ..Default::default() }],
            ..Default::default()
        };
        let r = check(&asset, no_cancel()).unwrap();
        assert_eq!(r.metrics.map_bindings, 3);
        // Одна карта у двух материалов: память и байты один раз.
        assert_eq!(r.metrics.texture_bytes, 1000 + 10 + 5);
        assert_eq!(r.metrics.texture_memory, 64 * 32 * 4 + 16 * 16 * 4 + 8 * 8 * 4);
        assert_eq!(r.metrics.max_texture_size, 64);
        assert_eq!(r.metrics.missing_uv, 1);
        assert!(has(&r, "material.uv_missing"));
        assert!(has(&r, "texture.missing"));
        assert!(has(&r, "texture.unused"));
        assert!(has(&r, "material.unused")); // mat1 ничем не используется
    }

    #[test]
    fn cancellation_aborts() {
        let asset = Asset::default();
        assert!(check(&asset, &|| true).is_err());
    }

    #[test]
    fn asset_findings_are_preserved_first() {
        let asset = Asset {
            findings: vec![Finding::new(Status::Warning, "reader.partial", "mesh[0]", "Частично.", "Partial.")],
            ..Default::default()
        };
        let r = check(&asset, no_cancel()).unwrap();
        assert_eq!(r.findings[0].code, "reader.partial");
    }

    #[test]
    fn parent_cycle_is_reported_and_terminates() {
        let a = Node { parent: Some(1), mesh: Some(0), ..Default::default() };
        let b = Node { parent: Some(0), ..Default::default() };
        let asset = Asset { meshes: vec![cube_mesh()], nodes: vec![a, b], ..Default::default() };
        let r = check(&asset, no_cancel()).unwrap();
        assert!(has(&r, "hierarchy.unreachable"));
        assert_eq!(r.metrics.instances, 0);
    }
}
