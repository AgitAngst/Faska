//! Ограниченный разбор GLB/glTF 2.0 для габаритов модели (задача 5.1).
//!
//! Публичный контракт: [`dimensions`] возвращает длины вдоль осей сцены
//! `[dx, dy, dz]` по фактически используемым позициям активной сцены с учётом
//! иерархии узлов, трансформаций, повторного использования мешей (экземпляров)
//! и индексов примитивов. Метаданные `min`/`max` аксессоров не используются:
//! границы всегда пересчитываются из координат.
//!
//! Документ ([`GltfDocument`]) можно загрузить один раз и переиспользовать:
//! сырой JSON, буферы по требованию и декодированные аксессоры доступны
//! следующему этапу (аудит игровых ресурсов); сам аудит здесь не реализован.
//!
//! Ограничения и явные отказы: сжатые примитивы (Draco) и сжатые
//! `bufferView` (meshopt) не декодируются — при их использовании в активной
//! сцене возвращается ошибка, а не неполные габариты. Поза — исходная:
//! скининг и морф-цели не применяются, базовые `POSITION` берутся как есть.
//! Неиндексированные примитивы учитывают все позиции аксессора, индексированные
//! — только те вершины, на которые ссылаются индексы.

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64_STANDARD};
use serde_json::Value;

/// Верхняя граница входного файла (GLB или JSON glTF).
pub const MAX_FILE_BYTES: u64 = 512 * 1024 * 1024;
/// Верхняя граница одного буфера.
pub const MAX_BUFFER_BYTES: u64 = 512 * 1024 * 1024;
/// Суммарный объём загруженных в память буферов.
pub const MAX_TOTAL_BUFFER_BYTES: u64 = 1024 * 1024 * 1024;
/// Сколько буферов допустимо объявить в документе.
pub const MAX_BUFFERS: usize = 4096;
/// Сколько элементов в массивах документа допустимо объявить.
pub const MAX_DOCUMENT_ITEMS: usize = 1_000_000;
/// Сколько элементов в одном аксессоре допустимо декодировать.
pub const MAX_ACCESSOR_COUNT: usize = 32_000_000;
/// Сколько преобразованных позиций допустимо обработать за один расчёт.
pub const MAX_POSITIONS_PROCESSED: usize = 64_000_000;
/// Сколько посещений узлов допустимо за один расчёт (защита от взрывного DAG).
pub const MAX_NODE_VISITS: usize = 200_000;
/// Глубина иерархии узлов.
pub const MAX_NODE_DEPTH: usize = 256;
/// Максимальный `byteStride` (по спецификации glTF — не больше 252).
pub const MAX_BYTE_STRIDE: usize = 252;

const GLB_MAGIC: &[u8; 4] = b"glTF";
const CHUNK_JSON: u32 = 0x4E4F_534A;
const CHUNK_BIN: u32 = 0x004E_4942;

type Mat4 = [[f64; 4]; 4];

/// Сведения об аксессоре, достаточные для повторного использования на
/// следующем этапе. Декодирование выполняет
/// [`GltfDocument::read_accessor`].
#[derive(Debug, Clone)]
pub struct AccessorInfo {
    pub component_type: u32,
    pub count: usize,
    /// Число компонентов в элементе (1–4 для скалярных/векторных типов).
    pub components: usize,
    pub type_name: String,
    pub buffer_view: Option<usize>,
    pub byte_offset: usize,
    pub normalized: bool,
    /// Число разреженных замен; 0, если `sparse` отсутствует.
    pub sparse_count: usize,
}

struct BufferViewInfo {
    buffer: usize,
    byte_offset: usize,
    byte_length: usize,
    byte_stride: Option<usize>,
}

/// Загруженный документ glTF/GLB: JSON плюс ленивая загрузка буферов.
/// Внешние буферы читаются только при обращении к связанным аксессорам и
/// только из каталога модели (см. проверку локальности в `resolve_local`).
pub struct GltfDocument {
    json: Value,
    fallback: bool,
    source_path: PathBuf,
    base_dir: PathBuf,
    glb_bin: Option<Rc<[u8]>>,
    buffers: RefCell<Vec<Option<Rc<[u8]>>>>,
}

impl GltfDocument {
    /// В режиме проверки можно использовать сохранённые обычные данные.
    /// Внешние и встроенные буферы при этом проходят те же проверки длины.
    pub fn load_with_fallback(path: &Path) -> Result<Self, String> {
        let mut doc = Self::load(path)?;
        doc.fallback = true;
        Ok(doc)
    }

