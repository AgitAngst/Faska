//! Чтение GLB/glTF 2.0 в общие данные проверки игрового ресурса
//! (задачи 2.3, 3.4–3.5 этапа 0.5.0): узлы активной сцены с мировыми
//! матрицами по столбцам, геометрия примитивов (внешние, встроенные и
//! разреженные аксессоры, шаги и смещения — через
//! [`crate::gltf::GltfDocument`]), материалы и карты, скины, морф-цели,
//! анимационные клипы и уровни детализации (`MSFT_lod` явно, группы по
//! именам — отдельно как предположение).
//!
//! Контракт: [`read`] возвращает `Err` только если документ разобрать
//! нельзя целиком (не glTF 2.0, повреждён контейнер/JSON) или чтение
//! отменено. Частичные повреждения не теряют остальные объекты и не
//! сдвигают исходную нумерацию: каждый недоступный слот остаётся на
//! своём месте как пустой/неполный, а причина записывается в
//! [`crate::asset::Asset::findings`] с безопасным адресом объекта
//! (`mesh 2 primitive 0`, `image 1`...) без путей и сырых ошибок
//! библиотек. Недопустимые значения (неконечные координаты, веса до
//! нормализации, индексы материалов/суставов вне диапазона,
//! неверный порядок ключей) сохраняются как есть для последующего
//! аудита; молча исправляются только те величины, без которых нельзя
//! построить матрицу (нулевой кватернион узла, неконечные элементы
//! матрицы), и каждое такое место отмечено находкой.
//!
//! Представление: позиции локальные, `Node::world` — мировая матрица
//! по столбцам (`[12..15]` — перенос), при общем узле DAG — по первому
//! посещению активной сцены, иначе по первой цепочке родителей.
//! Атрибуты примитива параллельны позициям (`per_corner = false`),
//! `indices` — плоский список углов с индексами исходных позиций,
//! `face_sizes` пуст (полигонов в glTF нет), материал один на примитив.
//! Влияния суставов — по парам JOINTS_n/WEIGHTS_n
//! подряд, индекс сустава локальный для скина, вес не нормализуется.
//! Текстуры `Asset::textures` соответствуют массиву `textures` glTF
//! (при его отсутствии — массиву `images`); `key` одинаков у повторных
//! ссылок на одну карту и не содержит каталогов. Внешние карты
//! читаются только обычными файлами из каталога снимка. Для
//! `CUBICSPLINE` значения канала хранятся плоско: три ряда
//! (входящая касательная, значение, исходящая) на ключ.
//!
//! Ограничения: Draco и meshopt не декодируются, доступны только данные
//! из независимого несжатого представления. meshopt передаётся строгому
//! `GltfDocument` только с полным резервным представлением
//! (`load_with_fallback`), при неполной замене — пропуск с находкой;
//! `KHR_texture_basis` и прочие расширения материалов не представлены
//! в общих типах и пропускаются.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64_STANDARD};
use serde_json::{Map, Value};

use crate::asset::{
    Alpha, Asset, Channel, Clip, Finding, IDENTITY, Influence, Lod, MAX_INDICES, MAX_NODES, MAX_TEXTURE_BYTES,
    MAX_VERTICES, Map as TextureMap, Material, Mode, Morph, Node, Primitive, Skin, Status, Texture, UvTransform,
    push_finding,
};
use crate::gltf::GltfDocument;

/// Больше мешей/материалов/текстур/скинов в одном документе допустимо
/// не обрабатывать: слоты сверх предела усекаются с находкой пропуска.
const MAX_MESHES: usize = 200_000;
const MAX_MATERIALS: usize = 200_000;
const MAX_TEXTURE_OBJECTS: usize = 200_000;
const MAX_IMAGES: usize = 200_000;
const MAX_SKINS: usize = 50_000;
const MAX_CLIPS: usize = 10_000;
const MAX_CHANNELS_PER_CLIP: usize = 100_000;

/// Читает снимок GLB/glTF 2.0 в общие данные проверки. `path` — путь
/// стабильной копии снимка; внешние буферы и карты допустимы только
/// внутри её каталога. Отмена опрашивается между объектами.
pub fn read(path: &Path, cancelled: &dyn Fn() -> bool) -> Result<Asset, String> {
    if cancelled() {
        return Err(cancelled_text());
    }
    let doc = GltfDocument::load_with_fallback(path)
        .map_err(|_| "не удалось разобрать документ glTF (glTF document could not be read)".to_string())?;
    if doc.json().pointer("/asset/version").and_then(Value::as_str) != Some("2.0") {
        return Err("для проверки требуется glTF 2.0 (glTF 2.0 required)".to_string());
    }
    let mut reader = Reader {
        doc: &doc,
        cancelled,
        asset: Asset::default(),
        vertices_left: MAX_VERTICES,
        indices_left: MAX_INDICES,
        values_left: 48_000_000,
        image_bytes_left: 256 * 1024 * 1024,
        external_keys: HashMap::new(),
    };
    reader.asset.format = detect_format(path).to_string();
    let root = doc.json();

    if !reader.nodes(root)? {
        return Err(cancelled_text());
    }
    reader.meshes(root)?;
    reader.textures(root)?;
    reader.materials(root)?;
    reader.skins(root)?;
    reader.clips(root)?;
    reader.lods(root)?;
    if cancelled() {
        return Err(cancelled_text());
    }
    Ok(reader.asset)
}

fn cancelled_text() -> String {
    "чтение отменено (reading cancelled)".to_string()
}

fn detect_format(path: &Path) -> &'static str {
    let mut magic = [0u8; 4];
    if let Ok(mut file) = fs::File::open(path)
        && file.read_exact(&mut magic).is_ok()
        && &magic == b"glTF"
    {
        "GLB"
    } else {
        "glTF"
    }
}

struct Reader<'a> {
    doc: &'a GltfDocument,
    cancelled: &'a dyn Fn() -> bool,
    asset: Asset,
    vertices_left: usize,
    indices_left: usize,
    values_left: usize,
    image_bytes_left: usize,
    external_keys: HashMap<PathBuf, String>,
}

