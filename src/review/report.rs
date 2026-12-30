//! Лимиты, фильтрация, копирование и JSON используют одни строки. Оценка
//! выполняется по сохранённым метрикам, без повторной загрузки геометрии.
use super::{Limit, Policy, Profile, Results, Review, display};
use crate::asset::{Finding, Metrics, Status};
use crate::compare::Side;
use serde_json::{Value, json};

#[derive(Debug, Default)]
pub struct Evaluation {
    pub rows: Vec<Finding>,
    pub errors: usize,
    pub warnings: usize,
    pub skipped: usize,
}

impl Evaluation {
    pub fn new(review: &Review, profile: &Profile) -> Self {
        let mut rows = Vec::new();
        let m = &review.report.metrics;
        let incomplete =
            review.report.findings.iter().any(|f| f.status == Status::Skipped && f.code != "load.rejected");
        let missing_texture = review.report.findings.iter().any(|f| {
            matches!(f.code.as_str(), "texture.missing" | "texture.damaged" | "material.texture_out_of_range")
        });
        for limit in Limit::ALL {
            let Some(bound) = profile.limits[limit as usize] else { continue };
            let value = limit.display_value(m);
            let code = format!("budget.{}", limit.key());
            let unknown =
                incomplete || !review.available || (missing_texture && matches!(limit, Limit::Memory | Limit::Size));
            let missing = match limit {
                Limit::Bones | Limit::Influences => m.bones == 0 && m.max_influences == 0,
                Limit::Size | Limit::Memory => m.textures == 0,
                _ => false,
            };
            let (status, ru, en) = if limit.exceeded(m, bound) {
                (Status::Warning, "Превышен лимит. Проверьте затраты.", "Over budget. Review resource usage.")
            } else if unknown {
                (
                    Status::Skipped,
                    "Неполные данные. Повторите после исправления.",
                    "Incomplete data. Fix the source and retry.",
                )
            } else if missing {
                (Status::NotApplicable, "Таких данных нет.", "No such data.")
            } else {
                (Status::Passed, "В пределах лимита.", "Within budget.")
            };
            let unit = limit.unit();
            let item = Finding::new(
                status,
                code,
                "scene",
                format!("Локальный · {} ≤ {}. {ru}", limit.label(true), display::number(&bound.to_string(), true)),
                format!("Local · {} ≤ {}. {en}", limit.label(false), display::number(&bound.to_string(), false)),
            );
            rows.push(if review.available { item.with_value(value, unit) } else { item });
        }
        for policy in Policy::ALL {
            if !profile.policies[policy as usize] {
                continue;
            }
            let violations = policy.violations(m);
            let (status, ru, en) = if !review.available || incomplete && violations == 0 {
                (Status::Skipped, "Данных недостаточно.", "Not enough data.")
            } else if policy != Policy::Lod && m.faces == 0 {
                (Status::NotApplicable, "У модели нет граней.", "No faces in this model.")
            } else if violations != 0 {
                (Status::Warning, "Проверьте экспорт для этого профиля.", "Review the export for this profile.")
            } else if !matches!(policy, Policy::Lod | Policy::Uv) && m.uv_sets == 0 {
                (Status::NotApplicable, "Нет UV.", "No UV sets.")
            } else {
                (Status::Passed, "Требование выполнено.", "Requirement met.")
            };
            let item = Finding::new(
                status,
                format!("budget.{}", policy.key()),
                "scene",
                format!("Локальный · {}. {ru}", policy.label(true)),
                format!("Local · {}. {en}", policy.label(false)),
            );
            rows.push(if review.available { item.with_value(violations, "violations") } else { item });
        }
        for source in &review.report.findings {
            let mut f = source.clone();
            let rule = match f.code.as_str() {
                "surface.uv_outside" => Some(Policy::UnitSquare),
                "surface.uv_mirrored" => Some(Policy::NoMirror),
                "surface.uv_overlap" => Some(Policy::NoOverlap),
                "surface.no_uv" => Some(Policy::Uv),
                _ => None,
            };
            if rule.is_some_and(|r| profile.policies[r as usize])
                && matches!(f.status, Status::NotApplicable | Status::Passed)
            {
                f.status = Status::Warning;
            }
            rows.push(f);
        }
        rows.sort_by_key(|f| match f.status {
            Status::Error => 0,
            Status::Warning => 1,
            Status::Skipped => 2,
            Status::Passed => 3,
            Status::NotApplicable => 4,
        });
        let count = |kind| rows.iter().filter(|v| v.status == kind).count();
        Self { errors: count(Status::Error), warnings: count(Status::Warning), skipped: count(Status::Skipped), rows }
    }
    pub fn status(&self) -> Status {
        if self.errors != 0 {
            Status::Error
        } else if self.warnings != 0 {
            Status::Warning
        } else if self.skipped != 0 {
            Status::Skipped
        } else {
            Status::Passed
        }
    }
}