    /// Загружает и разбирает GLB (по сигнатуре) или JSON glTF по пути копии
    /// файла из снимка ресурсов. Сам документ не валидируется целиком:
    /// проверяются только используемые при расчёте связи.
    pub fn load(path: &Path) -> Result<GltfDocument, String> {
        let meta = fs::metadata(path).map_err(|e| format!("модель недоступна для чтения: {e}"))?;
        if !meta.is_file() {
            return Err("модель не является обычным файлом".to_string());
        }
        if meta.len() > MAX_FILE_BYTES {
            return Err(format!("файл модели ({}) больше ограничения {MAX_FILE_BYTES} байт", meta.len()));
        }
        let bytes = read_bounded(path, meta.len().min(MAX_FILE_BYTES) as usize)?;
        let (json, glb_bin) = if bytes.starts_with(GLB_MAGIC) {
            let (json, bin) = parse_glb(&bytes)?;
            (json, bin.map(Rc::from))
        } else {
            (parse_json(&bytes)?, None)
        };
        let buffer_count = array_len(&json, "buffers")?;
        if buffer_count > MAX_BUFFERS {
            return Err(format!("в документе {buffer_count} буферов, больше ограничения {MAX_BUFFERS}"));
        }
        Ok(GltfDocument {
            json,
            fallback: false,
            source_path: path.to_path_buf(),
            base_dir: path
                .parent()
                .map(Path::to_path_buf)
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| PathBuf::from(".")),
            glb_bin,
            buffers: RefCell::new(vec![None; buffer_count]),
        })
    }

    /// Путь загруженной копии модели.
    pub fn source_path(&self) -> &Path {
        &self.source_path
    }

    /// Корень JSON-документа модели.
    pub fn json(&self) -> &Value {
        &self.json
    }

    pub fn buffer_count(&self) -> Result<usize, String> {
        array_len(&self.json, "buffers")
    }

    pub fn buffer_view_count(&self) -> Result<usize, String> {
        array_len(&self.json, "bufferViews")
    }

    pub fn accessor_count(&self) -> Result<usize, String> {
        array_len(&self.json, "accessors")
    }

    pub fn node_count(&self) -> Result<usize, String> {
        array_len(&self.json, "nodes")
    }

    pub fn mesh_count(&self) -> Result<usize, String> {
        array_len(&self.json, "meshes")
    }

    pub fn scene_count(&self) -> Result<usize, String> {
        array_len(&self.json, "scenes")
    }

    /// Возвращает буфер целиком (обрезанный до объявленного `byteLength`).
    /// Внешний файл при этом обязан находиться в каталоге модели.
    pub fn buffer(&self, index: usize) -> Result<Rc<[u8]>, String> {
        let buffers = self.buffer_at("buffers", index)?;
        let obj = buffers.as_object().ok_or_else(|| format!("буфер {index} не является объектом"))?;
        let byte_length = required_usize(obj, "byteLength", &format!("буфер {index}"))?;
        if byte_length as u64 > MAX_BUFFER_BYTES {
            return Err(format!("буфер {index}: объявленная длина больше ограничения {MAX_BUFFER_BYTES} байт"));
        }
        // Горячий путь: уже загружен.
        if let Some(data) = self.buffers.borrow()[index].clone() {
            return Ok(data);
        }
        let loaded: Vec<u8> = match obj.get("uri") {
            None if index != 0 => return Err(format!("буфер {index}: BIN разрешён только для буфера 0")),
            None => match &self.glb_bin {
                Some(bin) => {
                    if byte_length > bin.len() {
                        return Err(format!("буфер {index}: BIN-чанк короче объявленных {byte_length} байт"));
                    }
                    bin[..byte_length].to_vec()
                }
                None => {
                    return Err(format!("буфер {index}: нет uri, но документ не GLB с BIN-чанком"));
                }
            },
            Some(uri_value) => {
                let uri = uri_value.as_str().ok_or_else(|| format!("буфер {index}: uri не является строкой"))?;
                if let Some(data_uri) = uri.strip_prefix("data:") {
                    let decoded = decode_data_uri(data_uri, index)?;
                    if decoded.len() < byte_length {
                        return Err(format!("буфер {index}: встроенные данные короче объявленных {byte_length} байт"));
                    }
                    decoded[..byte_length].to_vec()
                } else {
                    let target = resolve_local(&self.base_dir, uri, index)?;
                    let target_meta =
                        fs::metadata(&target).map_err(|e| format!("буфер {index}: внешний файл недоступен: {e}"))?;
                    if target_meta.len() < byte_length as u64 {
                        return Err(format!("буфер {index}: внешний файл короче объявленных {byte_length} байт"));
                    }
                    read_prefix(&target, byte_length)?
                }
            }
        };
        let total: usize = self.buffers.borrow().iter().filter_map(|slot| slot.as_ref().map(|d| d.len())).sum();
        if total + loaded.len() > MAX_TOTAL_BUFFER_BYTES as usize {
            return Err("суммарный объём загруженных буферов превышен".to_string());
        }
        let rc: Rc<[u8]> = Rc::from(loaded);
        self.buffers.borrow_mut()[index] = Some(rc.clone());
        Ok(rc)
    }

    /// Сведения об аксессоре по индексу с проверкой ссылок и пределов.
    pub fn accessor_info(&self, index: usize) -> Result<AccessorInfo, String> {
        let accessors = self.array_at("accessors", index, "аксессор")?;
        let obj = accessors.as_object().ok_or_else(|| format!("аксессор {index} не является объектом"))?;
        let component_type = required_u32(obj, "componentType", &format!("аксессор {index}"))?;
        component_size_bytes(component_type)
            .ok_or_else(|| format!("аксессор {index}: неподдерживаемый componentType {component_type}"))?;
        let type_name = obj
            .get("type")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("аксессор {index}: нет строки type"))?
            .to_string();
        let components = components_for_type(&type_name)
            .ok_or_else(|| format!("аксессор {index}: неподдерживаемый type {type_name:?}"))?;
        let count = required_usize(obj, "count", &format!("аксессор {index}"))?;
        if count > MAX_ACCESSOR_COUNT {
            return Err(format!("аксессор {index}: count {count} больше ограничения {MAX_ACCESSOR_COUNT}"));
        }
        let normalized = optional_bool(obj, "normalized", false)?;
        if normalized && component_type == 5126 {
            return Err(format!("аксессор {index}: normalized недопустимо для float"));
        }
        let buffer_view = optional_usize(obj, "bufferView")?;
        if let Some(bv) = buffer_view {
            // Ссылка обязана существовать; содержимое проверяет чтение.
            let _ = self.buffer_view_info(bv)?;
        }
        let byte_offset = optional_usize(obj, "byteOffset")?.unwrap_or(0);
        let sparse_count = match obj.get("sparse") {
            None => 0,
            Some(sparse) => {
                let sparse_obj =
                    sparse.as_object().ok_or_else(|| format!("аксессор {index}: sparse не является объектом"))?;
                let sparse_count = required_usize(sparse_obj, "count", &format!("аксессор {index} sparse"))?;
                if sparse_count > count {
                    return Err(format!("аксессор {index}: sparse.count больше count аксессора"));
                }
                required_usize(
                    sparse_obj
                        .get("indices")
                        .and_then(Value::as_object)
                        .ok_or_else(|| format!("аксессор {index}: sparse без объекта indices"))?,
                    "bufferView",
                    &format!("аксессор {index} sparse.indices"),
                )?;
                required_usize(
                    sparse_obj
                        .get("values")
                        .and_then(Value::as_object)
                        .ok_or_else(|| format!("аксессор {index}: sparse без объекта values"))?,
                    "bufferView",
                    &format!("аксессор {index} sparse.values"),
                )?;
                sparse_count
            }
        };
        Ok(AccessorInfo {
            component_type,
            count,
            components,
            type_name,
            buffer_view,
            byte_offset,
            normalized,
            sparse_count,
        })
    }

    /// Декодирует аксессор в плоский вектор значений (порядок — по элементам,
    /// внутри элемента — по компонентам). Учитывает `byteOffset`, interleaved
    /// `byteStride`, нормализацию целых чисел и разреженные замены поверх
    /// нулевой базы. Метаданные `min`/`max` игнорируются.
    pub fn read_accessor(&self, index: usize) -> Result<Vec<f64>, String> {
        self.read_accessor_until(index, &|| false)
    }

    pub(crate) fn read_accessor_until(&self, index: usize, cancelled: &dyn Fn() -> bool) -> Result<Vec<f64>, String> {
        let info = self.accessor_info(index)?;
        let total = info
            .count
            .checked_mul(info.components)
            .ok_or_else(|| format!("аксессор {index}: размер элементов переполнен"))?;
        if total > MAX_POSITIONS_PROCESSED {
            return Err(format!("аксессор {index}: превышен предел декодированных данных"));
        }
        let mut out = Vec::new();
        let allocate = |out: &mut Vec<f64>| {
            out.try_reserve_exact(total).map_err(|_| format!("аксессор {index}: недостаточно памяти"))?;
            out.resize(total, 0.);
            Ok::<(), String>(())
        };

        if let Some(bv_index) = info.buffer_view {
            let bv = self.buffer_view_info(bv_index)?;
            let data = self.buffer(bv.buffer)?;
            if bv.byte_offset.checked_add(bv.byte_length).is_none_or(|end| end > data.len()) {
                return Err(format!("аксессор {index}: bufferView выходит за пределы буфера"));
            }
            let elem_size = info.components * component_size_bytes(info.component_type).unwrap();
            let stride = bv.byte_stride.unwrap_or(elem_size);
            if stride < elem_size || stride % component_size_bytes(info.component_type).unwrap() != 0 {
                return Err(format!("аксессор {index}: недопустимый byteStride"));
            }
            if info.count > 0 {
                let end = info
                    .byte_offset
                    .checked_add((info.count - 1) * stride)
                    .and_then(|start| start.checked_add(elem_size))
                    .ok_or_else(|| format!("аксессор {index}: смещение переполнено"))?;
                if end > bv.byte_length {
                    return Err(format!("аксессор {index}: данные выходят за пределы bufferView"));
                }
            }
            let comp_size = component_size_bytes(info.component_type).unwrap();
            allocate(&mut out)?;
            for i in 0..info.count {
                if i % 8192 == 0 && cancelled() {
                    return Err("чтение отменено".into());
                }
                let base = bv.byte_offset + info.byte_offset + i * stride;
                for c in 0..info.components {
                    out[i * info.components + c] =
                        read_component(&data, base + c * comp_size, info.component_type, info.normalized);
                }
            }
        } else {
            allocate(&mut out)?;
        }

        if info.sparse_count > 0 {
            self.apply_sparse(index, &info, &mut out, cancelled)?;
        }
        Ok(out)
    }

    /// Декодирует скалярный целочисленный аксессор индексов в `u32`.
    pub fn read_indices(&self, index: usize) -> Result<Vec<u32>, String> {
        self.read_indices_until(index, &|| false)
    }

    pub(crate) fn read_indices_until(&self, index: usize, cancelled: &dyn Fn() -> bool) -> Result<Vec<u32>, String> {
        let info = self.accessor_info(index)?;
        if info.components != 1 || info.type_name != "SCALAR" {
            return Err(format!("аксессор {index}: индексы обязаны быть SCALAR"));
        }
        if !matches!(info.component_type, 5121 | 5123 | 5125) {
            return Err(format!(
                "аксессор {index}: индексы обязаны быть ubyte/ushort/uint, получен componentType {}",
                info.component_type
            ));
        }
        if info.normalized {
            return Err(format!("аксессор {index}: индексы не могут быть normalized"));
        }
        let values = self.read_accessor_until(index, cancelled)?;
        let mut indices = Vec::with_capacity(values.len());
        for value in values {
            if !value.is_finite() || value.fract() != 0.0 || value < 0.0 || value > u32::MAX as f64 {
                return Err(format!("аксессор {index}: недопустимое значение индекса {value}"));
            }
            indices.push(value as u32);
        }
        Ok(indices)
    }

    /// Габариты по используемым позициям активной сцены загруженного
    /// документа. См. описание модуля.
    pub fn dimensions(&self) -> Result<[f64; 3], String> {
        let root = self.json.as_object().ok_or_else(|| "корень документа не является объектом".to_string())?;
        if self.json.pointer("/asset/version").and_then(Value::as_str) != Some("2.0") {
            return Err("для габаритов требуется glTF 2.0".into());
        }
        let scenes_len = self.scene_count()?;
        if scenes_len == 0 {
            return Err("в документе нет сцен".to_string());
        }
        let scene_index = optional_usize(root, "scene")?.unwrap_or(0);
        if scene_index >= scenes_len {
            return Err(format!("активная сцена {scene_index} не существует (сцен всего {scenes_len})"));
        }
        let scene = self.array_at("scenes", scene_index, "сцена")?;
        let scene_obj = scene.as_object().ok_or_else(|| format!("сцена {scene_index} не является объектом"))?;
        let nodes_len = self.node_count()?;
        if nodes_len > MAX_DOCUMENT_ITEMS {
            return Err(format!("в документе {nodes_len} узлов, больше ограничения"));
        }
        let empty: &[Value] = &[];
        let roots: &[Value] = match scene_obj.get("nodes") {
            None => empty,
            Some(Value::Array(items)) => items,
            Some(_) => return Err(format!("сцена {scene_index}: nodes не является массивом")),
        };
        if roots.len() > MAX_NODE_VISITS {
            return Err("превышен предел корневых узлов".into());
        }
        if roots.is_empty() {
            return Err("активная сцена не содержит узлов".to_string());
        }

        let mut bounds = Bounds::new();
        let mut ancestry = vec![false; nodes_len];
        let mut visits = 0usize;
        let mut processed = 0usize;
        let mut stack: Vec<Action> = Vec::new();
        for root_value in roots.iter().rev() {
            let node_index = value_usize(root_value)
                .ok_or_else(|| "сцена: индекс узла не является целым неотрицательным числом".to_string())?;
            stack.push(Action::Enter { node: node_index, parent: identity(), depth: 0 });
        }

        while let Some(action) = stack.pop() {
            match action {
                Action::Exit { node } => {
                    if node < ancestry.len() {
                        ancestry[node] = false;
                    }
                }
                Action::Enter { node, parent, depth } => {
                    if depth > MAX_NODE_DEPTH {
                        return Err(format!("иерархия узлов глубже ограничения {MAX_NODE_DEPTH}"));
                    }
                    if node >= nodes_len {
                        return Err(format!("узел {node} не существует (узлов всего {nodes_len})"));
                    }
                    if ancestry[node] {
                        return Err(format!("цикл в иерархии узлов у узла {node}"));
                    }
                    visits += 1;
                    if visits > MAX_NODE_VISITS {
                        return Err(format!("превышено ограничение посещений узлов {MAX_NODE_VISITS}"));
                    }
                    ancestry[node] = true;
                    let node_value = self.array_at("nodes", node, "узел")?;
                    let node_obj = node_value.as_object().ok_or_else(|| format!("узел {node} не является объектом"))?;
                    let world = multiply(&parent, &local_transform(node_obj, node)?);

                    if let Some(mesh_value) = node_obj.get("mesh") {
                        let mesh_index = value_usize(mesh_value)
                            .ok_or_else(|| format!("узел {node}: индекс меша не является целым числом"))?;
                        self.process_mesh(mesh_index, &world, &mut bounds, &mut processed)?;
                    }

                    stack.push(Action::Exit { node });
                    let empty_children: &[Value] = &[];
                    let children: &[Value] = match node_obj.get("children") {
                        None => empty_children,
                        Some(Value::Array(items)) => items,
                        Some(_) => {
                            return Err(format!("узел {node}: children не является массивом"));
                        }
                    };
                    if stack.len().saturating_add(children.len()) > MAX_NODE_VISITS {
                        return Err("превышен предел дочерних узлов".into());
                    }
                    for child_value in children.iter().rev() {
                        let child = value_usize(child_value)
                            .ok_or_else(|| format!("узел {node}: индекс дочернего узла не является числом"))?;
                        stack.push(Action::Enter { node: child, parent: world, depth: depth + 1 });
                    }
                }
            }
        }

        match bounds.finish() {
            Some(size) => Ok(size),
            None => Err("в активной сцене нет ни одной используемой позиции".to_string()),
        }
    }

    fn process_mesh(
        &self,
        mesh_index: usize,
        world: &Mat4,
        bounds: &mut Bounds,
        processed: &mut usize,
    ) -> Result<(), String> {
        let mesh_value = self.array_at("meshes", mesh_index, "меш")?;
        let mesh_obj = mesh_value.as_object().ok_or_else(|| format!("меш {mesh_index} не является объектом"))?;
        let primitives = mesh_obj
            .get("primitives")
            .and_then(Value::as_array)
            .ok_or_else(|| format!("меш {mesh_index}: нет массива primitives"))?;
        for (prim_pos, primitive) in primitives.iter().enumerate() {
            let prim_obj = primitive
                .as_object()
                .ok_or_else(|| format!("меш {mesh_index} примитив {prim_pos} не является объектом"))?;
            if prim_obj
                .get("extensions")
                .and_then(Value::as_object)
                .is_some_and(|ext| ext.contains_key("KHR_draco_mesh_compression"))
            {
                return Err(format!(
                    "меш {mesh_index} примитив {prim_pos}: сжатие Draco не декодируется, габариты недоступны"
                ));
            }
            let attributes = prim_obj
                .get("attributes")
                .and_then(Value::as_object)
                .ok_or_else(|| format!("меш {mesh_index} примитив {prim_pos}: нет объекта attributes"))?;
            let position_value = attributes.get("POSITION").ok_or_else(|| {
                format!("меш {mesh_index} примитив {prim_pos}: нет атрибута POSITION, габариты неполны")
            })?;
            let position_index = value_usize(position_value)
                .ok_or_else(|| format!("меш {mesh_index} примитив {prim_pos}: индекс POSITION не является числом"))?;
            let pos_info = self.accessor_info(position_index)?;
            if pos_info.components != 3 || pos_info.type_name != "VEC3" {
                return Err(format!("меш {mesh_index} примитив {prim_pos}: POSITION обязан быть VEC3"));
            }
            if pos_info.count == 0 || (pos_info.buffer_view.is_none() && pos_info.sparse_count == 0) {
                return Err(format!("меш {mesh_index} примитив {prim_pos}: POSITION пуст, габариты неполны"));
            }
            let positions = self.read_accessor(position_index)?;

            let apply = |flat: &[f64], bounds: &mut Bounds, processed: &mut usize| -> Result<(), String> {
                *processed += 1;
                if *processed > MAX_POSITIONS_PROCESSED {
                    return Err(format!("превышено ограничение обработанных позиций {MAX_POSITIONS_PROCESSED}"));
                }
                let point = [flat[0], flat[1], flat[2]];
                let world_point = transform_point(world, point);
                bounds.expand(world_point)
            };

            if let Some(indices_value) = prim_obj.get("indices") {
                let indices_index = value_usize(indices_value).ok_or_else(|| {
                    format!("меш {mesh_index} примитив {prim_pos}: индекс индексов не является числом")
                })?;
                let indices = self.read_indices(indices_index)?;
                for idx in indices {
                    if idx as usize >= pos_info.count {
                        return Err(format!(
                            "меш {mesh_index} примитив {prim_pos}: индекс {idx} выходит за POSITION (позиций {})",
                            pos_info.count
                        ));
                    }
                    let base = idx as usize * 3;
                    apply(&positions[base..base + 3], bounds, processed)?;
                }
            } else {
                for vertex in positions.as_chunks::<3>().0 {
                    apply(vertex, bounds, processed)?;
                }
            }
        }
        Ok(())
    }

    fn apply_sparse(
        &self,
        accessor_index: usize,
        info: &AccessorInfo,
        out: &mut [f64],
        cancelled: &dyn Fn() -> bool,
    ) -> Result<(), String> {
        let accessors = self.array_at("accessors", accessor_index, "аксессор")?;
        let obj = accessors.as_object().ok_or_else(|| format!("аксессор {accessor_index} не является объектом"))?;
        let sparse = obj
            .get("sparse")
            .and_then(Value::as_object)
            .ok_or_else(|| format!("аксессор {accessor_index}: нет sparse"))?;
        let indices_obj = sparse
            .get("indices")
            .and_then(Value::as_object)
            .ok_or_else(|| format!("аксессор {accessor_index}: sparse.indices не объект"))?;
        let values_obj = sparse
            .get("values")
            .and_then(Value::as_object)
            .ok_or_else(|| format!("аксессор {accessor_index}: sparse.values не объект"))?;
        let indices_bv_index = required_usize(indices_obj, "bufferView", "sparse.indices")?;
        let indices_offset = optional_usize(indices_obj, "byteOffset")?.unwrap_or(0);
        let index_component = required_u32(indices_obj, "componentType", "sparse.indices")?;
        if !matches!(index_component, 5121 | 5123 | 5125) {
            return Err(format!(
                "аксессор {accessor_index}: sparse.indices componentType обязан быть 5121, 5123 или 5125"
            ));
        }
        let values_bv_index = required_usize(values_obj, "bufferView", "sparse.values")?;
        let values_offset = optional_usize(values_obj, "byteOffset")?.unwrap_or(0);

        let indices_bv = self.buffer_view_info(indices_bv_index)?;
        let idx_comp_size = component_size_bytes(index_component).unwrap();
        if indices_bv.byte_stride.is_some() {
            return Err(format!("аксессор {accessor_index}: sparse.indices с byteStride не поддерживается"));
        }
        let indices_data = self.buffer(indices_bv.buffer)?;
        let values_bv = self.buffer_view_info(values_bv_index)?;
        let elem_size = info.components * component_size_bytes(info.component_type).unwrap();
        if values_bv.byte_stride.is_some() {
            return Err(format!("аксессор {accessor_index}: sparse.values с byteStride не поддерживается"));
        }
        let values_data = self.buffer(values_bv.buffer)?;

        let idx_end = indices_offset
            .checked_add(info.sparse_count * idx_comp_size)
            .ok_or_else(|| format!("аксессор {accessor_index}: sparse.indices переполнен"))?;
        if idx_end > indices_bv.byte_length
            || indices_bv.byte_offset.checked_add(idx_end).is_none_or(|end| end > indices_data.len())
        {
            return Err(format!("аксессор {accessor_index}: sparse.indices выходит за пределы bufferView"));
        }
        let val_end = values_offset
            .checked_add(info.sparse_count * elem_size)
            .ok_or_else(|| format!("аксессор {accessor_index}: sparse.values переполнен"))?;
        if val_end > values_bv.byte_length
            || values_bv.byte_offset.checked_add(val_end).is_none_or(|end| end > values_data.len())
        {
            return Err(format!("аксессор {accessor_index}: sparse.values выходит за пределы bufferView"));
        }

        let comp_size = component_size_bytes(info.component_type).unwrap();
        let mut previous: Option<u64> = None;
        for s in 0..info.sparse_count {
            if s % 8192 == 0 && cancelled() {
                return Err("чтение отменено".into());
            }
            let raw = read_unsigned(
                &indices_data,
                indices_bv.byte_offset + indices_offset + s * idx_comp_size,
                index_component,
            );
            let target = raw as usize;
            if target >= info.count {
                return Err(format!("аксессор {accessor_index}: sparse индекс {raw} выходит за пределы count"));
            }
            if previous.is_some_and(|prev| raw <= prev) {
                return Err(format!("аксессор {accessor_index}: sparse.indices не строго возрастают"));
            }
            previous = Some(raw);
            let value_base = values_bv.byte_offset + values_offset + s * elem_size;
            for c in 0..info.components {
                out[target * info.components + c] =
                    read_component(&values_data, value_base + c * comp_size, info.component_type, info.normalized);
            }
        }
        Ok(())
    }

    /// Проверяет границы до копирования встроенной карты и до использования
    /// альтернативы сжатого примитива. Сжатые байты не являются заменой.
    pub(crate) fn view_range(&self, index: usize) -> Option<(usize, std::ops::Range<usize>)> {
        let view = self.buffer_view_info(index).ok()?;
        let end = view.byte_offset.checked_add(view.byte_length)?;
        (view.byte_length != 0 && end <= self.buffer(view.buffer).ok()?.len())
            .then_some((view.buffer, view.byte_offset..end))
    }

    pub(crate) fn draco_fallback(&self, accessor: usize, compressed: usize) -> bool {
        let Ok(info) = self.accessor_info(accessor) else { return false };
        if info.count == 0 {
            return false;
        }
        let Some((packed, bytes)) = self.view_range(compressed) else {
            return false;
        };
        let independent = |index| {
            self.view_range(index).is_some_and(|(buf, r)| buf != packed || r.end <= bytes.start || r.start >= bytes.end)
        };
        if !info.buffer_view.map_or(info.sparse_count == info.count, independent) {
            return false;
        }
        if info.sparse_count != 0 {
            let sparse = &self.json["accessors"][accessor]["sparse"];
            for key in ["indices", "values"] {
                if !value_usize(&sparse[key]["bufferView"]).is_some_and(independent) {
                    return false;
                }
            }
        }
        true
    }

    fn buffer_view_info(&self, index: usize) -> Result<BufferViewInfo, String> {
        let value = self.array_at("bufferViews", index, "bufferView")?;
        let obj = value.as_object().ok_or_else(|| format!("bufferView {index} не является объектом"))?;
        let buffer = required_usize(obj, "buffer", &format!("bufferView {index}"))?;
        let buffer_count = self.buffer_count()?;
        if buffer >= buffer_count {
            return Err(format!("bufferView {index}: буфер {buffer} не существует (буферов всего {buffer_count})"));
        }
        let byte_offset = optional_usize(obj, "byteOffset")?.unwrap_or(0);
        let byte_length = required_usize(obj, "byteLength", &format!("bufferView {index}"))?;
        let byte_stride = optional_usize(obj, "byteStride")?;
        for name in ["EXT_meshopt_compression", "KHR_meshopt_compression"] {
            if let Some(ext) = value.get("extensions").and_then(|e| e.get(name)) {
                let plain = &self.json["buffers"][buffer];
                let placeholder = plain["extensions"][name]["fallback"].as_bool() == Some(true);
                let unpacked = ext["count"].as_u64().and_then(|n| n.checked_mul(ext["byteStride"].as_u64()?));
                let overlaps = ext["buffer"].as_u64() == Some(buffer as u64) && {
                    let start = ext["byteOffset"].as_u64().unwrap_or(0);
                    let end = start.saturating_add(ext["byteLength"].as_u64().unwrap_or(u64::MAX));
                    start < byte_offset.saturating_add(byte_length) as u64 && end > byte_offset as u64
                };
                if !self.fallback
                    || placeholder
                    || overlaps
                    || unpacked != Some(byte_length as u64)
                    || byte_length == 0
                    || (plain.get("uri").is_none() && (buffer != 0 || self.glb_bin.is_none()))
                    || byte_stride.is_some_and(|stride| ext["byteStride"].as_u64() != Some(stride as u64))
                {
                    return Err(format!("bufferView {index}: сжатие meshopt без доступной полной копии"));
                }
            }
        }
        if let Some(stride) = byte_stride
            && !(4..=MAX_BYTE_STRIDE).contains(&stride)
        {
            return Err(format!("bufferView {index}: недопустимый byteStride {stride}"));
        }
        let size = self.json["buffers"][buffer]["byteLength"].as_u64().unwrap_or_default();
        if byte_offset.checked_add(byte_length).is_none_or(|end| end as u64 > size) {
            return Err(format!("bufferView {index}: диапазон за пределами буфера"));
        }
        Ok(BufferViewInfo { buffer, byte_offset, byte_length, byte_stride })
    }

    fn array_at(&self, key: &str, index: usize, what: &str) -> Result<&Value, String> {
        let items =
            self.json.get(key).and_then(Value::as_array).ok_or_else(|| format!("в документе нет массива {key}"))?;
        items.get(index).ok_or_else(|| format!("{what} {index} не существует (всего {})", items.len()))
    }

    fn buffer_at(&self, key: &str, index: usize) -> Result<&Value, String> {
        self.array_at(key, index, "буфер")
    }
}