impl Reader<'_> {
    fn charge(&mut self, n: usize, object: &str) -> bool {
        if let Some(left) = self.values_left.checked_sub(n) {
            self.values_left = left;
            true
        } else {
            self.find(
                Status::Skipped,
                "gltf.limit",
                object.to_owned(),
                "Превышен предел распакованных значений. Разделите модель и проверьте части отдельно.",
                "Decoded value limit reached. Split the model and check each part separately.",
            );
            false
        }
    }
    /// `true` — чтение отменено.
    fn stop(&self) -> bool {
        (self.cancelled)()
    }

    fn find(&mut self, status: Status, code: &str, object: String, ru: &str, en: &str) {
        push_finding(&mut self.asset.findings, Finding::new(status, code, object, ru, en));
    }

    #[allow(clippy::too_many_arguments)]
    fn find_value(
        &mut self,
        status: Status,
        code: &str,
        object: String,
        value: impl ToString,
        unit: &str,
        ru: &str,
        en: &str,
    ) {
        push_finding(&mut self.asset.findings, Finding::new(status, code, object, ru, en).with_value(value, unit));
    }

    fn is_meshopt_accessor(&self, index: usize) -> bool {
        let Some(bv_index) = self.doc.json().pointer(&format!("/accessors/{index}/bufferView")).and_then(Value::as_u64)
        else {
            return false;
        };
        let ext = self.doc.json().pointer(&format!("/bufferViews/{bv_index}/extensions"));
        ext.is_some_and(|e| e.get("EXT_meshopt_compression").is_some() || e.get("KHR_meshopt_compression").is_some())
    }

    /// Декодирует аксессор; при отказе — находка с безопасным адресом.
    fn read_acc(&mut self, index: usize, object: &str) -> Option<Vec<f64>> {
        if self.stop() {
            return None;
        }
        if let Ok(info) = self.doc.accessor_info(index)
            && !self.charge(info.count.saturating_mul(info.components), object)
        {
            return None;
        }
        match self.doc.read_accessor_until(index, self.cancelled) {
            Ok(values) => Some(values),
            Err(_) => {
                let meshopt = self.is_meshopt_accessor(index);
                if meshopt {
                    self.find(
                        Status::Skipped,
                        "gltf.meshopt",
                        object.to_string(),
                        "Данные сжаты meshopt без полного несжатого представления; проверка этих данных пропущена. Замените файл вариантом с резервным несжатым представлением или без сжатия.",
                        "Data is meshopt-compressed without a complete uncompressed fallback; checks over it are skipped. Replace the file with one that has a full fallback or no compression.",
                    );
                } else {
                    self.find(
                        Status::Error,
                        "gltf.accessor",
                        object.to_string(),
                        "Данные аксессора недоступны или повреждены; остальные объекты проверены. Исправьте или переэкспортируйте модель.",
                        "Accessor data is unavailable or damaged; other objects were still checked. Fix or re-export the model.",
                    );
                }
                None
            }
        }
    }

    /// Узлы, родители, локальные и мировые матрицы, активность.
    /// Возвращает `false`, если чтение отменено посреди узлов.
    fn nodes(&mut self, root: &Value) -> Result<bool, String> {
        let items = array_of(root, "nodes");
        let total = items.len();
        let count = total.min(MAX_NODES);
        if total > MAX_NODES {
            self.find(
                Status::Skipped,
                "gltf.limit",
                "nodes".to_string(),
                "Число узлов превышает предел разбора; оставшиеся узлы пропущены. Разделите модель на части.",
                "Node count exceeds the reading limit; remaining nodes are skipped. Split the model into parts.",
            );
        }
        let mut locals: Vec<crate::asset::Matrix> = Vec::with_capacity(count);
        let mut children: Vec<Vec<usize>> = Vec::with_capacity(count);
        for (index, value) in items.iter().take(count).enumerate() {
            if self.stop() {
                return Err(cancelled_text());
            }
            let obj = value.as_object();
            let mut node = Node::default();
            if let Some(obj) = obj {
                node.name = string_of(obj, "name");
                node.mesh = ref_field(&mut self.asset, obj, "mesh", &format!("node {index}"), "gltf.node");
                node.skin = ref_field(&mut self.asset, obj, "skin", &format!("node {index}"), "gltf.node");
                node.active = false;
                let mut local = crate::asset::Local::default();
                local.matrix = self.local_matrix(obj, index, &mut local);
                local.weights = morph_weights(obj.get("weights"));
                locals.push(local.matrix);
                self.asset.locals.push(local);
                let mut kids = Vec::new();
                if let Some(Value::Array(list)) = obj.get("children") {
                    let mut distinct = HashSet::new();
                    for child in list {
                        match usize_of(child) {
                            Some(c) if c < count => {
                                if distinct.insert(c) {
                                    kids.push(c);
                                } else {
                                    self.find(Status::Error,"gltf.node_duplicate",format!("node {index}"),
                                        "Дочерний узел указан повторно. Удалите лишнюю ссылку.",
                                        "Duplicate child node. Remove the repeated reference.");
                                }
                            }
                            Some(c) => self.find_value(
                                Status::Warning,
                                "gltf.node_ref",
                                format!("node {index}"),
                                c,
                                "node",
                                "Ссылка на дочерний узел вне диапазона; она сохранена для аудита, но не использована при обходе.",
                                "Child node reference is out of range; it is kept for audit but not used in traversal.",
                            ),
                            None => self.find(
                                Status::Warning,
                                "gltf.node_ref",
                                format!("node {index}"),
                                "Дочерний узел задан не целым числом; запись пропущена в обходе.",
                                "Child node is not an integer; the entry is skipped in traversal.",
                            ),
                        }
                    }
                } else if obj.contains_key("children") {
                    self.find(
                        Status::Warning,
                        "gltf.node",
                        format!("node {index}"),
                        "Поле children не является массивом; дочерние связи пропущены.",
                        "The children field is not an array; child links are skipped.",
                    );
                }
                children.push(kids);
            } else {
                self.find(
                    Status::Error,
                    "gltf.node",
                    format!("node {index}"),
                    "Узел не является объектом; слот сохранён пустым.",
                    "Node is not an object; its slot is kept empty.",
                );
                locals.push(IDENTITY);
                self.asset.locals.push(Default::default());
                children.push(Vec::new());
            }
            self.asset.nodes.push(node);
        }
        // Узел glTF может принадлежать только одному родителю.
        for (index, kids) in children.iter().enumerate() {
            for &child in kids {
                if self.asset.nodes[child].parent.is_none() {
                    self.asset.nodes[child].parent = Some(index);
                } else {
                    self.find(
                        Status::Error,
                        "gltf.node_parent",
                        format!("node {child}"),
                        "У узла несколько родителей. Выделите отдельный узел для каждого экземпляра.",
                        "Node has multiple parents. Use a separate node for each instance.",
                    );
                }
            }
        }
        self.activate_and_worlds(root, &children, &locals)
    }

    fn activate_and_worlds(
        &mut self,
        root: &Value,
        children: &[Vec<usize>],
        locals: &[crate::asset::Matrix],
    ) -> Result<bool, String> {
        let count = self.asset.nodes.len();
        let mut assigned = vec![false; count];
        let scenes = array_of(root, "scenes");
        let mut roots: Vec<usize> = Vec::new();
        if scenes.is_empty() {
            self.find(
                Status::Warning,
                "gltf.scene",
                "scene".to_string(),
                "В документе нет сцен; активность узлов не отмечена, мировые матрицы построены по цепочкам родителей.",
                "The document has no scenes; node activity is unset and world matrices follow parent chains.",
            );
        } else {
            let scene_index = usize_field(root.as_object().unwrap_or(&Map::new()), "scene").unwrap_or(0);
            match scenes.get(scene_index).and_then(Value::as_object) {
                Some(scene) => {
                    if let Some(Value::Array(list)) = scene.get("nodes") {
                        for value in list.iter().take(MAX_NODES) {
                            match usize_of(value) {
                                Some(r) if r < count => roots.push(r),
                                Some(r) => self.find_value(
                                    Status::Warning,
                                    "gltf.scene_ref",
                                    format!("scene {scene_index}"),
                                    r,
                                    "node",
                                    "Корневой узел активной сцены вне диапазона; запись пропущена.",
                                    "Active scene root node is out of range; the entry is skipped.",
                                ),
                                None => self.find(
                                    Status::Warning,
                                    "gltf.scene_ref",
                                    format!("scene {scene_index}"),
                                    "Корневой узел сцены задан не целым числом; запись пропущена.",
                                    "Scene root node is not an integer; the entry is skipped.",
                                ),
                            }
                        }
                        if list.len() > MAX_NODES {
                            self.find(
                                Status::Skipped,
                                "gltf.limit",
                                "scene".into(),
                                "Слишком много корневых узлов. Разделите сцену.",
                                "Too many root nodes. Split the scene.",
                            );
                        }
                    } else if scene.contains_key("nodes") {
                        self.find(
                            Status::Warning,
                            "gltf.scene",
                            format!("scene {scene_index}"),
                            "Поле nodes сцены не является массивом; активная сцена пуста.",
                            "The scene nodes field is not an array; the active scene is empty.",
                        );
                    }
                }
                None => self.find(
                    Status::Error,
                    "gltf.scene_ref",
                    "scene".to_string(),
                    "Активная сцена не существует; активность узлов не отмечена.",
                    "The active scene does not exist; node activity is unset.",
                ),
            }
        }
        enum Step {
            Enter { node: usize, parent: crate::asset::Matrix, depth: usize },
            Exit { node: usize },
        }
        let mut ancestry = vec![false; count];
        let mut stack: Vec<Step> = Vec::new();
        for &r in roots.iter().rev() {
            stack.push(Step::Enter { node: r, parent: IDENTITY, depth: 0 });
        }
        let mut visits = 0usize;
        let mut cycle_reported: HashSet<usize> = HashSet::new();
        while let Some(step) = stack.pop() {
            match step {
                Step::Exit { node } => ancestry[node] = false,
                Step::Enter { node, parent, depth } => {
                    if self.stop() {
                        return Err(cancelled_text());
                    }
                    visits += 1;
                    if visits > crate::gltf::MAX_NODE_VISITS {
                        self.find(
                            Status::Skipped,
                            "gltf.limit",
                            "nodes".to_string(),
                            "Превышен предел обхода активной сцены; дальнейшая активность не отмечена. Разделите модель на части.",
                            "Active scene traversal limit exceeded; further activity is not marked. Split the model into parts.",
                        );
                        break;
                    }
                    if depth > crate::gltf::MAX_NODE_DEPTH {
                        self.find(
                            Status::Error,
                            "gltf.node_depth",
                            format!("node {node}"),
                            "Иерархия узлов глубже допустимой; ветка не пройдена.",
                            "Node hierarchy is deeper than allowed; this branch was not traversed.",
                        );
                        continue;
                    }
                    if ancestry[node] {
                        if cycle_reported.insert(node) {
                            self.find(
                                Status::Error,
                                "gltf.node_cycle",
                                format!("node {node}"),
                                "Цикл в иерархии узлов; ветка остановлена, остальные узлы сохранены.",
                                "Cycle in the node hierarchy; this branch stopped, other nodes are kept.",
                            );
                        }
                        continue;
                    }
                    if assigned[node] {
                        continue;
                    }
                    ancestry[node] = true;
                    self.asset.nodes[node].active = true;
                    self.asset.nodes[node].world = multiply(parent, locals[node]);
                    assigned[node] = true;
                    stack.push(Step::Exit { node });
                    if stack.len().saturating_add(children[node].len()) > 2 * MAX_NODES {
                        self.find(
                            Status::Skipped,
                            "gltf.limit",
                            format!("node {node}"),
                            "Превышен предел обхода узлов. Проверьте связи и разделите сцену.",
                            "Node traversal limit reached. Check links and split the scene.",
                        );
                        break;
                    }
                    for &child in children[node].iter().rev() {
                        stack.push(Step::Enter { node: child, parent: self.asset.nodes[node].world, depth: depth + 1 });
                    }
                }
            }
        }
        // Остальные узлы: мировая матрица по первой цепочке родителей.
        let parents: Vec<Option<usize>> = self.asset.nodes.iter().map(|n| n.parent).collect();
        for start in 0..count {
            if self.stop() {
                return Err(cancelled_text());
            }
            if assigned[start] {
                continue;
            }
            let mut chain: Vec<usize> = Vec::new();
            let mut seen: HashMap<usize, usize> = HashMap::new();
            let mut cur = start;
            let mut suffix = IDENTITY;
            loop {
                if assigned[cur] {
                    suffix = self.asset.nodes[cur].world;
                    break;
                }
                if let Some(&pos) = seen.get(&cur) {
                    // Цикл: его узлы получают локальные матрицы от тождества.
                    self.find(
                        Status::Error,
                        "gltf.node_cycle",
                        format!("node {cur}"),
                        "Цикл в цепочке родителей вне активной сцены; мировая матрица цикла условна.",
                        "Parent cycle outside the active scene; its world matrices are nominal.",
                    );
                    let cycle = chain[pos..].to_vec();
                    let mut acc = IDENTITY;
                    for &n in cycle.iter().rev() {
                        acc = multiply(acc, locals[n]);
                        self.asset.nodes[n].world = acc;
                        assigned[n] = true;
                    }
                    chain.truncate(pos);
                    suffix = self.asset.nodes[cur].world;
                    break;
                }
                seen.insert(cur, chain.len());
                chain.push(cur);
                match parents[cur] {
                    Some(p) => cur = p,
                    None => {
                        suffix = IDENTITY;
                        break;
                    }
                }
                if chain.len() > count + 1 {
                    break;
                }
            }
            for &n in chain.iter().rev() {
                suffix = multiply(suffix, locals[n]);
                self.asset.nodes[n].world = suffix;
                assigned[n] = true;
            }
        }
        Ok(true)
    }

    /// Локальная матрица узла (по столбцам). Недопустимые значения
    /// отмечаются, чтобы расчёт с резервным значением был виден в отчёте.
    fn local_matrix(
        &mut self,
        obj: &Map<String, Value>,
        index: usize,
        local: &mut crate::asset::Local,
    ) -> crate::asset::Matrix {
        let object = format!("node {index}");
        if let Some(matrix) = obj.get("matrix") {
            let values: Option<Vec<f64>> = matrix
                .as_array()
                .and_then(|list| list.iter().map(|v| v.as_f64().filter(|n| n.is_finite())).collect::<Option<Vec<_>>>());
            return match (matrix.as_array(), values) {
                (Some(list), Some(v)) if list.len() == 16 && v.len() == 16 => {
                    let mut out = [0f64; 16];
                    out.copy_from_slice(&v);
                    out
                }
                _ => {
                    self.find(
                        Status::Error,
                        "gltf.node_matrix",
                        object,
                        "Матрица узла не содержит 16 конечных чисел; использована тождественная локальная матрица.",
                        "Node matrix does not hold 16 finite numbers; an identity local matrix is used.",
                    );
                    IDENTITY
                }
            };
        }
        let translation = self.vec3(obj, "translation", [0.0; 3], index);
        let scale = self.vec3(obj, "scale", [1.0; 3], index);
        let mut quat = [0.0, 0.0, 0.0, 1.0];
        if let Some(value) = obj.get("rotation") {
            let parsed: Option<Vec<f64>> = value
                .as_array()
                .and_then(|list| list.iter().map(|v| v.as_f64().filter(|n| n.is_finite())).collect::<Option<Vec<_>>>());
            match parsed {
                Some(v) if v.len() == 4 => quat.copy_from_slice(&v),
                _ => {
                    self.find(
                        Status::Error,
                        "gltf.node_rotation",
                        object.clone(),
                        "Поворот узла не содержит 4 конечных чисел; применён тождественный поворот.",
                        "Node rotation does not hold 4 finite numbers; identity rotation is applied.",
                    );
                }
            }
        }
        let length = (quat[0] * quat[0] + quat[1] * quat[1] + quat[2] * quat[2] + quat[3] * quat[3]).sqrt();
        if !length.is_finite() || length == 0.0 {
            self.find(
                Status::Error,
                "gltf.node_rotation",
                object,
                "Кватернион узла нулевой или неконечный; применён тождественный поворот.",
                "Node quaternion is zero or non-finite; identity rotation is applied.",
            );
            quat = [0.0, 0.0, 0.0, 1.0];
        } else {
            if (length - 1.0).abs() > 1e-3 {
                self.find_value(
                    Status::Warning,
                    "gltf.node_rotation",
                    object,
                    format!("{length:.6}"),
                    "length",
                    "Кватернион узла не единичной длины; матрица построена по нормализованному значению.",
                    "Node quaternion is not unit length; the matrix uses its normalized value.",
                );
            }
            quat = [quat[0] / length, quat[1] / length, quat[2] / length, quat[3] / length];
        }
        local.translation = translation;
        local.rotation = quat;
        local.scale = scale;
        trs_matrix(translation, quat, scale)
    }

    fn vec3(&mut self, obj: &Map<String, Value>, key: &str, default: [f64; 3], node: usize) -> [f64; 3] {
        match obj.get(key) {
            None => default,
            Some(value) => {
                let parsed: Option<Vec<f64>> = value.as_array().and_then(|list| {
                    list.iter().map(|v| v.as_f64().filter(|n| n.is_finite())).collect::<Option<Vec<_>>>()
                });
                match parsed {
                    Some(v) if v.len() == 3 => [v[0], v[1], v[2]],
                    _ => {
                        self.find(
                            Status::Error,
                            "gltf.node_transform",
                            format!("node {node}"),
                            "Компонент преобразования не содержит 3 конечных чисел; использовано значение по умолчанию.",
                            "Transform component does not hold 3 finite numbers; the default value is used.",
                        );
                        default
                    }
                }
            }
        }
    }

    fn meshes(&mut self, root: &Value) -> Result<(), String> {
        let items = array_of(root, "meshes");
        let count = items.len().min(MAX_MESHES);
        if items.len() > MAX_MESHES {
            self.find(
                Status::Skipped,
                "gltf.limit",
                "meshes".to_string(),
                "Число мешей превышает предел разбора; оставшиеся меши пропущены.",
                "Mesh count exceeds the reading limit; remaining meshes are skipped.",
            );
        }
        let materials_len = array_of(root, "materials").len();
        for (mi, value) in items.iter().take(count).enumerate() {
            if self.stop() {
                return Err(cancelled_text());
            }
            let mut mesh = crate::asset::Mesh::default();
            self.asset.mesh_weights.push(morph_weights(value.get("weights")));
            let Some(obj) = value.as_object() else {
                self.find(
                    Status::Error,
                    "gltf.mesh",
                    format!("mesh {mi}"),
                    "Меш не является объектом; слот сохранён пустым.",
                    "Mesh is not an object; its slot is kept empty.",
                );
                self.asset.meshes.push(mesh);
                continue;
            };
            mesh.name = string_of(obj, "name");
            let target_names: Vec<String> = obj
                .get("extras")
                .and_then(|e| e.pointer("/targetNames"))
                .and_then(Value::as_array)
                .map(|l| l.iter().map(|v| v.as_str().unwrap_or("").to_string()).collect())
                .unwrap_or_default();
            let Some(primitives) = obj.get("primitives").and_then(Value::as_array) else {
                self.find(
                    Status::Error,
                    "gltf.mesh",
                    format!("mesh {mi}"),
                    "У меша нет массива primitives; слот сохранён пустым.",
                    "Mesh has no primitives array; its slot is kept empty.",
                );
                self.asset.meshes.push(mesh);
                continue;
            };
            for (pi, primitive) in primitives.iter().enumerate() {
                if self.stop() {
                    return Err(cancelled_text());
                }
                mesh.primitives.push(self.primitive(mi, pi, primitive, &target_names, materials_len));
            }
            self.asset.meshes.push(mesh);
        }
        Ok(())
    }

    fn primitive(
        &mut self,
        mi: usize,
        pi: usize,
        value: &Value,
        target_names: &[String],
        materials_len: usize,
    ) -> Primitive {
        let object = format!("mesh {mi} primitive {pi}");
        let mut prim = Primitive::default();
        let Some(obj) = value.as_object() else {
            self.find(
                Status::Error,
                "gltf.primitive",
                object,
                "Примитив не является объектом; слот сохранён пустым и неполным.",
                "Primitive is not an object; its slot is kept empty and incomplete.",
            );
            prim.incomplete = true;
            return prim;
        };
        prim.mode = match usize_field(obj, "mode") {
            None | Some(4) => Mode::Triangles,
            Some(0) => Mode::Points,
            Some(1) => Mode::Lines,
            Some(2) => Mode::LineLoop,
            Some(3) => Mode::LineStrip,
            Some(5) => Mode::TriangleStrip,
            Some(6) => Mode::TriangleFan,
            Some(other) => {
                self.find_value(
                    Status::Warning,
                    "gltf.primitive_mode",
                    object.clone(),
                    other,
                    "mode",
                    "Неизвестный режим примитива; сохранён как треугольники.",
                    "Unknown primitive mode; kept as triangles.",
                );
                Mode::Triangles
            }
        };
        if let Some(material) = obj.get("material") {
            match usize_of(material) {
                Some(m) => {
                    prim.material = Some(m);
                    if m >= materials_len {
                        self.find_value(
                            Status::Warning,
                            "gltf.material_ref",
                            object.clone(),
                            m,
                            "material",
                            "Ссылка примитива на материал вне диапазона; индекс сохранён для аудита.",
                            "Primitive material reference is out of range; the index is kept for audit.",
                        );
                    }
                }
                None => self.find(
                    Status::Warning,
                    "gltf.material_ref",
                    object.clone(),
                    "Материал примитива задан не целым числом; привязка пропущена.",
                    "Primitive material is not an integer; the binding is skipped.",
                ),
            }
        }
        // Индексы в расширении Draco адресуют сжатый поток. Пригодны только
        // обычные аксессоры с самостоятельным полным диапазоном данных.
        let draco = value.pointer("/extensions/KHR_draco_mesh_compression");
        if let Some(draco) = draco
            && !self.has_draco_copy(obj, draco)
        {
            prim.incomplete = true;
            self.find(
                Status::Skipped,
                "gltf.draco",
                object,
                "Нет полной несжатой копии Draco. Материал сохранён. Экспортируйте геометрию с резервными данными.",
                "No complete uncompressed Draco fallback. Material retained. Export the mesh with fallback data.",
            );
            return prim;
        }
        let attrs = obj.get("attributes").and_then(Value::as_object);
        let Some(attrs) = attrs else {
            prim.incomplete = true;
            self.find(
                Status::Error,
                "gltf.primitive",
                object,
                "У примитива нет объекта attributes; геометрия пропущена.",
                "Primitive has no attributes object; geometry is skipped.",
            );
            return prim;
        };
        let Some(pos_index) = attrs.get("POSITION").and_then(usize_of) else {
            prim.incomplete = true;
            self.find(
                Status::Error,
                "gltf.primitive",
                object,
                "У примитива нет атрибута POSITION; геометрия пропущена.",
                "Primitive has no POSITION attribute; geometry is skipped.",
            );
            return prim;
        };
        let pos_object = format!("{object} POSITION accessor {pos_index}");
        let Some(pos_info) = self.doc.accessor_info(pos_index).ok() else {
            prim.incomplete = true;
            let _ = self.read_acc(pos_index, &pos_object);
            return prim;
        };
        if pos_info.type_name != "VEC3" || pos_info.components != 3 {
            prim.incomplete = true;
            self.find(
                Status::Error,
                "gltf.accessor_type",
                pos_object,
                "Атрибут POSITION не является VEC3; геометрия пропущена.",
                "POSITION attribute is not VEC3; geometry is skipped.",
            );
            return prim;
        }
        if pos_info.count > self.vertices_left {
            prim.incomplete = true;
            self.find(
                Status::Skipped,
                "gltf.limit",
                object,
                "Превышен суммарный предел вершин разбора; геометрия этого примитива пропущена.",
                "Total vertex reading limit exceeded; this primitive's geometry is skipped.",
            );
            return prim;
        }
        let Some(flat) = self.read_acc(pos_index, &pos_object) else {
            prim.incomplete = true;
            return prim;
        };
        self.vertices_left -= pos_info.count;
        prim.positions = chunks3(&flat);
        let position_count = prim.positions.len();

        prim.normals = self.attr_vec3(attrs, "NORMAL", &object, position_count);
        prim.tangents = self.attr_vec4(attrs, "TANGENT", &object, position_count);
        // Наборы UV и цветов по возрастанию номера.
        let mut uv_keys: Vec<(usize, String)> = attrs
            .keys()
            .filter_map(|k| k.strip_prefix("TEXCOORD_").and_then(|n| n.parse::<usize>().ok()).map(|n| (n, k.clone())))
            .collect();
        uv_keys.sort();
        for (set, key) in uv_keys {
            if set >= 32 {
                self.find(
                    Status::Skipped,
                    "gltf.limit",
                    format!("{object} {key}"),
                    "Доступны первые 32 набора UV. Уберите лишние наборы.",
                    "Only the first 32 UV sets are supported. Remove extra sets.",
                );
                break;
            }
            if set != prim.uvs.len() {
                self.find(
                    Status::Error,
                    "gltf.uv_slot",
                    format!("{object} {key}"),
                    "Нарушена нумерация наборов UV. Проверьте пропущенные номера и ссылки материалов.",
                    "UV set numbering has gaps. Check missing sets and material references.",
                );
            }
            prim.uvs.resize_with(set + 1, Vec::new);
            if let Some(index) = attrs.get(&key).and_then(usize_of) {
                if let Some(values) = self.typed_accessor(index, &format!("{object} {key} accessor {index}"), 2, "VEC2")
                {
                    if values.len() / 2 != position_count {
                        self.count_mismatch(&format!("{object} {key}"), values.len() / 2, position_count);
                    }
                    prim.uvs[set] = chunks2(&values);
                }
            } else {
                self.bad_ref(&format!("{object} {key}"));
            }
        }
        let mut color_keys: Vec<(usize, String)> = attrs
            .keys()
            .filter_map(|k| k.strip_prefix("COLOR_").and_then(|n| n.parse::<usize>().ok()).map(|n| (n, k.clone())))
            .collect();
        color_keys.sort();
        if color_keys.len() > 1 {
            self.find(
                Status::Warning,
                "gltf.color_sets",
                object.clone(),
                "У примитива несколько наборов вершинного цвета; представлен только первый.",
                "Primitive has several vertex color sets; only the first is represented.",
            );
        }
        if let Some((0, key)) = color_keys.first() {
            prim.colors = self.colors(attrs, key, &object, position_count);
        } else if !color_keys.is_empty() {
            self.find(
                Status::Error,
                "gltf.color_slot",
                object.clone(),
                "Нет начального набора COLOR_0. Проверьте номера цветов.",
                "Missing COLOR_0. Check vertex color set numbers.",
            );
        }

        prim.influences = self.influences(attrs, &object, position_count);

        // Индексы: плоский список углов; значения сохраняются как есть.
        if let Some(indices_value) = obj.get("indices") {
            match usize_of(indices_value) {
                Some(index) if self.doc.accessor_info(index).is_ok_and(|info| info.count > self.indices_left) => {
                    self.find(
                        Status::Skipped,
                        "gltf.limit",
                        object.clone(),
                        "Слишком много индексов. Разделите сетку и повторите проверку.",
                        "Too many indices. Split the mesh and check again.",
                    );
                }
                Some(index) => match self.doc.read_indices_until(index, self.cancelled) {
                    Ok(indices) => {
                        if indices.len() > self.indices_left {
                            self.find(
                                Status::Skipped,
                                "gltf.limit",
                                object.clone(),
                                "Превышен суммарный предел индексов разбора; связность примитива пропущена.",
                                "Total index reading limit exceeded; this primitive's connectivity is skipped.",
                            );
                        } else {
                            self.indices_left -= indices.len();
                            prim.indices = indices.iter().map(|&i| i as usize).collect();
                        }
                    }
                    Err(_) => {
                        let meshopt = self.is_meshopt_accessor(index);
                        let (status, code, ru, en) = if meshopt {
                            (
                                Status::Skipped,
                                "gltf.meshopt",
                                "Индексы сжаты meshopt без полного несжатого представления; связность пропущена.",
                                "Indices are meshopt-compressed without a complete fallback; connectivity is skipped.",
                            )
                        } else {
                            (
                                Status::Error,
                                "gltf.accessor",
                                "Индексы примитива недоступны или повреждены; позиции сохранены.",
                                "Primitive indices are unavailable or damaged; positions are kept.",
                            )
                        };
                        self.find(status, code, format!("{object} indices accessor {index}"), ru, en);
                    }
                },
                None => self.bad_ref(&format!("{object} indices")),
            }
            if prim.indices.is_empty() {
                prim.incomplete = true;
            }
        }

        // Морф-цели: смещения POSITION/NORMAL/TANGENT(VEC3).
        if let Some(targets) = obj.get("targets").and_then(Value::as_array) {
            for (ti, target) in targets.iter().enumerate() {
                if self.stop() {
                    break;
                }
                let t_object = format!("{object} target {ti}");
                let mut morph = Morph { name: target_names.get(ti).cloned().unwrap_or_default(), ..Morph::default() };
                if let Some(tobj) = target.as_object() {
                    morph.positions = self.morph_vec3(tobj, "POSITION", &t_object);
                    morph.normals = self.morph_vec3(tobj, "NORMAL", &t_object);
                    morph.tangents = self.morph_vec3(tobj, "TANGENT", &t_object);
                } else {
                    self.find(
                        Status::Warning,
                        "gltf.morph",
                        t_object,
                        "Морф-цель не является объектом; слот сохранён пустым.",
                        "Morph target is not an object; its slot is kept empty.",
                    );
                }
                prim.morphs.push(morph);
            }
        }
        if draco.is_some() {
            if prim.incomplete
                || attrs.keys().any(|k| match k.as_str() {
                    "NORMAL" => prim.normals.len() != position_count,
                    "TANGENT" => prim.tangents.len() != position_count,
                    "COLOR_0" => prim.colors.len() != position_count,
                    _ => k
                        .strip_prefix("TEXCOORD_")
                        .and_then(|s| s.parse::<usize>().ok())
                        .is_some_and(|set| prim.uvs.get(set).is_none_or(|uv| uv.len() != position_count)),
                })
            {
                prim.incomplete = true;
                self.find(
                    Status::Skipped,
                    "gltf.draco",
                    object,
                    "Неполная копия данных Draco. Повторите экспорт без сжатия.",
                    "Incomplete Draco fallback. Export without compression.",
                );
            } else {
                self.find(
                    Status::Passed,
                    "gltf.draco_fallback",
                    object,
                    "Проверена несжатая копия геометрии Draco.",
                    "Checked the uncompressed Draco fallback.",
                );
            }
        }
        prim
    }

    fn has_draco_copy(&self, prim: &Map<String, Value>, draco: &Value) -> bool {
        let Some(packed) = usize_of(&draco["bufferView"]) else {
            return false;
        };
        let Some(attrs) = prim.get("attributes").and_then(Value::as_object) else {
            return false;
        };
        let Some(encoded) = draco["attributes"].as_object() else {
            return false;
        };
        let Some(positions) = attrs.get("POSITION").and_then(usize_of).and_then(|i| self.doc.accessor_info(i).ok())
        else {
            return false;
        };
        encoded.keys().all(|key| attrs.contains_key(key))
            && attrs.values().all(|v| {
                usize_of(v).is_some_and(|i| {
                    self.doc.draco_fallback(i, packed)
                        && self.doc.accessor_info(i).is_ok_and(|it| it.count == positions.count)
                })
            })
            && prim.get("indices").is_none_or(|v| usize_of(v).is_some_and(|i| self.doc.draco_fallback(i, packed)))
    }

    fn count_mismatch(&mut self, object: &str, found: usize, expected: usize) {
        self.find(
            Status::Warning,
            "gltf.attribute_count",
            object.to_string(),
            "Число элементов атрибута не совпадает с числом позиций; значения сохранены как есть.",
            "Attribute element count differs from the position count; values are kept as read.",
        );
        let _ = (found, expected);
    }

    fn bad_ref(&mut self, object: &str) {
        self.find(
            Status::Warning,
            "gltf.accessor_ref",
            object.to_string(),
            "Ссылка на аксессор задана не целым неотрицательным числом; атрибут пропущен.",
            "Accessor reference is not a non-negative integer; the attribute is skipped.",
        );
    }

    /// Соответствие аксессора ожидаемому типу: `Some(true)` — да,
    /// `Some(false)` — другой тип, `None` — сведения недоступны
    /// (тогда находку с нужным кодом даст [`Self::read_acc`]).
    fn accessor_matches(&self, index: usize, components: usize, type_name: &str) -> Option<bool> {
        self.doc.accessor_info(index).ok().map(|i| i.components == components && i.type_name == type_name)
    }

    /// Аксессор с проверкой типа; `None` — пропуск с находкой.
    fn typed_accessor(&mut self, index: usize, object: &str, components: usize, type_name: &str) -> Option<Vec<f64>> {
        match self.accessor_matches(index, components, type_name) {
            Some(true) => self.read_acc(index, object),
            Some(false) => {
                self.find(
                    Status::Error,
                    "gltf.accessor_type",
                    object.to_string(),
                    "Тип аксессора не соответствует атрибуту; атрибут пропущен.",
                    "Accessor type does not match the attribute; the attribute is skipped.",
                );
                None
            }
            None => {
                let _ = self.read_acc(index, object);
                None
            }
        }
    }

    fn attr_vec3(
        &mut self,
        attrs: &Map<String, Value>,
        key: &str,
        object: &str,
        position_count: usize,
    ) -> Vec<[f64; 3]> {
        let Some(index) = attrs.get(key).and_then(usize_of) else {
            if attrs.contains_key(key) {
                self.bad_ref(&format!("{object} {key}"));
            }
            return Vec::new();
        };
        match self.typed_accessor(index, &format!("{object} {key} accessor {index}"), 3, "VEC3") {
            Some(values) => {
                if values.len() / 3 != position_count {
                    self.count_mismatch(&format!("{object} {key}"), values.len() / 3, position_count);
                }
                chunks3(&values)
            }
            None => Vec::new(),
        }
    }

    fn attr_vec4(
        &mut self,
        attrs: &Map<String, Value>,
        key: &str,
        object: &str,
        position_count: usize,
    ) -> Vec<[f64; 4]> {
        let Some(index) = attrs.get(key).and_then(usize_of) else {
            if attrs.contains_key(key) {
                self.bad_ref(&format!("{object} {key}"));
            }
            return Vec::new();
        };
        match self.typed_accessor(index, &format!("{object} {key} accessor {index}"), 4, "VEC4") {
            Some(values) => {
                if values.len() / 4 != position_count {
                    self.count_mismatch(&format!("{object} {key}"), values.len() / 4, position_count);
                }
                chunks4(&values)
            }
            None => Vec::new(),
        }
    }

    fn colors(&mut self, attrs: &Map<String, Value>, key: &str, object: &str, position_count: usize) -> Vec<[f64; 4]> {
        let Some(index) = attrs.get(key).and_then(usize_of) else {
            self.bad_ref(&format!("{object} {key}"));
            return Vec::new();
        };
        let Some(info) = self.doc.accessor_info(index).ok() else {
            let _ = self.read_acc(index, &format!("{object} {key} accessor {index}"));
            return Vec::new();
        };
        if info.type_name != "VEC3" && info.type_name != "VEC4" {
            self.find(
                Status::Error,
                "gltf.accessor_type",
                format!("{object} {key} accessor {index}"),
                "Вершинный цвет не является VEC3/VEC4; атрибут пропущен.",
                "Vertex color is not VEC3/VEC4; the attribute is skipped.",
            );
            return Vec::new();
        }
        let comps = info.components;
        match self.read_acc(index, &format!("{object} {key} accessor {index}")) {
            Some(values) => {
                let n = values.len() / comps;
                if n != position_count {
                    self.count_mismatch(&format!("{object} {key}"), n, position_count);
                }
                if comps == 3 {
                    chunks3(&values).iter().map(|c| [c[0], c[1], c[2], 1.0]).collect()
                } else {
                    chunks4(&values)
                }
            }
            None => Vec::new(),
        }
    }

    fn influences(&mut self, attrs: &Map<String, Value>, object: &str, position_count: usize) -> Vec<Vec<Influence>> {
        let mut sets: Vec<_> = attrs
            .keys()
            .filter_map(|key| {
                key.strip_prefix("JOINTS_").or_else(|| key.strip_prefix("WEIGHTS_"))?.parse::<usize>().ok()
            })
            .collect();
        sets.sort_unstable();
        sets.dedup();
        let mut out: Vec<Vec<Influence>> = Vec::new();
        let mut reported = false;
        for (n, set) in sets.into_iter().enumerate() {
            if self.stop() {
                break;
            }
            let label = format!("{object} JOINTS_{set}/WEIGHTS_{set}");
            let (Some(joints), Some(weights)) = (
                attrs.get(&format!("JOINTS_{set}")).and_then(usize_of),
                attrs.get(&format!("WEIGHTS_{set}")).and_then(usize_of),
            ) else {
                self.find(
                    Status::Error,
                    "gltf.influences",
                    label,
                    "Неполная пара индексов и весов. Проверьте JOINTS и WEIGHTS с одинаковым номером.",
                    "Incomplete joint and weight pair. Check JOINTS and WEIGHTS with the same set number.",
                );
                continue;
            };
            if set != n
                || self
                    .doc
                    .accessor_info(joints)
                    .is_ok_and(|i| i.normalized || !matches!(i.component_type, 5121 | 5123))
                || self
                    .doc
                    .accessor_info(weights)
                    .is_ok_and(|i| !matches!((i.component_type, i.normalized), (5126, false) | (5121 | 5123, true)))
            {
                self.find(
                    Status::Error,
                    "gltf.skin_attribute",
                    label.clone(),
                    "Проверьте нумерацию, тип и нормализацию атрибутов скина.",
                    "Check skin attribute set numbers, component types and normalization.",
                );
            }
            let Some(joints) = self.typed_accessor(joints, &label, 4, "VEC4") else {
                continue;
            };
            let Some(weights) = self.typed_accessor(weights, &label, 4, "VEC4") else {
                continue;
            };
            for size in [joints.len() / 4, weights.len() / 4] {
                if size != position_count {
                    self.count_mismatch(&label, size, position_count);
                }
            }
            if out.is_empty() {
                out.resize_with(position_count, Vec::new);
            }
            for (i, ((row, js), ws)) in
                out.iter_mut().zip(joints.as_chunks::<4>().0).zip(weights.as_chunks::<4>().0).enumerate()
            {
                if i % 8192 == 0 && self.stop() {
                    break;
                }
                for (&raw, &weight) in js.iter().zip(ws) {
                    let joint = sanitize_joint(raw, &mut reported);
                    row.push(Influence { joint, weight });
                }
            }
        }
        if reported {
            self.find(
                Status::Error,
                "gltf.joint_index",
                object.to_string(),
                "Индекс сустава не является целым неотрицательным числом; значение приведено при чтении и отмечено для аудита.",
                "A joint index is not a non-negative integer; the value was coerced on read and noted for audit.",
            );
        }
        out
    }

    fn morph_vec3(&mut self, target: &Map<String, Value>, key: &str, object: &str) -> Vec<[f64; 3]> {
        let Some(index) = target.get(key).and_then(usize_of) else {
            return Vec::new();
        };
        self.typed_accessor(index, &format!("{object} {key} accessor {index}"), 3, "VEC3")
            .map(|v| chunks3(&v))
            .unwrap_or_default()
    }

    fn textures(&mut self, root: &Value) -> Result<(), String> {
        let images = array_of(root, "images");
        let image_count = images.len().min(MAX_IMAGES);
        if images.len() > MAX_IMAGES {
            self.find(
                Status::Skipped,
                "gltf.limit",
                "images".to_string(),
                "Число карт превышает предел разбора; оставшиеся пропущены.",
                "Image count exceeds the reading limit; the rest are skipped.",
            );
        }
        let mut resolved: Vec<Texture> = Vec::with_capacity(image_count);
        for (index, value) in images.iter().take(image_count).enumerate() {
            if self.stop() {
                return Err(cancelled_text());
            }
            resolved.push(self.image(index, value));
        }
        let tex_items = array_of(root, "textures");
        if tex_items.is_empty() {
            // Ссылок на объекты textures нет: карта = изображение.
            self.asset.textures = resolved;
            return Ok(());
        }
        let count = tex_items.len().min(MAX_TEXTURE_OBJECTS);
        if tex_items.len() > MAX_TEXTURE_OBJECTS {
            self.find(
                Status::Skipped,
                "gltf.limit",
                "textures".to_string(),
                "Число объектов текстур превышает предел разбора; оставшиеся пропущены.",
                "Texture object count exceeds the reading limit; the rest are skipped.",
            );
        }
        let mut used = vec![false; resolved.len()];
        for (index, value) in tex_items.iter().take(count).enumerate() {
            if self.stop() {
                return Err(cancelled_text());
            }
            let object = format!("texture {index}");
            let Some(obj) = value.as_object() else {
                self.find(
                    Status::Error,
                    "gltf.texture",
                    object.clone(),
                    "Объект текстуры не является объектом; слот сохранён пустым и отсутствующим.",
                    "Texture object is not an object; its slot is kept empty and missing.",
                );
                self.asset.textures.push(Texture {
                    key: format!("texture-{index}"),
                    missing: true,
                    ..Texture::default()
                });
                continue;
            };
            let name = string_of(obj, "name");
            let alternative = ["KHR_texture_basisu", "EXT_texture_webp", "EXT_texture_avif"]
                .into_iter()
                .find_map(|key| usize_of(&value["extensions"][key]["source"]));
            match alternative.or_else(|| usize_field(obj, "source")) {
                Some(source) if source < resolved.len() => {
                    used[source] = true;
                    if let Some(slot) = usize_field(obj, "source").and_then(|i| used.get_mut(i)) {
                        *slot = true;
                    }
                    let mut tex = resolved[source].clone();
                    if let Some(sampler) = usize_field(obj, "sampler").and_then(|i| array_of(root, "samplers").get(i)) {
                        tex.wrap = ["wrapS", "wrapT"].map(|key| match sampler[key].as_u64() {
                            Some(33071) => 33071,
                            Some(33648) => 33648,
                            _ => 0,
                        });
                        tex.nearest = sampler["magFilter"].as_u64() == Some(9728);
                    }
                    if !name.is_empty() {
                        tex.name = name;
                    }
                    self.asset.textures.push(tex);
                }
                Some(source) => {
                    self.find_value(
                        Status::Warning,
                        "gltf.texture_ref",
                        object,
                        source,
                        "image",
                        "Текстура ссылается на изображение вне диапазона; карта отмечена отсутствующей.",
                        "Texture references an out-of-range image; the map is marked missing.",
                    );
                    self.asset.textures.push(Texture {
                        name,
                        key: format!("texture-{index}"),
                        missing: true,
                        ..Texture::default()
                    });
                }
                None => {
                    self.find(
                        Status::Warning,
                        "gltf.texture_ref",
                        object,
                        "У текстуры нет источника-изображения; карта отмечена отсутствующей.",
                        "Texture has no source image; the map is marked missing.",
                    );
                    self.asset.textures.push(Texture {
                        name,
                        key: format!("texture-{index}"),
                        missing: true,
                        ..Texture::default()
                    });
                }
            }
        }
        for (i, referenced) in used.into_iter().enumerate() {
            if !referenced {
                self.find(
                    Status::Warning,
                    "gltf.unused_image",
                    format!("image {i}"),
                    "Изображение не связано с текстурой. Удалите его, если оно не нужно.",
                    "Image is not used by any texture. Remove it if unnecessary.",
                );
            }
        }
        Ok(())
    }

    fn image(&mut self, index: usize, value: &Value) -> Texture {
        let object = format!("image {index}");
        let mut tex = Texture { key: format!("image-{index}"), missing: true, ..Texture::default() };
        let Some(obj) = value.as_object() else {
            self.find(
                Status::Error,
                "gltf.image",
                object,
                "Изображение не является объектом; слот сохранён отсутствующим.",
                "Image is not an object; its slot is kept missing.",
            );
            return tex;
        };
        tex.name = string_of(obj, "name");
        let data: Option<Vec<u8>> = if let Some(bv) = usize_field(obj, "bufferView") {
            tex.key = format!("image-{index}");
            self.image_from_buffer_view(bv, &object)
        } else if let Some(uri) = obj.get("uri").and_then(Value::as_str) {
            if let Some(rest) = uri.strip_prefix("data:") {
                tex.key = format!("image-{index}");
                self.image_from_data_uri(rest, &object)
            } else {
                tex.key = safe_key(uri, index);
                if tex.name.is_empty() {
                    tex.name = tex.key.clone();
                }
                if let Some(path) = self.doc.source_path().parent().and_then(|p| resolve_local_image(p, uri).ok()) {
                    // Одинаковые имена файлов в разных подкаталогах — разные карты.
                    // Номер первой ссылки используется как обезличенный ключ.
                    tex.key = self.external_keys.entry(path).or_insert_with(|| format!("external-{index}")).clone();
                }
                self.image_from_file(uri, &object)
            }
        } else {
            self.find(
                Status::Warning,
                "gltf.image",
                object.clone(),
                "У изображения нет ни bufferView, ни uri; карта отмечена отсутствующей.",
                "Image has neither bufferView nor uri; the map is marked missing.",
            );
            None
        };
        let Some(data) = data else {
            return tex;
        };
        self.image_bytes_left = self.image_bytes_left.saturating_sub(data.len());
        tex.missing = false;
        tex.bytes = data.len() as u64;
        if let Some((w, h)) = image_dimensions(&data) {
            tex.width = w;
            tex.height = h;
        } else {
            tex.damaged = true;
            self.find(
                Status::Error,
                "gltf.image_size",
                object,
                "Размер карты не определён; байты карты сохранены для показа.",
                "Map size could not be determined; map bytes are kept for display.",
            );
        }
        tex.channels = png_channels(&data);
        tex.data = Arc::from(data);
        tex
    }

    fn image_from_buffer_view(&mut self, bv_index: usize, object: &str) -> Option<Vec<u8>> {
        let Some((buffer, range)) = self.doc.view_range(bv_index) else {
            let ext = &self.doc.json()["bufferViews"][bv_index]["extensions"];
            if ext.get("EXT_meshopt_compression").is_some() || ext.get("KHR_meshopt_compression").is_some() {
                self.find(
                    Status::Skipped,
                    "gltf.meshopt",
                    object.to_string(),
                    "У карты нет полной замены meshopt. Сохраните несжатую копию.",
                    "Missing full meshopt fallback for image. Save an uncompressed copy.",
                );
            } else {
                self.find(
                    Status::Error,
                    "gltf.buffer",
                    object.to_string(),
                    "Повреждён диапазон встроенной карты. Проверьте границы буфера.",
                    "Invalid embedded map range. Check the buffer bounds.",
                );
            }
            return None;
        };
        if range.len() > self.image_bytes_left.min(MAX_TEXTURE_BYTES) {
            self.find(
                Status::Skipped,
                "gltf.limit",
                object.to_string(),
                "Карта превышает предел объёма текстур; данные пропущены.",
                "Map exceeds the texture byte limit; its data is skipped.",
            );
            return None;
        }
        Some(self.doc.buffer(buffer).ok()?[range].to_vec())
    }

    fn image_from_data_uri(&mut self, rest: &str, object: &str) -> Option<Vec<u8>> {
        let comma = rest.find(',')?;
        let meta = &rest[..comma];
        if !meta.split(';').any(|p| p.eq_ignore_ascii_case("base64")) {
            self.find(
                Status::Warning,
                "gltf.image",
                object.to_string(),
                "Встроенная карта не в base64; данные пропущены.",
                "Embedded map is not base64; its data is skipped.",
            );
            return None;
        }
        let payload = &rest[comma + 1..];
        let estimated = payload.len() / 4 * 3 + 3;
        if estimated > self.image_bytes_left.min(MAX_TEXTURE_BYTES) + 3 {
            self.find(
                Status::Skipped,
                "gltf.limit",
                object.to_string(),
                "Карта превышает предел объёма текстур; данные пропущены.",
                "Map exceeds the texture byte limit; its data is skipped.",
            );
            return None;
        }
        let mut padded = payload.to_string();
        while !padded.len().is_multiple_of(4) {
            padded.push('=');
        }
        match BASE64_STANDARD.decode(&padded) {
            Ok(data) if data.len() <= self.image_bytes_left.min(MAX_TEXTURE_BYTES) => Some(data),
            Ok(_) => {
                self.find(
                    Status::Skipped,
                    "gltf.limit",
                    object.to_string(),
                    "Карта превышает предел объёма текстур; данные пропущены.",
                    "Map exceeds the texture byte limit; its data is skipped.",
                );
                None
            }
            Err(_) => {
                self.find(
                    Status::Warning,
                    "gltf.image",
                    object.to_string(),
                    "Встроенная карта содержит неразборные base64-данные; данные пропущены.",
                    "Embedded map holds undecodable base64; its data is skipped.",
                );
                None
            }
        }
    }

    fn image_from_file(&mut self, uri: &str, object: &str) -> Option<Vec<u8>> {
        let base = self
            .doc
            .source_path()
            .parent()
            .map(Path::to_path_buf)
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| PathBuf::from("."));
        let target = match resolve_local_image(&base, uri) {
            Ok(t) => t,
            Err(_) => {
                self.find(
                    Status::Warning,
                    "gltf.image_path",
                    object.to_string(),
                    "Внешний путь карты недопустим (вне каталога снимка, абсолютный или сетевой); карта пропущена.",
                    "External map path is not allowed (outside the snapshot folder, absolute, or network); the map is skipped.",
                );
                return None;
            }
        };
        let meta = match fs::metadata(&target) {
            Ok(m) if m.is_file() => m,
            _ => {
                self.find(
                    Status::Warning,
                    "gltf.image_missing",
                    object.to_string(),
                    "Файл карты отсутствует в каталоге снимка; остальные данные сохранены.",
                    "Map file is missing from the snapshot folder; other data is kept.",
                );
                return None;
            }
        };
        if meta.len() > self.image_bytes_left.min(MAX_TEXTURE_BYTES) as u64 {
            self.find(
                Status::Skipped,
                "gltf.limit",
                object.to_string(),
                "Карта превышает предел объёма текстур; данные пропущены.",
                "Map exceeds the texture byte limit; its data is skipped.",
            );
            return None;
        }
        let mut file = match fs::File::open(&target) {
            Ok(f) => f,
            Err(_) => {
                self.find(
                    Status::Warning,
                    "gltf.image_missing",
                    object.to_string(),
                    "Файл карты не удалось открыть; остальные данные сохранены.",
                    "Map file could not be opened; other data is kept.",
                );
                return None;
            }
        };
        let mut data = Vec::new();
        if file.by_ref().take(MAX_TEXTURE_BYTES as u64 + 1).read_to_end(&mut data).is_err()
            || data.len() > MAX_TEXTURE_BYTES
        {
            self.find(
                Status::Error,
                "gltf.image",
                object.to_string(),
                "Карту не удалось прочитать целиком; данные пропущены.",
                "Map could not be read fully; its data is skipped.",
            );
            return None;
        }
        Some(data)
    }

    fn materials(&mut self, root: &Value) -> Result<(), String> {
        let items = array_of(root, "materials");
        let count = items.len().min(MAX_MATERIALS);
        if items.len() > MAX_MATERIALS {
            self.find(
                Status::Skipped,
                "gltf.limit",
                "materials".to_string(),
                "Число материалов превышает предел разбора; оставшиеся пропущены.",
                "Material count exceeds the reading limit; the rest are skipped.",
            );
        }
        let textures_len = self.asset.textures.len();
        for (index, value) in items.iter().take(count).enumerate() {
            if self.stop() {
                return Err(cancelled_text());
            }
            let object = format!("material {index}");
            let Some(obj) = value.as_object() else {
                self.find(
                    Status::Error,
                    "gltf.material",
                    object,
                    "Материал не является объектом; слот сохранён по умолчанию.",
                    "Material is not an object; its slot is kept at defaults.",
                );
                self.asset.materials.push(Material::default());
                continue;
            };
            let mut material = Material {
                name: string_of(obj, "name"),
                double_sided: obj.get("doubleSided").and_then(Value::as_bool).unwrap_or(false),
                ..Material::default()
            };
            if obj.contains_key("doubleSided") && obj.get("doubleSided").and_then(Value::as_bool).is_none() {
                self.find(
                    Status::Warning,
                    "gltf.material",
                    object.clone(),
                    "Признак двусторонности задан не булевым значением.",
                    "Double-sided flag is not a boolean.",
                );
            }
            match obj.get("alphaMode").and_then(Value::as_str) {
                None | Some("OPAQUE") => {}
                Some("MASK") => material.alpha = Alpha::Mask,
                Some("BLEND") => material.alpha = Alpha::Blend,
                Some(_) => self.find(
                    Status::Warning,
                    "gltf.material_alpha",
                    object.clone(),
                    "Неизвестный режим прозрачности; сохранён как непрозрачный.",
                    "Unknown alpha mode; kept as opaque.",
                ),
            }
            if let Some(cutoff) = obj.get("alphaCutoff").and_then(Value::as_f64) {
                material.cutoff = cutoff;
                if !(0.0..=1.0).contains(&cutoff) {
                    self.find_value(
                        Status::Warning,
                        "gltf.material_cutoff",
                        object.clone(),
                        format!("{cutoff}"),
                        "cutoff",
                        "Порог альфы-маски вне диапазона 0..1; значение сохранено для аудита.",
                        "Alpha cutoff is outside 0..1; the value is kept for audit.",
                    );
                }
            }
            let pbr = obj.get("pbrMetallicRoughness").and_then(Value::as_object);
            if let Some(pbr) = pbr {
                if let Some(factor) = pbr.get("baseColorFactor") {
                    match factor.as_array() {
                        Some(list) => {
                            for (i, v) in list.iter().take(4).enumerate() {
                                if let Some(n) = v.as_f64() {
                                    material.color[i] = n;
                                }
                            }
                            if list.len() != 4 {
                                self.find(
                                    Status::Warning,
                                    "gltf.material_color",
                                    object.clone(),
                                    "Базовый цвет материала не содержит 4 чисел; недостающие дополнены значениями по умолчанию.",
                                    "Material base color does not hold 4 numbers; missing parts use defaults.",
                                );
                            }
                        }
                        None => self.find(
                            Status::Warning,
                            "gltf.material_color",
                            object.clone(),
                            "Базовый цвет материала не является массивом.",
                            "Material base color is not an array.",
                        ),
                    }
                }
                self.add_map(&mut material, pbr.get("baseColorTexture"), "baseColor", "RGBA", &object, textures_len);
                self.add_map(
                    &mut material,
                    pbr.get("metallicRoughnessTexture"),
                    "metallicRoughness",
                    "roughness=G,metallic=B",
                    &object,
                    textures_len,
                );
            }
            self.add_map(&mut material, obj.get("normalTexture"), "normal", "RGB", &object, textures_len);
            self.add_map(&mut material, obj.get("occlusionTexture"), "occlusion", "R", &object, textures_len);
            self.add_map(&mut material, obj.get("emissiveTexture"), "emissive", "RGBA", &object, textures_len);
            self.asset.materials.push(material);
        }
        Ok(())
    }

    fn add_map(
        &mut self,
        material: &mut Material,
        info: Option<&Value>,
        usage: &str,
        channels: &str,
        object: &str,
        textures_len: usize,
    ) {
        let Some(info) = info else { return };
        let Some(info) = info.as_object() else {
            self.find(
                Status::Warning,
                "gltf.material_map",
                format!("{object} {usage}"),
                "Привязка карты не является объектом; привязка пропущена.",
                "Map binding is not an object; the binding is skipped.",
            );
            return;
        };
        let Some(texture) = usize_field(info, "index") else {
            self.find(
                Status::Warning,
                "gltf.material_map",
                format!("{object} {usage}"),
                "Привязка карты без допустимого индекса текстуры; привязка пропущена.",
                "Map binding has no valid texture index; the binding is skipped.",
            );
            return;
        };
        if texture >= textures_len {
            self.find_value(
                Status::Warning,
                "gltf.material_map_ref",
                format!("{object} {usage}"),
                texture,
                "texture",
                "Карта материала ссылается на текстуру вне диапазона; индекс сохранён для аудита.",
                "Material map references an out-of-range texture; the index is kept for audit.",
            );
        }
        let uv = info
            .get("extensions")
            .and_then(|e| e.pointer("/KHR_texture_transform/texCoord"))
            .and_then(usize_of)
            .or_else(|| usize_field(info, "texCoord"))
            .unwrap_or(0);
        let transform =
            info.get("extensions").and_then(|e| e.pointer("/KHR_texture_transform")).and_then(Value::as_object).map(
                |ext| UvTransform {
                    offset: vec2_of(ext, "offset", [0.0, 0.0]),
                    scale: vec2_of(ext, "scale", [1.0, 1.0]),
                    rotation: ext.get("rotation").and_then(Value::as_f64).unwrap_or(0.0),
                },
            );
        material.maps.push(TextureMap {
            usage: usage.to_string(),
            texture,
            uv,
            channels: channels.to_string(),
            transform,
        });
    }

    fn skins(&mut self, root: &Value) -> Result<(), String> {
        let items = array_of(root, "skins");
        let count = items.len().min(MAX_SKINS);
        if items.len() > MAX_SKINS {
            self.find(
                Status::Skipped,
                "gltf.limit",
                "skins".to_string(),
                "Число скинов превышает предел разбора; оставшиеся пропущены.",
                "Skin count exceeds the reading limit; the rest are skipped.",
            );
        }
        let nodes_len = array_of(root, "nodes").len();
        for (index, value) in items.iter().take(count).enumerate() {
            if self.stop() {
                return Err(cancelled_text());
            }
            let object = format!("skin {index}");
            let mut skin = Skin::default();
            let Some(obj) = value.as_object() else {
                self.find(
                    Status::Error,
                    "gltf.skin",
                    object,
                    "Скин не является объектом; слот сохранён пустым.",
                    "Skin is not an object; its slot is kept empty.",
                );
                self.asset.skins.push(skin);
                continue;
            };
            skin.name = string_of(obj, "name");
            if let Some(joints) = obj.get("joints").and_then(Value::as_array) {
                for joint in joints {
                    match usize_of(joint) {
                        Some(j) => {
                            if j >= nodes_len {
                                self.find_value(
                                    Status::Warning,
                                    "gltf.skin_joint_ref",
                                    object.clone(),
                                    j,
                                    "node",
                                    "Сустав скина вне диапазона узлов; индекс сохранён для аудита.",
                                    "Skin joint is out of node range; the index is kept for audit.",
                                );
                            }
                            skin.joints.push(j);
                        }
                        None => {
                            skin.joints.push(usize::MAX);
                            self.find(
                                Status::Error,
                                "gltf.skin_joint_ref",
                                object.clone(),
                                "Индекс сустава задан не целым числом. Проверьте список суставов.",
                                "Joint index is not an integer. Check the joint list.",
                            );
                        }
                    }
                }
            } else if obj.contains_key("joints") {
                self.find(
                    Status::Warning,
                    "gltf.skin",
                    object.clone(),
                    "Суставы скина не являются массивом; список суставов пуст.",
                    "Skin joints are not an array; the joint list is empty.",
                );
            }
            if let Some(root_node) = usize_field(obj, "skeleton") {
                skin.root = Some(root_node);
                if root_node >= nodes_len {
                    self.find_value(
                        Status::Warning,
                        "gltf.skin_root_ref",
                        object.clone(),
                        root_node,
                        "node",
                        "Корень скина вне диапазона узлов; индекс сохранён для аудита.",
                        "Skin skeleton root is out of node range; the index is kept for audit.",
                    );
                }
            }
            if let Some(ibm) = usize_field(obj, "inverseBindMatrices") {
                let iobject = format!("{object} inverseBindMatrices accessor {ibm}");
                if self.doc.accessor_info(ibm).is_ok_and(|i| i.component_type != 5126) {
                    self.find(
                        Status::Error,
                        "gltf.bind_type",
                        iobject.clone(),
                        "Матрицы привязки должны содержать числа FLOAT.",
                        "Inverse bind matrices must use FLOAT.",
                    );
                }
                match self.accessor_matches(ibm, 16, "MAT4") {
                    Some(false) => {
                        self.find(
                            Status::Error,
                            "gltf.accessor_type",
                            iobject.clone(),
                            "Обратные матрицы привязки не являются MAT4; привязки пропущены.",
                            "Inverse bind matrices are not MAT4; bindings are skipped.",
                        );
                    }
                    None => {
                        let _ = self.read_acc(ibm, &iobject);
                    }
                    Some(true) => {}
                }
                if self.accessor_matches(ibm, 16, "MAT4") == Some(true)
                    && let Some(flat) = self.read_acc(ibm, &iobject)
                {
                    if flat.len() / 16 != skin.joints.len() {
                        self.find(
                            Status::Warning,
                            "gltf.skin_bind_count",
                            object.clone(),
                            "Число матриц привязки не совпадает с числом суставов; матрицы сохранены как есть.",
                            "Inverse bind matrix count differs from the joint count; matrices are kept as read.",
                        );
                    }
                    for chunk in flat.as_chunks::<16>().0 {
                        let mut matrix = [0f64; 16];
                        matrix.copy_from_slice(chunk);
                        skin.inverse_bind.push(matrix);
                    }
                }
            }
            self.asset.skins.push(skin);
        }
        Ok(())
    }

    fn clips(&mut self, root: &Value) -> Result<(), String> {
        let items = array_of(root, "animations");
        let count = items.len().min(MAX_CLIPS);
        if items.len() > MAX_CLIPS {
            self.find(
                Status::Skipped,
                "gltf.limit",
                "animations".to_string(),
                "Число клипов превышает предел разбора; оставшиеся пропущены.",
                "Clip count exceeds the reading limit; the rest are skipped.",
            );
        }
        for (ai, value) in items.iter().take(count).enumerate() {
            if self.stop() {
                return Err(cancelled_text());
            }
            let object = format!("animation {ai}");
            let mut clip = Clip::default();
            let Some(obj) = value.as_object() else {
                self.find(
                    Status::Error,
                    "gltf.clip",
                    object,
                    "Анимация не является объектом; слот сохранён пустым.",
                    "Animation is not an object; its slot is kept empty.",
                );
                self.asset.clips.push(clip);
                continue;
            };
            clip.name = string_of(obj, "name");
            // Сэмплеры этого клипа.
            struct Sampler {
                times: Vec<f64>,
                values: Vec<f64>,
                components: usize,
            }
            let mut samplers: Vec<Option<Sampler>> = Vec::new();
            if let Some(list) = obj.get("samplers").and_then(Value::as_array) {
                for (si, svalue) in list.iter().enumerate() {
                    if self.stop() {
                        return Err(cancelled_text());
                    }
                    let s_object = format!("{object} sampler {si}");
                    let Some(sobj) = svalue.as_object() else {
                        self.find(
                            Status::Error,
                            "gltf.clip_sampler",
                            s_object,
                            "Сэмплер не является объектом; каналы на него получат пустые данные.",
                            "Sampler is not an object; its channels get empty data.",
                        );
                        samplers.push(None);
                        continue;
                    };
                    let times = match usize_field(sobj, "input") {
                        Some(input) => {
                            if self.doc.accessor_info(input).is_ok_and(|i| i.component_type != 5126) {
                                self.find(
                                    Status::Error,
                                    "gltf.time_type",
                                    s_object.clone(),
                                    "Времена ключей должны содержать числа FLOAT.",
                                    "Key times must use FLOAT.",
                                );
                            }
                            self.typed_accessor(input, &format!("{s_object} input accessor {input}"), 1, "SCALAR")
                                .unwrap_or_default()
                        }
                        None => {
                            self.find(
                                Status::Warning,
                                "gltf.clip_sampler",
                                s_object.clone(),
                                "Сэмплер без допустимого входного аксессора времени.",
                                "Sampler has no valid time input accessor.",
                            );
                            Vec::new()
                        }
                    };
                    let (values, components) = match usize_field(sobj, "output") {
                        Some(output) => {
                            let comps = self.doc.accessor_info(output).map(|i| i.components).unwrap_or(0);
                            let values = self
                                .read_acc(output, &format!("{s_object} output accessor {output}"))
                                .unwrap_or_default();
                            (values, comps)
                        }
                        None => {
                            self.find(
                                Status::Warning,
                                "gltf.clip_sampler",
                                s_object,
                                "Сэмплер без допустимого выходного аксессора значений.",
                                "Sampler has no valid values output accessor.",
                            );
                            (Vec::new(), 0)
                        }
                    };
                    samplers.push(Some(Sampler { times, values, components }));
                }
            }
            let interpolations: Vec<String> = obj
                .get("samplers")
                .and_then(Value::as_array)
                .map(|list| {
                    list.iter()
                        .map(|v| match v.get("interpolation").and_then(Value::as_str) {
                            Some(s) => s.chars().take(32).collect(),
                            _ => "LINEAR".to_string(),
                        })
                        .collect()
                })
                .unwrap_or_default();
            let mut first: Option<f64> = None;
            let mut last: Option<f64> = None;
            if let Some(channels) = obj.get("channels").and_then(Value::as_array) {
                if channels.len() > MAX_CHANNELS_PER_CLIP {
                    self.find(
                        Status::Skipped,
                        "gltf.limit",
                        object.clone(),
                        "Слишком много каналов. Разделите клип.",
                        "Too many channels. Split this clip.",
                    );
                }
                for (ci, cvalue) in channels.iter().take(MAX_CHANNELS_PER_CLIP).enumerate() {
                    if self.stop() {
                        return Err(cancelled_text());
                    }
                    let c_object = format!("{object} channel {ci}");
                    let mut channel = Channel::default();
                    let Some(cobj) = cvalue.as_object() else {
                        self.find(
                            Status::Warning,
                            "gltf.clip_channel",
                            c_object,
                            "Канал анимации не является объектом; слот сохранён пустым.",
                            "Animation channel is not an object; its slot is kept empty.",
                        );
                        clip.channels.push(channel);
                        continue;
                    };
                    if let Some(target) = cobj.get("target").and_then(Value::as_object) {
                        channel.node = usize_field(target, "node");
                        if target.contains_key("node") && channel.node.is_none() {
                            self.find(
                                Status::Warning,
                                "gltf.clip_channel",
                                c_object.clone(),
                                "Цель канала задаёт узел недопустимым значением.",
                                "Channel target node is an invalid value.",
                            );
                        }
                        channel.path =
                            target.get("path").and_then(Value::as_str).unwrap_or("").chars().take(128).collect();
                    }
                    let sampler_index = usize_field(cobj, "sampler");
                    channel.interpolation = sampler_index
                        .and_then(|si| interpolations.get(si).cloned())
                        .unwrap_or_else(|| "LINEAR".to_string());
                    match sampler_index.and_then(|si| samplers.get(si)).and_then(|s| s.as_ref()) {
                        Some(sampler) => {
                            let components = if channel.path == "weights" { 1 } else { path_components(&channel.path) };
                            if components != 0 && components != sampler.components {
                                self.find(
                                    Status::Error,
                                    "gltf.channel_type",
                                    c_object.clone(),
                                    "Размерность выходного аксессора не соответствует цели канала. Проверьте тип.",
                                    "Output accessor shape does not match the target. Check its type.",
                                );
                            }
                            if !self.charge(sampler.times.len().saturating_add(sampler.values.len()), &c_object) {
                                clip.channels.push(channel);
                                continue;
                            }
                            channel.times = sampler.times.clone();
                            channel.values = sampler.values.clone();
                            channel.components = channel_components(
                                &channel.path,
                                &channel.interpolation,
                                &sampler.times,
                                &sampler.values,
                                sampler.components,
                            );
                        }
                        None => {
                            channel.components = path_components(&channel.path);
                            self.find(
                                Status::Warning,
                                "gltf.clip_channel",
                                c_object,
                                "Канал ссылается на отсутствующий сэмплер; данные канала пусты.",
                                "Channel references a missing sampler; channel data is empty.",
                            );
                        }
                    }
                    if let (Some(f), Some(l)) = (channel.times.first().copied(), channel.times.last().copied()) {
                        first = Some(first.map_or(f, |v: f64| v.min(f)));
                        last = Some(last.map_or(l, |v: f64| v.max(l)));
                    }
                    clip.channels.push(channel);
                }
            }
            clip.start = first.unwrap_or(0.0);
            clip.end = last.unwrap_or(0.0);
            self.asset.clips.push(clip);
        }
        Ok(())
    }

    fn lods(&mut self, root: &Value) -> Result<(), String> {
        let nodes = array_of(root, "nodes");
        let node_count = nodes.len().min(MAX_NODES);
        for (index, value) in nodes.iter().take(node_count).enumerate() {
            if self.stop() {
                return Err(cancelled_text());
            }
            let Some(lod) = value.pointer("/extensions/MSFT_lod") else {
                continue;
            };
            let Some(ids) = lod.get("ids").and_then(Value::as_array) else {
                self.find(
                    Status::Error,
                    "gltf.lod_ref",
                    format!("node {index}"),
                    "У MSFT_lod нет массива ids. Проверьте связи уровней.",
                    "Missing MSFT_lod ids array. Check level links.",
                );
                continue;
            };
            let mut levels = vec![index];
            for id in ids {
                if self.stop() {
                    return Err(cancelled_text());
                }
                match usize_of(id) {
                    Some(n) => {
                        levels.push(n);
                    }
                    None => {
                        levels.push(usize::MAX);
                        self.find(
                            Status::Error,
                            "gltf.lod_ref",
                            format!("node {index}"),
                            "Уровень MSFT_lod задан не целым числом; запись пропущена.",
                            "MSFT_lod level is not an integer; the entry is skipped.",
                        )
                    }
                }
            }
            self.asset.lods.push(Lod {
                name: self.asset.nodes[index].name.clone(),
                levels,
                materials: false,
                inferred: false,
            });
        }
        let materials = array_of(root, "materials");
        for (index, value) in materials.iter().take(MAX_MATERIALS).enumerate() {
            if self.stop() {
                return Err(cancelled_text());
            }
            let Some(lod) = value.pointer("/extensions/MSFT_lod") else {
                continue;
            };
            let Some(ids) = lod.get("ids").and_then(Value::as_array) else {
                self.find(
                    Status::Error,
                    "gltf.lod_ref",
                    format!("material {index}"),
                    "У MSFT_lod нет массива ids. Проверьте связи уровней.",
                    "Missing MSFT_lod ids array. Check level links.",
                );
                continue;
            };
            let mut levels = vec![index];
            for id in ids {
                match usize_of(id) {
                    Some(n) => levels.push(n),
                    None => {
                        levels.push(usize::MAX);
                        self.find(
                            Status::Error,
                            "gltf.lod_ref",
                            format!("material {index}"),
                            "Уровень MSFT_lod материала задан не целым числом; запись пропущена.",
                            "Material MSFT_lod level is not an integer; the entry is skipped.",
                        )
                    }
                }
            }
            let name = self.asset.materials.get(index).map(|m| m.name.clone()).unwrap_or_default();
            self.asset.lods.push(Lod { name, levels, materials: true, inferred: false });
        }
        self.asset.infer_lods();
        Ok(())
    }
}

