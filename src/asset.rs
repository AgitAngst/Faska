//! Общие данные читателей. Индексы относятся к исходным массивам; недоступные
//! части описываются отдельно, поэтому пропуск не меняет адреса остальных объектов.

use std::sync::Arc;

pub type Matrix = [f64; 16];
pub const IDENTITY: Matrix = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.];
pub const MAX_FINDINGS: usize = 4096;
pub const MAX_VERTICES: usize = 4_000_000;
pub const MAX_INDICES: usize = 12_000_000;
pub const MAX_NODES: usize = 200_000;
pub const MAX_TEXTURE_BYTES: usize = 128 * 1024 * 1024;

#[derive(Debug, Default, Clone)]
pub struct Asset {
    pub format: String,
    pub nodes: Vec<Node>,
    pub meshes: Vec<Mesh>,
    pub materials: Vec<Material>,
    pub textures: Vec<Texture>,
    pub skins: Vec<Skin>,
    pub clips: Vec<Clip>,
    /// Локальные значения glTF до выборки каналов и веса морфов по умолчанию.
    pub locals: Vec<Local>,
    pub mesh_weights: Vec<Vec<f64>>,
    pub lods: Vec<Lod>,
    pub findings: Vec<Finding>,
}

#[derive(Clone, Debug)]
pub struct Local {
    pub matrix: Matrix,
    pub translation: [f64; 3],
    pub rotation: [f64; 4],
    pub scale: [f64; 3],
    pub weights: Vec<f64>,
}

impl Default for Local {
    fn default() -> Self {
        Self { matrix: IDENTITY, translation: [0.; 3], rotation: [0., 0., 0., 1.], scale: [1.; 3], weights: Vec::new() }
    }
}

impl Asset {
    pub(crate) fn lod_label(&self, id: usize) -> Option<(String, usize)> {
        let node = self.nodes.get(id)?;
        let suffix = |name: &str| {
            let at = name.to_ascii_uppercase().rfind("LOD")?;
            let digits = &name[at + 3..];
            if digits.is_empty() || digits.len() > 3 || !digits.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let base = name[..at].trim_end_matches(['_', '-', ' ', '.']);
            if base.is_empty() {
                return None;
            }
            Some((base.to_string(), digits.parse::<usize>().ok()?))
        };
        suffix(&node.name).or_else(|| suffix(&self.meshes.get(node.mesh?)?.name))
    }

    /// Имена дают подсказку, но не подменяют явную связь узлов или материалов.
    pub(crate) fn infer_lods(&mut self) {
        use std::collections::{BTreeMap, HashSet};
        let explicit: HashSet<_> =
            self.lods.iter().filter(|l| !l.materials).flat_map(|l| l.levels.iter().copied()).collect();
        let mut by_name = BTreeMap::<String, Vec<(usize, usize)>>::new();
        for id in 0..self.nodes.len() {
            if !explicit.contains(&id)
                && let Some((name, n)) = self.lod_label(id)
            {
                by_name.entry(name).or_default().push((n, id));
            }
        }
        for (name, mut levels) in by_name {
            levels.sort_unstable();
            if levels.first().map(|p| p.0) == levels.last().map(|p| p.0) {
                continue;
            }
            self.lods.push(Lod {
                name,
                levels: levels.into_iter().map(|p| p.1).collect(),
                materials: false,
                inferred: true,
            });
        }
    }
}

#[derive(Debug, Clone)]
pub struct Node {
    pub name: String,
    pub parent: Option<usize>,
    pub mesh: Option<usize>,
    pub skin: Option<usize>,
    /// Мировая матрица по столбцам, включая преобразования родителей.
    pub world: Matrix,
    pub active: bool,
    /// Переопределения материалов экземпляра FBX.
    pub materials: Vec<usize>,
}

