//! Безопасное чтение FBX (текстового и двоичного) через ufbx в общие данные
//! проверяющего модуля (`crate::asset`).
//!
//! Границы безопасности: вход читается целиком с пределом размера, сцена
//! разбирается из памяти (`load_memory`), ufbx не получает права открывать
//! внешние файлы: `load_external_files = false`, а колбэк открытия файлов
//! всегда отказывает. Внешние карты текстур читает только этот модуль и
//! только обычные файлы под каталогом снимка (каталог переданного пути);
//! встроенные карты берутся из содержимого, загруженного ufbx.
//!
//! Исходные индексы, веса (до нормализации) и значения анимации не
//! «исправляются»: недопустимые значения сохраняются для аудита или
//! помечаются `Finding`. Позиции — локальные координаты сетки как в файле,
//! матрицы узлов — мировые по столбцам (ufbx хранит матрицу колонками:
//! `cols[0..2]` — базис, `cols[3]` — перенос).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::animation::{ChannelLimit, MAX_CLIPS};
use crate::asset::{
    Alpha, Asset, Channel, Clip, Finding, Influence, Lod, MAX_INDICES, MAX_NODES, MAX_TEXTURE_BYTES, MAX_VERTICES, Map,
    Material, Matrix, Mesh, Mode, Morph, Node, Primitive, Skin, Status, Texture, UvTransform, push_finding,
};

/// Предел размера входного файла FBX на диске.
const MAX_INPUT_BYTES: u64 = 256 * 1024 * 1024;
/// Предел суммарного числа значений анимационных каналов.
const MAX_ANIM_VALUES: usize = 4_000_000;
/// Предел суммарного числа координат морфов (позиций по всем целям).
const MAX_MORPH_POSITIONS: usize = 8_000_000;
/// Предел числа внешних зависимостей в `dependencies`.
const MAX_DEPENDENCIES: usize = 4096;

fn cancelled_err() -> String {
    "Чтение FBX отменено".to_string()
}

fn check(cancelled: &dyn Fn() -> bool) -> Result<(), String> {
    if cancelled() { Err(cancelled_err()) } else { Ok(()) }
}

/// Адрес объекта ufbx для построения карт «указатель → индекс».
fn addr<T>(value: &T) -> usize {
    value as *const T as usize
}

pub(crate) fn matrix(m: &ufbx::Matrix) -> Matrix {
    // ufbx: поля идут по колонкам (m00,m10,m20 — первая колонка и т.д.).
    [m.m00, m.m10, m.m20, 0.0, m.m01, m.m11, m.m21, 0.0, m.m02, m.m12, m.m22, 0.0, m.m03, m.m13, m.m23, 1.0]
}

fn v3(v: &ufbx::Vec3) -> [f64; 3] {
    [v.x, v.y, v.z]
}

fn finding(asset: &mut Asset, status: Status, code: &str, object: String, ru: String, en: String) {
    push_finding(&mut asset.findings, Finding::new(status, code, object, ru, en));
}

/// Прочитать файл целиком с пределом и проверкой отмены.
fn read_input(path: &Path, cancelled: &dyn Fn() -> bool) -> Result<Vec<u8>, String> {
    check(cancelled)?;
    let meta = std::fs::metadata(path).map_err(|_| "Не удалось открыть файл FBX".to_string())?;
    if meta.len() > MAX_INPUT_BYTES {
        return Err("Файл FBX превышает предел размера для проверки".to_string());
    }
    let data = crate::meshes::read_bytes(path, MAX_INPUT_BYTES as usize, cancelled)
        .map_err(|_| "Не удалось прочитать файл FBX".to_string())?;
    check(cancelled)?;
    Ok(data)
}

fn load_scene(
    data: &[u8],
    filename: &str,
    cancelled: &dyn Fn() -> bool,
    for_dependencies: bool,
) -> Result<ufbx::SceneRoot, String> {
    let mut progress = move |_: &ufbx::Progress| {
        if cancelled() { ufbx::ProgressResult::Cancel } else { ufbx::ProgressResult::Continue }
    };
    // Неверные индексы обозначаются специальным значением ufbx. Не разрешаем
    // нативной библиотеке обходить собственные проверки границ.
    let opts = ufbx::LoadOpts {
        file_format: ufbx::FileFormat::Fbx,
        load_external_files: false,
        evaluate_skinning: false,
        evaluate_caches: false,
        clean_skin_weights: false,
        generate_missing_normals: false,
        strict: false,
        connect_broken_elements: false,
        allow_missing_vertex_position: true,
        allow_nodes_out_of_root: true,
        index_error_handling: ufbx::IndexErrorHandling::NoIndex,
        ignore_geometry: for_dependencies,
        ignore_animation: false,
        node_depth_limit: 1000,
        file_size_estimate: data.len() as u64,
        filename: ufbx::StringOpt::Ref(filename),
        temp_allocator: ufbx::AllocatorOpts { memory_limit: 512 * 1024 * 1024, ..Default::default() },
        result_allocator: ufbx::AllocatorOpts { memory_limit: 1024 * 1024 * 1024, ..Default::default() },
        progress_cb: ufbx::ProgressCb::Mut(&mut progress),
        open_file_cb: ufbx::OpenFileCb::Ref(&|_, _| None),
        ..Default::default()
    };
    ufbx::load_memory(data, opts).map_err(|_| "Не удалось разобрать файл FBX".to_string())
}

fn push_dependency(out: &mut Vec<String>, raw: &str) {
    let raw = raw.trim();
    if !raw.is_empty() && out.len() < MAX_DEPENDENCIES && !out.iter().any(|v| v == raw) {
        out.push(raw.to_string());
    }
}

/// Предварительный сбор внешних ссылок FBX (текстуры и кэши геометрии)
/// без разрешения ufbx читать их. Возвращает пути как записаны в файле,
/// в порядке первого появления, без повторов.
pub fn dependencies(path: &Path) -> Result<Vec<String>, String> {
    metadata(path, &|| false).map(|(refs, _)| refs)
}

pub(crate) fn metadata(
    path: &Path,
    cancelled: &dyn Fn() -> bool,
) -> Result<(Vec<String>, Vec<crate::resources::ClipInfo>), String> {
    let data = read_input(path, cancelled)?;
    let filename = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let root = load_scene(&data, &filename, cancelled, true)?;
    let scene: &ufbx::Scene = &root;
    let mut out: Vec<String> = Vec::new();
    for texture in &scene.textures {
        check(cancelled)?;
        if !texture.content.is_empty() || texture.video.as_ref().is_some_and(|v| !v.content.is_empty()) {
            continue;
        }
        push_dependency(&mut out, &texture.relative_filename);
        if texture.relative_filename.is_empty() {
            // относительный путь пуст — имя файла как записано
            push_dependency(&mut out, &texture.filename);
        }
        if let Some(video) = &texture.video {
            push_dependency(&mut out, &video.relative_filename);
        }
    }
    for cache in &scene.cache_files {
        push_dependency(&mut out, &cache.relative_filename);
    }
    if out.len() >= MAX_DEPENDENCIES {
        return Err("Слишком много внешних ссылок FBX".into());
    }
    let mut clips = Vec::new();
    for stack in scene.anim_stacks.iter().take(MAX_CLIPS) {
        check(cancelled)?;
        let mut limit = None;
        'layers: for layer in &stack.layers {
            for prop in &layer.anim_props {
                check(cancelled)?;
                let name: &str = &prop.prop_name;
                if prop.element.type_ == ufbx::ElementType::BlendChannel || name.eq_ignore_ascii_case("DeformPercent") {
                    limit = Some(ChannelLimit::FbxMorph);
                    break 'layers;
                }
                if !matches!(name, "Lcl Translation" | "Lcl Rotation" | "Lcl Scaling" | "T" | "R" | "S") {
                    limit = Some(ChannelLimit::UnknownProperty);
                }
            }
        }
        let name: &str = &stack.element.name;
        // Обрезанные длинные имена разных стеков могли бы совпасть при переэкспорте.
        clips.push(crate::resources::ClipInfo {
            name: if name.len() > 1024 { String::new() } else { name.to_owned() },
            limit,
        });
    }
    Ok((out, clips))
}