fn sanitize_joint(raw: f64, reported: &mut bool) -> usize {
    if raw.is_finite() && raw >= 0.0 && raw.fract() == 0.0 && raw <= usize::MAX as f64 {
        raw as usize
    } else {
        *reported = true;
        if raw.is_finite() && raw > 0.0 { raw.min(usize::MAX as f64) as usize } else { 0 }
    }
}

fn ref_field(asset: &mut Asset, obj: &Map<String, Value>, key: &str, object: &str, code: &str) -> Option<usize> {
    match obj.get(key) {
        None => None,
        Some(value) => match usize_of(value) {
            Some(v) => Some(v),
            None => {
                push_finding(
                    &mut asset.findings,
                    Finding::new(
                        Status::Warning,
                        code,
                        object.to_string(),
                        "Ссылка узла задана не целым неотрицательным числом; привязка пропущена.",
                        "Node reference is not a non-negative integer; the binding is skipped.",
                    ),
                );
                None
            }
        },
    }
}

fn morph_weights(value: Option<&Value>) -> Vec<f64> {
    value.and_then(Value::as_array).into_iter().flatten().take(4096).map(|v| v.as_f64().unwrap_or(0.)).collect()
}

pub(crate) fn multiply(a: crate::asset::Matrix, b: crate::asset::Matrix) -> crate::asset::Matrix {
    let mut out = [0f64; 16];
    for col in 0..4 {
        for row in 0..4 {
            out[col * 4 + row] = (0..4).map(|k| a[k * 4 + row] * b[col * 4 + k]).sum();
        }
    }
    out
}