/// Сообщения проверок не включают пути или строки ошибок ОС. Дополнительная
/// защита на границе вывода на случай нового читателя со свободным текстом.
pub(super) fn public(s: &str) -> &str {
    if s.contains(['\\', '\0'])
        || s.contains(":/")
        || s.contains("//")
        || s.split_whitespace().any(|token| {
            let token = token.trim_start_matches(['\'', '"', '«', '(', '[', '<']);
            token.starts_with('/') || token.contains("../") || token.contains("~/") || token.matches('/').count() >= 2
        })
    {
        "…"
    } else {
        s
    }
}

pub(super) fn reason(row: &Finding, ru: bool) -> &str {
    public(if ru { &row.ru } else { &row.en })
}

pub fn selected_text<'a>(rows: impl IntoIterator<Item = &'a Finding>, ru: bool) -> String {
    let mut lines = Vec::new();
    for row in rows {
        let fields = [
            row.status.id(),
            public(&row.code),
            public(&row.object),
            public(&row.value),
            public(&row.unit),
            reason(row, ru),
        ];
        lines.push(fields.join("\t").replace(['\n', '\r'], " "));
    }
    lines.join("\r\n")
}

fn metrics(m: &Metrics) -> Value {
    json!({
        "nodes":m.nodes,"instances":m.instances,"meshes":m.meshes,"primitives":m.primitives,
        "vertices":m.vertices,"faces":m.faces,"triangles":m.triangles,"estimatedTriangles":m.estimated,
        "instanceVertices":m.instance_vertices,"instanceTriangles":m.instance_triangles,"worldBounds":m.bounds,
        "materials":m.materials,"textures":m.textures,"mapBindings":m.map_bindings,"textureFileBytes":m.texture_bytes,
        "textureRgba8Bytes":m.texture_memory,"maxTextureSidePx":m.max_texture_size,
        "bones":m.bones,"maxInfluences":m.max_influences,"morphs":m.morphs,"clips":m.clips,
        "lodGroups":m.lod_groups,"explicitGeometryChains":m.lod_chains,"uvSets":m.uv_sets,
        "missingMapUvBindings":m.missing_uv,"primitivesWithoutUv":m.unwrapped_missing,
        "outsideUvFaces":m.uv_outside,"overlappingUvPairs":m.uv_overlaps,"mirroredUvFaces":m.uv_mirrored
    })
}

fn model(result: &Review, profile: &Profile, ru: bool) -> Value {
    let e = Evaluation::new(result, profile);
    let rows = e
        .rows
        .iter()
        .map(|r| {
            json!({
                "status":r.status.id(),"code":public(&r.code),"object":public(&r.object),
                "value":public(&r.value),"unit":public(&r.unit),"reason":reason(r,ru)
            })
        })
        .collect::<Vec<_>>();
    let levels = result
        .report
        .levels
        .iter()
        .map(|l| {
            json!({
                "group":l.group,"level":l.level,"target":l.target,"inferred":l.inferred,"materialOnly":l.material_only,
                "triangles":l.triangles,"materials":l.materials,"deltaTriangles":l.delta
            })
        })
        .collect::<Vec<_>>();
    json!({
        "file":result.file.rsplit(['/', '\\']).next().unwrap_or(""),"version":result.version,
        "source":if result.rejected{"rejected"}else{"displayed"},"format":public(&result.format),
        "status":e.status().id(),"complete":e.skipped==0,"errors":e.errors,"warnings":e.warnings,"skipped":e.skipped,
        "metrics":result.available.then(||metrics(&result.report.metrics)),"levels":levels,"findings":rows
    })
}