/// Хэш содержимого встроенной карты для общего ключа повторных ссылок.
fn content_key(data: &[u8]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in data {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("embedded-{}-{hash:016x}", data.len())
}

/// Имя файла без каталогов (для ключа внешней карты; полные пути не сохраняем).
fn base_name(raw: &str) -> String {
    raw.rsplit(['/', '\\']).next().unwrap_or(raw).to_string()
}

/// Прочитать внешнюю карту только из обычного файла под каталогом снимка.
fn read_external(dir: &Path, rel: &str, total: &mut usize, cancelled: &dyn Fn() -> bool) -> Option<Vec<u8>> {
    let candidate = crate::resources::local_dependency(dir, dir, rel)?;
    let bytes = crate::meshes::read_bytes(&candidate, MAX_TEXTURE_BYTES.saturating_sub(*total), cancelled).ok()?;
    *total += bytes.len();
    Some(bytes)
}

fn uv_transform(texture: &ufbx::Texture) -> Option<UvTransform> {
    if !texture.has_uv_transform {
        return None;
    }
    let t = &texture.uv_transform;
    let angle = 2.0 * t.rotation.z.atan2(t.rotation.w);
    Some(UvTransform { offset: [t.translation.x, t.translation.y], scale: [t.scale.x, t.scale.y], rotation: angle })
}

/// Значение атрибута вершины: при `unique_per_vertex` — через первую
/// вершину, иначе по углу. Возвращает `None`, если индекс вне диапазона.
fn attrib_at<'a, T>(
    values: &'a [T],
    indices: &[u32],
    first_indices: &[u32],
    unique_per_vertex: bool,
    vertex: usize,
    corner: usize,
) -> Option<&'a T> {
    let index = if unique_per_vertex {
        let first = *first_indices.get(vertex)? as usize;
        *indices.get(first)? as usize
    } else {
        *indices.get(corner)? as usize
    };
    values.get(index)
}

struct MeshSkin {
    skin: usize,
    /// Веса по исходному индексу вершины (local joint, сырой вес).
    per_vertex: Vec<Vec<Influence>>,
}

struct Converter<'a> {
    scene: &'a ufbx::Scene,
    node_map: HashMap<usize, usize>,
    node_by_element: HashMap<usize, usize>,
    morph_nodes: HashMap<usize, Option<usize>>,
    mesh_map: HashMap<usize, usize>,
    material_map: HashMap<usize, usize>,
    texture_map: HashMap<usize, usize>,
    uv_set_names: Vec<String>,
    mesh_skin: HashMap<usize, usize>,
    total_positions: usize,
    total_indices: usize,
    total_texture_bytes: usize,
    attribute_budget: usize,
    weight_budget: usize,
    morph_positions: usize,
    anim_values: usize,
    limit_reported: bool,
}

impl<'a> Converter<'a> {
    fn limit_finding(&mut self, asset: &mut Asset, object: String, what_ru: &str, what_en: &str) {
        if !self.limit_reported {
            self.limit_reported = true;
            finding(
                asset,
                Status::Skipped,
                "fbx.limit",
                object,
                format!(
                    "Достигнут предел анализа ({what_ru}). Остаток данных сохранён с отметкой неполноты; разделите модель и повторите проверку."
                ),
                format!(
                    "Analysis limit reached ({what_en}). The rest is kept marked incomplete; split the model and check the parts separately."
                ),
            );
        }
    }

    fn uv_index(&self, texture: &ufbx::Texture) -> usize {
        let name: &str = &texture.uv_set;
        if name.is_empty() {
            return 0;
        }
        self.uv_set_names.iter().position(|n| n == name).unwrap_or(0)
    }

    fn convert_textures(&mut self, asset: &mut Asset, dir: &Path, cancelled: &dyn Fn() -> bool) -> Result<(), String> {
        for (index, texture) in (&self.scene.textures).into_iter().enumerate() {
            check(cancelled)?;
            let object = format!("texture[{index}]");
            let mut entry = Texture { name: texture.element.name.to_string(), ..Texture::default() };
            let embedded: &[u8] = if !texture.content.is_empty() {
                &texture.content
            } else if let Some(video) = &texture.video {
                &video.content
            } else {
                &[]
            };
            let mut data: Vec<u8> = Vec::new();
            if !embedded.is_empty() {
                if self.total_texture_bytes + embedded.len() <= MAX_TEXTURE_BYTES {
                    data = embedded.to_vec();
                    self.total_texture_bytes += data.len();
                } else {
                    self.limit_finding(asset, object.clone(), "объём текстур", "texture bytes");
                }
            } else if texture.type_ == ufbx::TextureType::File {
                let rel: &str =
                    if !texture.relative_filename.is_empty() { &texture.relative_filename } else { &texture.filename };
                match read_external(dir, rel, &mut self.total_texture_bytes, cancelled) {
                    Some(bytes) => data = bytes,
                    None => {
                        entry.missing = true;
                        finding(
                            asset,
                            Status::Warning,
                            "fbx.texture_missing",
                            object.clone(),
                            "Внешняя карта текстуры недоступна: файл отсутствует, находится вне каталога снимка или не является обычным файлом. Проверьте остальные связи и сами данные; поместите карту в каталог модели и повторите проверку.".to_string(),
                            "External texture is unavailable: the file is missing, outside the snapshot folder, or not a regular file. Other links and data were still checked; place the map in the model folder and check again.".to_string(),
                        );
                    }
                }
            } else {
                entry.missing = true;
                finding(
                    asset,
                    Status::Skipped,
                    "fbx.texture_skipped",
                    object.clone(),
                    "Карта создана процедурно или слоем и не имеет файла для проверки её пикселей. Проверьте привязку карты к материалам и замените процедурный источник файлом, если нужна проверка изображения.".to_string(),
                    "The map is procedural or layered and has no file whose pixels can be checked. Check the map binding and replace the procedural source with a file if pixel checks are needed.".to_string(),
                );
            }
            if entry.missing {
                entry.key = base_name(if !texture.filename.is_empty() {
                    &texture.filename
                } else {
                    &texture.relative_filename
                });
            } else if data.is_empty() {
                entry.key = texture.element.name.to_string();
                entry.missing = true;
            } else {
                entry.key = content_key(&data);
                entry.channels = crate::game_gltf::png_channels(&data);
                match imagesize::blob_size(&data) {
                    Ok(size) => {
                        entry.width = u32::try_from(size.width).unwrap_or(u32::MAX);
                        entry.height = u32::try_from(size.height).unwrap_or(u32::MAX);
                    }
                    Err(_) => {
                        entry.damaged = true;
                        finding(
                            asset,
                            Status::Warning,
                            "fbx.texture_damaged",
                            object.clone(),
                            "Содержимое карты не распознано как изображение. Проверьте файл карты и повторите проверку; остальные данные доступны.".to_string(),
                            "The map content is not recognized as an image. Check the map file and check again; the rest of the data is available.".to_string(),
                        );
                    }
                }
            }
            entry.bytes = data.len() as u64;
            entry.data = std::sync::Arc::from(data);
            asset.textures.push(entry);
        }
        Ok(())
    }

    fn add_map(&self, material: &mut Material, usage: &str, map: &ufbx::MaterialMap) {
        let Some(texture_ref) = &map.texture else {
            return;
        };
        let texture: &ufbx::Texture = texture_ref.as_ref();
        let Some(&texture_index) = self.texture_map.get(&addr(texture)) else {
            return;
        };
        if material.maps.iter().any(|m| m.texture == texture_index && m.usage == usage) {
            return;
        }
        material.maps.push(Map {
            usage: usage.to_string(),
            texture: texture_index,
            uv: self.uv_index(texture),
            channels: match usage {
                "baseColor" => "RGBA",
                "normal" | "emissive" => "RGB",
                _ => "R",
            }
            .into(),
            transform: uv_transform(texture),
        });
    }