pub(crate) fn trs_matrix(t: [f64; 3], q: [f64; 4], s: [f64; 3]) -> crate::asset::Matrix {
    let (x, y, z, w) = (q[0], q[1], q[2], q[3]);
    // Построчная форма T*R*S, затем в хранение по столбцам.
    let r: [[f64; 3]; 3] = [
        [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y - z * w), 2.0 * (x * z + y * w)],
        [2.0 * (x * y + z * w), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z - x * w)],
        [2.0 * (x * z - y * w), 2.0 * (y * z + x * w), 1.0 - 2.0 * (x * x + y * y)],
    ];
    let mut out = [0f64; 16];
    for row in 0..3 {
        for col in 0..3 {
            out[col * 4 + row] = r[row][col] * s[col];
        }
    }
    out[12] = t[0];
    out[13] = t[1];
    out[14] = t[2];
    out[15] = 1.0;
    out
}

fn array_of<'a>(root: &'a Value, key: &str) -> &'a [Value] {
    match root.get(key) {
        Some(Value::Array(items)) => items,
        _ => &[],
    }
}

fn string_of(obj: &Map<String, Value>, key: &str) -> String {
    obj.get(key).and_then(Value::as_str).unwrap_or("").chars().filter(|c| !c.is_control()).take(256).collect()
}

