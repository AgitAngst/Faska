//! Снимок готовых строк. Язык фиксируется до открытия системного диалога.
use super::{Counts, Model, Outcome, Profile, Run};
use serde_json::{Value, json};
use std::sync::Arc;

pub struct Export {
    models: Arc<Vec<Model>>,
    counts: Counts,
    profile: Profile,
    fallback: bool,
    ru: bool,
}

impl Run {
    pub fn export(&self, ru: bool) -> Option<Export> {
        self.pending.is_none().then(|| Export {
            models: self.models.clone(),
            counts: self.counts,
            profile: self.profile,
            fallback: self.fallback,
            ru,
        })
    }
}

impl Export {
    pub fn json(self) -> Vec<u8> {
        let c = self.counts;
        let total = self.models.len();
        let rows = self
            .models
            .iter()
            .map(|m| json!({"file": m.name(), "result": m.result.as_ref().map(|row| result(row, self.ru))}))
            .collect::<Vec<_>>();
        let document = json!({
            "schema": "faska.folder-review", "version": 1,
            "language": if self.ru { "ru" } else { "en" },
            "profile": self.profile.json(), "profileFallback": self.fallback,
            "state": if c.processed == total { "completed" } else { "cancelled" },
            "counts": {
                "total": total, "processed": c.processed, "unprocessed": total - c.processed,
                "passed": c.passed, "withErrors": c.errors, "withWarnings": c.warnings, "withSkipped": c.skipped,
            },
            "models": rows
        });
        serde_json::to_vec_pretty(&document).expect("JSON value")
    }
}

fn result(row: &Outcome, ru: bool) -> Value {
    json!({
        "status": row.status.id(), "complete": row.complete(),
        "errors": row.errors, "warnings": row.warnings, "skipped": row.skipped,
        "metrics": row.metrics.map(|m| json!({
            "instanceTriangles": m.instance_triangles, "estimatedTriangles": m.estimated,
            "textureRgba8Bytes": m.texture_memory,
        })),
        "issue": row.issue.as_ref().map(|i| json!({"code": i.code, "reason": i.reason(ru)})),
    })
}