    fn convert_materials(&mut self, asset: &mut Asset, cancelled: &dyn Fn() -> bool) -> Result<(), String> {
        for mat in &self.scene.materials {
            check(cancelled)?;
            let pbr_on = mat.features.pbr.enabled;
            let base = if pbr_on && mat.pbr.base_color.has_value {
                &mat.pbr.base_color
            } else if mat.fbx.diffuse_color.has_value {
                &mat.fbx.diffuse_color
            } else if mat.pbr.base_color.has_value {
                &mat.pbr.base_color
            } else {
                &mat.fbx.diffuse_color
            };
            let mut color = [1.0_f64; 4];
            if base.has_value {
                color = [
                    base.value_vec4.x,
                    base.value_vec4.y,
                    base.value_vec4.z,
                    if base.value_components >= 4 { base.value_vec4.w } else { 1. },
                ];
            }
            let alpha = if pbr_on && mat.pbr.opacity.has_value {
                mat.pbr.opacity.value_vec4.x
            } else if mat.fbx.transparency_factor.has_value {
                1.0 - mat.fbx.transparency_factor.value_vec4.x
            } else {
                color[3]
            };
            color[3] = alpha;
            let alpha_mode = if alpha < 0.999 { Alpha::Blend } else { Alpha::Opaque };
            let mut material = Material {
                name: mat.element.name.to_string(),
                alpha: alpha_mode,
                color,
                double_sided: mat.features.double_sided.enabled,
                ..Material::default()
            };
            // Сначала PBR-представление ufbx, затем исходные FBX-карты;
            // одинаковые (назначение, карта) не дублируются.
            self.add_map(&mut material, "baseColor", &mat.pbr.base_color);
            self.add_map(&mut material, "opacity", &mat.pbr.opacity);
            self.add_map(&mut material, "normal", &mat.pbr.normal_map);
            self.add_map(&mut material, "emissive", &mat.pbr.emission_color);
            self.add_map(&mut material, "occlusion", &mat.pbr.ambient_occlusion);
            self.add_map(&mut material, "metalness", &mat.pbr.metalness);
            self.add_map(&mut material, "roughness", &mat.pbr.roughness);
            self.add_map(&mut material, "displacement", &mat.pbr.displacement_map);
            self.add_map(&mut material, "baseColor", &mat.fbx.diffuse_color);
            self.add_map(&mut material, "opacity", &mat.fbx.transparency_factor);
            self.add_map(&mut material, "normal", &mat.fbx.normal_map);
            self.add_map(&mut material, "bump", &mat.fbx.bump);
            self.add_map(&mut material, "emissive", &mat.fbx.emission_color);
            self.add_map(&mut material, "displacement", &mat.fbx.displacement);
            let mut seen = material.maps.iter().map(|map| map.texture).collect::<std::collections::HashSet<_>>();
            // Шейдерные текстуры, не попавшие в карты выше.
            for link in &mat.textures {
                let texture: &ufbx::Texture = link.texture.as_ref();
                let Some(&texture_index) = self.texture_map.get(&addr(texture)) else {
                    continue;
                };
                if !seen.insert(texture_index) {
                    continue;
                }
                material.maps.push(Map {
                    usage: link.material_prop.to_string(),
                    texture: texture_index,
                    uv: self.uv_index(texture),
                    channels: String::new(),
                    transform: uv_transform(texture),
                });
            }
            if material.maps.iter().any(|map| map.usage == "opacity") {
                material.alpha = Alpha::Blend;
            }
            asset.materials.push(material);
        }
        Ok(())
    }