fn usize_of(value: &Value) -> Option<usize> {
    value.as_u64().and_then(|n| usize::try_from(n).ok())
}

fn usize_field(obj: &Map<String, Value>, key: &str) -> Option<usize> {
    obj.get(key).and_then(usize_of)
}

fn vec2_of(obj: &Map<String, Value>, key: &str, default: [f64; 2]) -> [f64; 2] {
    match obj.get(key).and_then(Value::as_array) {
        Some(list) if list.len() >= 2 => {
            [list[0].as_f64().unwrap_or(default[0]), list[1].as_f64().unwrap_or(default[1])]
        }
        _ => default,
    }
}

fn chunks2(flat: &[f64]) -> Vec<[f64; 2]> {
    flat.as_chunks::<2>().0.to_vec()
}

fn chunks3(flat: &[f64]) -> Vec<[f64; 3]> {
    flat.as_chunks::<3>().0.to_vec()
}

fn chunks4(flat: &[f64]) -> Vec<[f64; 4]> {
    flat.as_chunks::<4>().0.to_vec()
}

fn path_components(path: &str) -> usize {
    match path {
        "translation" | "scale" => 3,
        "rotation" => 4,
        _ => 0,
    }
}

fn channel_components(
    path: &str,
    interpolation: &str,
    times: &[f64],
    values: &[f64],
    accessor_components: usize,
) -> usize {
    // Для CUBICSPLINE на ключ приходятся три ряда (касательные и значение).
    let rows = if interpolation == "CUBICSPLINE" { 3 } else { 1 };
    if path == "weights" {
        let per_key = times.len().saturating_mul(rows);
        if per_key > 0 && values.len().is_multiple_of(per_key) {
            values.len() / per_key
        } else if accessor_components > 0 {
            accessor_components
        } else {
            0
        }
    } else {
        let by_path = path_components(path);
        if by_path > 0 { by_path } else { accessor_components }
    }
}