pub fn export(results: &Results, profile: &Profile, ru: bool) -> Vec<u8> {
    let mut v = json!({"schema":"faska.game-review","version":1,"language":if ru{"ru"}else{"en"},
        "profile":profile.json(),"models":{}});
    for side in Side::BOTH {
        if let Some(r) = &results[side] {
            v["models"][side.label()] = model(r, profile, ru);
        }
    }
    if let (Some(a), Some(b)) = (&results.0, &results.1)
        && a.available
        && b.available
    {
        let a = metrics(&a.report.metrics);
        let b = metrics(&b.report.metrics);
        let mut change = json!({});
        for (key, first) in a.as_object().unwrap() {
            if let (Some(x), Some(y)) = (first.as_u64(), b[key].as_u64()) {
                change[key] = if y >= x {
                    json!(y - x)
                } else if let Ok(d) = i64::try_from(x - y) {
                    json!(-d)
                } else {
                    json!(format!("-{}", x - y))
                };
            }
        }
        v["deltaBMinusA"] = change;
    }
    serde_json::to_vec_pretty(&v).expect("JSON value")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::asset::{Report, Status::*};
    use crate::compare::Pair;
    use std::sync::Arc;

    fn sample(n: u64) -> Arc<Review> {
        let report = Report {
            metrics: Metrics {
                instance_triangles: n,
                triangles: n,
                faces: n,
                texture_memory: 1_048_577,
                textures: 1,
                ..Default::default()
            },
            ..Default::default()
        };
        Arc::new(Review {
            version: n,
            file: "demo.glb".into(),
            format: "GLB".into(),
            available: true,
            report,
            ..Default::default()
        })
    }
    #[test]
    fn rescoring_both_versions_uses_the_same_limits_without_import() {
        let results = Pair(Some(sample(1000)), Some(sample(1001)));
        let mut profile = Profile::default();
        for limit in ["1000", "1001"] {
            profile.set(Limit::Triangles, limit).unwrap();
            let v: Value = serde_json::from_slice(&export(&results, &profile, true)).unwrap();
            assert_eq!(v["models"]["A"]["warnings"], 0);
            assert_eq!(v["models"]["B"]["warnings"], u64::from(limit == "1000"));
            assert_eq!(v["deltaBMinusA"]["instanceTriangles"], 1);
            assert_eq!(v["profile"]["limits"]["triangles"], limit.parse::<u64>().unwrap());
        }
        profile.set(Limit::Memory, "1").unwrap();
        assert_eq!(Evaluation::new(&sample(0), &profile).warnings, 1);
    }

    #[test]
    fn full_report_hides_paths_even_in_errors_and_independent_of_copy() {
        let mut r = (*sample(1)).clone();
        r.file = r"X:\Examples\Parts\box.glb".into();
        r.report.findings = vec![
            Finding::new(Error, "geometry.invalid", "mesh[0]", "Проверьте индексы.", "Check indices."),
            Finding::new(
                Skipped,
                "texture.unknown",
                r"X:\Examples\map.png",
                "Карта /Examples/dir/image.png",
                "Map ../Examples/dir/image.png",
            ),
            Finding::new(NotApplicable, "skin.none", "scene", "Скелета нет.", "No skeleton."),
        ];
        let mut profile = Profile::default();
        profile.policies[Policy::Uv as usize] = true;
        let e = Evaluation::new(&r, &profile);
        assert_eq!(e.status(), Error);
        assert!(e.skipped > 0);
        let copy = selected_text(e.rows.iter().filter(|s| s.status == Error), true);
        assert!(copy.contains("индексы") && !copy.contains("skin.none") && !copy.contains("Examples"));
        let pair = Pair(Some(Arc::new(r)), None);
        for ru in [true, false] {
            let bytes = export(&pair, &profile, ru);
            assert!(!std::str::from_utf8(&bytes).unwrap().contains("Examples"));
            let doc: Value = serde_json::from_slice(&bytes).unwrap();
            let a = &doc["models"]["A"];
            assert_eq!(a["file"], "box.glb");
            assert_eq!(a["complete"], false);
            assert_eq!(a["status"], "error");
            assert_eq!(a["findings"].as_array().unwrap().len(), 4);
            assert_eq!(a["findings"][0]["reason"], if ru { "Проверьте индексы." } else { "Check indices." });
        }
    }
}