    fn convert_skin(
        &mut self,
        asset: &mut Asset,
        mesh_index: usize,
        mesh: &ufbx::Mesh,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Option<MeshSkin>, String> {
        if mesh.skin_deformers.count == 0 {
            return Ok(None);
        }
        let object = format!("mesh[{mesh_index}]");
        let num_vertices = mesh.num_vertices;
        let mut per_vertex: Vec<Vec<Influence>> = vec![Vec::new(); num_vertices];
        let mut skin = Skin { name: mesh.skin_deformers[0].element.name.to_string(), ..Skin::default() };
        let mut joint_by_cluster: HashMap<(usize, usize), usize> = HashMap::new();
        for (deformer_index, deformer) in (&mesh.skin_deformers).into_iter().enumerate() {
            check(cancelled)?;
            for (cluster_index, cluster) in (&deformer.clusters).into_iter().enumerate() {
                let Some(bone_ref) = &cluster.bone_node else {
                    finding(
                        asset,
                        Status::Warning,
                        "fbx.skin_bone_missing",
                        format!("{object}.skin_deformer[{deformer_index}].cluster[{cluster_index}]"),
                        "Кластер скина не связан с костью, его веса нельзя привязать к суставу. Проверьте связь кости в источнике; остальные веса сохранены.".to_string(),
                        "A skin cluster is not linked to a bone, so its weights cannot be bound to a joint. Check the bone link in the source; other weights are kept.".to_string(),
                    );
                    continue;
                };
                let bone: &ufbx::Node = bone_ref.as_ref();
                let Some(&node_index) = self.node_map.get(&addr(bone)) else {
                    continue;
                };
                let local = skin.joints.len();
                skin.joints.push(node_index);
                skin.inverse_bind.push(matrix(&cluster.geometry_to_bone));
                joint_by_cluster.insert((deformer_index, cluster_index), local);
            }
            for (vertex, entry) in deformer.vertices.iter().enumerate() {
                if cancelled() {
                    return Err(cancelled_err());
                }
                let begin = entry.weight_begin as usize;
                for offset in 0..entry.num_weights as usize {
                    let Some(weight) = deformer.weights.get(begin + offset) else {
                        break;
                    };
                    let Some(&local) = joint_by_cluster.get(&(deformer_index, weight.cluster_index as usize)) else {
                        continue;
                    };
                    if vertex < per_vertex.len() {
                        per_vertex[vertex].push(Influence { joint: local, weight: weight.weight });
                    }
                }
            }
        }
        // Корень скелета: первый сустав, чей родитель не входит в набор суставов.
        let joint_set: std::collections::HashSet<usize> = skin.joints.iter().copied().collect();
        let mut roots = skin.joints.iter().copied().filter(|joint| {
            let Some(node) = self.scene.nodes.get(*joint) else {
                return true;
            };
            let Some(parent) = &node.parent else {
                return true;
            };
            let parent_node: &ufbx::Node = parent.as_ref();
            match self.node_map.get(&addr(parent_node)) {
                Some(parent_index) => !joint_set.contains(parent_index),
                None => true,
            }
        });
        // При нескольких корневых костях общий предок может быть обычным
        // узлом. В таком случае не приписываем всем костям корень первой.
        skin.root = roots.next().filter(|_| roots.next().is_none());
        let skin_index = asset.skins.len();
        asset.skins.push(skin);
        Ok(Some(MeshSkin { skin: skin_index, per_vertex }))
    }

    fn convert_morphs(
        &mut self,
        asset: &mut Asset,
        mesh_index: usize,
        mesh: &ufbx::Mesh,
        base_normals: &[Option<[f64; 3]>],
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<Morph>, String> {
        let mut morphs: Vec<Morph> = Vec::new();
        let mut seen_shapes = std::collections::HashSet::new();
        // Кривая DeformPercent связана с каналом формы, а не напрямую с
        // узлом. Для общей сетки нельзя выдавать первый экземпляр за единственный.
        let instances = &mesh.element.instances;
        let owner = if instances.len() == 1 { self.node_map.get(&addr(&instances[0])).copied() } else { None };
        for deformer in &mesh.blend_deformers {
            for channel in &deformer.channels {
                check(cancelled)?;
                self.morph_nodes
                    .entry(addr(&channel.element))
                    .and_modify(|old| {
                        if *old != owner {
                            *old = None;
                        }
                    })
                    .or_insert(owner);
                let Some(shape_ref) = &channel.target_shape else {
                    continue;
                };
                let shape: &ufbx::BlendShape = shape_ref.as_ref();
                if !seen_shapes.insert(addr(shape)) {
                    continue;
                }
                if self.morph_positions + mesh.num_vertices > MAX_MORPH_POSITIONS {
                    self.limit_finding(asset, format!("mesh[{mesh_index}]"), "морфы", "morph targets");
                    continue;
                }
                self.morph_positions += mesh.num_vertices;
                // Абсолютные позиции цели: база + смещение для затронутых вершин.
                let mut positions: Vec<[f64; 3]> = mesh.vertices.iter().map(|v| [v.x, v.y, v.z]).collect();
                let mut normals: Vec<[f64; 3]> = Vec::new();
                let has_offsets = !shape.normal_offsets.is_empty();
                if has_offsets {
                    normals = base_normals.iter().map(|n| n.unwrap_or([0.0, 0.0, 0.0])).collect();
                }
                for (i, vertex) in shape.offset_vertices.iter().enumerate() {
                    if i % 8192 == 0 {
                        check(cancelled)?;
                    }
                    let vertex = *vertex as usize;
                    if vertex >= positions.len() {
                        push_finding(
                            &mut asset.findings,
                            Finding::new(
                                Status::Error,
                                "fbx.morph_index",
                                format!("mesh[{mesh_index}].morph[{}]", morphs.len()),
                                "Индекс вершины морфа вне сетки. Проверьте привязку.",
                                "Morph vertex outside mesh. Check the binding.",
                            )
                            .with_value(vertex, "vertex"),
                        );
                        continue;
                    }
                    if let Some(offset) = shape.position_offsets.get(i) {
                        positions[vertex][0] += offset.x;
                        positions[vertex][1] += offset.y;
                        positions[vertex][2] += offset.z;
                    }
                    if has_offsets && let Some(offset) = shape.normal_offsets.get(i) {
                        normals[vertex][0] += offset.x;
                        normals[vertex][1] += offset.y;
                        normals[vertex][2] += offset.z;
                    }
                }
                morphs.push(Morph { name: shape.element.name.to_string(), positions, normals, tangents: Vec::new() });
            }
        }
        Ok(morphs)
    }

    #[allow(clippy::too_many_arguments)]
    fn convert_mesh(
        &mut self,
        asset: &mut Asset,
        mesh_index: usize,
        mesh: &ufbx::Mesh,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<(), String> {
        let object = format!("mesh[{mesh_index}]");
        let num_vertices = mesh.num_vertices;
        let num_indices = mesh.num_indices;
        check(cancelled)?;

        // Бюджет уникальных позиций и углов по всему файлу.
        let positions_truncated = self.total_positions + num_vertices > MAX_VERTICES;
        let indices_truncated = self.total_indices + num_indices > MAX_INDICES;
        if positions_truncated || indices_truncated || mesh.uv_sets.len() > 32 {
            self.limit_finding(asset, object, "объём сетки или число наборов UV", "mesh size or UV set count");
            asset.meshes.push(Mesh {
                name: mesh.element.name.to_string(),
                primitives: vec![Primitive { incomplete: true, ..Default::default() }],
            });
            return Ok(());
        }
        self.total_positions += num_vertices;
        self.total_indices += num_indices;
        let positions: Vec<[f64; 3]> = mesh.vertices.iter().map(|v| [v.x, v.y, v.z]).collect();

        let skin = self.convert_skin(asset, mesh_index, mesh, cancelled)?;

        // Базовые нормали по вершинам (для морфов и знака касательной):
        // значение берётся через первую индексную запись вершины.
        let first = mesh.vertex_first_index.as_ref();
        let per_vertex_normal: Vec<Option<[f64; 3]>> = (0..num_vertices)
            .map(|vertex| {
                if mesh.vertex_normal.exists {
                    attrib_at(
                        mesh.vertex_normal.values.as_ref(),
                        mesh.vertex_normal.indices.as_ref(),
                        first,
                        true,
                        vertex,
                        0,
                    )
                    .map(v3)
                } else {
                    None
                }
            })
            .collect();
        let morphs = self.convert_morphs(asset, mesh_index, mesh, &per_vertex_normal, cancelled)?;

        // Материал(ы) сетки: индекс материала грани — в mesh.materials.
        let face_material_global = |lookup: &HashMap<usize, usize>, mesh: &ufbx::Mesh, face: usize| -> Option<usize> {
            let local = *mesh.face_material.get(face)? as usize;
            // Доступ через индексацию RefList: `as_ref()` на RefList даёт
            // срез указателей, а не адрес самих объектов.
            let material_ref = mesh.materials.get(local)?;
            let material: &ufbx::Material = material_ref.as_ref();
            lookup.get(&addr(material)).copied()
        };

        // Группировка граней по режиму в исходном порядке.
        #[derive(PartialEq, Clone, Copy)]
        enum Group {
            Triangles,
            Polygons,
            Lines,
            Points,
        }
        let mut groups: Vec<(Group, Vec<usize>)> = Vec::new();
        let polygons = mesh.faces.iter().any(|face| face.num_indices > 3);
        let mut empty_faces = 0usize;
        for (face_index, face) in mesh.faces.iter().enumerate() {
            if face_index.is_multiple_of(8192) {
                check(cancelled)?;
            }
            let group = match face.num_indices {
                0 => {
                    empty_faces += 1;
                    continue;
                }
                1 => Group::Points,
                2 => Group::Lines,
                3 if !polygons => Group::Triangles,
                _ => Group::Polygons,
            };
            match groups.iter_mut().find(|(g, _)| *g == group) {
                Some((_, faces)) => faces.push(face_index),
                None => groups.push((group, vec![face_index])),
            }
        }
        if empty_faces > 0 {
            finding(
                asset,
                Status::Warning,
                "fbx.empty_faces",
                object.clone(),
                "Сетка содержит пустые грани без вершин; они пропущены, остальные грани сохранены. Удалите пустые грани в источнике.".to_string(),
                "The mesh contains empty faces without vertices; they were skipped and other faces kept. Remove empty faces in the source.".to_string(),
            );
        }

        let tangent_set = mesh.uv_sets.iter().find(|set| set.vertex_tangent.exists);
        let need_corner = mesh.vertex_normal.exists && !mesh.vertex_normal.unique_per_vertex
            || mesh.vertex_color.exists && !mesh.vertex_color.unique_per_vertex
            || mesh.uv_sets.iter().any(|s| s.vertex_uv.exists && !s.vertex_uv.unique_per_vertex)
            || tangent_set.map(|s| !s.vertex_tangent.unique_per_vertex).unwrap_or(false);

        let mut out_mesh = Mesh { name: mesh.element.name.to_string(), primitives: Vec::new() };

        for (group, face_list) in &groups {
            check(cancelled)?;
            let mode = match group {
                Group::Triangles => Mode::Triangles,
                Group::Polygons => Mode::Polygons,
                Group::Lines => Mode::Lines,
                Group::Points => Mode::Points,
            };
            let mut corners: Vec<usize> = Vec::new();
            let mut source_corners = Vec::new();
            let mut face_sizes: Vec<usize> = Vec::new();
            let mut face_materials: Vec<Option<usize>> = Vec::new();
            for &face_index in face_list {
                let face = &mesh.faces[face_index];
                let begin = face.index_begin as usize;
                let count = face.num_indices as usize;
                for offset in 0..count {
                    if corners.len().is_multiple_of(8192) {
                        check(cancelled)?;
                    }
                    if let Some(&vertex) = mesh.vertex_indices.get(begin + offset) {
                        corners.push(vertex as usize);
                        source_corners.push(begin + offset);
                    }
                }
                if *group == Group::Polygons {
                    face_sizes.push(count);
                }
                face_materials.push(face_material_global(&self.material_map, mesh, face_index));
            }
            // Атрибуты: либо по позициям, либо по углам (флаг per_corner).
            let slots = if need_corner { corners.len() } else { num_vertices };
            let cost = slots.saturating_mul(
                3 * usize::from(mesh.vertex_normal.exists)
                    + 2 * mesh.uv_sets.len().max(1)
                    + 4 * usize::from(mesh.vertex_color.exists)
                    + 4 * usize::from(tangent_set.is_some()),
            );
            if cost > self.attribute_budget {
                self.limit_finding(asset, object.clone(), "объём атрибутов", "attribute values");
                out_mesh.primitives.push(Primitive { incomplete: true, ..Default::default() });
                continue;
            }
            self.attribute_budget -= cost;
            let slot_ref = |slot: usize| if need_corner { (corners[slot], source_corners[slot]) } else { (slot, 0) };
            let mut normals: Vec<[f64; 3]> = Vec::new();
            if mesh.vertex_normal.exists {
                normals.reserve(slots);
                for slot in 0..slots {
                    if slot % 8192 == 0 {
                        check(cancelled)?;
                    }
                    let (vertex, corner) = slot_ref(slot);
                    let value = attrib_at(
                        mesh.vertex_normal.values.as_ref(),
                        mesh.vertex_normal.indices.as_ref(),
                        first,
                        mesh.vertex_normal.unique_per_vertex,
                        vertex,
                        corner,
                    );
                    normals.push(value.map(v3).unwrap_or([0.0, 0.0, 0.0]));
                }
            }
            let mut uvs: Vec<Vec<[f64; 2]>> = Vec::new();
            for set in mesh.uv_sets.iter() {
                if !set.vertex_uv.exists {
                    uvs.push(Vec::new());
                    continue;
                }
                check(cancelled)?;
                let mut values: Vec<[f64; 2]> = Vec::with_capacity(slots);
                for slot in 0..slots {
                    if slot % 8192 == 0 {
                        check(cancelled)?;
                    }
                    let (vertex, corner) = slot_ref(slot);
                    let value = attrib_at(
                        set.vertex_uv.values.as_ref(),
                        set.vertex_uv.indices.as_ref(),
                        first,
                        set.vertex_uv.unique_per_vertex,
                        vertex,
                        corner,
                    );
                    values.push(value.map(|v| [v.x, v.y]).unwrap_or([f64::NAN; 2]));
                }
                uvs.push(values);
            }
            if mesh.uv_sets.is_empty() && mesh.vertex_uv.exists {
                let mut values: Vec<[f64; 2]> = Vec::with_capacity(slots);
                for slot in 0..slots {
                    if slot % 8192 == 0 {
                        check(cancelled)?;
                    }
                    let (vertex, corner) = slot_ref(slot);
                    let value = attrib_at(
                        mesh.vertex_uv.values.as_ref(),
                        mesh.vertex_uv.indices.as_ref(),
                        first,
                        mesh.vertex_uv.unique_per_vertex,
                        vertex,
                        corner,
                    );
                    values.push(value.map(|v| [v.x, v.y]).unwrap_or([f64::NAN; 2]));
                }
                uvs.push(values);
            }
            let mut tangents: Vec<[f64; 4]> = Vec::new();
            if let Some(set) = tangent_set {
                tangents.reserve(slots);
                for slot in 0..slots {
                    if slot % 8192 == 0 {
                        check(cancelled)?;
                    }
                    let (vertex, corner) = slot_ref(slot);
                    let tangent = attrib_at(
                        set.vertex_tangent.values.as_ref(),
                        set.vertex_tangent.indices.as_ref(),
                        first,
                        set.vertex_tangent.unique_per_vertex,
                        vertex,
                        corner,
                    )
                    .map(v3)
                    .unwrap_or([1.0, 0.0, 0.0]);
                    let bitangent = attrib_at(
                        set.vertex_bitangent.values.as_ref(),
                        set.vertex_bitangent.indices.as_ref(),
                        first,
                        set.vertex_bitangent.unique_per_vertex,
                        vertex,
                        corner,
                    )
                    .filter(|_| set.vertex_bitangent.exists)
                    .map(v3);
                    let normal = if need_corner {
                        normals.get(slot).copied()
                    } else if mesh.vertex_normal.exists {
                        per_vertex_normal.get(vertex).copied().flatten()
                    } else {
                        None
                    };
                    let w = match (normal, bitangent) {
                        (Some(n), Some(b)) => {
                            let cross = [
                                n[1] * tangent[2] - n[2] * tangent[1],
                                n[2] * tangent[0] - n[0] * tangent[2],
                                n[0] * tangent[1] - n[1] * tangent[0],
                            ];
                            let dot = cross[0] * b[0] + cross[1] * b[1] + cross[2] * b[2];
                            if dot < 0.0 { -1.0 } else { 1.0 }
                        }
                        _ => 1.0,
                    };
                    tangents.push([tangent[0], tangent[1], tangent[2], w]);
                }
            }
            let mut colors: Vec<[f64; 4]> = Vec::new();
            if mesh.vertex_color.exists {
                colors.reserve(slots);
                for slot in 0..slots {
                    if slot % 8192 == 0 {
                        check(cancelled)?;
                    }
                    let (vertex, corner) = slot_ref(slot);
                    let value = attrib_at(
                        mesh.vertex_color.values.as_ref(),
                        mesh.vertex_color.indices.as_ref(),
                        first,
                        mesh.vertex_color.unique_per_vertex,
                        vertex,
                        corner,
                    );
                    colors.push(value.map(|v| [v.x, v.y, v.z, v.w]).unwrap_or([1.0, 1.0, 1.0, 1.0]));
                }
            }
            let mut influences: Vec<Vec<Influence>> = Vec::new();
            if let Some(skin_data) = &skin {
                influences.reserve(slots);
                for slot in 0..slots {
                    if slot % 8192 == 0 {
                        check(cancelled)?;
                    }
                    let vertex = if need_corner { corners.get(slot).copied().unwrap_or(0) } else { slot };
                    let row = skin_data.per_vertex.get(vertex).map(Vec::as_slice).unwrap_or_default();
                    if row.len() > self.weight_budget {
                        self.limit_finding(asset, object.clone(), "число влияний", "weight count");
                        break;
                    }
                    self.weight_budget -= row.len();
                    influences.push(row.to_vec());
                }
            }

            // Один материал на примитив, иначе — по граням.
            let single_material = match face_materials.first() {
                Some(first) if face_materials.iter().all(|m| m == first) => *first,
                _ => None,
            };
            let face_materials_field = if single_material.is_some() { Vec::new() } else { face_materials };

            out_mesh.primitives.push(Primitive {
                mode,
                positions: positions.clone(),
                indices: corners,
                face_sizes,
                per_corner: need_corner,
                normals,
                tangents,
                uvs,
                colors,
                influences,
                morphs: morphs.clone(),
                material: single_material,
                face_materials: face_materials_field,
                source_corners,
                incomplete: !mesh.vertex_position.exists,
            });
        }
        if out_mesh.primitives.is_empty() {
            out_mesh.primitives.push(Primitive {
                positions: positions.clone(),
                morphs: morphs.clone(),
                incomplete: true,
                ..Primitive::default()
            });
            finding(
                asset,
                Status::Warning,
                "fbx.mesh_no_faces",
                object.clone(),
                "Сетка не содержит граней; сохранён только массив позиций. Проверьте геометрию в источнике."
                    .to_string(),
                "The mesh has no faces; only the position array was kept. Check the geometry in the source."
                    .to_string(),
            );
        }
        if let Some(skin_data) = &skin {
            self.mesh_skin.insert(mesh_index, skin_data.skin);
        }
        asset.meshes.push(out_mesh);
        Ok(())
    }

    fn convert_nodes(&mut self, asset: &mut Asset, cancelled: &dyn Fn() -> bool) -> Result<(), String> {
        let mesh_skin = &self.mesh_skin;
        let mut node_truncated = false;
        for (index, node) in (&self.scene.nodes).into_iter().enumerate() {
            check(cancelled)?;
            if index >= MAX_NODES {
                node_truncated = true;
                break;
            }
            let parent = node.parent.as_ref().and_then(|parent| {
                let parent_node: &ufbx::Node = parent.as_ref();
                self.node_map.get(&addr(parent_node)).copied()
            });
            let mesh_index = node.mesh.as_ref().and_then(|mesh_ref| {
                let mesh: &ufbx::Mesh = mesh_ref.as_ref();
                self.mesh_map.get(&addr(mesh)).copied()
            });
            let mut materials = Vec::new();
            for material in &node.materials {
                if let Some(&material_index) = self.material_map.get(&addr(material)) {
                    materials.push(material_index);
                }
            }
            let object = format!("node[{index}]");
            if node.is_geometry_transform_helper || node.is_scale_helper {
                finding(
                    asset,
                    Status::Warning,
                    "fbx.helper_node",
                    object.clone(),
                    "ufbx добавил служебный узел преобразования. Он сохранён в исходной нумерации: не считайте его отдельной деталью модели.".to_string(),
                    "ufbx inserted a helper transform node. It is kept in the original numbering: do not count it as a separate model part.".to_string(),
                );
            } else if mesh_index.is_none()
                && !matches!(
                    node.attrib_type,
                    ufbx::ElementType::Unknown
                        | ufbx::ElementType::Node
                        | ufbx::ElementType::Empty
                        | ufbx::ElementType::Bone
                        | ufbx::ElementType::LodGroup
                )
            {
                finding(
                    asset,
                    Status::Skipped,
                    "fbx.unsupported_geometry",
                    object.clone(),
                    "Узел ссылается на геометрию, не преобразуемую в сетку (кривая, поверхность или процедурная геометрия); его треугольники не проверены. Замените источник сеткой для полной проверки.".to_string(),
                    "The node refers to geometry that cannot be converted to a mesh (curve, surface, or procedural geometry); its triangles were not checked. Replace the source with a mesh for a full check.".to_string(),
                );
            }
            asset.nodes.push(Node {
                name: node.element.name.to_string(),
                parent,
                mesh: mesh_index,
                skin: mesh_index.and_then(|m| mesh_skin.get(&m).copied()),
                world: matrix(if mesh_index.is_some() { &node.geometry_to_world } else { &node.node_to_world }),
                active: node.visible,
                materials,
            });
        }
        if node_truncated {
            self.limit_finding(asset, "nodes".to_string(), "узлы", "nodes");
        }
        Ok(())
    }

    fn interpolation_kind(curve: &ufbx::AnimCurve) -> &'static str {
        let kind = curve.keyframes.first().map(|k| k.interpolation).unwrap_or_default();
        if curve.keyframes.iter().take(curve.keyframes.len().saturating_sub(1)).any(|k| k.interpolation != kind) {
            return "FBX_MIXED";
        }
        match kind {
            ufbx::Interpolation::Linear => "LINEAR",
            ufbx::Interpolation::ConstantPrev | ufbx::Interpolation::ConstantNext => "STEP",
            ufbx::Interpolation::Cubic => "FBX_CUBIC",
        }
    }

    fn curve_times_equal(a: &ufbx::AnimCurve, b: &ufbx::AnimCurve) -> bool {
        a.keyframes.len() == b.keyframes.len()
            && a.keyframes.iter().zip(b.keyframes.iter()).all(|(x, y)| x.time.to_bits() == y.time.to_bits())
    }

    fn emit_channel(
        &mut self,
        asset: &mut Asset,
        clip_index: usize,
        node: Option<usize>,
        path: &str,
        curves: &[Option<&ufbx::AnimCurve>],
        cancelled: &dyn Fn() -> bool,
    ) -> Result<(), String> {
        let present: Vec<(usize, &ufbx::AnimCurve)> = curves
            .iter()
            .enumerate()
            .filter_map(|(axis, curve)| curve.map(|c| (axis, c)))
            .filter(|(_, c)| !c.keyframes.is_empty())
            .collect();
        if present.is_empty() {
            return Ok(());
        }
        let needs_three = matches!(path, "translation" | "rotation_euler_deg" | "scale");
        let can_merge = present.len() > 1
            && (!needs_three || present.len() == 3)
            && present.windows(2).all(|w| Self::curve_times_equal(w[0].1, w[1].1));
        let object = format!("clip[{clip_index}]");
        for (axis, curve) in &present {
            for (ki, key) in curve.keyframes.iter().enumerate() {
                if ki % 8192 == 0 {
                    check(cancelled)?;
                }
                if key.interpolation == ufbx::Interpolation::Cubic
                    && [key.left.dx, key.left.dy, key.right.dx, key.right.dy].iter().any(|v| !v.is_finite())
                {
                    push_finding(
                        &mut asset.findings,
                        Finding::new(
                            Status::Error,
                            "animation.tangents",
                            format!(
                                "{object}.channel[{}].axis[{axis}].key[{ki}]",
                                asset.clips.last().unwrap().channels.len()
                            ),
                            "Проверьте входящую и исходящую касательные кривой FBX.",
                            "Check incoming and outgoing FBX curve tangents.",
                        ),
                    );
                }
            }
        }
        if can_merge {
            let count = present[0].1.keyframes.len();
            let kinds_uniform = present.iter().all(|(_, curve)| {
                curve.keyframes.iter().all(|k| k.interpolation == present[0].1.keyframes[0].interpolation)
            });
            if kinds_uniform {
                if self.anim_values + count * present.len() > MAX_ANIM_VALUES {
                    self.limit_finding(asset, object, "анимация", "animation");
                    return Ok(());
                }
                self.anim_values += count * present.len();
                let mut values = Vec::with_capacity(count * present.len());
                for key in 0..count {
                    if key % 8192 == 0 {
                        check(cancelled)?;
                    }
                    for (_, curve) in &present {
                        values.push(curve.keyframes[key].value);
                    }
                }
                // Источник канала добавляет вызывающий код через channels;
                // здесь только канал в сборке клипа (см. convert_clips).
                asset.clips.last_mut().expect("clip exists").channels.push(Channel {
                    node,
                    path: path.to_string(),
                    interpolation: Self::interpolation_kind(present[0].1).to_string(),
                    times: present[0].1.keyframes.iter().map(|k| k.time).collect(),
                    components: present.len(),
                    values,
                });
                return Ok(());
            }
        }
        // По осям: сохраняет ключи каждой кривой как в источнике.
        let present_len = present.len();
        for (axis, curve) in &present {
            let curve = *curve;
            if self.anim_values + curve.keyframes.len() > MAX_ANIM_VALUES {
                self.limit_finding(asset, object.clone(), "анимация", "animation");
                continue;
            }
            self.anim_values += curve.keyframes.len();
            let axis_path = match present_len {
                1 if !needs_three => path.chars().take(128).collect(),
                _ => format!("{path}.{}", ["x", "y", "z"][*axis]),
            };
            asset.clips.last_mut().expect("clip exists").channels.push(Channel {
                node,
                path: axis_path,
                interpolation: Self::interpolation_kind(curve).to_string(),
                times: curve.keyframes.iter().map(|k| k.time).collect(),
                components: 1,
                values: curve.keyframes.iter().map(|k| k.value).collect(),
            });
        }
        Ok(())
    }

    fn classify_prop(prop: &str) -> &'static str {
        let lower = prop.to_ascii_lowercase();
        if lower.contains("translation") || lower == "t" || lower == "lcl translation" {
            "translation"
        } else if lower.contains("rotation") || lower == "r" || lower == "lcl rotation" {
            "rotation_euler_deg"
        } else if lower.contains("scaling") || lower == "s" || lower == "lcl scaling" {
            "scale"
        } else if lower.contains("weight") || lower == "deformpercent" {
            "weights"
        } else if lower == "visibility" {
            "visibility"
        } else {
            // Произвольное свойство FBX: путь канала — его имя как в источнике.
            // Возвращается статическая строка-заглушка, вызывающий код подменяет путь.
            "fbx_prop"
        }
    }

    fn convert_clips(&mut self, asset: &mut Asset, cancelled: &dyn Fn() -> bool) -> Result<(), String> {
        for (clip_index, stack) in (&self.scene.anim_stacks).into_iter().enumerate() {
            check(cancelled)?;
            let object = format!("clip[{clip_index}]");
            asset.clips.push(Clip {
                name: stack.element.name.to_string(),
                start: stack.time_begin,
                end: stack.time_end,
                channels: Vec::new(),
            });
            let mut covered = std::collections::HashSet::new();
            for layer in &stack.layers {
                for prop_anim in &layer.anim_props {
                    check(cancelled)?;
                    covered.insert(addr(prop_anim.anim_value.as_ref()));
                    let element = addr(prop_anim.element.as_ref());
                    let node = self
                        .node_by_element
                        .get(&element)
                        .copied()
                        .or_else(|| self.morph_nodes.get(&element).copied().flatten());
                    let prop_name: &str = &prop_anim.prop_name;
                    let classified = Self::classify_prop(prop_name);
                    let curves: [Option<&ufbx::AnimCurve>; 3] = [
                        prop_anim.anim_value.curves[0].as_ref().map(|c| c.as_ref()),
                        prop_anim.anim_value.curves[1].as_ref().map(|c| c.as_ref()),
                        prop_anim.anim_value.curves[2].as_ref().map(|c| c.as_ref()),
                    ];
                    if classified == "weights" {
                        let single = [curves[0].or(curves[1]).or(curves[2]), None, None];
                        self.emit_channel(asset, clip_index, node, "weights", &single, cancelled)?;
                    } else if classified == "fbx_prop" {
                        self.emit_channel(asset, clip_index, node, prop_name, &curves, cancelled)?;
                    } else {
                        self.emit_channel(asset, clip_index, node, classified, &curves, cancelled)?;
                    }
                }
                for value in &layer.anim_values {
                    if covered.contains(&addr(value)) {
                        continue;
                    }
                    check(cancelled)?;
                    let node = self.node_by_element.get(&addr(&value.element)).copied();
                    let curves: [Option<&ufbx::AnimCurve>; 3] = [
                        value.curves[0].as_ref().map(|c| c.as_ref()),
                        value.curves[1].as_ref().map(|c| c.as_ref()),
                        value.curves[2].as_ref().map(|c| c.as_ref()),
                    ];
                    self.emit_channel(asset, clip_index, node, "fbx_anim_value", &curves, cancelled)?;
                }
            }
            if asset.clips[clip_index].channels.is_empty() {
                finding(
                    asset,
                    Status::Warning,
                    "fbx.anim_no_channels",
                    object,
                    "Стек анимации не содержит анимируемых каналов с ключами. Проверьте кривые в источнике; статичная поза и остальные данные доступны.".to_string(),
                    "The animation stack contains no animated channels with keys. Check the curves in the source; the static pose and other data are available.".to_string(),
                );
            }
        }
        Ok(())
    }

    fn convert_lods(&mut self, asset: &mut Asset) {
        for (index, group) in (&self.scene.lod_groups).into_iter().enumerate() {
            let object = format!("lod_group[{index}]");
            let mut levels: Vec<usize> = Vec::new();
            // Владелец группы — узел, экземпляром атрибута которого она является;
            // уровни — дочерние узлы владельца в иерархии.
            let mut owners: Vec<usize> = Vec::new();
            for instance in &group.element.instances {
                if let Some(&node_index) = self.node_map.get(&addr(instance)) {
                    owners.push(node_index);
                }
            }
            if owners.is_empty()
                && let Some(&group_node) = self.node_by_element.get(&addr(&group.element))
            {
                owners.push(group_node);
            }
            if owners.is_empty() {
                // Запасной путь: связи от элемента группы к моделям-владельцам.
                for connection in &group.element.connections_src {
                    let dst: &ufbx::Element = connection.dst.as_ref();
                    if let Some(&node_index) = self.node_by_element.get(&addr(dst))
                        && !owners.contains(&node_index)
                    {
                        owners.push(node_index);
                    }
                }
            }
            let mut listed = std::collections::HashSet::new();
            for owner in &owners {
                if let Some(node) = self.scene.nodes.get(*owner) {
                    for child in &node.children {
                        if let Some(&child_index) = self.node_map.get(&addr(child))
                            && listed.insert(child_index)
                        {
                            levels.push(child_index);
                        }
                    }
                }
            }
            if levels.is_empty() {
                finding(
                    asset,
                    Status::Warning,
                    "fbx.lod_no_levels",
                    object,
                    "Явная группа LOD не связана ни с одним узлом уровня. Проверьте связи уровней в источнике; цепочка не подтверждена.".to_string(),
                    "An explicit LOD group is not linked to any level node. Check the level links in the source; the chain is not confirmed.".to_string(),
                );
                continue;
            }
            asset.lods.push(Lod { name: group.element.name.to_string(), levels, materials: false, inferred: false });
        }
    }
}

/// Прочитать FBX с приватной стабильной копии в общие данные проверки.
/// `Err` — только полная невозможность чтения или отмена.
pub fn read(path: &Path, cancelled: &dyn Fn() -> bool) -> Result<Asset, String> {
    read_scene(path, cancelled).map(|(asset, _)| asset)
}

pub(crate) fn read_scene(path: &Path, cancelled: &dyn Fn() -> bool) -> Result<(Asset, ufbx::SceneRoot), String> {
    let data = read_input(path, cancelled)?;
    let filename = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let root = load_scene(&data, &filename, cancelled, false)?;
    check(cancelled)?;
    let scene: &ufbx::Scene = &root;

    let mut asset = Asset { format: "FBX".to_string(), ..Asset::default() };
    for warning in &scene.metadata.warnings {
        use ufbx::WarningType::*;
        let (status, code, ru, en) = match warning.type_ {
            IndexClamped => (
                Status::Error,
                "fbx.index",
                "Индекс вне диапазона. Проверьте ссылки вершин и атрибутов.",
                "Index out of bounds. Check vertex and attribute references.",
            ),
            MissingGeometryData | TruncatedArray | BadBase64Content => (
                Status::Error,
                "fbx.truncated",
                "Повреждены данные FBX. Проверьте целостность экспорта.",
                "Invalid FBX data. Check export integrity.",
            ),
            DuplicateConnection | DuplicateObjectId => (
                Status::Error,
                "fbx.duplicate",
                "Повторная связь или идентификатор. Проверьте структуру сцены.",
                "Duplicate link or identifier. Check scene structure.",
            ),
            _ => (
                Status::Warning,
                "fbx.reader",
                "Читатель сообщил о проблеме FBX. Проверьте свойства объекта.",
                "FBX reader warning. Check object properties.",
            ),
        };
        push_finding(
            &mut asset.findings,
            Finding::new(status, code, format!("element[{}].{:?}", warning.element_id, warning.type_), ru, en)
                .with_value(warning.count, "events"),
        );
    }

    let mut node_map: HashMap<usize, usize> = HashMap::new();
    let mut node_by_element: HashMap<usize, usize> = HashMap::new();
    for (index, node) in (&scene.nodes).into_iter().enumerate() {
        node_map.insert(addr(node), index);
        node_by_element.insert(addr(&node.element), index);
    }
    let mut mesh_map: HashMap<usize, usize> = HashMap::new();
    for (index, mesh) in (&scene.meshes).into_iter().enumerate() {
        mesh_map.insert(addr(mesh), index);
    }
    let mut material_map: HashMap<usize, usize> = HashMap::new();
    for (index, material) in (&scene.materials).into_iter().enumerate() {
        material_map.insert(addr(material), index);
    }
    let mut texture_map: HashMap<usize, usize> = HashMap::new();
    for (index, texture) in (&scene.textures).into_iter().enumerate() {
        texture_map.insert(addr(texture), index);
    }
    let mut uv_set_names: Vec<String> = Vec::new();
    for mesh in &scene.meshes {
        for set in &mesh.uv_sets {
            let name = set.name.to_string();
            if uv_set_names.len() < 32 && !uv_set_names.contains(&name) {
                uv_set_names.push(name);
            }
        }
    }

    let mut converter = Converter {
        scene,
        node_map,
        node_by_element,
        morph_nodes: HashMap::new(),
        mesh_map,
        material_map,
        texture_map,
        uv_set_names,
        mesh_skin: HashMap::new(),
        total_positions: 0,
        total_indices: 0,
        total_texture_bytes: 0,
        attribute_budget: 48_000_000,
        weight_budget: 8_000_000,
        morph_positions: 0,
        anim_values: 0,
        limit_reported: false,
    };

    let dir = path.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| PathBuf::from("."));
    converter.convert_textures(&mut asset, &dir, cancelled)?;
    converter.convert_materials(&mut asset, cancelled)?;
    for (mesh_index, mesh) in (&scene.meshes).into_iter().enumerate() {
        converter.convert_mesh(&mut asset, mesh_index, mesh, cancelled)?;
    }
    converter.convert_nodes(&mut asset, cancelled)?;
    converter.convert_clips(&mut asset, cancelled)?;
    converter.convert_lods(&mut asset);
    asset.infer_lods();

