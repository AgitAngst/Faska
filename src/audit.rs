//! Проверка игровых данных модели: затраты, топология, поверхность, UV и карты.
//!
//! Проверка детерминирована, не читает диск и не оценивает лимиты профиля:
//! числа попадают в [`crate::asset::Metrics`], проблемы — в список
//! [`crate::asset::Finding`] (исходные находки читателя сохраняются первыми).
//! Допуски и метод оценок — в `docs/guide/audit.md`.

use crate::asset::{
    Alpha, Asset, Example, Finding, MAX_EXAMPLES, Matrix, Metrics, Mode, Places, Primitive, Report, Status, Target,
    push_finding,
};
use std::collections::{BTreeSet, HashMap, HashSet};
mod deformation;
mod details;
mod lod;
#[cfg(test)]
mod places_tests;

/// Относительный порог вырождения треугольника: `|cross| / (|e1|*|e2|)`.
const DEGENERATE_REL: f64 = 1e-12;
/// Допуск выхода UV за единичный квадрат.
const UV_OUTSIDE_TOL: f64 = 1e-6;
/// Допустимое отклонение длины нормали/касательной от единицы.
const UNIT_TOLERANCE: f64 = 0.01;
/// Бюджет попарных сравнений треугольников UV на всю проверку.
const MAX_UV_PAIR_TESTS: usize = 1_000_000;
/// Предел одновременного хранения таблиц смежности одного примитива.
const MAX_TOPOLOGY: usize = 1_000_000;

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
    id: u32,
    attributes: [usize; 3],
}

#[derive(Default)]
struct Samples {
    total: u64,
    examples: Vec<Example>,
}

impl Samples {
    fn record(&mut self, triangle: u32, other: u32) {
        self.total += 1;
        if self.examples.len() < MAX_EXAMPLES {
            self.examples.push(Example { triangle, other });
        }
    }

    // Порядок обхода HashMap не определён. У каждого ребра своё первое
    // вхождение, поэтому даже при переполнении отбор однозначен.
    fn edge(&mut self, first: u32) {
        self.total += 1;
        let item = Example { triangle: first / 3, other: first % 3 };
        if self.examples.len() == MAX_EXAMPLES {
            if item >= self.examples[MAX_EXAMPLES - 1] {
                return;
            }
            self.examples.pop();
        }
        let at = self.examples.partition_point(|e| *e < item);
        self.examples.insert(at, item);
    }

    fn attach(self, mut row: Finding, mesh: usize, primitive: usize, set: Option<usize>, target: Target) -> Finding {
        row.places = Some(std::sync::Arc::new(Places {
            mesh,
            primitive,
            set,
            target,
            total: self.total,
            examples: self.examples.into_boxed_slice(),
        }));
        row
    }
}

#[derive(Default)]
struct Edge {
    first: u32,
    // Для классификации достаточно различать 1, 2 и больше двух граней.
    count: u8,
    forward: u8,
}

struct PrimInfo {
    faces: u64,
    triangles: u64,
}

fn poll_cancelled(cancelled: &dyn Fn() -> bool, counter: &mut u64) -> bool {
    *counter = counter.wrapping_add(1);
    (*counter).is_multiple_of(4096) && cancelled()
}