impl Default for Node {
    fn default() -> Self {
        Self {
            name: String::new(),
            parent: None,
            mesh: None,
            skin: None,
            world: IDENTITY,
            active: true,
            materials: Vec::new(),
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct Mesh {
    pub name: String,
    pub primitives: Vec<Primitive>,
}

#[derive(Debug, Clone, Copy, Default, Eq, PartialEq)]
pub enum Mode {
    Points,
    Lines,
    LineLoop,
    LineStrip,
    #[default]
    Triangles,
    TriangleStrip,
    TriangleFan,
    Polygons,
}

#[derive(Debug, Default, Clone)]
pub struct Primitive {
    pub mode: Mode,
    pub positions: Vec<[f64; 3]>,
    /// Номер позиции для каждого угла. Пусто — последовательность без индексов.
    pub indices: Vec<usize>,
    /// Длины многоугольников в исходном порядке обхода.
    pub face_sizes: Vec<usize>,
    /// При независимых индексах атрибуты ниже адресуются номером угла.
    pub per_corner: bool,
    pub normals: Vec<[f64; 3]>,
    pub tangents: Vec<[f64; 4]>,
    pub uvs: Vec<Vec<[f64; 2]>>,
    pub colors: Vec<[f64; 4]>,
    pub influences: Vec<Vec<Influence>>,
    pub morphs: Vec<Morph>,
    pub material: Option<usize>,
    pub face_materials: Vec<Option<usize>>,
    /// Исходный номер угла FBX после разбиения на примитивы по типу грани.
    pub source_corners: Vec<usize>,
    /// Читатель не получил все координаты (например, сжатие без замены).
    pub incomplete: bool,
}

impl Primitive {
    pub fn corner_count(&self) -> usize {
        if self.indices.is_empty() { self.positions.len() } else { self.indices.len() }
    }

    pub fn position_index(&self, corner: usize) -> Option<usize> {
        let n = if self.indices.is_empty() { corner } else { *self.indices.get(corner)? };
        (n < self.positions.len()).then_some(n)
    }

    pub fn attribute_count(&self) -> usize {
        if self.per_corner { self.corner_count() } else { self.positions.len() }
    }

    pub fn face_count(&self) -> usize {
        let n = self.corner_count();
        match self.mode {
            Mode::Triangles => n / 3,
            Mode::TriangleFan | Mode::TriangleStrip => n.saturating_sub(2),
            Mode::Polygons => self.face_sizes.len(),
            _ => 0,
        }
    }

    pub fn triangle_count(&self) -> usize {
        if self.mode != Mode::Polygons {
            return self.face_count();
        }
        let mut left = self.corner_count();
        let mut count = 0;
        for &requested in &self.face_sizes {
            let size = requested.min(left);
            count += size.saturating_sub(2);
            left -= size;
            if left == 0 {
                break;
            }
        }
        count
    }

    /// Номер исходной грани и три **угловых** индекса. Общий для аудита
    /// и диагностического отображения порядок триангуляции многоугольников.
    pub fn triangles(&self) -> impl Iterator<Item = (usize, [usize; 3])> + '_ {
        let mut face = 0;
        let mut start = 0;
        let mut offset = 1;
        let n = self.corner_count();
        std::iter::from_fn(move || {
            let index = face;
            let tri = match self.mode {
                Mode::Triangles if face < n / 3 => [3 * face, 3 * face + 1, 3 * face + 2],
                Mode::TriangleFan if face + 2 < n => [0, face + 1, face + 2],
                Mode::TriangleStrip if face + 2 < n => {
                    if face.is_multiple_of(2) {
                        [face, face + 1, face + 2]
                    } else {
                        [face + 1, face, face + 2]
                    }
                }
                Mode::Polygons => {
                    while start < n {
                        let size = (*self.face_sizes.get(face)?).min(n - start);
                        if offset + 1 < size {
                            let t = [start, start + offset, start + offset + 1];
                            offset += 1;
                            return Some((face, t));
                        }
                        start += size;
                        face += 1;
                        offset = 1;
                    }
                    return None;
                }
                _ => return None,
            };
            face += 1;
            Some((index, tri))
        })
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct Influence {
    /// Местный индекс в Skin::joints; вес сохранён до нормализации.
    pub joint: usize,
    pub weight: f64,
}

#[derive(Debug, Default, Clone)]
pub struct Morph {
    pub name: String,
    pub positions: Vec<[f64; 3]>,
    pub normals: Vec<[f64; 3]>,
    pub tangents: Vec<[f64; 3]>,
}

#[derive(Debug, Default, Clone)]
pub struct Skin {
    pub name: String,
    pub joints: Vec<usize>,
    pub inverse_bind: Vec<Matrix>,
    pub root: Option<usize>,
}

#[derive(Debug, Clone, Copy, Default, Eq, PartialEq)]
pub enum Alpha {
    #[default]
    Opaque,
    Mask,
    Blend,
}

#[derive(Debug, Clone)]
pub struct Material {
    pub name: String,
    pub alpha: Alpha,
    pub cutoff: f64,
    pub color: [f64; 4],
    pub double_sided: bool,
    pub maps: Vec<Map>,
}

impl Default for Material {
    fn default() -> Self {
        Self {
            name: String::new(),
            alpha: Alpha::Opaque,
            cutoff: 0.5,
            color: [1.; 4],
            double_sided: false,
            maps: Vec::new(),
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct Map {
    /// baseColor, opacity, normal, metallicRoughness, emissive, occlusion и др.
    pub usage: String,
    pub texture: usize,
    pub uv: usize,
    pub channels: String,
    pub transform: Option<UvTransform>,
}

#[derive(Debug, Clone, Copy)]
pub struct UvTransform {
    pub offset: [f64; 2],
    pub scale: [f64; 2],
    pub rotation: f64,
}

#[derive(Debug, Default, Clone)]
pub struct Texture {
    pub name: String,
    /// Одинаковый для повторных ссылок на одну карту. Полные пути сюда не попадают.
    pub key: String,
    pub width: u32,
    pub height: u32,
    /// 0 — формат не сообщает число каналов.
    pub channels: u8,
    /// Адресация по S/T и фильтр увеличения glTF, ноль — повтор и линейная фильтрация.
    pub wrap: [u32; 2],
    pub nearest: bool,
    pub bytes: u64,
    pub data: Arc<[u8]>,
    pub missing: bool,
    pub damaged: bool,
}

#[derive(Debug, Default, Clone)]
pub struct Clip {
    pub name: String,
    pub start: f64,
    pub end: f64,
    pub channels: Vec<Channel>,
}

#[derive(Debug, Default, Clone)]
pub struct Channel {
    pub node: Option<usize>,
    /// translation, rotation (кватернион xyzw), scale, weights или канал FBX.
    pub path: String,
    pub interpolation: String,
    pub times: Vec<f64>,
    /// Плоский ряд: число компонентов на ключ. Для CUBICSPLINE — три ряда
    /// (входящая касательная, значение, исходящая касательная) на один ключ.
    pub components: usize,
    pub values: Vec<f64>,
}

#[derive(Debug, Default, Clone)]
pub struct Lod {
    pub name: String,
    /// Индексы узлов либо материалов от высшей до низшей детализации.
    pub levels: Vec<usize>,
    pub materials: bool,
    pub inferred: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Passed,
    Warning,
    Error,
    NotApplicable,
    Skipped,
}

impl Status {
    pub fn id(self) -> &'static str {
        match self {
            Self::Passed => "passed",
            Self::Warning => "warning",
            Self::Error => "error",
            Self::NotApplicable => "not_applicable",
            Self::Skipped => "skipped",
        }
    }
}

/// Вид адреса. Точное правило и единица измерения остаются в строке отчёта.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Face,
    Edge,
    Duplicate,
    Overlap,
}

/// Номер до отбрасывания непригодных треугольников. Второе число — начало
/// ребра в обходе (0..3), номер второго треугольника в паре либо ноль.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Example {
    pub triangle: u32,
    pub other: u32,
}

pub const MAX_EXAMPLES: usize = 64;

#[derive(Debug, PartialEq, Eq)]
pub struct Places {
    pub mesh: usize,
    pub primitive: usize,
    pub set: Option<usize>,
    pub target: Target,
    pub total: u64,
    pub examples: Box<[Example]>,
}

#[derive(Debug, Clone)]
pub struct Finding {
    pub status: Status,
    pub code: String,
    pub object: String,
    pub value: String,
    pub unit: String,
    /// Текст с причиной и рекомендацией. Язык выбирается при выводе.
    pub ru: String,
    pub en: String,
    /// Только в памяти проверенной версии, вне схемы JSON и текста копии.
    pub places: Option<Arc<Places>>,
}

impl Finding {
    pub fn new(
        status: Status,
        code: impl Into<String>,
        object: impl Into<String>,
        ru: impl Into<String>,
        en: impl Into<String>,
    ) -> Self {
        Self {
            status,
            code: code.into(),
            object: object.into(),
            value: String::new(),
            unit: String::new(),
            ru: ru.into(),
            en: en.into(),
            places: None,
        }
    }

    pub fn with_value(mut self, value: impl ToString, unit: impl Into<String>) -> Self {
        self.value = value.to_string();
        self.unit = unit.into();
        self
    }
}

/// Отчёт отделён от больших буферов. После проверки для переоценки лимитов
/// достаточно этих значений и исходных строк без повторного чтения модели.
#[derive(Debug, Default, Clone)]
pub struct Metrics {
    pub nodes: u64,
    pub instances: u64,
    pub meshes: u64,
    pub primitives: u64,
    pub vertices: u64,
    pub faces: u64,
    pub triangles: u64,
    pub instance_vertices: u64,
    pub instance_triangles: u64,
    pub estimated: bool,
    pub bounds: Option<[[f64; 3]; 2]>,
    pub materials: u64,
    pub textures: u64,
    pub map_bindings: u64,
    pub texture_bytes: u64,
    pub texture_memory: u64,
    pub max_texture_size: u64,
    pub bones: u64,
    pub max_influences: u64,
    pub morphs: u64,
    pub clips: u64,
    pub lod_groups: u64,
    pub lod_chains: u64,
    pub uv_sets: u64,
    pub missing_uv: u64,
    pub unwrapped_missing: u64,
    pub uv_outside: u64,
    pub uv_overlaps: u64,
    pub uv_mirrored: u64,
}

#[derive(Debug, Default, Clone)]
pub struct Report {
    pub metrics: Metrics,
    pub findings: Vec<Finding>,
    pub levels: Vec<LevelCost>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LevelCost {
    pub group: usize,
    pub level: usize,
    pub target: usize,
    pub inferred: bool,
    pub material_only: bool,
    pub triangles: Option<u64>,
    pub materials: u64,
    pub delta: Option<i64>,
}

pub fn push_finding(items: &mut Vec<Finding>, item: Finding) {
    match items.len() {
        MAX_FINDINGS => items.push(Finding::new(
            Status::Skipped,
            "report.limit",
            "report",
            "Достигнут предел строк отчёта. Разделите модель и повторите проверку.",
            "Report row limit reached. Split the model and check the parts separately.",
        )),
        n if n < MAX_FINDINGS => items.push(item),
        _ => {}
    }
}