    // Кэши геометрии не вычисляются: исходная геометрия сеток уже передана.
    for (index, _cache) in (&scene.cache_deformers).into_iter().enumerate() {
        finding(
            &mut asset,
            Status::Skipped,
            "fbx.cache_deformer_skipped",
            format!("cache_deformer[{index}]"),
            "Деформер кэша геометрии не вычислен: проверка использует исходные сетки файла. Для проверки кэшированной позы экспортируйте сетку явно.".to_string(),
            "The geometry cache deformer was not evaluated: checking uses the source meshes of the file. Export the mesh explicitly to check a cached pose.".to_string(),
        );
    }
    check(cancelled)?;
    Ok((asset, root))
}

#[cfg(test)]
pub(crate) mod sample;

#[cfg(test)]
mod tests {
    use super::sample::ASCII_FBX;
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn write_sample(name: &str, content: &str) -> PathBuf {
        let dir = std::env::temp_dir().join("faska-fbx-tests");
        std::fs::create_dir_all(&dir).unwrap();
        let unique = COUNTER.fetch_add(1, Ordering::SeqCst);
        let path = dir.join(format!("{name}-{}-{unique}.fbx", std::process::id()));
        std::fs::write(&path, content).unwrap();
        path
    }

    #[test]
    fn binary_and_ascii_have_the_same_deformers_hierarchy_and_clip() {
        let data = sample::binary(ASCII_FBX);
        let src = write_sample("binary", ASCII_FBX);
        let ascii = read(&src, &|| false).unwrap();
        std::fs::write(&src, &data).unwrap();
        let error = crate::resources::prepare_for_view(&src, || false).unwrap_err();
        assert_eq!(error.kind, std::io::ErrorKind::NotFound);
        let copy = error.partial.unwrap();
        std::fs::remove_file(&src).unwrap();
        assert_eq!(copy.clips()[0].name, "Walk");
        let binary = read(copy.path(), &|| false).unwrap();
        let p = &binary.meshes[0].primitives[0];
        assert_eq!(p.indices, ascii.meshes[0].primitives[0].indices);
        assert_eq!(p.uvs, ascii.meshes[0].primitives[0].uvs);
        assert_eq!(p.morphs[0].positions[1], [2., 0.5, 0.]);
        assert_eq!(p.influences[0][0].weight, 0.25);
        assert_eq!(binary.skins[0].joints, ascii.skins[0].joints);
        assert_eq!(binary.lods[0].levels, ascii.lods[0].levels);
        assert_eq!(binary.clips[0].channels[0].values, ascii.clips[0].channels[0].values);
        assert_eq!(binary.materials[0].color, ascii.materials[0].color);
        let result = crate::audit::check(&binary, &|| false).unwrap();
        assert_eq!((result.metrics.triangles, result.metrics.instance_triangles), (4, 8));
        assert!(result.findings.iter().any(|f| f.code == "texture.missing"));
    }