enum Action {
    Enter { node: usize, parent: Mat4, depth: usize },
    Exit { node: usize },
}

struct Bounds {
    min: [f64; 3],
    max: [f64; 3],
    seen: bool,
}

impl Bounds {
    fn new() -> Bounds {
        Bounds { min: [f64::INFINITY; 3], max: [f64::NEG_INFINITY; 3], seen: false }
    }

    fn expand(&mut self, point: [f64; 3]) -> Result<(), String> {
        for (axis, value) in point.into_iter().enumerate() {
            if !value.is_finite() {
                return Err(format!("неконечная координата по оси {axis} в используемой позиции"));
            }
            self.min[axis] = self.min[axis].min(value);
            self.max[axis] = self.max[axis].max(value);
        }
        self.seen = true;
        Ok(())
    }

    fn finish(&self) -> Option<[f64; 3]> {
        let size = std::array::from_fn(|axis| self.max[axis] - self.min[axis]);
        (self.seen && size.iter().all(|v| v.is_finite())).then_some(size)
    }
}

/// Габариты `[dx, dy, dz]` в единицах сцены по используемым позициям активной
/// сцены файла по пути `path` (копия из снимка ресурсов, задача 2.1).
/// При неполных или повреждённых данных возвращает явную причину отказа.
pub fn dimensions(path: &Path) -> Result<[f64; 3], String> {
    GltfDocument::load(path)?.dimensions()
}

