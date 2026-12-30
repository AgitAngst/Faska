//! Проверка стабильной версии. Проигрыватель и рендер продолжают работать
//! независимо от разбора. Результат не удерживает ни снимок, ни сетки.

use crate::asset::{Asset, Finding, Report, Status};
use crate::compare::Pair;
use crate::resources::Snapshot;
use std::io::ErrorKind;
use std::path::Path;
use std::sync::Arc;

pub mod display;
pub mod folder;
mod profile;
mod report;
mod service;
pub use profile::{Limit, Policy, Profile, ProfileError};
pub use report::{Evaluation, export, selected_text};
pub use service::Service;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    Missing,
    Access,
    Invalid,
    Unsupported,
    Display,
}

impl From<ErrorKind> for Failure {
    fn from(kind: ErrorKind) -> Self {
        match kind {
            ErrorKind::NotFound => Self::Missing,
            ErrorKind::InvalidData | ErrorKind::UnexpectedEof | ErrorKind::InvalidInput => Self::Invalid,
            ErrorKind::Unsupported => Self::Unsupported,
            _ => Self::Access,
        }
    }
}

impl Failure {
    fn finding(self) -> Finding {
        let (code, ru, en) = match self {
            Self::Missing => (
                "load.missing",
                "Модель или зависимость отсутствует. Верните файл и повторите открытие.",
                "Model or dependency missing. Restore the file and open again.",
            ),
            Self::Access => (
                "load.access",
                "Нет доступа к файлу. Проверьте права и локальные ссылки.",
                "Cannot read file. Check permissions and local references.",
            ),
            Self::Invalid => (
                "load.invalid",
                "Повреждение или превышение пределов чтения. Проверьте экспорт и размер.",
                "Damaged data or read limit exceeded. Check export and size.",
            ),
            Self::Unsupported => (
                "load.unsupported",
                "Нет подходящего читателя F3D. Проверьте установку и формат.",
                "No suitable F3D reader. Check installation and format.",
            ),
            Self::Display => (
                "load.display",
                "Не удалось показать сцену. Проверьте экспорт и повторите открытие.",
                "Scene could not be displayed. Check export and reopen.",
            ),
        };
        Finding::new(Status::Error, code, "file", ru, en)
    }
}

#[derive(Debug, Clone)]
pub struct Source {
    pub version: u64,
    pub file: String,
    pub rejected: Option<Failure>,
    pub snapshot: Option<Snapshot>,
}

impl Source {
    pub fn new(version: u64, path: &Path, rejected: Option<Failure>, snapshot: Option<Snapshot>) -> Self {
        Self { version, file: file_name(path), rejected, snapshot }
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .take(255)
        .collect()
}

#[derive(Debug, Clone, Default)]
pub struct Review {
    pub version: u64,
    pub file: String,
    pub format: String,
    pub rejected: bool,
    pub available: bool,
    pub report: Report,
}

enum Reader {
    Gltf,
    Mesh,
    Fbx,
}

fn reader(path: &Path) -> Option<Reader> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "glb" | "gltf" => Some(Reader::Gltf),
        "obj" | "stl" | "ply" => Some(Reader::Mesh),
        "fbx" => Some(Reader::Fbx),
        _ => None,
    }
}

/// Для остальных форматов F3D работает с путём оригинала. Не читаем этот
/// путь из фоновой проверки: у него нет зафиксированной версии.
pub fn read(snapshot: &Snapshot, cancelled: &dyn Fn() -> bool) -> Result<Asset, Failure> {
    let path = snapshot.path();
    let result = match reader(path).ok_or(Failure::Unsupported)? {
        Reader::Gltf => crate::game_gltf::read(path, cancelled),
        Reader::Mesh => crate::meshes::read(path, cancelled),
        Reader::Fbx => crate::fbx::read(path, cancelled),
    };
    result.map_err(|_| Failure::Invalid)
}

pub fn analyze(input: &Source, cancelled: &dyn Fn() -> bool) -> Option<Review> {
    if cancelled() {
        return None;
    }
    let mut result = Review {
        version: input.version,
        file: input.file.clone(),
        rejected: input.rejected.is_some(),
        ..Default::default()
    };
    let mut issues = Vec::new();
    if let Some(error) = input.rejected {
        issues.push(error.finding());
        issues.push(Finding::new(
            Status::Skipped,
            "load.rejected",
            "file",
            "Неудачная попытка открытия. Доступные данные проверены отдельно от показанной версии.",
            "Failed load attempt. Available data checked separately from the displayed version.",
        ));
    }
    match input.snapshot.as_ref().map(|s| read(s, cancelled)) {
        Some(Ok(asset)) => {
            result.format = asset.format.clone();
            result.report = crate::audit::check(&asset, cancelled).ok()?;
            result.available = true;
        }
        Some(Err(Failure::Unsupported)) => issues.push(Finding::new(
            Status::Skipped,
            "reader.unsupported",
            "file",
            "Для проверки нужны GLB, glTF 2, OBJ, STL, PLY или FBX.",
            "Source checks support GLB, glTF 2, OBJ, STL, PLY and FBX.",
        )),
        _ => {
            if input.rejected.is_none() {
                issues.push(Failure::Invalid.finding());
            }
            issues.push(Finding::new(
                Status::Skipped,
                "reader.failed",
                "file",
                "Нет читаемой копии этой версии. Проверьте формат и пределы, повторите открытие.",
                "No readable copy of this version. Check format and limits, then reopen.",
            ));
        }
    }
    result.report.findings.splice(..0, issues);
    (!cancelled()).then_some(result)
}

pub type Inputs = Pair<Option<Source>>;
pub type Results = Pair<Option<Arc<Review>>>;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resources::{prepare, prepare_for_view};
    use std::fs;
    use std::time::Duration;

    #[test]
    fn only_last_attempt_survives_a_b_a_and_original_can_disappear() {
        let dir = std::env::temp_dir().join(format!("faska-review-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let a = dir.join("a.obj");
        let b = dir.join("b.obj");
        let original = "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n";
        fs::write(&a, original).unwrap();
        fs::write(&b, format!("mtllib gone.mtl\n{original}")).unwrap();
        let first = Source::new(1, &a, None, Some(prepare(&a).unwrap()));
        let partial = prepare_for_view(&b, || false).unwrap_err().partial;
        assert!(partial.is_some());
        let second = Source::new(2, &b, Some(Failure::Missing), partial);
        fs::write(&a, format!("{original}v 0 0 1\nf 1 3 4\n")).unwrap();
        let last = Source::new(3, &a, None, Some(prepare(&a).unwrap()));
        fs::remove_dir_all(dir).unwrap();
        assert!(analyze(&first, &|| true).is_none());
        let service = Service::start().unwrap();
        service.submit(Pair(Some(first), None));
        service.submit(Pair(Some(second.clone()), None));
        service.cancel();
        service.submit(Pair(Some(last), Some(second)));
        let results = service.wait_result(Duration::from_secs(15));
        let a = results.0.as_ref().unwrap();
        let b = results.1.as_ref().unwrap();
        assert_eq!((a.version, a.report.metrics.triangles, a.rejected), (3, 2, false));
        assert_eq!((b.version, b.report.metrics.triangles, b.rejected), (2, 1, true));
        assert_eq!(b.file, "b.obj");
        assert!(b.report.findings.iter().any(|f| f.code == "load.missing"));
        let missing =
            analyze(&Source::new(4, Path::new("missing.obj"), Some(Failure::Missing), None), &|| false).unwrap();
        assert!(!missing.available);
        assert!(missing.report.findings.iter().any(|f| f.status == Status::Skipped));
    }
}