    #[test]
    fn animated_ascii_and_binary_evaluate_node_joint_and_shape() {
        use crate::surface::{Mode, Settings, Source};
        for kind in ["node", "skin", "morph"] {
            let ascii = sample::animated(kind);
            for binary in [false, true] {
                let path = write_sample(kind, &ascii);
                if binary {
                    std::fs::write(&path, sample::binary(&ascii)).unwrap();
                }
                let snapshot = crate::resources::prepare(&path).unwrap();
                std::fs::remove_file(path).unwrap();
                let asset = read(snapshot.path(), &|| false).unwrap();
                assert_eq!(asset.clips.len(), 1);
                assert_eq!(
                    snapshot.clips()[0].limit,
                    (kind == "morph").then_some(ChannelLimit::FbxMorph),
                    "{kind}, binary={binary}"
                );
                let channel = &asset.clips[0].channels[0];
                assert_eq!(channel.times, [0., 1.]);
                if kind == "morph" {
                    assert_eq!(channel.path, "weights");
                    assert_eq!(asset.nodes[channel.node.unwrap()].mesh, Some(0));
                    assert_eq!(channel.values, [0., 100.]);
                    assert_eq!(asset.meshes[0].primitives[0].morphs.len(), 1);
                } else {
                    assert_eq!(channel.path, "translation");
                    assert_eq!(
                        asset.nodes[channel.node.unwrap()].name,
                        if kind == "skin" { "BoneA" } else { "MeshNodeA" }
                    );
                }
                let source = Source::load(&snapshot, &|| false).unwrap();
                let settings = Settings { mode: Mode::Normals, ..Settings::default() };
                let edges = crate::audit::check(&asset, &|| false)
                    .unwrap()
                    .findings
                    .into_iter()
                    .find(|f| f.code == "topology.open_edge")
                    .unwrap()
                    .places
                    .unwrap();
                assert_eq!(
                    source.highlight(edges.clone(), &[0, 0], 0., &|| false).unwrap_err(),
                    crate::surface::highlight::Failure::Surface(crate::surface::Error::Pose)
                );
                for time in [0., 0.5, 1.] {
                    let geometry = source.build(settings, &[0], time, &|| false).unwrap();
                    assert_eq!(geometry.vertices.len(), 6);
                    let h = source.highlight(edges.clone(), &[0], time, &|| false).unwrap();
                    assert_eq!(h.locations[0].face.corners, [0, 1, 2]);
                    let mark = h.mark(Default::default()).unwrap();
                    assert_eq!(mark.primary[0], geometry.vertices[0].xyz.map(f64::from));
                    assert_eq!(mark.primary[1], geometry.vertices[1].xyz.map(f64::from));
                    let x = geometry.vertices.iter().map(|v| v.xyz[0]).fold(f32::INFINITY, f32::min);
                    assert!((f64::from(x) - time * 0.75).abs() < 1e-5, "{kind}, binary={binary}, t={time}, x={x}");
                }
            }
        }
    }