fn identity() -> Mat4 {
    [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]]
}

fn multiply(a: &Mat4, b: &Mat4) -> Mat4 {
    let mut out = [[0.0; 4]; 4];
    for i in 0..4 {
        for j in 0..4 {
            out[i][j] = (0..4).map(|k| a[i][k] * b[k][j]).sum();
        }
    }
    out
}

fn transform_point(m: &Mat4, p: [f64; 3]) -> [f64; 3] {
    [
        m[0][0] * p[0] + m[0][1] * p[1] + m[0][2] * p[2] + m[0][3],
        m[1][0] * p[0] + m[1][1] * p[1] + m[1][2] * p[2] + m[1][3],
        m[2][0] * p[0] + m[2][1] * p[1] + m[2][2] * p[2] + m[2][3],
    ]
}

fn local_transform(node: &serde_json::Map<String, Value>, node_index: usize) -> Result<Mat4, String> {
    if let Some(matrix_value) = node.get("matrix") {
        let matrix =
            matrix_value.as_array().ok_or_else(|| format!("узел {node_index}: matrix не является массивом"))?;
        if matrix.len() != 16 {
            return Err(format!("узел {node_index}: matrix обязан содержать 16 чисел"));
        }
        let mut column_major = [0f64; 16];
        for (i, value) in matrix.iter().enumerate() {
            column_major[i] =
                finite_number(value).ok_or_else(|| format!("узел {node_index}: matrix[{i}] не конечное число"))?;
        }
        // glTF хранит матрицу по столбцам; внутри — построчная форма.
        let mut out = [[0.0; 4]; 4];
        for row in 0..4 {
            for col in 0..4 {
                out[row][col] = column_major[col * 4 + row];
            }
        }
        return Ok(out);
    }
    let translation = vec3_field(node, "translation", node_index, [0.0, 0.0, 0.0])?;
    let scale = vec3_field(node, "scale", node_index, [1.0, 1.0, 1.0])?;
    let rotation = match node.get("rotation") {
        None => [0.0, 0.0, 0.0, 1.0],
        Some(value) => {
            let items = value.as_array().ok_or_else(|| format!("узел {node_index}: rotation не является массивом"))?;
            if items.len() != 4 {
                return Err(format!("узел {node_index}: rotation обязан содержать 4 числа"));
            }
            let mut q = [0f64; 4];
            for (i, item) in items.iter().enumerate() {
                q[i] =
                    finite_number(item).ok_or_else(|| format!("узел {node_index}: rotation[{i}] не конечное число"))?;
            }
            q
        }
    };
    let length =
        (rotation[0] * rotation[0] + rotation[1] * rotation[1] + rotation[2] * rotation[2] + rotation[3] * rotation[3])
            .sqrt();
    if !length.is_finite() || length == 0.0 {
        return Err(format!("узел {node_index}: нулевой или неконечный кватернион"));
    }
    let q = [rotation[0] / length, rotation[1] / length, rotation[2] / length, rotation[3] / length];
    let (x, y, z, w) = (q[0], q[1], q[2], q[3]);
    let r: Mat4 = [
        [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y - z * w), 2.0 * (x * z + y * w), 0.0],
        [2.0 * (x * y + z * w), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z - x * w), 0.0],
        [2.0 * (x * z - y * w), 2.0 * (y * z + x * w), 1.0 - 2.0 * (x * x + y * y), 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    // T * R * S: масштаб применяетcя к столбцам поворота.
    let mut out = r;
    for row in 0..3 {
        for col in 0..3 {
            out[row][col] = r[row][col] * scale[col];
        }
    }
    out[0][3] = translation[0];
    out[1][3] = translation[1];
    out[2][3] = translation[2];
    Ok(out)
}