fn safe_key(uri: &str, index: usize) -> String {
    let segment = uri.rsplit('/').next().unwrap_or("");
    let cleaned: String =
        segment
            .chars()
            .map(|c| {
                if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                    '_'
                } else {
                    c
                }
            })
            .collect();
    let stem = cleaned.trim();
    if stem.is_empty() { format!("image-{index}") } else { stem.to_string() }
}

/// Внешний путь только внутри каталога снимка: зеркалит правила
/// строгого читателя буферов, но для карт и со своими находками.
fn resolve_local_image(base_dir: &Path, uri: &str) -> Result<PathBuf, ()> {
    if uri.is_empty()
        || uri.contains('\\')
        || uri.contains('\0')
        || uri.contains('?')
        || uri.contains('#')
        || uri.starts_with('/')
    {
        return Err(());
    }
    if let Some(colon) = uri.find(':') {
        let slash = uri.find('/').unwrap_or(usize::MAX);
        if colon < slash {
            return Err(());
        }
    }
    let decoded = percent_decode(uri).ok_or(())?;
    if decoded.contains('\\') || decoded.contains('\0') || decoded.starts_with('/') {
        return Err(());
    }
    let mut relative = PathBuf::new();
    for segment in decoded.split('/') {
        match segment {
            "" | "." => {
                if segment.is_empty() && decoded.contains("//") {
                    return Err(());
                }
            }
            ".." => {
                if !relative.pop() {
                    return Err(());
                }
            }
            other => {
                if !crate::resources::valid_component(other) {
                    return Err(());
                }
                relative.push(other);
            }
        }
    }
    if relative.as_os_str().is_empty() {
        return Err(());
    }
    let joined = base_dir.join(&relative);
    let canonical_base = fs::canonicalize(base_dir).map_err(|_| ())?;
    match fs::canonicalize(&joined) {
        Ok(canonical_target) => {
            if !canonical_target.starts_with(&canonical_base) {
                return Err(());
            }
            Ok(canonical_target)
        }
        Err(_) => {
            // Цели нет на месте: лексически путь уже проверен выше.
            // Родитель, если существует, не должен выходить наружу
            // через символическую ссылку; отсутствие цели обработает
            // вызывающий как «файл отсутствует».
            match joined.parent().and_then(|p| fs::canonicalize(p).ok()) {
                Some(parent) if !parent.starts_with(&canonical_base) => Err(()),
                _ => Ok(joined),
            }
        }
    }
}