    #[test]
    fn ascii_mesh_materials_nodes_and_missing_texture() {
        let path = write_sample("ascii", ASCII_FBX);
        let asset = read(&path, &|| false).expect("ascii FBX must load");
        assert_eq!(asset.format, "FBX");
        assert_eq!(
            asset.meshes.len(),
            1,
            "findings: {:?}",
            asset.findings.iter().map(|f| f.code.as_str()).collect::<Vec<_>>()
        );
        let mesh = &asset.meshes[0];
        assert_eq!(mesh.primitives.len(), 1);
        let prim = &mesh.primitives[0];
        assert_eq!(prim.positions.len(), 4);
        assert_eq!(prim.positions[1], [1.0, 0.0, 0.0]);
        assert_eq!(prim.indices.len(), 8);
        assert_eq!(prim.mode, Mode::Polygons);
        assert_eq!(prim.face_sizes, vec![4, 4]);
        assert!(prim.per_corner, "normals/uv are per corner in the sample");
        assert_eq!(prim.normals.len(), 8);
        assert_eq!(prim.normals[0], [0.0, 0.0, 1.0]);
        assert_eq!(prim.uvs.len(), 1);
        assert_eq!(prim.uvs[0].len(), 8);
        assert_eq!(prim.uvs[0][1], [1.0, 0.0]);
        assert_eq!(prim.material, Some(0));
        assert_eq!(asset.materials.len(), 1);
        assert_eq!(asset.materials[0].color, [0.25, 0.5, 0.75, 1.0]);
        // Отсутствующая внешняя карта: слот сохранён, помечен missing.
        assert_eq!(asset.textures.len(), 1);
        assert!(asset.textures[0].missing);
        assert_eq!(asset.textures[0].key, "missing.png");
        assert!(asset.findings.iter().any(|f| f.code == "fbx.texture_missing" && f.object == "texture[0]"));
        // Два узла с одной сеткой (экземпляры), исходный порядок сохранён.
        let mesh_nodes: Vec<usize> = asset
            .nodes
            .iter()
            .filter(|n| n.mesh == Some(0))
            .map(|n| asset.nodes.iter().position(|x| std::ptr::eq(x, n)).unwrap())
            .collect();
        assert_eq!(mesh_nodes.len(), 2, "nodes: {:?}", asset.nodes.iter().map(|n| n.name.clone()).collect::<Vec<_>>());
        // Мировая матрица второго экземпляра содержит перенос x=5.
        let second = &asset.nodes[mesh_nodes[1]];
        assert_eq!(second.world[12], 5.0);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn ascii_animation_stack_becomes_clip() {
        let path = write_sample("anim", ASCII_FBX);
        let asset = read(&path, &|| false).expect("ascii FBX must load");
        assert_eq!(
            asset.clips.len(),
            1,
            "findings: {:?}",
            asset.findings.iter().map(|f| f.code.as_str()).collect::<Vec<_>>()
        );
        let clip = &asset.clips[0];
        assert_eq!(clip.name, "Walk");
        assert!(clip.end > clip.start && clip.start >= 0.0);
        let channel = clip.channels.iter().find(|c| c.path == "translation").unwrap_or_else(|| {
            panic!("channels: {:?}", clip.channels.iter().map(|c| c.path.clone()).collect::<Vec<_>>())
        });
        assert_eq!(channel.components, 3);
        assert_eq!(channel.values.len(), 6);
        assert_eq!(channel.values[3], 3.0);
        assert!(channel.node.is_some());
        assert_eq!(channel.interpolation, "LINEAR");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn skin_morph_and_lod_are_preserved_raw() {
        let path = write_sample("skinmorphlod", ASCII_FBX);
        let asset = read(&path, &|| false).expect("ascii FBX must load");
        // Скин: один сустав (кость), веса как в источнике (0.25/0.75 без
        // нормализации), влияния развёрнуты по углам.
        assert_eq!(
            asset.skins.len(),
            1,
            "findings: {:?}",
            asset.findings.iter().map(|f| f.code.as_str()).collect::<Vec<_>>()
        );
        let bone_index = asset.nodes.iter().position(|n| n.name == "BoneA").expect("bone node present");
        assert_eq!(asset.skins[0].joints, vec![bone_index]);
        assert_eq!(asset.skins[0].root, Some(bone_index));
        assert_eq!(asset.skins[0].inverse_bind.len(), 1);
        let prim = &asset.meshes[0].primitives[0];
        assert!(prim.per_corner);
        assert_eq!(prim.influences.len(), 8);
        assert_eq!(prim.influences[0].len(), 1);
        assert_eq!(prim.influences[0][0].joint, 0);
        assert_eq!(prim.influences[0][0].weight, 0.25);
        assert_eq!(prim.influences[7][0].weight, 0.75);
        assert!(asset.nodes.iter().filter(|n| n.mesh == Some(0)).all(|n| n.skin == Some(0)));
        // Морф: абсолютные позиции цели = база + смещение ufbx
        // (вершина 1: (1,0,0) + (1,0.5,0)).
        assert_eq!(prim.morphs.len(), 1);
        assert_eq!(prim.morphs[0].name, "Smile");
        assert_eq!(prim.morphs[0].positions.len(), 4);
        assert_eq!(prim.morphs[0].positions[1], [2.0, 0.5, 0.0]);
        assert_eq!(prim.morphs[0].positions[0], [0.0, 0.0, 0.0]);
        // Явный LOD: уровни — дочерние узлы группы (обе сетки), не эвристика.
        assert_eq!(asset.lods.len(), 1);
        assert!(!asset.lods[0].inferred);
        assert!(!asset.lods[0].materials);
        let mesh_nodes: Vec<usize> =
            asset.nodes.iter().enumerate().filter(|(_, n)| n.mesh == Some(0)).map(|(i, _)| i).collect();
        assert_eq!(asset.lods[0].levels, mesh_nodes);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn cancelled_and_broken_inputs_are_errors() {
        let path = write_sample("anim2", ASCII_FBX);
        assert!(read(&path, &|| true).is_err());
        let broken = write_sample("broken", "this is not an FBX file at all\n");
        let result = read(&broken, &|| false);
        assert!(result.is_err(), "garbage input must be Err, got ok");
        let missing = std::env::temp_dir().join("faska-fbx-tests").join("no-such-file.fbx");
        assert!(read(&missing, &|| false).is_err());
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(&broken);
    }

    #[test]
    fn dependencies_lists_relative_texture() {
        let path = write_sample("deps", ASCII_FBX);
        let deps = dependencies(&path).expect("dependencies must parse");
        assert!(deps.iter().any(|d| d.contains("missing.png")), "deps: {deps:?}");
        let _ = std::fs::remove_file(&path);
    }
}