/// Проверяет данные после чтения. Смена профиля не требует нового разбора.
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
            bones.extend(skin.joints.iter().copied().filter(|&i| i < asset.nodes.len()));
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
    check_materials(asset, &mut metrics, &mut findings, cancelled)?;

    metrics.estimated = estimated;
    let levels = lod::check(asset, &mesh_totals, &mut metrics, &mut findings, cancelled)?;
    deformation::check(asset, &mut metrics, &mut findings, cancelled)?;
    details::append(asset, &mesh_totals, &metrics, &mut findings, cancelled)?;
    if cancelled() {
        return Err("cancelled".into());
    }
    Ok(Report { metrics, findings, levels })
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

    let corner_count = prim.corner_count();
    let pos_of = |corner: usize| prim.position_index(corner);
    let attr_index = |corner: usize, pos: usize| if prim.per_corner { corner } else { pos };
    let expected_len = prim.attribute_count();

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

    // Длины параллельных массивов атрибутов.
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
    let faces_metric = prim.face_count() as u64;
    let triangles_metric = prim.triangle_count() as u64;
    if prim.mode == Mode::Triangles && !corner_count.is_multiple_of(3) {
        err(
            findings,
            "geometry.incomplete_face",
            (corner_count % 3) as u64,
            "corners",
            "Число углов не кратно трём. Проверьте индексы последней грани.".into(),
            "Corner count is not a multiple of three. Check the last face indices.".into(),
        );
    }
    if prim.mode == Mode::Polygons {
        let total = prim.face_sizes.iter().copied().try_fold(0usize, usize::checked_add);
        if total != Some(corner_count) || prim.face_sizes.iter().any(|&n| n < 3) {
            err(
                findings,
                "geometry.face_sizes_length",
                corner_count as u64,
                "corners",
                "Проверьте длины граней: минимум три угла и точное соответствие массиву индексов.".into(),
                "Check face sizes: at least three corners and an exact match to the index array.".into(),
            );
        }
    }
    if has_faces && !prim.face_materials.is_empty() && prim.face_materials.len() as u64 != faces_metric {
        err(
            findings,
            "material.face_count",
            prim.face_materials.len() as u64,
            "bindings",
            format!(
                "Число привязок материалов не совпадает с числом граней ({faces_metric}). Проверьте разбиение сетки."
            ),
            format!("Material binding count differs from face count ({faces_metric}). Check mesh partitions."),
        );
    }
    if has_faces && faces_metric == 0 && !prim.incomplete {
        err(
            findings,
            "geometry.empty_faces",
            0,
            "faces",
            "Нет полных граней. Проверьте режим примитива и индексы.".into(),
            "No complete faces. Verify primitive mode and indices.".into(),
        );
    }
    if triangles_metric > MAX_TOPOLOGY as u64 {
        push_finding(
            findings,
            Finding::new(
                Status::Skipped,
                "topology.limit",
                &object,
                "Примитив слишком велик для полной проверки топологии и UV. Разделите его и повторите.",
                "Too many triangles for full topology and UV checks. Split the primitive and retry.",
            )
            .with_value(MAX_TOPOLOGY, "triangles"),
        );
    }

    // Геометрия треугольников, рёбра, дубли граней, обратные нормали.
    let mut tri_geoms: Vec<TriGeom> = Vec::new();
    let mut degenerate = Samples::default();
    let mut inverted_normals = Samples::default();
    let mut duplicate_faces = Samples::default();
    let mut unique = HashMap::<CoordKey, u32>::new();
    let mut seen_faces = HashMap::<[u32; 3], u32>::new();
    let mut edges = HashMap::<(u32, u32), Edge>::new();

    const { assert!(MAX_TOPOLOGY <= (u32::MAX / 3) as usize) };
    for (id, (_, tri)) in prim.triangles().take(MAX_TOPOLOGY).enumerate() {
        let id = id as u32;
        if poll_cancelled(cancelled, counter) {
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
        let keys = pts.map(|p| {
            let id = unique.len() as u32;
            *unique.entry(coord_key(p)).or_insert(id)
        });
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
            degenerate.record(id, 0);
            continue;
        }
        if !prim.uvs.is_empty() {
            tri_geoms.push(TriGeom { id, attributes: if prim.per_corner { tri } else { pos_idx } });
        }

        let mut sorted = keys;
        sorted.sort_unstable();
        let first = *seen_faces.entry(sorted).or_insert(id);
        if first != id {
            duplicate_faces.record(first, id);
        }
        for k in 0..3 {
            let (a, b) = (keys[k], keys[(k + 1) % 3]);
            let (lo, hi, forward) = if a <= b { (a, b, true) } else { (b, a, false) };
            let entry = edges.entry((lo, hi)).or_insert(Edge { first: id * 3 + k as u32, ..Default::default() });
            entry.count = entry.count.saturating_add(1);
            if forward {
                entry.forward = entry.forward.saturating_add(1);
            }
        }

        if normals_len_ok
            && !prim.normals.is_empty()
            && (0..3).any(|k| {
                let ai = attr_index(tri[k], pos_idx[k]);
                let n = prim.normals[ai];
                finite3(n) && n[0] * cr[0] + n[1] * cr[1] + n[2] * cr[2] < -DEGENERATE_REL * cross_mag
            })
        {
            inverted_normals.record(id, 0);
        }
    }
    drop(unique);
    drop(seen_faces);

    let mut located = |status, code: &str, samples: Samples, target, ru: &str, en: &str| {
        if samples.total != 0 {
            let unit = if target == Target::Edge { "edges" } else { "faces" };
            let row = Finding::new(status, code, &object, ru, en).with_value(samples.total, unit);
            push_finding(findings, samples.attach(row, mi, pi, None, target));
        }
    };
    located(
        Status::Error,
        "geometry.degenerate_face",
        degenerate,
        Target::Face,
        "Треугольники с нулевой площадью (совпадающие или коллинеарные вершины).",
        "Triangles with zero area (coincident or collinear vertices).",
    );
    located(
        Status::Warning,
        "geometry.duplicate_face",
        duplicate_faces,
        Target::Duplicate,
        "Повторяющиеся грани с тем же набором вершин; проверьте дублирование поверхности.",
        "Repeated faces with the same vertex set; check for duplicated surface.",
    );
    located(
        Status::Warning,
        "surface.normals_inverted",
        inverted_normals,
        Target::Face,
        "Сохранённые нормали противоположны геометрическим нормалям граней.",
        "Stored normals oppose the geometric face normals.",
    );
    if has_faces && triangles_metric <= MAX_TOPOLOGY as u64 {
        let mut open = Samples::default();
        let mut nonmanifold = Samples::default();
        let mut winding = Samples::default();
        for &Edge { first, count, forward } in edges.values() {
            if poll_cancelled(cancelled, counter) {
                return Err("cancelled".into());
            }
            if count == 1 {
                open.edge(first);
            } else if count > 2 {
                nonmanifold.edge(first);
            } else if forward != 1 {
                // Две грани идут по ребру в одну сторону: обход несогласован.
                winding.edge(first);
            }
        }
        located(
            Status::Warning,
            "topology.open_edge",
            open,
            Target::Edge,
            "Рёбра, принадлежащие только одной грани: поверхность разомкнута.",
            "Edges belonging to a single face: the surface is open.",
        );
        located(
            Status::Error,
            "topology.nonmanifold_edge",
            nonmanifold,
            Target::Edge,
            "Рёбра с более чем двумя гранями: поверхность не является многообразием.",
            "Edges shared by more than two faces: the surface is not a manifold.",
        );
        located(
            Status::Error,
            "topology.winding",
            winding,
            Target::Edge,
            "Соседние грани проходят по общему ребру в одну сторону: обход несогласован.",
            "Adjacent faces traverse their shared edge in the same direction: winding is inconsistent.",
        );
    }

    drop(edges);
    // Неиспользуемые позиции (включая дубли строк, на которые никто не ссылается).
    if !prim.indices.is_empty() && !prim.positions.is_empty() {
        let mut used = vec![false; prim.positions.len()];
        for corner in 0..corner_count {
            if poll_cancelled(cancelled, counter) {
                return Err("cancelled".into());
            }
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
    let face_modes = has_faces && !prim.incomplete;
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
            if poll_cancelled(cancelled, counter) {
                return Err("cancelled".into());
            }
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
        let mut wrong_frame = 0;
        for (i, t) in prim.tangents.iter().enumerate() {
            if poll_cancelled(cancelled, counter) {
                return Err("cancelled".into());
            }
            let xyz = [t[0], t[1], t[2]];
            if !finite3(xyz) || !t[3].is_finite() || len3(xyz) == 0.0 || (t[3].abs() - 1.0).abs() > UNIT_TOLERANCE {
                bad += 1;
            } else if (len3(xyz) - 1.).abs() > UNIT_TOLERANCE
                || prim.normals.get(i).is_some_and(|n| (t[0] * n[0] + t[1] * n[1] + t[2] * n[2]).abs() > UNIT_TOLERANCE)
            {
                wrong_frame += 1;
            }
        }
        if wrong_frame > 0 {
            warn(
                findings,
                "surface.tangents_frame",
                wrong_frame,
                "values",
                "Проверьте длину касательных и перпендикулярность нормалям.".into(),
                "Check tangent length and orthogonality to normals.".into(),
            );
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
    if face_modes && prim.uvs.iter().all(Vec::is_empty) {
        metrics.unwrapped_missing += 1;
        push_finding(
            findings,
            Finding::new(
                Status::NotApplicable,
                "surface.no_uv",
                &object,
                "Нет координат UV. Для наложения карты добавьте развёртку.",
                "No UV coordinates. Add a UV set when using a texture.",
            ),
        );
    }
    for (si, set) in prim.uvs.iter().enumerate() {
        if set.is_empty() {
            continue;
        }
        metrics.uv_sets += 1;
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

        let mut outside = Samples::default();
        let mut mirrored = Samples::default();
        let mut degenerate_uv = Samples::default();
        let mut uv_tris = Vec::new();
        for tg in &tri_geoms {
            if poll_cancelled(cancelled, counter) {
                return Err("cancelled".into());
            }
            let uvs = tg.attributes.map(|i| set[i]);
            if uvs.iter().any(|uv| {
                uv[0] < -UV_OUTSIDE_TOL
                    || uv[0] > 1.0 + UV_OUTSIDE_TOL
                    || uv[1] < -UV_OUTSIDE_TOL
                    || uv[1] > 1.0 + UV_OUTSIDE_TOL
            }) {
                outside.record(tg.id, 0);
            }
            let a = [uvs[1][0] - uvs[0][0], uvs[1][1] - uvs[0][1]];
            let b = [uvs[2][0] - uvs[0][0], uvs[2][1] - uvs[0][1]];
            let cross2 = a[0] * b[1] - a[1] * b[0];
            let denom = (a[0] * a[0] + a[1] * a[1]).sqrt() * (b[0] * b[0] + b[1] * b[1]).sqrt();
            if denom == 0.0 || cross2.abs() <= DEGENERATE_REL * denom {
                degenerate_uv.record(tg.id, 0);
                continue;
            }
            if cross2 < 0.0 {
                // Отрицательная ориентированная площадь UV при виде с лицевой
                // стороны грани — признак зеркального острова (метрика профиля).
                mirrored.record(tg.id, 0);
            }
            uv_tris.push((tg.id, uvs));
        }
        metrics.uv_outside += outside.total;
        metrics.uv_mirrored += mirrored.total;
        if degenerate_uv.total > 0 {
            let row = Finding::new(
                Status::Warning,
                "surface.uv_degenerate",
                set_object.clone(),
                "Острова UV с нулевой площадью при невырожденных гранях геометрии.",
                "UV islands with zero area on non-degenerate geometry faces.",
            )
            .with_value(degenerate_uv.total, "faces");
            push_finding(findings, degenerate_uv.attach(row, mi, pi, Some(si), Target::Face));
        }
        let (pairs, skipped) = count_uv_overlaps(&uv_tris, uv_pair_budget, cancelled, counter)?;
        metrics.uv_overlaps += pairs.total;
        for (code, samples, target, ru, en) in [
            (
                "surface.uv_outside",
                outside,
                Target::Face,
                "UV за пределами 0–1. Проверьте повтор текстуры.",
                "UVs outside 0–1. Check texture tiling.",
            ),
            (
                "surface.uv_mirrored",
                mirrored,
                Target::Face,
                "Отрицательная ориентация UV. Проверьте зеркальные острова.",
                "Negative UV orientation. Check mirrored islands.",
            ),
            (
                "surface.uv_overlap",
                pairs,
                Target::Overlap,
                "UV перекрываются по площади. Проверьте совместное использование участков карты.",
                "UVs overlap in area. Check whether these faces should share a texture region.",
            ),
        ] {
            if samples.total > 0 {
                let unit = if target == Target::Overlap { "pairs" } else { "faces" };
                let row = Finding::new(Status::Passed, code, &set_object, ru, en).with_value(samples.total, unit);
                push_finding(findings, samples.attach(row, mi, pi, Some(si), target));
            }
        }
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
    tris: &[(u32, [[f64; 2]; 3])],
    budget: &mut usize,
    cancelled: &dyn Fn() -> bool,
    counter: &mut u64,
) -> Result<(Samples, bool), String> {
    let n = tris.len();
    let mut pairs = Samples::default();
    if n < 2 || *budget == 0 {
        return Ok((pairs, n >= 2 && *budget == 0));
    }
    // Сортировка по началу проекции. Остановка на правом крае исключает
    // остальные пары, длинный треугольник не занимает тысячи ячеек.
    let mut boxes = Vec::with_capacity(n);
    for (i, (_, tri)) in tris.iter().enumerate() {
        if poll_cancelled(cancelled, counter) {
            return Err("cancelled".into());
        }
        let lo = tri.iter().map(|p| p[0]).fold(f64::INFINITY, f64::min);
        let hi = tri.iter().map(|p| p[0]).fold(f64::NEG_INFINITY, f64::max);
        let bottom = tri.iter().map(|p| p[1]).fold(f64::INFINITY, f64::min);
        let top = tri.iter().map(|p| p[1]).fold(f64::NEG_INFINITY, f64::max);
        boxes.push((lo, hi, bottom, top, i));
    }
    boxes.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.4.cmp(&b.4)));
    // Ограничиваем и перебор соседних проекций, и собственно отсечения.
    let mut steps = budget.saturating_mul(32);
    for (p, &(_, hi, bottom, top, i)) in boxes.iter().enumerate() {
        for &(lo, _, lower, upper, j) in &boxes[p + 1..] {
            if lo >= hi {
                break;
            }
            if poll_cancelled(cancelled, counter) {
                return Err("cancelled".into());
            }
            if steps == 0 {
                *budget = 0;
                return Ok((pairs, true));
            }
            steps -= 1;
            if upper <= bottom || top <= lower {
                continue;
            }
            if *budget == 0 {
                return Ok((pairs, true));
            }
            *budget -= 1;
            if triangles_overlap_area(tris[i].1, tris[j].1) {
                pairs.record(tris[i].0, tris[j].0);
            }
        }
    }
    Ok((pairs, false))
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
        if !det.is_finite() || det == 0.0 {
            push_finding(
                findings,
                Finding::new(
                    Status::Error,
                    "geometry.singular",
                    &object,
                    "Вырожденная матрица. Проверьте оси и масштаб.",
                    "Singular matrix. Check axes and scale.",
                ),
            );
        } else if det < 0.0 {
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
    let mut remaining = crate::gltf::MAX_POSITIONS_PROCESSED;
    let mut incomplete = false;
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
                if (verts as usize) > remaining || !node.world.iter().all(|v| v.is_finite()) {
                    incomplete = true;
                } else if verts > 0 {
                    remaining -= verts as usize;
                    for prim in &asset.meshes[mi].primitives {
                        if poll_cancelled(cancelled, counter) {
                            return Err("cancelled".into());
                        }
                        for p in &prim.positions {
                            if poll_cancelled(cancelled, counter) {
                                return Err("cancelled".into());
                            }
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
                                } else {
                                    incomplete = true;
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

    if incomplete {
        push_finding(
            findings,
            Finding::new(
                Status::Skipped,
                "geometry.bounds_limit",
                "scene",
                "Не все координаты удалось преобразовать. Проверьте матрицы и число экземпляров.",
                "Could not transform all positions. Check matrices and instance count.",
            ),
        );
        return Ok(());
    }
    if bounds.is_none() && asset.nodes.is_empty() {
        // Запасной вариант: локальные габариты уникальных сеток.
        for mesh in &asset.meshes {
            for prim in &mesh.primitives {
                for p in &prim.positions {
                    if poll_cancelled(cancelled, counter) {
                        return Err("cancelled".into());
                    }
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

fn check_materials(
    asset: &Asset,
    metrics: &mut Metrics,
    findings: &mut Vec<Finding>,
    cancelled: &dyn Fn() -> bool,
) -> Result<(), String> {
    let mut texture_referenced = vec![false; asset.textures.len()];
    for (ti, tex) in asset.textures.iter().enumerate() {
        if cancelled() {
            return Err("cancelled".into());
        }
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
        if cancelled() {
            return Err("cancelled".into());
        }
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
        if mat.color[3].is_finite() && !(0.0..=1.0).contains(&mat.color[3]) {
            push_finding(
                findings,
                Finding::new(
                    Status::Error,
                    "material.alpha_range",
                    &object,
                    "Коэффициент альфа вне 0–1. Проверьте прозрачность материала.",
                    "Alpha factor outside 0–1. Check material opacity.",
                )
                .with_value(mat.color[3], "alpha"),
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

    // Память карт: каждая уникальная карта один раз,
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
                    Status::Skipped,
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

    let mut overrides: HashMap<(usize, usize), BTreeSet<usize>> = HashMap::new();
    for (ni, node) in asset.nodes.iter().enumerate() {
        if cancelled() {
            return Err("cancelled".into());
        }
        for (slot, &id) in node.materials.iter().enumerate() {
            if validate_id(id, &format!("node[{ni}].materials[{slot}]"), findings) {
                material_referenced[id] = true;
                if let Some(mi) = node.mesh
                    && let Some(mesh) = asset.meshes.get(mi)
                {
                    // FBX хранит слоты на экземпляре, в том числе несколько на один примитив.
                    let slot = if mesh.primitives.len() == node.materials.len() { slot } else { usize::MAX };
                    overrides.entry((mi, slot)).or_default().insert(id);
                }
            }
        }
    }
    for lod in asset.lods.iter().filter(|l| l.materials) {
        for &i in lod.levels.iter().skip(1) {
            if let Some(v) = material_referenced.get_mut(i) {
                *v = true;
            }
        }
    }
    let mut budget = 4_000_000usize;
    'meshes: for (mi, mesh) in asset.meshes.iter().enumerate() {
        for (pi, prim) in mesh.primitives.iter().enumerate() {
            if cancelled() {
                return Err("cancelled".into());
            }
            let object = format!("mesh[{mi}].primitive[{pi}]");
            let mut used_here = BTreeSet::new();
            for (index, id) in prim
                .material
                .into_iter()
                .chain(prim.face_materials.iter().flatten().copied())
                .chain(overrides.get(&(mi, pi)).into_iter().flatten().copied())
                .chain(overrides.get(&(mi, usize::MAX)).into_iter().flatten().copied())
                .enumerate()
            {
                if index % 4096 == 0 && cancelled() {
                    return Err("cancelled".into());
                }
                if budget == 0 {
                    break 'meshes;
                }
                budget -= 1;
                if used_here.insert(id) && validate_id(id, &object, findings) {
                    material_referenced[id] = true;
                }
            }
            for id in used_here {
                let Some(material) = asset.materials.get(id) else { continue };
                for map in &material.maps {
                    if budget == 0 {
                        break 'meshes;
                    }
                    budget -= 1;
                    if budget.is_multiple_of(4096) && cancelled() {
                        return Err("cancelled".into());
                    }
                    if prim.uvs.get(map.uv).is_none_or(|uv| uv.is_empty() || uv.len() != prim.attribute_count()) {
                        metrics.missing_uv += 1;
                        push_finding(
                            findings,
                            Finding::new(
                                if prim.incomplete { Status::Skipped } else { Status::Error },
                                "material.uv_missing",
                                &object,
                                format!("Для material[{id}] нет полного набора UV {}. Сверьте привязку карты.", map.uv),
                                format!("No complete UV set {} for material[{id}]. Check the map binding.", map.uv),
                            )
                            .with_value(map.uv, "uv_set"),
                        );
                    }
                    if map.usage.eq_ignore_ascii_case("normal") && prim.tangents.is_empty() && !prim.incomplete {
                        push_finding(
                            findings,
                            Finding::new(
                                Status::Warning,
                                "surface.tangents_missing",
                                &object,
                                "У материала с картой нормалей нет касательных. Проверьте их построение при импорте.",
                                "Normal map without tangents. Check how tangents are generated during import.",
                            )
                            .with_value(id, "material"),
                        );
                    }
                }
            }
        }
    }
    if budget == 0 {
        push_finding(
            findings,
            Finding::new(
                Status::Skipped,
                "material.limit",
                "scene",
                "Достигнут предел проверки привязок. Разделите модель и повторите.",
                "Material binding budget reached. Split this model and retry.",
            ),
        );
        return Ok(());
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
    Ok(())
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
    fn overlap_spans_complete_projection_and_honours_global_budget() {
        let mut tris = vec![[[0., 0.], [200., 0.], [200., 2.]], [[198., 0.1], [199., 0.1], [198., 1.]]];
        for i in 0..5000 {
            let x = i as f64 / 100.;
            tris.push([[x, 2.], [x + 0.001, 2.], [x, 3.]]);
        }
        let tris: Vec<_> = (0..).zip(tris).collect();
        let count = |tris: &[_], left: &mut usize| {
            let (pairs, skipped) = count_uv_overlaps(tris, left, no_cancel(), &mut 0).unwrap();
            (pairs.total, skipped)
        };
        let mut left = 1000;
        assert_eq!(count(&tris, &mut left), (1, false));
        let mut left = 3;
        assert_eq!(count(&[tris[0]; 3], &mut left), (3, false));
        assert_eq!(left, 0);
        assert_eq!(count(&[tris[0]; 4], &mut 3), (3, true));
        assert!(count_uv_overlaps(&tris, &mut 100, &|| true, &mut 0).is_err());
    }

    #[test]
    fn bad_slot_face_counts_and_one_inverted_normal() {
        let mut model = square_asset(vec![[0., 0.], [1., 0.], [1., 1.], [0., 1.]], &[]);
        let p = &mut model.meshes[0].primitives[0];
        p.uvs.insert(0, vec![]);
        p.normals[1][2] = -1.;
        p.face_materials = vec![Some(0)];
        model
            .materials
            .push(Material { maps: vec![Map { usage: "normal".into(), ..Default::default() }], ..Default::default() });
        model.textures.push(Texture { damaged: true, ..Default::default() });
        let r = check(&model, no_cancel()).unwrap();
        for code in [
            "texture.damaged",
            "material.face_count",
            "material.uv_missing",
            "surface.tangents_missing",
            "surface.normals_inverted",
        ] {
            assert!(has(&r, code), "{code}");
        }
        assert_eq!((r.metrics.uv_sets, r.metrics.missing_uv), (1, 1));
        assert!(!has(&r, "surface.uv_length"));
        model.textures[0] = Texture { width: 4, height: 8, channels: 3, ..Default::default() };
        let r = check(&model, no_cancel()).unwrap();
        assert!(!has(&r, "texture.damaged"));
        assert!(has(&r, "material.uv_missing"));
        assert_eq!(r.metrics.texture_memory, 128);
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