fn percent_decode(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

pub(crate) fn image_dimensions(data: &[u8]) -> Option<(u32, u32)> {
    if let Ok(size) = imagesize::blob_size(data) {
        return Some((u32::try_from(size.width).unwrap_or(u32::MAX), u32::try_from(size.height).unwrap_or(u32::MAX)));
    }
    // Запасной разбор заголовка PNG, если библиотека его не знает.
    if data.len() >= 24 && &data[..8] == b"\x89PNG\r\n\x1a\n" {
        let w = u32::from_be_bytes(data[16..20].try_into().ok()?);
        let h = u32::from_be_bytes(data[20..24].try_into().ok()?);
        if w > 0 && h > 0 {
            return Some((w, h));
        }
    }
    None
}

pub(crate) fn png_channels(data: &[u8]) -> u8 {
    if data.len() >= 26 && &data[..8] == b"\x89PNG\r\n\x1a\n" && &data[12..16] == b"IHDR" {
        return match data[25] {
            0 => 1,
            2 => 3,
            3 => 1,
            4 => 2,
            6 => 4,
            _ => 0,
        };
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    struct TempDir(PathBuf);
    impl std::ops::Deref for TempDir {
        type Target = Path;
        fn deref(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn test_dir(name: &str) -> TempDir {
        let id = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("faska-gamegltf-{}-{id}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }
    fn f32b(values: &[f32]) -> Vec<u8> {
        values.iter().flat_map(|v| v.to_le_bytes()).collect()
    }
    fn u16b(values: &[u16]) -> Vec<u8> {
        values.iter().flat_map(|v| v.to_le_bytes()).collect()
    }
    fn glb(json: &str, bin: &[u8]) -> Vec<u8> {
        fn chunk(out: &mut Vec<u8>, kind: u32, mut data: Vec<u8>, pad: u8) {
            while !data.len().is_multiple_of(4) {
                data.push(pad);
            }
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&kind.to_le_bytes());
            out.extend_from_slice(&data);
        }
        let mut body = Vec::new();
        chunk(&mut body, 0x4E4F_534A, json.as_bytes().to_vec(), b' ');
        if !bin.is_empty() {
            chunk(&mut body, 0x004E_4942, bin.to_vec(), 0);
        }
        let mut out = Vec::new();
        out.extend_from_slice(b"glTF");
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&((body.len() + 12) as u32).to_le_bytes());
        out.extend_from_slice(&body);
        out
    }
    fn write(path: &Path, bytes: &[u8]) {
        if let Some(p) = path.parent() {
            fs::create_dir_all(p).unwrap();
        }
        fs::write(path, bytes).unwrap();
    }
    fn png_2x1_rgba() -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        out.extend_from_slice(&13u32.to_be_bytes());
        out.extend_from_slice(b"IHDR");
        out.extend_from_slice(&2u32.to_be_bytes());
        out.extend_from_slice(&1u32.to_be_bytes());
        out.extend_from_slice(&[8, 6, 0, 0, 0]);
        out.extend_from_slice(&[0, 0, 0, 0]);
        out
    }

    /// Полноценный GLB: треугольник с нормалью/UV/касательной/цветом,
    /// влияниями (сумма 0.6), морфом, материалом с картой и
    /// трансформацией UV, скином, двумя клиповыми каналами и
    /// явным MSFT_lod из двух узлов.
    #[test]
    fn full_glb_skin_morph_clips_lod_material() {
        let dir = test_dir("full");
        let png = png_2x1_rgba();
        let mut bin: Vec<u8> = Vec::new();
        let mut views: Vec<Value> = Vec::new();
        let mut push = |bytes: &[u8]| {
            views.push(serde_json::json!({"buffer":0,"byteOffset":bin.len(),"byteLength":bytes.len()}));
            bin.extend_from_slice(bytes);
        };
        push(&f32b(&[0., 0., 0., 1., 0., 0., 0., 1., 0.])); // 0 POSITION
        push(&f32b(&[0., 0., 1., 0., 0., 1., 0., 0., 1.])); // 1 NORMAL
        push(&f32b(&[1., 0., 0., 1., 0., 1., 0., 1., 0., 0., 1., 1.])); // 2 TANGENT
        push(&f32b(&[0., 0., 1., 0., 0., 1.])); // 3 TEXCOORD_0
        push(&f32b(&[1., 0., 0., 0., 1., 0., 0., 0., 1.])); // 4 COLOR_0 (VEC3)
        push(&[0u8, 1, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0]); // 5 JOINTS_0 ubyte
        push(&f32b(&[0.6, 0., 0., 0., 0.4, 0.6, 0., 0., 0., 0., 0., 0.])); // 6 WEIGHTS_0
        push(&u16b(&[0, 1, 2])); // 7 indices
        push(&f32b(&[0., 0., 1., 0., 0., 1., 0., 1., 0.])); // 8 morph POSITION
        push(&png); // 9 image bufferView
        push(&f32b(&[1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.])); // 10 IBM MAT4 (identity)
        push(&f32b(&[0., 1.])); // 11 times
        push(&f32b(&[0., 0., 0., 1., 0., 0., 0., 1.])); // 12 rotation values
        push(&f32b(&[0., 0., 0., 0., 0., 0.])); // 13 weights CUBICSPLINE (2 ключа * 3 ряда * 1 вес)
        let mut doc = serde_json::json!({
            "asset":{"version":"2.0"},"scene":0,
            "scenes":[{"nodes":[0,2]}],
            "nodes":[
                {"name":"root","children":[1],"extensions":{"MSFT_lod":{"ids":[2]}}},
                {"name":"joint","translation":[2,0,0]},
                {"name":"low","mesh":1,"translation":[5,0,0]}
            ],
            "meshes":[
                {"name":"tri","extras":{"targetNames":["smile"]},
                 "primitives":[{"attributes":{"POSITION":0,"NORMAL":1,"TANGENT":2,"TEXCOORD_0":3,"COLOR_0":4,"JOINTS_0":5,"WEIGHTS_0":6},
                                 "indices":7,"material":0,
                                 "targets":[{"POSITION":8}]}]},
                {"name":"low","primitives":[{"attributes":{"POSITION":0}}]}
            ],
            "materials":[{"name":"mat","alphaMode":"MASK","alphaCutoff":0.25,"doubleSided":true,
                "pbrMetallicRoughness":{"baseColorFactor":[1,0.5,0.25,1],
                    "baseColorTexture":{"index":0,"texCoord":0,"extensions":{"KHR_texture_transform":{"offset":[0.5,0],"scale":[2,2],"rotation":0.5}}}}}],
            "textures":[{"source":0,"name":"base"}],
            "images":[{"name":"base.png","bufferView":9,"mimeType":"image/png"}],
            "skins":[{"name":"skin","joints":[1],"inverseBindMatrices":9,"skeleton":1}],
            "animations":[{"name":"wave",
                "samplers":[
                    {"input":10,"interpolation":"LINEAR","output":11},
                    {"input":10,"interpolation":"CUBICSPLINE","output":12}],
                "channels":[
                    {"sampler":0,"target":{"node":1,"path":"rotation"}},
                    {"sampler":1,"target":{"node":0,"path":"weights"}}]}],
            "accessors":[
                {"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"},
                {"bufferView":1,"componentType":5126,"count":3,"type":"VEC3"},
                {"bufferView":2,"componentType":5126,"count":3,"type":"VEC4"},
                {"bufferView":3,"componentType":5126,"count":3,"type":"VEC2"},
                {"bufferView":4,"componentType":5126,"count":3,"type":"VEC3"},
                {"bufferView":5,"componentType":5121,"count":3,"type":"VEC4"},
                {"bufferView":6,"componentType":5126,"count":3,"type":"VEC4"},
                {"bufferView":7,"componentType":5123,"count":3,"type":"SCALAR"},
                {"bufferView":8,"componentType":5126,"count":3,"type":"VEC3"},
                {"bufferView":10,"componentType":5126,"count":1,"type":"MAT4"},
                {"bufferView":11,"componentType":5126,"count":2,"type":"SCALAR"},
                {"bufferView":12,"componentType":5126,"count":2,"type":"VEC4"},
                {"bufferView":13,"componentType":5126,"count":6,"type":"SCALAR"}
            ],
            "bufferViews":[],
            "buffers":[{"byteLength":0}]
        });
        doc["bufferViews"] = Value::Array(views);
        doc["buffers"][0]["byteLength"] = bin.len().into();
        let path = dir.join("full.glb");
        write(&path, &glb(&doc.to_string(), &bin));
        let asset = read(&path, &|| false).expect("полный GLB обязан читаться");
        assert_eq!(asset.format, "GLB");
        assert_eq!(asset.nodes.len(), 3);
        assert_eq!(asset.nodes[1].parent, Some(0));
        assert!(asset.nodes.iter().all(|n| n.active));
        assert_eq!(asset.nodes[1].world[12], 2.0);
        assert_eq!(asset.nodes[2].world[12], 5.0);
        let prim = &asset.meshes[0].primitives[0];
        assert_eq!(prim.positions.len(), 3);
        assert_eq!(prim.indices, vec![0, 1, 2]);
        assert!(!prim.per_corner);
        assert_eq!(prim.normals.len(), 3);
        assert_eq!(prim.tangents[0], [1., 0., 0., 1.]);
        assert_eq!(prim.uvs[0][1], [1., 0.]);
        assert_eq!(prim.colors[0], [1., 0., 0., 1.]);
        assert_eq!(prim.influences.len(), 3);
        assert_eq!(prim.influences[0][0].joint, 0);
        assert!((prim.influences[0][0].weight - 0.6).abs() < 1e-6, "вес до нормализации");
        assert_eq!(prim.material, Some(0));
        assert_eq!(prim.morphs.len(), 1);
        assert_eq!(prim.morphs[0].name, "smile");
        assert_eq!(prim.morphs[0].positions[0], [0., 0., 1.]);
        assert!(!prim.incomplete);
        let mat = &asset.materials[0];
        assert_eq!(mat.alpha, Alpha::Mask);
        assert_eq!(mat.cutoff, 0.25);
        assert!(mat.double_sided);
        assert_eq!(mat.color, [1., 0.5, 0.25, 1.]);
        assert_eq!(mat.maps.len(), 1);
        assert_eq!(mat.maps[0].usage, "baseColor");
        assert_eq!(mat.maps[0].texture, 0);
        let tr = mat.maps[0].transform.expect("трансформация UV");
        assert_eq!(tr.offset, [0.5, 0.0]);
        assert_eq!(tr.scale, [2.0, 2.0]);
        assert_eq!(tr.rotation, 0.5);
        let tex = &asset.textures[0];
        assert_eq!(tex.name, "base");
        assert_eq!(tex.key, "image-0");
        assert_eq!((tex.width, tex.height), (2, 1));
        assert_eq!(tex.channels, 4);
        assert_eq!(tex.bytes as usize, png.len());
        assert_eq!(tex.data.len(), png.len());
        assert!(!tex.missing && !tex.damaged);
        assert_eq!(asset.skins[0].joints, vec![1]);
        assert_eq!(asset.skins[0].root, Some(1));
        assert_eq!(asset.skins[0].inverse_bind.len(), 1);
        assert_eq!(asset.skins[0].inverse_bind[0], IDENTITY);
        assert_eq!(asset.clips.len(), 1);
        assert_eq!(asset.clips[0].name, "wave");
        assert_eq!((asset.clips[0].start, asset.clips[0].end), (0.0, 1.0));
        let ch0 = &asset.clips[0].channels[0];
        assert_eq!(ch0.node, Some(1));
        assert_eq!(ch0.path, "rotation");
        assert_eq!(ch0.interpolation, "LINEAR");
        assert_eq!(ch0.components, 4);
        assert_eq!(ch0.values.len(), 8);
        let ch1 = &asset.clips[0].channels[1];
        assert_eq!(ch1.path, "weights");
        assert_eq!(ch1.interpolation, "CUBICSPLINE");
        assert_eq!(ch1.components, 1);
        assert_eq!(ch1.values.len(), 6);
        assert_eq!(asset.lods.len(), 1);
        assert_eq!(asset.lods[0].levels, vec![0, 2]);
        assert!(!asset.lods[0].inferred && !asset.lods[0].materials);
        assert!(
            asset.findings.iter().all(|f| f.status != Status::Error),
            "находки: {:?}",
            asset.findings.iter().map(|f| &f.code).collect::<Vec<_>>()
        );
    }

    #[test]
    fn external_sparse_and_interleaved() {
        let dir = test_dir("external");
        // Interleaved: POS(3)+NORMAL(3) float, stride 24.
        let mut interleaved = Vec::new();
        for (p, n) in [([0f32, 0., 0.], [0f32, 0., 1.]), ([3., 0., 0.], [0., 0., 1.]), ([0., 1., 0.], [0., 0., 1.])] {
            interleaved.extend_from_slice(&f32b(&p));
            interleaved.extend_from_slice(&f32b(&n));
        }
        // Sparse morph positions: indices u16 [0,2], values 2*VEC3.
        let sparse_idx = u16b(&[0, 2]);
        let sparse_vals = f32b(&[9., 9., 9., 8., 8., 8.]);
        let mut bin = interleaved.clone();
        let idx_off = bin.len();
        bin.extend_from_slice(&sparse_idx);
        let vals_off = bin.len();
        bin.extend_from_slice(&sparse_vals);
        write(&dir.join("geom.bin"), &bin);
        let json = format!(
            r#"{{"asset":{{"version":"2.0"}},"scenes":[{{"nodes":[0]}}],
            "nodes":[{{"mesh":0}}],
            "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0,"NORMAL":1}},"targets":[{{"POSITION":2}}]}}]}}],
            "accessors":[
                {{"bufferView":0,"byteOffset":0,"componentType":5126,"count":3,"type":"VEC3"}},
                {{"bufferView":0,"byteOffset":12,"componentType":5126,"count":3,"type":"VEC3"}},
                {{"componentType":5126,"count":3,"type":"VEC3","sparse":{{"count":2,"indices":{{"bufferView":1,"componentType":5123}},"values":{{"bufferView":2}}}}}}
            ],
            "bufferViews":[
                {{"buffer":0,"byteOffset":0,"byteLength":{},"byteStride":24}},
                {{"buffer":0,"byteOffset":{idx_off},"byteLength":{}}},
                {{"buffer":0,"byteOffset":{vals_off},"byteLength":{}}}
            ],
            "buffers":[{{"uri":"geom.bin","byteLength":{}}}]}}"#,
            interleaved.len(),
            sparse_idx.len(),
            sparse_vals.len(),
            bin.len()
        );
        let path = dir.join("model.gltf");
        write(&path, json.as_bytes());
        let asset = read(&path, &|| false).expect("внешний glTF");
        assert_eq!(asset.format, "glTF");
        let prim = &asset.meshes[0].primitives[0];
        assert_eq!(prim.positions[1], [3., 0., 0.]);
        assert_eq!(prim.normals[2], [0., 0., 1.]);
        assert_eq!(prim.morphs[0].positions[0], [9., 9., 9.]);
        assert_eq!(prim.morphs[0].positions[1], [0., 0., 0.]);
        assert_eq!(prim.morphs[0].positions[2], [8., 8., 8.]);
    }

    #[test]
    fn partial_damage_preserves_other_objects() {
        let dir = test_dir("partial");
        let mut bin = f32b(&[0., 0., 0., 1., 0., 0., 0., 1., 0.]); // prim1 positions 36 bytes at 0
        let bad_off = bin.len();
        bin.extend_from_slice(&f32b(&[5., 5., 5.])); // prim0 accessor needs 36 but bv only 12
        let json = format!(
            r#"{{"asset":{{"version":"2.0"}},"scenes":[{{"nodes":[0]}}],
            "nodes":[{{"mesh":0}}],
            "meshes":[{{"primitives":[
                {{"attributes":{{"POSITION":0}},"material":7}},
                {{"attributes":{{"POSITION":1}}}}
            ]}}],
            "materials":[],
            "textures":[{{"source":0}}],
            "images":[{{"name":"gone.png","uri":"gone.png"}}],
            "accessors":[
                {{"bufferView":1,"componentType":5126,"count":3,"type":"VEC3"}},
                {{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"}}
            ],
            "bufferViews":[
                {{"buffer":0,"byteOffset":0,"byteLength":36}},
                {{"buffer":0,"byteOffset":{bad_off},"byteLength":12}}
            ],
            "buffers":[{{"byteLength":{}}}]}}"#,
            bin.len()
        );
        let path = dir.join("partial.glb");
        write(&path, &glb(&json, &bin));
        let asset = read(&path, &|| false).expect("частично повреждённый GLB всё ещё читается");
        let prims = &asset.meshes[0].primitives;
        assert_eq!(prims.len(), 2);
        assert!(prims[0].incomplete && prims[0].positions.is_empty());
        assert_eq!(prims[0].material, Some(7), "неверная ссылка сохранена");
        assert!(!prims[1].incomplete);
        assert_eq!(prims[1].positions[1], [1., 0., 0.]);
        assert!(asset.textures[0].missing);
        assert_eq!(asset.textures[0].name, "gone.png");
        let codes: Vec<&str> = asset.findings.iter().map(|f| f.code.as_str()).collect();
        assert!(codes.contains(&"gltf.accessor"), "{codes:?}");
        assert!(codes.contains(&"gltf.image_missing"), "{codes:?}");
        assert!(codes.contains(&"gltf.material_ref"), "{codes:?}");
        for f in &asset.findings {
            assert!(
                !f.ru.contains(dir.to_str().unwrap()) && !f.en.contains("gone.png"),
                "путь/uri не должны попадать в находки: {} {}",
                f.ru,
                f.en
            );
            assert!(!f.object.contains("gone"), "адрес объекта безопасен");
        }
    }

    #[test]
    fn complete_draco_copy_and_partial_replacement() {
        let dir = test_dir("draco-copy");
        let file = dir.join("packed.glb");
        let mut bin = f32b(&[4., 7., 1., 0., 1., 0., 1., 0., 0., 0., 0., 1., 0., 0., 1., 0., 0., 1.]);
        bin.extend_from_slice(&[0, 1, 2, 0, 42, 42, 42, 42]);
        let mut root = serde_json::json!({
            "asset":{"version":"2.0"}, "nodes":[{"mesh":0}], "scenes":[{"nodes":[0]}],
            "meshes":[{"primitives":[{"indices":2,"attributes":{"POSITION":0,"NORMAL":1},
                "extensions":{"KHR_draco_mesh_compression":{"bufferView":3,"attributes":{"POSITION":7,"NORMAL":8}}}}]}],
            "buffers":[{"byteLength":80}],
            "bufferViews":[{"buffer":0,"byteLength":36},{"buffer":0,"byteOffset":36,"byteLength":36},
                {"buffer":0,"byteOffset":72,"byteLength":3},{"buffer":0,"byteOffset":76,"byteLength":4}],
            "accessors":[{"bufferView":0,"type":"VEC3","count":3,"componentType":5126},
                {"bufferView":1,"type":"VEC3","count":3,"componentType":5126},
                {"bufferView":2,"type":"SCALAR","count":3,"componentType":5121}]
        });
        write(&file, &glb(&root.to_string(), &bin));
        let asset = read(&file, &|| false).unwrap();
        let p = &asset.meshes[0].primitives[0];
        assert!(!p.incomplete);
        assert_eq!(p.positions[0], [4., 7., 1.]);
        assert_eq!(p.indices, [0, 1, 2]);
        assert!(asset.findings.iter().any(|f| f.code == "gltf.draco_fallback"));
        for i in 0..3usize {
            root["accessors"][i].as_object_mut().unwrap().remove("bufferView");
            write(&file, &glb(&root.to_string(), &bin));
            let asset = read(&file, &|| false).unwrap();
            assert!(asset.meshes[0].primitives[0].incomplete);
            assert!(asset.findings.iter().any(|f| f.code == "gltf.draco" && f.status == Status::Skipped));
            root["accessors"][i]["bufferView"] = Value::from(i);
        }
    }

    #[test]
    fn stable_uv_numbers_active_scene_modes_and_data_uri() {
        let dir = test_dir("slots");
        let file = dir.join("slots.gltf");
        let bin = f32b(&[0., 0., 0., 0., 1., 0., 1., 0., 0., 0., 0., 1., 0., 1., 1.]);
        let primitives: Vec<_> = (0..=6)
            .map(|mode| {
                serde_json::json!({
                    "mode":mode,"attributes":{"POSITION":0,"TEXCOORD_1":1,"JOINTS_0":2,"WEIGHTS_1":3}
                })
            })
            .collect();
        let root = serde_json::json!({
            "asset":{"version":"2.0"}, "nodes":[{"mesh":0},{"children":[2],"translation":[1,0,0]},{"mesh":0,"translation":[0,2,0]}],
            "scene":1,"scenes":[{"nodes":[0]},{"nodes":[1]}],
            "meshes":[{"primitives":primitives}],
            "buffers":[{"byteLength":60,"uri":format!("data:application/octet-stream;base64,{}",BASE64_STANDARD.encode(&bin))}],
            "bufferViews":[{"buffer":0,"byteLength":36},{"buffer":0,"byteOffset":36,"byteLength":24}],
            "accessors":[{"bufferView":0,"type":"VEC3","count":3,"componentType":5126},
                {"bufferView":1,"type":"VEC2","count":3,"componentType":5126}]
        });
        write(&file, root.to_string().as_bytes());
        let asset = read(&file, &|| false).unwrap();
        assert!(!asset.nodes[0].active && asset.nodes[2].active);
        assert_eq!(&asset.nodes[2].world[12..15], &[1., 2., 0.]);
        let mesh = &asset.meshes[0];
        assert_eq!(
            mesh.primitives.iter().map(|p| p.mode).collect::<Vec<_>>(),
            [
                Mode::Points,
                Mode::Lines,
                Mode::LineLoop,
                Mode::LineStrip,
                Mode::Triangles,
                Mode::TriangleStrip,
                Mode::TriangleFan
            ]
        );
        assert!(mesh.primitives[0].uvs[0].is_empty());
        assert_eq!(mesh.primitives[0].uvs[1][2], [1., 1.]);
        assert!(mesh.primitives[0].influences.is_empty());
        assert!(asset.findings.iter().any(|f| f.code == "gltf.influences"));
    }

    #[test]
    fn draco_skipped_meshopt_fallback_rules() {
        let dir = test_dir("compressed");
        // Draco-примитив с выдуманными атрибутами.
        let bin = f32b(&[0., 0., 0.]);
        let draco = r#"{"asset":{"version":"2.0"},"scenes":[{"nodes":[0]}],
            "nodes":[{"mesh":0}],
            "meshes":[{"primitives":[{"attributes":{"POSITION":0},"material":0,
                "extensions":{"KHR_draco_mesh_compression":{"bufferView":0,"attributes":{"POSITION":0}}}}]}],
            "materials":[{"name":"m"}],
            "accessors":[{"bufferView":0,"componentType":5126,"count":1,"type":"VEC3"}],
            "bufferViews":[{"buffer":0,"byteLength":12}],
            "buffers":[{"byteLength":12}]}"#;
        let path = dir.join("draco.glb");
        write(&path, &glb(draco, &bin));
        let asset = read(&path, &|| false).unwrap();
        let prim = &asset.meshes[0].primitives[0];
        assert!(prim.incomplete && prim.positions.is_empty());
        assert_eq!(prim.material, Some(0));
        assert!(asset.findings.iter().any(|f| f.code == "gltf.draco"));

        // Meshopt без резервной копии (fallback=true в буфере) → пропуск.
        let bin2 = f32b(&[1., 2., 3., 0., 0.]);
        let make = |fallback: bool| -> String {
            let buf_ext = if fallback { r#","extensions":{"EXT_meshopt_compression":{"fallback":true}}"# } else { "" };
            format!(
                r#"{{"asset":{{"version":"2.0"}},"scenes":[{{"nodes":[0]}}],
                "nodes":[{{"mesh":0}}],
                "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}}}}]}}],
                "accessors":[{{"bufferView":0,"componentType":5126,"count":1,"type":"VEC3"}}],
                "bufferViews":[{{"buffer":0,"byteOffset":0,"byteLength":12,
                    "extensions":{{"EXT_meshopt_compression":{{"buffer":0,"byteOffset":14,"byteLength":6,"count":1,"byteStride":12}}}}}}],
                "buffers":[{{"byteLength":20{buf_ext}}}]}}"#
            )
        };
        let path2 = dir.join("no-fallback.glb");
        write(&path2, &glb(&make(true), &bin2));
        let asset = read(&path2, &|| false).unwrap();
        assert!(asset.meshes[0].primitives[0].incomplete);
        assert!(
            asset.findings.iter().any(|f| f.code == "gltf.meshopt"),
            "{:?}",
            asset.findings.iter().map(|f| &f.code).collect::<Vec<_>>()
        );

        let path3 = dir.join("full-fallback.glb");
        write(&path3, &glb(&make(false), &bin2));
        let asset = read(&path3, &|| false).unwrap();
        assert_eq!(asset.meshes[0].primitives[0].positions, vec![[1., 2., 3.]]);
    }

    #[test]
    fn inferred_lod_and_node_cycle() {
        let dir = test_dir("lod");
        let bin = f32b(&[0., 0., 0.]);
        let json = r#"{"asset":{"version":"2.0"},"scenes":[{"nodes":[0,1,4]}],
            "nodes":[
                {"mesh":0,"children":[1]},
                {"mesh":1,"children":[0]},
                {"mesh":2},
                {"name":"unit_LOD9_out"},
                {"mesh":3,"extensions":{"MSFT_lod":{"ids":[0]}}}
            ],
            "meshes":[
                {"name":"unit_LOD0","primitives":[{"attributes":{"POSITION":0}}]},
                {"name":"unit_LOD1","primitives":[{"attributes":{"POSITION":0}}]},
                {"name":"unit_LOD2","primitives":[{"attributes":{"POSITION":0}}]},
                {"name":"other","primitives":[{"attributes":{"POSITION":0}}]}
            ],
            "accessors":[{"bufferView":0,"componentType":5126,"count":1,"type":"VEC3"}],
            "bufferViews":[{"buffer":0,"byteLength":12}],
            "buffers":[{"byteLength":12}]}"#;
        let path = dir.join("lod.glb");
        write(&path, &glb(json, &bin));
        let asset = read(&path, &|| false).expect("цикл узлов не должен блокировать чтение");
        assert_eq!(asset.nodes.len(), 5);
        assert!(asset.findings.iter().any(|f| f.code == "gltf.node_cycle"));
        let inferred: Vec<_> = asset.lods.iter().filter(|l| l.inferred).collect();
        assert_eq!(inferred.len(), 1, "группы: {:?}", asset.lods);
        assert_eq!(inferred[0].name, "unit");
        // Узлы явной цепочки (4 и её цель 0) исключены из предполагаемой;
        // остаются узлы 1 и 2 по именам мешей unit_LOD1/unit_LOD2.
        assert_eq!(inferred[0].levels, vec![1, 2]);
        let explicit: Vec<_> = asset.lods.iter().filter(|l| !l.inferred).collect();
        assert_eq!(explicit.len(), 1);
        assert_eq!(explicit[0].levels, vec![4, 0]);
    }

    #[test]
    fn cancelled_and_nonfinite_preserved() {
        let dir = test_dir("cancel");
        let bin = f32b(&[f32::NAN, 0., 0.]);
        let json = r#"{"asset":{"version":"2.0"},"scenes":[{"nodes":[0]}],
            "nodes":[{"mesh":0}],
            "meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],
            "accessors":[{"bufferView":0,"componentType":5126,"count":1,"type":"VEC3"}],
            "bufferViews":[{"buffer":0,"byteLength":12}],
            "buffers":[{"byteLength":12}]}"#;
        let path = dir.join("nan.glb");
        write(&path, &glb(json, &bin));
        assert!(read(&path, &|| true).is_err(), "отмена обязательна");
        let asset = read(&path, &|| false).unwrap();
        assert!(asset.meshes[0].primitives[0].positions[0][0].is_nan(), "неконечное значение сохранено");
        let mut asset = Asset { nodes: vec![Node::default()], ..Default::default() };
        for (name, want) in [("unit_lod12", Some(("unit".to_string(), 12))), ("LOD3", None), ("plain", None)] {
            asset.nodes[0].name = name.into();
            assert_eq!(asset.lod_label(0), want);
        }
    }
}