fn vec3_field(
    node: &serde_json::Map<String, Value>,
    key: &str,
    node_index: usize,
    default: [f64; 3],
) -> Result<[f64; 3], String> {
    match node.get(key) {
        None => Ok(default),
        Some(value) => {
            let items = value.as_array().ok_or_else(|| format!("узел {node_index}: {key} не является массивом"))?;
            if items.len() != 3 {
                return Err(format!("узел {node_index}: {key} обязан содержать 3 числа"));
            }
            let mut out = [0f64; 3];
            for (i, item) in items.iter().enumerate() {
                out[i] =
                    finite_number(item).ok_or_else(|| format!("узел {node_index}: {key}[{i}] не конечное число"))?;
            }
            Ok(out)
        }
    }
}

fn parse_glb(bytes: &[u8]) -> Result<(Value, Option<Vec<u8>>), String> {
    if bytes.len() < 12 {
        return Err("GLB короче заголовка из 12 байт".to_string());
    }
    let version = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
    if version != 2 {
        return Err(format!("неподдерживаемая версия GLB: {version}"));
    }
    let declared = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
    if declared > bytes.len() {
        return Err("GLB обрезан: объявленная длина больше фактической".to_string());
    }
    if declared != bytes.len() {
        return Err(format!("GLB: объявленная длина {declared} не равна фактической {}", bytes.len()));
    }
    let mut offset = 12usize;
    let mut json: Option<Value> = None;
    let mut bin: Option<Vec<u8>> = None;
    let mut first_chunk = true;
    while offset < bytes.len() {
        if bytes.len() - offset < 8 {
            return Err("GLB: обрезанный заголовок чанка".to_string());
        }
        let chunk_length = u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap()) as usize;
        let chunk_type = u32::from_le_bytes(bytes[offset + 4..offset + 8].try_into().unwrap());
        let data_start = offset + 8;
        let data_end =
            data_start.checked_add(chunk_length).ok_or_else(|| "GLB: длина чанка переполнена".to_string())?;
        if data_end > bytes.len() {
            return Err("GLB обрезан: чанк выходит за конец файла".to_string());
        }
        let data = &bytes[data_start..data_end];
        match chunk_type {
            c if c == CHUNK_JSON => {
                if !first_chunk {
                    return Err("GLB: JSON-чанк обязан быть первым".to_string());
                }
                if json.is_some() {
                    return Err("GLB: дублирующий JSON-чанк".to_string());
                }
                let trimmed_len =
                    data.iter().rposition(|byte| *byte != b' ' && *byte != 0).map(|pos| pos + 1).unwrap_or(0);
                json = Some(parse_json(&data[..trimmed_len])?);
            }
            c if c == CHUNK_BIN => {
                if bin.is_some() {
                    return Err("GLB: дублирующий BIN-чанк".to_string());
                }
                bin = Some(data.to_vec());
            }
            _ => {}
        }
        first_chunk = false;
        offset = data_end;
    }
    match json {
        Some(value) => Ok((value, bin)),
        None => Err("GLB без JSON-чанка".to_string()),
    }
}

fn parse_json(bytes: &[u8]) -> Result<Value, String> {
    let value: Value = serde_json::from_slice(bytes).map_err(|e| format!("неразборная JSON-структура модели: {e}"))?;
    if !value.is_object() {
        return Err("корень документа модели не является объектом".to_string());
    }
    Ok(value)
}

fn read_bounded(path: &Path, limit: usize) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut file = fs::File::open(path).map_err(|e| format!("файл недоступен для чтения: {e}"))?;
    let mut data = Vec::with_capacity(limit.min(1024 * 1024));
    let mut limited = file.by_ref().take(limit as u64 + 1);
    limited.read_to_end(&mut data).map_err(|e| format!("ошибка чтения файла: {e}"))?;
    if data.len() > limit {
        return Err(format!("файл больше ограничения {limit} байт"));
    }
    Ok(data)
}

fn read_prefix(path: &Path, length: usize) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut file = fs::File::open(path).map_err(|e| format!("не удалось открыть буфер: {e}"))?;
    let mut data = Vec::new();
    data.try_reserve_exact(length).map_err(|_| "недостаточно памяти для буфера")?;
    data.resize(length, 0);
    file.read_exact(&mut data).map_err(|e| format!("не удалось прочитать буфер: {e}"))?;
    Ok(data)
}

fn decode_data_uri(data_uri: &str, buffer_index: usize) -> Result<Vec<u8>, String> {
    let comma =
        data_uri.find(',').ok_or_else(|| format!("буфер {buffer_index}: встроенные данные без запятой-разделителя"))?;
    let meta = &data_uri[..comma];
    let payload = &data_uri[comma + 1..];
    let is_base64 = meta.split(';').any(|part| part.eq_ignore_ascii_case("base64"));
    if !is_base64 {
        return Err(format!("буфер {buffer_index}: встроенные данные не в base64 не поддерживаются"));
    }
    let media = meta.split(';').next().unwrap_or("");
    if !media.is_empty()
        && !media.eq_ignore_ascii_case("application/octet-stream")
        && !media.eq_ignore_ascii_case("application/gltf-buffer")
    {
        return Err(format!("буфер {buffer_index}: неподдерживаемый тип встроенных данных {media:?}"));
    }
    match BASE64_STANDARD.decode(payload) {
        Ok(decoded) => Ok(decoded),
        Err(_) => {
            // Экспортёры иногда пропускают завершающий '='.
            let mut padded = payload.to_string();
            while !padded.len().is_multiple_of(4) {
                padded.push('=');
            }
            BASE64_STANDARD.decode(&padded).map_err(|e| format!("буфер {buffer_index}: неразборные base64-данные: {e}"))
        }
    }
}

/// Проверяет локальность внешнего URI: только относительные пути внутри
/// каталога модели, без выхода за него (`..`), абсолютных путей, схем URI,
/// разделителей Windows и точек монтирования NTFS. Существующие цели также
/// сверяются по каноническим путям (защита от симлинков наружу).
fn resolve_local(base_dir: &Path, uri: &str, buffer_index: usize) -> Result<PathBuf, String> {
    let fail = |reason: &str| -> String {
        format!("буфер {buffer_index}: внешний uri отклонён ({reason}): {uri:?}")
    };
    if uri.is_empty() {
        return Err(fail("пустой uri"));
    }
    if uri.contains('\\') || uri.contains('\0') {
        return Err(fail("обратная косая черта или NUL"));
    }
    if uri.contains('?') || uri.contains('#') {
        return Err(fail("запрос или фрагмент uri"));
    }
    if uri.starts_with('/') {
        return Err(fail("абсолютный путь"));
    }
    // Любое ':' до первого '/' — схема или буква диска; data: обработана выше.
    if let Some(colon) = uri.find(':') {
        let slash = uri.find('/').unwrap_or(usize::MAX);
        if colon < slash {
            return Err(fail("схема uri или буква диска"));
        }
    }
    let decoded = percent_decode(uri).ok_or_else(|| fail("неразборное %-кодирование"))?;
    if decoded.contains('\\') || decoded.contains('\0') || decoded.starts_with('/') {
        return Err(fail("абсолютный путь после %-декодирования"));
    }
    let mut relative = PathBuf::new();
    for segment in decoded.split('/') {
        match segment {
            "" | "." => {
                if segment.is_empty() && decoded.contains("//") {
                    return Err(fail("пустая компонента пути"));
                }
            }
            ".." => {
                if !relative.pop() {
                    return Err(fail("выход за каталог модели через .."));
                }
            }
            other => {
                if !crate::resources::valid_component(other) {
                    return Err(fail("двоеточие в компоненте пути (диск или поток NTFS)"));
                }
                relative.push(other);
            }
        }
    }
    if relative.as_os_str().is_empty() {
        return Err(fail("uri указывает на каталог модели"));
    }
    let joined = base_dir.join(&relative);
    let canonical_base =
        fs::canonicalize(base_dir).map_err(|e| format!("буфер {buffer_index}: каталог модели недоступен: {e}"))?;
    let canonical_target =
        fs::canonicalize(&joined).map_err(|e| format!("буфер {buffer_index}: внешний файл недоступен: {e}"))?;
    if !canonical_target.starts_with(&canonical_base) {
        return Err(fail("канонический путь выходит за каталог модели"));
    }
    Ok(canonical_target)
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
            let value = u8::from_str_radix(hex, 16).ok()?;
            out.push(value);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn array_len(root: &Value, key: &str) -> Result<usize, String> {
    match root.get(key) {
        None => Ok(0),
        Some(Value::Array(items)) => {
            if items.len() > MAX_DOCUMENT_ITEMS {
                return Err(format!("массив {key}: элементов больше ограничения {MAX_DOCUMENT_ITEMS}"));
            }
            Ok(items.len())
        }
        Some(_) => Err(format!("поле {key} не является массивом")),
    }
}

fn value_usize(value: &Value) -> Option<usize> {
    value.as_u64().and_then(|n| usize::try_from(n).ok())
}

fn finite_number(value: &Value) -> Option<f64> {
    value.as_f64().filter(|n| n.is_finite())
}

fn required_usize(obj: &serde_json::Map<String, Value>, key: &str, context: &str) -> Result<usize, String> {
    obj.get(key)
        .and_then(value_usize)
        .ok_or_else(|| format!("{context}: поле {key} отсутствует или не целое неотрицательное"))
}

fn required_u32(obj: &serde_json::Map<String, Value>, key: &str, context: &str) -> Result<u32, String> {
    obj.get(key)
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .ok_or_else(|| format!("{context}: поле {key} отсутствует или не целое неотрицательное"))
}

fn optional_usize(obj: &serde_json::Map<String, Value>, key: &str) -> Result<Option<usize>, String> {
    match obj.get(key) {
        None => Ok(None),
        Some(value) => {
            value_usize(value).map(Some).ok_or_else(|| format!("поле {key} не является целым неотрицательным числом"))
        }
    }
}

fn optional_bool(obj: &serde_json::Map<String, Value>, key: &str, default: bool) -> Result<bool, String> {
    match obj.get(key) {
        None => Ok(default),
        Some(value) => value.as_bool().ok_or_else(|| format!("поле {key} не является булевым")),
    }
}

fn component_size_bytes(component_type: u32) -> Option<usize> {
    match component_type {
        5120 | 5121 => Some(1),
        5122 | 5123 => Some(2),
        5125 | 5126 => Some(4),
        _ => None,
    }
}

fn components_for_type(type_name: &str) -> Option<usize> {
    match type_name {
        "SCALAR" => Some(1),
        "VEC2" => Some(2),
        "VEC3" => Some(3),
        "VEC4" => Some(4),
        "MAT2" => Some(4),
        "MAT3" => Some(9),
        "MAT4" => Some(16),
        _ => None,
    }
}

fn read_component(data: &[u8], offset: usize, component_type: u32, normalized: bool) -> f64 {
    match component_type {
        5120 => {
            let value = data[offset] as i8;
            if normalized { (value as f64 / 127.0).max(-1.0) } else { value as f64 }
        }
        5121 => {
            let value = data[offset];
            if normalized { value as f64 / 255.0 } else { value as f64 }
        }
        5122 => {
            let value = i16::from_le_bytes(data[offset..offset + 2].try_into().unwrap());
            if normalized { (value as f64 / 32767.0).max(-1.0) } else { value as f64 }
        }
        5123 => {
            let value = u16::from_le_bytes(data[offset..offset + 2].try_into().unwrap());
            if normalized { value as f64 / 65535.0 } else { value as f64 }
        }
        5125 => {
            let value = u32::from_le_bytes(data[offset..offset + 4].try_into().unwrap());
            if normalized { value as f64 / u32::MAX as f64 } else { value as f64 }
        }
        5126 => f32::from_le_bytes(data[offset..offset + 4].try_into().unwrap()) as f64,
        _ => f64::NAN,
    }
}

fn read_unsigned(data: &[u8], offset: usize, component_type: u32) -> u64 {
    match component_type {
        5121 => data[offset] as u64,
        5123 => u16::from_le_bytes(data[offset..offset + 2].try_into().unwrap()) as u64,
        5125 => u32::from_le_bytes(data[offset..offset + 4].try_into().unwrap()) as u64,
        _ => 0,
    }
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
        let dir = std::env::temp_dir().join(format!("faska-gltf-{}-{id}-{name}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        TempDir(dir)
    }

    fn f32_bytes(values: &[f32]) -> Vec<u8> {
        let mut out = Vec::with_capacity(values.len() * 4);
        for value in values {
            out.extend_from_slice(&value.to_le_bytes());
        }
        out
    }

    fn box_corners(min: [f32; 3], max: [f32; 3]) -> Vec<f32> {
        let mut out = Vec::new();
        for x in [min[0], max[0]] {
            for y in [min[1], max[1]] {
                for z in [min[2], max[2]] {
                    out.extend([x, y, z]);
                }
            }
        }
        out
    }

    fn write(path: &Path, bytes: &[u8]) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, bytes).unwrap();
    }

    fn assert_dims(actual: [f64; 3], expected: [f64; 3]) {
        for axis in 0..3 {
            assert!(
                (actual[axis] - expected[axis]).abs() < 1e-9,
                "ось {axis}: получено {}, ожидалось {}",
                actual[axis],
                expected[axis]
            );
        }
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
        let mut body: Vec<u8> = Vec::new();
        chunk(&mut body, CHUNK_JSON, json.as_bytes().to_vec(), b' ');
        if !bin.is_empty() {
            chunk(&mut body, CHUNK_BIN, bin.to_vec(), 0);
        }
        let mut out: Vec<u8> = Vec::new();
        out.extend_from_slice(GLB_MAGIC);
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&((body.len() + 12) as u32).to_le_bytes());
        out.extend_from_slice(&body);
        out
    }

    /// Один меш с позициями и индексы; `extra_positions` добавляются в конец
    /// аксессора и при наличии индексов не должны влиять на габариты.
    fn indexed_box_json(positions: usize, indices: &[u16]) -> String {
        format!(
            r#"{{"asset":{{"version":"2.0"}},"scene":0,
                "scenes":[{{"nodes":[0]}}],
                "nodes":[{{"mesh":0}}],
                "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}},"indices":1}}]}}],
                "accessors":[
                    {{"bufferView":0,"componentType":5126,"count":{positions},"type":"VEC3","min":[999,999,999],"max":[999,999,999]}},
                    {{"bufferView":1,"componentType":5123,"count":{},"type":"SCALAR"}}
                ],
                "bufferViews":[
                    {{"buffer":0,"byteOffset":0,"byteLength":{}}},
                    {{"buffer":0,"byteOffset":{},"byteLength":{}}}
                ],
                "buffers":[{{"byteLength":{}}}]}}"#,
            indices.len(),
            positions * 12,
            positions * 12,
            indices.len() * 2,
            positions * 12 + indices.len() * 2,
        )
    }

    #[test]
    fn meshopt_only_uses_a_complete_uncompressed_copy() {
        let dir = test_dir("meshopt");
        let path = dir.join("rail.glb");
        let mut doc: Value = serde_json::from_str(&indexed_box_json(1, &[0])).unwrap();
        let bin = f32_bytes(&[1., 2., 3., 0., 0.]);
        doc["bufferViews"][0]["extensions"] = serde_json::json!({
            "EXT_meshopt_compression":{"buffer":0,"byteOffset":14,"byteLength":6,"count":1,"byteStride":12}
        });
        doc["buffers"][0]["byteLength"] = 20.into();
        write(&path, &glb(&doc.to_string(), &bin));
        let read = || GltfDocument::load_with_fallback(&path).unwrap().read_accessor(0);
        assert!(GltfDocument::load(&path).unwrap().read_accessor(0).is_err());
        assert_eq!(read().unwrap(), vec![1., 2., 3.]);
        doc["bufferViews"][0]["extensions"]["EXT_meshopt_compression"]["byteOffset"] = 8.into();
        write(&path, &glb(&doc.to_string(), &bin));
        assert!(read().is_err());
        doc["bufferViews"][0]["extensions"]["EXT_meshopt_compression"]["byteOffset"] = 14.into();
        doc["buffers"][0]["extensions"] = serde_json::json!({"EXT_meshopt_compression":{"fallback":true}});
        write(&path, &glb(&doc.to_string(), &bin));
        assert!(read().is_err());
        doc["buffers"][0]["extensions"] = Value::Null;
        write(&path, &glb(&doc.to_string(), &bin[..8]));
        assert!(read().is_err());
    }

    #[test]
    fn glb_indexed_box_ignores_unused_vertex_minmax_and_metadata() {
        let dir = test_dir("indexed");
        // Коробка 2×3×4 плюс «мусорная» вершина far away, не используемая индексами.
        let mut positions = box_corners([0.0, 0.0, 0.0], [2.0, 3.0, 4.0]);
        positions.extend([100.0, 100.0, 100.0]);
        let indices: Vec<u16> = (0..8).collect();
        let mut bin = f32_bytes(&positions);
        for index in &indices {
            bin.extend_from_slice(&index.to_le_bytes());
        }
        let path = dir.join("box.glb");
        write(&path, &glb(&indexed_box_json(9, &indices), &bin));
        assert_dims(dimensions(&path).unwrap(), [2.0, 3.0, 4.0]);
    }

    #[test]
    fn external_bin_scale_instances_and_shared_child() {
        let dir = test_dir("external");
        // Коробка 2×3×4 в отдельном BIN; один меш у двух узлов (экземпляры),
        // общий дочерний узел под двумя родителями (смещение по X в одном месте).
        let bin = f32_bytes(&box_corners([0.0, 0.0, 0.0], [2.0, 3.0, 4.0]));
        write(&dir.join("geom.bin"), &bin);
        let json = format!(
            r#"{{"asset":{{"version":"2.0"}},
                "scenes":[{{"nodes":[0,1]}}],
                "nodes":[
                    {{"mesh":0,"scale":[2,1,1]}},
                    {{"children":[2]}},
                    {{"mesh":0,"translation":[10,0,0]}}
                ],
                "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}}}}]}}],
                "accessors":[{{"bufferView":0,"componentType":5126,"count":8,"type":"VEC3"}}],
                "bufferViews":[{{"buffer":0,"byteOffset":0,"byteLength":{}}}],
                "buffers":[{{"uri":"geom.bin","byteLength":{}}}]}}"#,
            bin.len(),
            bin.len()
        );
        let path = dir.join("model.gltf");
        write(&path, json.as_bytes());
        // Экземпляр со scale: X 0..4. Общий узел под переводом: X 10..12. Итого X = 12.
        assert_dims(dimensions(&path).unwrap(), [12.0, 3.0, 4.0]);
    }

    #[test]
    fn rotation_quaternion_and_matrix_node() {
        let dir = test_dir("rot");
        let bin = f32_bytes(&box_corners([0.0, 0.0, 0.0], [2.0, 3.0, 4.0]));
        write(&dir.join("geom.bin"), &bin);
        // Поворот на 90° вокруг Z: (x,y) -> (-y,x): X-размер становится 3, Y — 2.
        // Матричный узел добавляет копию с масштабом 1 по X: размеры не меняют.
        let s = std::f64::consts::FRAC_1_SQRT_2 as f32;
        let json = format!(
            r#"{{"asset":{{"version":"2.0"}},
                "scenes":[{{"nodes":[0,1]}}],
                "nodes":[
                    {{"mesh":0,"rotation":[0,0,{s},{s}]}},
                    {{"mesh":0,"matrix":[1,0,0,0, 0,1,0,0, 0,0,1,0, 5,5,5,1]}}
                ],
                "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}}}}]}}],
                "accessors":[{{"bufferView":0,"componentType":5126,"count":8,"type":"VEC3"}}],
                "bufferViews":[{{"buffer":0,"byteLength":{}}}],
                "buffers":[{{"uri":"geom.bin","byteLength":{}}}]}}"#,
            bin.len(),
            bin.len()
        );
        let path = dir.join("model.gltf");
        write(&path, json.as_bytes());
        // Повернутая копия: X -3..0, Y 0..2, Z 0..4.
        // Матричная (перевод 5,5,5): X 5..7, Y 5..8, Z 5..9.
        // Объединение: X 10, Y 8, Z 9.
        assert_dims(dimensions(&path).unwrap(), [10.0, 8.0, 9.0]);
    }

    #[test]
    fn embedded_base64_and_sparse_and_interleaved() {
        let dir = test_dir("embedded");

        // Встроенный base64-буфер: треугольник 1×2×0.
        let tri = f32_bytes(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 2.0, 0.0]);
        let encoded = BASE64_STANDARD.encode(&tri);
        let json = format!(
            r#"{{"asset":{{"version":"2.0"}},"scenes":[{{"nodes":[0]}}],
                "nodes":[{{"mesh":0}}],
                "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}}}}]}}],
                "accessors":[{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"}}],
                "bufferViews":[{{"buffer":0,"byteLength":{}}}],
                "buffers":[{{"uri":"data:application/octet-stream;base64,{encoded}","byteLength":{}}}]}}"#,
            tri.len(),
            tri.len()
        );
        let path = dir.join("embedded.gltf");
        write(&path, json.as_bytes());
        assert_dims(dimensions(&path).unwrap(), [1.0, 2.0, 0.0]);

        // Разреженный аксессор без базового bufferView: нули плюс две замены.
        let sparse_values = f32_bytes(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);
        let sparse_indices: Vec<u16> = vec![0, 2];
        let mut sparse_bin = Vec::new();
        sparse_bin.extend_from_slice(&sparse_indices.iter().flat_map(|i| i.to_le_bytes()).collect::<Vec<_>>());
        let values_offset = sparse_bin.len();
        sparse_bin.extend_from_slice(&sparse_values);
        let gltf = format!(
            r#"{{"asset":{{"version":"2.0"}},"scenes":[{{"nodes":[0]}}],
                "nodes":[{{"mesh":0}}],
                "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}}}}]}}],
                "accessors":[{{"componentType":5126,"count":3,"type":"VEC3",
                    "sparse":{{"count":2,
                        "indices":{{"bufferView":0,"componentType":5123}},
                        "values":{{"bufferView":1}}}}}}],
                "bufferViews":[
                    {{"buffer":0,"byteOffset":0,"byteLength":4}},
                    {{"buffer":0,"byteOffset":{values_offset},"byteLength":{}}}
                ],
                "buffers":[{{"byteLength":{}}}]}}"#,
            sparse_values.len(),
            sparse_bin.len()
        );
        let sparse_path = dir.join("sparse.glb");
        write(&sparse_path, &glb(&gltf, &sparse_bin));
        assert_dims(dimensions(&sparse_path).unwrap(), [4.0, 5.0, 6.0]);

        // Interleaved: каждая вершина — позиция плюс фиктивный float, шаг 16.
        let mut interleaved: Vec<u8> = Vec::new();
        for corner in [[0.0f32, 0.0, 0.0], [3.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
            interleaved.extend_from_slice(&f32_bytes(&corner));
            interleaved.extend_from_slice(&9.0f32.to_le_bytes());
        }
        let gltf = format!(
            r#"{{"asset":{{"version":"2.0"}},"scenes":[{{"nodes":[0]}}],
                "nodes":[{{"mesh":0}}],
                "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}}}}]}}],
                "accessors":[{{"bufferView":0,"byteOffset":0,"componentType":5126,"count":3,"type":"VEC3"}}],
                "bufferViews":[{{"buffer":0,"byteLength":{},"byteStride":16}}],
                "buffers":[{{"byteLength":{}}}]}}"#,
            interleaved.len(),
            interleaved.len()
        );
        let interleaved_path = dir.join("interleaved.glb");
        write(&interleaved_path, &glb(&gltf, &interleaved));
        assert_dims(dimensions(&interleaved_path).unwrap(), [3.0, 1.0, 0.0]);
    }

    #[test]
    fn transformed_box_uses_referenced_vertices_and_checked_ranges() {
        let dir = test_dir("transformed");
        let mut bin = f32_bytes(&box_corners([0.; 3], [2., 3., 4.]));
        bin.extend([0, 0, 7, 0]);
        let mut model: Value = serde_json::from_str(&indexed_box_json(8, &[0, 7])).unwrap();
        model["nodes"][0]["scale"] = serde_json::json!([2, 1, 1]);
        let path = dir.join("box.glb");
        write(&path, &glb(&model.to_string(), &bin));
        assert_dims(dimensions(&path).unwrap(), [4., 3., 4.]);
        for offset in [u64::MAX, u64::MAX - 90, 12] {
            model["bufferViews"][0]["byteOffset"] = offset.into();
            write(&path, &glb(&model.to_string(), &bin));
            assert!(dimensions(&path).is_err());
        }
    }

    #[test]
    fn explicit_errors_on_corruption_and_escape() {
        let dir = test_dir("errors");
        let bin = f32_bytes(&box_corners([0.0, 0.0, 0.0], [1.0, 1.0, 1.0]));

        // Цикл в иерархии узлов.
        let cyclic = r#"{"asset":{"version":"2.0"},"scenes":[{"nodes":[0]}],
            "nodes":[{"children":[1]},{"mesh":0,"children":[0]}],
            "meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],
            "accessors":[{"bufferView":0,"componentType":5126,"count":8,"type":"VEC3"}],
            "bufferViews":[{"buffer":0,"byteLength":96}],
            "buffers":[{"byteLength":96}]}"#;
        let path = dir.join("cycle.glb");
        write(&path, &glb(cyclic, &bin));
        assert!(dimensions(&path).unwrap_err().contains("цикл"), "{}", dimensions(&path).unwrap_err());

        // Индекс за пределами POSITION.
        let bad_index = indexed_box_json(8, &[0, 9]);
        let mut bad_bin = f32_bytes(&box_corners([0.0, 0.0, 0.0], [1.0, 1.0, 1.0]));
        bad_bin.extend_from_slice(&9u16.to_le_bytes());
        bad_bin.extend_from_slice(&0u16.to_le_bytes());
        let path = dir.join("badindex.glb");
        write(&path, &glb(&bad_index, &bad_bin));
        assert!(dimensions(&path).is_err());

        // URI выходит за каталог модели, хотя файл существует снаружи.
        write(&dir.join("outside.bin"), &bin);
        let sub = dir.join("inner");
        fs::create_dir_all(&sub).unwrap();
        let escaping = format!(
            r#"{{"asset":{{"version":"2.0"}},"scenes":[{{"nodes":[0]}}],
                "nodes":[{{"mesh":0}}],
                "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}}}}]}}],
                "accessors":[{{"bufferView":0,"componentType":5126,"count":8,"type":"VEC3"}}],
                "bufferViews":[{{"buffer":0,"byteLength":{}}}],
                "buffers":[{{"uri":"../outside.bin","byteLength":{}}}]}}"#,
            bin.len(),
            bin.len()
        );
        let path = sub.join("escaping.gltf");
        write(&path, escaping.as_bytes());
        assert!(dimensions(&path).is_err(), "выход за каталог обязан отклоняться");

        // Абсолютный URI и сетевой URI отклоняются.
        for uri in ["C:/outside.bin", "https://example.invalid/x.bin", "/abs.bin"] {
            let json = format!(
                r#"{{"asset":{{"version":"2.0"}},"scenes":[{{"nodes":[0]}}],
                    "nodes":[{{"mesh":0}}],
                    "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}}}}]}}],
                    "accessors":[{{"bufferView":0,"componentType":5126,"count":8,"type":"VEC3"}}],
                    "bufferViews":[{{"buffer":0,"byteLength":{}}}],
                    "buffers":[{{"uri":"{uri}","byteLength":{}}}]}}"#,
                bin.len(),
                bin.len()
            );
            let path = dir.join("absolute.gltf");
            write(&path, json.as_bytes());
            assert!(dimensions(&path).is_err(), "uri {uri} обязан отклоняться");
        }

        // Примитив без POSITION.
        let no_position = r#"{"asset":{"version":"2.0"},"scenes":[{"nodes":[0]}],
            "nodes":[{"mesh":0}],
            "meshes":[{"primitives":[{"attributes":{"NORMAL":0}}]}],
            "accessors":[{"bufferView":0,"componentType":5126,"count":8,"type":"VEC3"}],
            "bufferViews":[{"buffer":0,"byteLength":96}],
            "buffers":[{"byteLength":96}]}"#;
        let path = dir.join("noposition.glb");
        write(&path, &glb(no_position, &bin));
        assert!(dimensions(&path).is_err());

        // Нет сцен.
        let path = dir.join("noscene.gltf");
        write(&path, br#"{"asset":{"version":"2.0"},"nodes":[],"meshes":[]}"#);
        assert!(dimensions(&path).is_err());

        // Обрезанный GLB.
        let mut truncated = glb(cyclic, &bin);
        truncated.truncate(truncated.len() - 3);
        let path = dir.join("truncated.glb");
        write(&path, &truncated);
        assert!(dimensions(&path).is_err());

        // Аксессор выходит за bufferView.
        let overrun = r#"{"asset":{"version":"2.0"},"scenes":[{"nodes":[0]}],
            "nodes":[{"mesh":0}],
            "meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],
            "accessors":[{"bufferView":0,"componentType":5126,"count":8,"type":"VEC3"}],
            "bufferViews":[{"buffer":0,"byteLength":10}],
            "buffers":[{"byteLength":96}]}"#;
        let path = dir.join("overrun.glb");
        write(&path, &glb(overrun, &bin));
        assert!(dimensions(&path).is_err());
    }

    #[test]
    fn document_accessors_are_reusable() {
        let dir = test_dir("reusable");
        let bin = f32_bytes(&[0.0, 0.0, 0.0, 7.0, 0.0, 0.0]);
        let json = r#"{"asset":{"version":"2.0"},"scenes":[{"nodes":[0]}],
            "nodes":[{"mesh":0}],
            "meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],
            "accessors":[{"bufferView":0,"componentType":5126,"count":2,"type":"VEC3"}],
            "bufferViews":[{"buffer":0,"byteLength":24}],
            "buffers":[{"byteLength":24}]}"#;
        let path = dir.join("reuse.glb");
        write(&path, &glb(json, &bin));
        let document = GltfDocument::load(&path).unwrap();
        assert_eq!(document.accessor_count().unwrap(), 1);
        assert_eq!(document.buffer(0).unwrap().len(), 24);
        let values = document.read_accessor(0).unwrap();
        assert_eq!(values, vec![0.0, 0.0, 0.0, 7.0, 0.0, 0.0]);
        assert_dims(document.dimensions().unwrap(), [7.0, 0.0, 0.0]);
        assert!(document.json().get("meshes").is_some());
    }
}
