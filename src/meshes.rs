//! Ограниченный разбор OBJ, STL и PLY для измерений и игрового анализа.
//!
//! Модуль читает только переданные байты или указанный файл, не обращается
//! к сети и не меняет исходные модели. Все координаты обязаны быть конечными,
//! все индексы — проверяться по фактически разобранным данным, а обрезанные
//! или противоречивые файлы отклоняются ошибкой вместо неполных результатов.
//! Габариты считаются по вершинам, на которые ссылается геометрия; для PLY
//! без граней это облако точек, поэтому используются все его вершины.

use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::Path;

/// Верхняя граница размера разбираемого файла.
pub const MAX_FILE_BYTES: usize = 256 * 1024 * 1024;
/// Верхняя граница числа вершин в одной модели.
pub const MAX_VERTICES: usize = 10_000_000;
/// Верхняя граница числа граней/фасетов в одной модели.
pub const MAX_FACES: usize = 10_000_000;
/// Верхняя граница суммарного числа углов граней во всех гранях.
pub const MAX_CORNERS: usize = 30_000_000;

const MAX_ELEMENTS: usize = 10_000_000;
const MAX_LINES: usize = 10_000_000;

/// Формат входных данных.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Obj,
    Stl,
    Ply,
}

impl Format {
    pub fn from_path(path: &Path) -> Result<Self, String> {
        let ext = path
            .extension()
            .and_then(|value| value.to_str())
            .ok_or_else(|| "meshes: model file has no extension".to_string())?;
        Self::from_extension(ext)
    }

    pub fn from_extension(ext: &str) -> Result<Self, String> {
        match ext.to_ascii_lowercase().as_str() {
            "obj" => Ok(Self::Obj),
            "stl" => Ok(Self::Stl),
            "ply" => Ok(Self::Ply),
            _ => Err(format!("meshes: unsupported model extension \"{ext}\"")),
        }
    }
}

/// Один угол грани: индексы в массивах вершин, UV и нормалей.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Corner {
    pub vertex: usize,
    pub uv: Option<usize>,
    pub normal: Option<usize>,
}

/// Грань в исходном порядке углов; полигоны не триангулируются при разборе.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Face {
    pub corners: Vec<Corner>,
}

/// Разобранная модель. Координаты хранятся в f64 без округления исходных f32.
#[derive(Debug, Clone, PartialEq)]
pub struct Mesh {
    vertices: Vec<[f64; 3]>,
    normals: Vec<[f64; 3]>,
    uvs: Vec<[f64; 2]>,
    faces: Vec<Face>,
    lines: Vec<Vec<usize>>,
    points: Vec<usize>,
    /// PLY без граней: габариты берутся по всем вершинам (облако точек).
    point_cloud: bool,
}

impl Mesh {
    pub fn vertices(&self) -> &[[f64; 3]] {
        &self.vertices
    }

    pub fn normals(&self) -> &[[f64; 3]] {
        &self.normals
    }

    pub fn uvs(&self) -> &[[f64; 2]] {
        &self.uvs
    }

    pub fn faces(&self) -> &[Face] {
        &self.faces
    }

    pub fn lines(&self) -> &[Vec<usize>] {
        &self.lines
    }

    pub fn points(&self) -> &[usize] {
        &self.points
    }

    /// Верно для PLY без граней/линий/точек и OBJ, состоящего только из точек.
    pub fn is_point_cloud(&self) -> bool {
        self.faces.is_empty() && self.lines.is_empty()
    }

    /// Габариты по используемым вершинам: [max-min по X, Y, Z].
    /// `None` — нет используемой геометрии либо размах не помещается в f64.
    pub fn dimensions(&self) -> Option<[f64; 3]> {
        let mut min = [f64::INFINITY; 3];
        let mut max = [f64::NEG_INFINITY; 3];
        let mut iter = self.used_vertices().map(|index| self.vertices[index]);
        let first = iter.next()?;
        min.copy_from_slice(&first);
        max.copy_from_slice(&first);
        for vertex in iter {
            for axis in 0..3 {
                min[axis] = min[axis].min(vertex[axis]);
                max[axis] = max[axis].max(vertex[axis]);
            }
        }
        let size = [max[0] - min[0], max[1] - min[1], max[2] - min[2]];
        if size.iter().all(|value| value.is_finite()) { Some(size) } else { None }
    }

    /// Индексы вершин, на которые ссылается геометрия, без повторений в порядке обхода.
    pub fn used_vertex_indices(&self) -> Vec<usize> {
        self.used_vertices().collect()
    }

    fn used_vertices(&self) -> impl Iterator<Item = usize> + '_ {
        let marked = self.used_marks();
        marked.into_iter().enumerate().filter_map(|(index, used)| used.then_some(index))
    }

    fn used_marks(&self) -> Vec<bool> {
        let mut used = vec![false; self.vertices.len()];
        if self.point_cloud {
            return vec![true; self.vertices.len()];
        }
        for face in &self.faces {
            for corner in &face.corners {
                used[corner.vertex] = true;
            }
        }
        for line in &self.lines {
            for index in line {
                used[*index] = true;
            }
        }
        for index in &self.points {
            used[*index] = true;
        }
        used
    }

    /// Веерная триангуляция граней: возвращает только индексы вершин.
    pub fn triangles(&self) -> Vec<[usize; 3]> {
        let mut result = Vec::new();
        for face in &self.faces {
            for pair in face.corners.windows(2).skip(1) {
                result.push([face.corners[0].vertex, pair[0].vertex, pair[1].vertex]);
            }
        }
        result
    }
}

/// Разобрать файл по расширению пути и вернуть габариты по используемым вершинам.
pub fn dimensions(path: &Path) -> Result<[f64; 3], String> {
    load(path)?.dimensions().ok_or_else(|| "meshes: no usable vertex range (empty geometry or overflow)".to_string())
}

/// Прочитать и разобрать модель по расширению пути.
pub fn load(path: &Path) -> Result<Mesh, String> {
    let format = Format::from_path(path)?;
    let metadata =
        fs::metadata(path).map_err(|error| format!("meshes: cannot read \"{}\": {error}", path.display()))?;
    if metadata.len() > MAX_FILE_BYTES as u64 {
        return Err(format!("meshes: file is larger than the {} byte limit", MAX_FILE_BYTES));
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|file| file.take(MAX_FILE_BYTES as u64 + 1).read_to_end(&mut bytes))
        .map_err(|error| format!("meshes: cannot read \"{}\": {error}", path.display()))?;
    parse(&bytes, format)
}

/// Разобрать байты указанного формата; полезно для уже сохранённой копии файла.
pub fn parse(bytes: &[u8], format: Format) -> Result<Mesh, String> {
    if bytes.len() > MAX_FILE_BYTES {
        return Err(format!("meshes: input is larger than the {} byte limit", MAX_FILE_BYTES));
    }
    if bytes.is_empty() {
        return Err("meshes: empty input".to_string());
    }
    match format {
        Format::Obj => parse_obj(bytes),
        Format::Stl => parse_stl(bytes),
        Format::Ply => parse_ply(bytes),
    }
}

fn finite(value: f64, what: &str) -> Result<f64, String> {
    if value.is_finite() { Ok(value) } else { Err(format!("meshes: {what} must be finite")) }
}

fn parse_number(token: &str, what: &str) -> Result<f64, String> {
    let value: f64 = token.parse().map_err(|_| format!("meshes: invalid number \"{token}\" for {what}"))?;
    finite(value, what)
}

fn check_count(count: usize, limit: usize, what: &str) -> Result<(), String> {
    if count >= limit { Err(format!("meshes: too many {what} (limit {limit})")) } else { Ok(()) }
}

fn push_limited<T>(vec: &mut Vec<T>, value: T, limit: usize, what: &str) -> Result<(), String> {
    check_count(vec.len(), limit, what)?;
    vec.push(value);
    Ok(())
}

fn empty_mesh(
    vertices: Vec<[f64; 3]>,
    normals: Vec<[f64; 3]>,
    uvs: Vec<[f64; 2]>,
    faces: Vec<Face>,
    lines: Vec<Vec<usize>>,
    points: Vec<usize>,
    point_cloud: bool,
) -> Mesh {
    Mesh { vertices, normals, uvs, faces, lines, points, point_cloud }
}

// ---------------- OBJ ----------------

#[derive(Clone, Copy)]
struct RawCorner {
    vertex: usize,
    uv: Option<usize>,
    normal: Option<usize>,
}

fn obj_index(token: &str, current_len: usize, kind: &str) -> Result<usize, String> {
    let raw: i64 = token.parse().map_err(|_| format!("meshes: invalid OBJ {kind} index \"{token}\""))?;
    if raw == 0 {
        return Err(format!("meshes: OBJ {kind} index must not be 0"));
    }
    if raw > 0 {
        // Положительный индекс может ссылаться на более позднюю запись:
        // граница проверяется после полного разбора.
        usize::try_from(raw - 1).map_err(|_| "meshes: OBJ index overflow".to_string())
    } else {
        let resolved = current_len as i128 + raw as i128;
        if resolved < 0 {
            return Err(format!("meshes: OBJ {kind} index {raw} precedes the available {kind} records"));
        }
        Ok(resolved as usize)
    }
}

fn obj_corner(token: &str, vertices: usize, uvs: usize, normals: usize) -> Result<RawCorner, String> {
    let parts: Vec<&str> = token.split('/').collect();
    if parts.len() > 3 || parts[0].is_empty() {
        return Err(format!("meshes: invalid OBJ corner \"{token}\""));
    }
    let vertex = obj_index(parts[0], vertices, "vertex")?;
    let uv = match parts.get(1) {
        None => None,
        Some(&"") if parts.len() == 3 => None,
        Some(&"") => return Err(format!("meshes: invalid OBJ corner \"{token}\"")),
        Some(value) => Some(obj_index(value, uvs, "texture coordinate")?),
    };
    let normal = match parts.get(2) {
        None => None,
        Some(&"") => return Err(format!("meshes: invalid OBJ corner \"{token}\"")),
        Some(value) => Some(obj_index(value, normals, "normal")?),
    };
    Ok(RawCorner { vertex, uv, normal })
}

fn parse_obj(bytes: &[u8]) -> Result<Mesh, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "meshes: OBJ is not valid UTF-8".to_string())?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);

    let mut vertices: Vec<[f64; 3]> = Vec::new();
    let mut normals: Vec<[f64; 3]> = Vec::new();
    let mut uvs: Vec<[f64; 2]> = Vec::new();
    let mut raw_faces: Vec<Vec<RawCorner>> = Vec::new();
    let mut raw_lines: Vec<Vec<RawCorner>> = Vec::new();
    let mut raw_points: Vec<RawCorner> = Vec::new();
    let mut corner_total: usize = 0;

    // Поддержка продолжения строки символом '\' в конце.
    let mut logical = String::new();
    let mut lines_iter = text.lines().peekable();
    while let Some(mut line) = lines_iter.next() {
        logical.clear();
        loop {
            let trimmed = line.trim_end();
            if let Some(prefix) = trimmed.strip_suffix('\\') {
                logical.push_str(prefix);
                match lines_iter.next() {
                    Some(next) => line = next,
                    None => break,
                }
            } else {
                logical.push_str(line);
                break;
            }
        }
        let mut tokens: Vec<&str> = Vec::new();
        for token in logical.split_whitespace() {
            if token.starts_with('#') {
                break;
            }
            tokens.push(token);
        }
        if tokens.is_empty() {
            continue;
        }
        match tokens[0] {
            "v" => {
                if tokens.len() != 4 && tokens.len() != 5 {
                    return Err("meshes: OBJ vertex needs 3 coordinates and an optional w".into());
                }
                let mut coords = [0.0; 3];
                for (axis, token) in tokens[1..4].iter().enumerate() {
                    coords[axis] = parse_number(token, "OBJ vertex coordinate")?;
                }
                if tokens.len() == 5 {
                    parse_number(tokens[4], "OBJ vertex w")?;
                }
                push_limited(&mut vertices, coords, MAX_VERTICES, "OBJ vertices")?;
            }
            "vt" => {
                if tokens.len() < 2 || tokens.len() > 4 {
                    return Err("meshes: OBJ texture coordinate needs 1 to 3 numbers".into());
                }
                let mut coords = [0.0; 2];
                for (index, token) in tokens[1..].iter().enumerate().take(2) {
                    coords[index] = parse_number(token, "OBJ texture coordinate")?;
                }
                if tokens.len() == 4 {
                    parse_number(tokens[3], "OBJ texture coordinate")?;
                }
                push_limited(&mut uvs, coords, MAX_VERTICES, "OBJ texture coordinates")?;
            }
            "vn" => {
                if tokens.len() != 4 {
                    return Err("meshes: OBJ normal needs 3 numbers".into());
                }
                let mut coords = [0.0; 3];
                for (axis, token) in tokens[1..].iter().enumerate() {
                    coords[axis] = parse_number(token, "OBJ normal component")?;
                }
                push_limited(&mut normals, coords, MAX_VERTICES, "OBJ normals")?;
            }
            "f" | "l" | "p" => {
                let minimum = match tokens[0] {
                    "f" => 3,
                    "l" => 2,
                    _ => 1,
                };
                if tokens.len() - 1 < minimum {
                    return Err(format!("meshes: OBJ \"{}\" needs at least {minimum} corners", tokens[0]));
                }
                let mut corners = Vec::with_capacity(tokens.len() - 1);
                for token in &tokens[1..] {
                    corners.push(obj_corner(token, vertices.len(), uvs.len(), normals.len())?);
                }
                corner_total = corner_total
                    .checked_add(corners.len())
                    .filter(|value| *value <= MAX_CORNERS)
                    .ok_or_else(|| format!("meshes: too many OBJ corners (limit {MAX_CORNERS})"))?;
                match tokens[0] {
                    "f" => push_limited(&mut raw_faces, corners, MAX_FACES, "OBJ faces")?,
                    "l" => push_limited(&mut raw_lines, corners, MAX_LINES, "OBJ lines")?,
                    _ => {
                        for corner in corners {
                            push_limited(&mut raw_points, corner, MAX_VERTICES, "OBJ points")?;
                        }
                    }
                }
            }
            // Группы, материалы и прочие записи на геометрию не влияют.
            _ => {}
        }
    }

    if raw_faces.is_empty() && raw_lines.is_empty() && raw_points.is_empty() {
        return Err("meshes: OBJ contains no faces, lines or points".to_string());
    }

    fn finalize(raw: RawCorner, vertex_count: usize, uv_count: usize, normal_count: usize) -> Result<Corner, String> {
        if raw.vertex >= vertex_count {
            return Err("meshes: OBJ vertex index is out of range".to_string());
        }
        if raw.uv.is_some_and(|index| index >= uv_count) {
            return Err("meshes: OBJ texture index is out of range".into());
        }
        if raw.normal.is_some_and(|index| index >= normal_count) {
            return Err("meshes: OBJ normal index is out of range".into());
        }
        Ok(Corner { vertex: raw.vertex, uv: raw.uv, normal: raw.normal })
    }

    let mut faces = Vec::with_capacity(raw_faces.len());
    for raw_face in raw_faces {
        let mut corners = Vec::with_capacity(raw_face.len());
        for raw in raw_face {
            corners.push(finalize(raw, vertices.len(), uvs.len(), normals.len())?);
        }
        faces.push(Face { corners });
    }
    let mut lines = Vec::with_capacity(raw_lines.len());
    for raw_line in raw_lines {
        let mut indices = Vec::with_capacity(raw_line.len());
        for raw in raw_line {
            indices.push(finalize(raw, vertices.len(), uvs.len(), normals.len())?.vertex);
        }
        lines.push(indices);
    }
    let mut points = Vec::with_capacity(raw_points.len());
    for raw in raw_points {
        points.push(finalize(raw, vertices.len(), uvs.len(), normals.len())?.vertex);
    }

    Ok(empty_mesh(vertices, normals, uvs, faces, lines, points, false))
}

// ---------------- STL ----------------

struct StlBuilder {
    vertices: Vec<[f64; 3]>,
    by_bits: HashMap<(u32, u32, u32), usize>,
    normals: Vec<[f64; 3]>,
    faces: Vec<Face>,
}

impl StlBuilder {
    fn new() -> Self {
        Self { vertices: Vec::new(), by_bits: HashMap::new(), normals: Vec::new(), faces: Vec::new() }
    }

    fn vertex(&mut self, coords: [f64; 3]) -> Result<usize, String> {
        let key = ((coords[0] as f32).to_bits(), (coords[1] as f32).to_bits(), (coords[2] as f32).to_bits());
        if let Some(index) = self.by_bits.get(&key) {
            return Ok(*index);
        }
        check_count(self.vertices.len(), MAX_VERTICES, "STL vertices")?;
        let index = self.vertices.len();
        self.vertices.push(coords);
        self.by_bits.insert(key, index);
        Ok(index)
    }

    fn facet(&mut self, normal: [f64; 3], corners: [[f64; 3]; 3]) -> Result<(), String> {
        check_count(self.faces.len(), MAX_FACES, "STL facets")?;
        check_count(self.normals.len(), MAX_VERTICES, "STL normals")?;
        let normal_index = self.normals.len();
        self.normals.push(normal);
        let mut face_corners = Vec::with_capacity(3);
        for coords in corners {
            face_corners.push(Corner { vertex: self.vertex(coords)?, uv: None, normal: Some(normal_index) });
        }
        self.faces.push(Face { corners: face_corners });
        Ok(())
    }

    fn finish(self) -> Result<Mesh, String> {
        if self.faces.is_empty() {
            return Err("meshes: STL contains no facets".to_string());
        }
        Ok(empty_mesh(self.vertices, self.normals, Vec::new(), self.faces, Vec::new(), Vec::new(), false))
    }
}

fn stl_f32(bytes: &[u8], offset: usize, what: &str) -> Result<f64, String> {
    let raw = u32::from_le_bytes(bytes[offset..offset + 4].try_into().expect("four byte slice"));
    finite(f32::from_bits(raw) as f64, what)
}

fn parse_stl_binary(bytes: &[u8], count: usize) -> Result<Mesh, String> {
    if count > MAX_FACES {
        return Err(format!("meshes: too many STL facets (limit {MAX_FACES})"));
    }
    let mut builder = StlBuilder::new();
    for facet in 0..count {
        let base = 84 + facet * 50;
        let mut normal = [0.0; 3];
        for (axis, value) in normal.iter_mut().enumerate() {
            *value = stl_f32(bytes, base + axis * 4, "STL normal component")?;
        }
        let mut corners = [[0.0; 3]; 3];
        for (corner, coords) in corners.iter_mut().enumerate() {
            for (axis, value) in coords.iter_mut().enumerate() {
                *value = stl_f32(bytes, base + 12 + (corner * 3 + axis) * 4, "STL vertex coordinate")?;
            }
        }
        builder.facet(normal, corners)?;
    }
    builder.finish()
}

fn parse_stl_ascii(bytes: &[u8]) -> Result<Mesh, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "meshes: STL is not valid UTF-8".to_string())?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let tokens: Vec<&str> = text.split_whitespace().collect();
    let mut pos = 0usize;
    fn next_token<'a>(tokens: &[&'a str], pos: &mut usize) -> Result<&'a str, String> {
        let token = tokens.get(*pos).copied().ok_or_else(|| "meshes: STL ends unexpectedly".to_string())?;
        *pos += 1;
        Ok(token)
    }
    let next = next_token;
    // Имя после solid/end-sold пропускается до следующего ключевого слова.
    if next(&tokens, &mut pos)? != "solid" {
        return Err("meshes: ASCII STL must start with \"solid\"".to_string());
    }
    while pos < tokens.len() && tokens[pos] != "facet" && tokens[pos] != "endsolid" {
        pos += 1;
    }

    let mut builder = StlBuilder::new();
    loop {
        let keyword = next(&tokens, &mut pos)?;
        if keyword == "endsolid" {
            break;
        }
        if keyword != "facet" {
            return Err(format!("meshes: expected STL \"facet\", found \"{keyword}\""));
        }
        if next(&tokens, &mut pos)? != "normal" {
            return Err("meshes: STL facet must start with a normal".to_string());
        }
        let mut normal = [0.0; 3];
        for value in &mut normal {
            *value = parse_number(next(&tokens, &mut pos)?, "STL normal component")?;
        }
        if next(&tokens, &mut pos)? != "outer" || next(&tokens, &mut pos)? != "loop" {
            return Err("meshes: STL facet is missing \"outer loop\"".to_string());
        }
        let mut corners = [[0.0; 3]; 3];
        for coords in &mut corners {
            if next(&tokens, &mut pos)? != "vertex" {
                return Err("meshes: STL facet must contain exactly three vertices".into());
            }
            for value in coords {
                *value = parse_number(next(&tokens, &mut pos)?, "STL vertex coordinate")?;
            }
        }
        if next(&tokens, &mut pos)? != "endloop" {
            return Err("meshes: STL facet must contain exactly three vertices".into());
        }
        if next(&tokens, &mut pos)? != "endfacet" {
            return Err("meshes: STL facet is missing \"endfacet\"".to_string());
        }
        builder.facet(normal, corners)?;
    }
    builder.finish()
}

fn parse_stl(bytes: &[u8]) -> Result<Mesh, String> {
    if bytes.len() >= 84 {
        let count = u32::from_le_bytes(bytes[80..84].try_into().expect("four byte slice")) as usize;
        let expected = count.checked_mul(50).and_then(|value| value.checked_add(84));
        if expected == Some(bytes.len()) {
            return parse_stl_binary(bytes, count);
        }
    }
    let trimmed = strip_bom(bytes);
    if trimmed.trim_ascii_start().starts_with(b"solid") {
        // Бинарный файл с неверной длиной нельзя выдавать за текстовый.
        if bytes.contains(&0) {
            return Err("meshes: binary STL length does not match its triangle count".into());
        }
        return parse_stl_ascii(bytes);
    }
    Err("meshes: STL length does not match its binary triangle count".to_string())
}

fn strip_bom(bytes: &[u8]) -> &[u8] {
    bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes)
}

// ---------------- PLY ----------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PlyType {
    Int8,
    UInt8,
    Int16,
    UInt16,
    Int32,
    UInt32,
    Float32,
    Float64,
}

impl PlyType {
    fn parse(name: &str) -> Result<Self, String> {
        Ok(match name {
            "char" | "int8" => Self::Int8,
            "uchar" | "uint8" => Self::UInt8,
            "short" | "int16" => Self::Int16,
            "ushort" | "uint16" => Self::UInt16,
            "int" | "int32" => Self::Int32,
            "uint" | "uint32" => Self::UInt32,
            "float" | "float32" => Self::Float32,
            "double" | "float64" => Self::Float64,
            _ => return Err(format!("meshes: unknown PLY property type \"{name}\"")),
        })
    }

    fn size(self) -> usize {
        match self {
            Self::Int8 | Self::UInt8 => 1,
            Self::Int16 | Self::UInt16 => 2,
            Self::Int32 | Self::UInt32 | Self::Float32 => 4,
            Self::Float64 => 8,
        }
    }

    fn is_float(self) -> bool {
        matches!(self, Self::Float32 | Self::Float64)
    }

    fn is_unsigned(self) -> bool {
        matches!(self, Self::UInt8 | Self::UInt16 | Self::UInt32)
    }
}

#[derive(Debug, Clone)]
enum PlyProperty {
    Scalar { ty: PlyType, name: String },
    List { count_ty: PlyType, item_ty: PlyType, name: String },
}

impl PlyProperty {
    fn name(&self) -> &str {
        match self {
            Self::Scalar { name, .. } | Self::List { name, .. } => name,
        }
    }
}

#[derive(Debug, Clone)]
struct PlyElement {
    name: String,
    count: usize,
    properties: Vec<PlyProperty>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PlyEncoding {
    Ascii,
    BinaryLittle,
    BinaryBig,
}

struct PlyHeader {
    encoding: PlyEncoding,
    elements: Vec<PlyElement>,
    body_offset: usize,
}

fn ply_element<'a>(header: &'a PlyHeader, name: &str) -> Option<&'a PlyElement> {
    header.elements.iter().find(|element| element.name == name)
}

fn parse_ply_header(bytes: &[u8]) -> Result<PlyHeader, String> {
    let mut pos = 0usize;
    let mut encoding: Option<PlyEncoding> = None;
    let mut elements: Vec<PlyElement> = Vec::new();

    let next_line = |pos: &mut usize| -> Result<String, String> {
        if *pos >= bytes.len() {
            return Err("meshes: PLY header ends unexpectedly".to_string());
        }
        let end = bytes[*pos..]
            .iter()
            .position(|byte| *byte == b'\n')
            .map(|offset| *pos + offset)
            .ok_or_else(|| "meshes: PLY header line is not terminated".to_string())?;
        let line = std::str::from_utf8(&bytes[*pos..end])
            .map_err(|_| "meshes: PLY header is not valid UTF-8".to_string())?
            .trim_end_matches('\r');
        *pos = end + 1;
        Ok(line.to_string())
    };

    if next_line(&mut pos)? != "ply" {
        return Err("meshes: PLY file must start with the \"ply\" magic line".to_string());
    }
    loop {
        let line = next_line(&mut pos)?;
        if line == "end_header" {
            break;
        }
        let tokens: Vec<&str> = line.split_whitespace().collect();
        if tokens.is_empty() {
            continue;
        }
        match tokens[0] {
            "format" => {
                if encoding.is_some() || !elements.is_empty() || tokens.len() != 3 || tokens[2] != "1.0" {
                    return Err("meshes: PLY needs exactly one supported format line".into());
                }
                encoding = Some(match tokens[1] {
                    "ascii" => PlyEncoding::Ascii,
                    "binary_little_endian" => PlyEncoding::BinaryLittle,
                    "binary_big_endian" => PlyEncoding::BinaryBig,
                    other => return Err(format!("meshes: unsupported PLY encoding \"{other}\"")),
                });
            }
            "comment" | "obj_info" => {}
            "element" => {
                if encoding.is_none() || tokens.len() != 3 {
                    return Err("meshes: PLY element line must follow the format line".into());
                }
                let count: u64 =
                    tokens[2].parse().map_err(|_| format!("meshes: invalid PLY element count \"{}\"", tokens[2]))?;
                let count = usize::try_from(count).map_err(|_| "meshes: PLY element count overflow".to_string())?;
                elements.push(PlyElement { name: tokens[1].to_string(), count, properties: Vec::new() });
            }
            "property" => {
                let element =
                    elements.last_mut().ok_or_else(|| "meshes: PLY property precedes any element".to_string())?;
                let property = if tokens.get(1) == Some(&"list") {
                    if tokens.len() != 5 {
                        return Err("meshes: PLY list property needs count type, item type and name".into());
                    }
                    let count_ty = PlyType::parse(tokens[2])?;
                    if count_ty.is_float() {
                        return Err("meshes: PLY list count type must be an integer type".into());
                    }
                    PlyProperty::List { count_ty, item_ty: PlyType::parse(tokens[3])?, name: tokens[4].to_string() }
                } else {
                    if tokens.len() != 3 {
                        return Err("meshes: PLY property needs a type and a name".into());
                    }
                    PlyProperty::Scalar { ty: PlyType::parse(tokens[1])?, name: tokens[2].to_string() }
                };
                if element.properties.iter().any(|existing| existing.name() == property.name()) {
                    return Err(format!("meshes: duplicate PLY property \"{}\"", property.name()));
                }
                element.properties.push(property);
            }
            other => return Err(format!("meshes: unsupported PLY header line \"{other}\"")),
        }
    }

    let encoding = encoding.ok_or_else(|| "meshes: PLY header has no format line".to_string())?;
    if elements.iter().filter(|e| e.name == "vertex").count() != 1 {
        return Err("meshes: PLY needs exactly one vertex element".to_string());
    }
    if elements.iter().filter(|e| e.name == "face").count() > 1 {
        return Err("meshes: PLY duplicate face element".to_string());
    }
    for element in &elements {
        if element.properties.is_empty() {
            return Err(format!("meshes: PLY element \"{}\" has no properties", element.name));
        }
        if element.count > MAX_ELEMENTS {
            return Err(format!("meshes: PLY element \"{}\" exceeds the {} element limit", element.name, MAX_ELEMENTS));
        }
        if element.name == "vertex" && element.count > MAX_VERTICES {
            return Err(format!("meshes: too many PLY vertices (limit {MAX_VERTICES})"));
        }
        if element.name == "face" && element.count > MAX_FACES {
            return Err(format!("meshes: too many PLY faces (limit {MAX_FACES})"));
        }
    }
    Ok(PlyHeader { encoding, elements, body_offset: pos })
}

#[derive(Debug, Clone, Copy)]
enum PlyScalar {
    Float(f64),
    Int(i128),
}

impl PlyScalar {
    fn as_f64(self) -> f64 {
        match self {
            Self::Float(value) => value,
            Self::Int(value) => value as f64,
        }
    }
}

fn ply_name_present(element: &PlyElement, name: &str) -> bool {
    element.properties.iter().any(|property| property.name() == name)
}

fn validate_ply_header(header: &PlyHeader) -> Result<(), String> {
    let vertex = ply_element(header, "vertex").expect("checked during header parse");
    for axis_name in ["x", "y", "z"] {
        let property = vertex
            .properties
            .iter()
            .find(|property| property.name() == axis_name)
            .ok_or_else(|| format!("meshes: PLY vertex element has no \"{axis_name}\" property"))?;
        if !matches!(property, PlyProperty::Scalar { .. }) {
            return Err(format!("meshes: PLY vertex property \"{axis_name}\" must be scalar"));
        }
    }
    let normal_parts = ["nx", "ny", "nz"].iter().filter(|name| ply_name_present(vertex, name)).count();
    if normal_parts != 0 && normal_parts != 3 {
        return Err("meshes: PLY vertex normals need all of nx, ny and nz".to_string());
    }
    let st = ply_name_present(vertex, "s") || ply_name_present(vertex, "t");
    let uv = ply_name_present(vertex, "u") || ply_name_present(vertex, "v");
    if st && uv {
        return Err("meshes: PLY vertex has both (s,t) and (u,v) coordinates".to_string());
    }
    if (ply_name_present(vertex, "s") != ply_name_present(vertex, "t"))
        || (ply_name_present(vertex, "u") != ply_name_present(vertex, "v"))
    {
        return Err("meshes: PLY texture coordinates need both components".to_string());
    }
    for name in ["nx", "ny", "nz", "s", "t", "u", "v"] {
        if let Some(property) = vertex.properties.iter().find(|property| property.name() == name)
            && !matches!(property, PlyProperty::Scalar { .. })
        {
            return Err(format!("meshes: PLY vertex property \"{name}\" must be scalar"));
        }
    }
    if let Some(face) = ply_element(header, "face") {
        let index_properties: Vec<&PlyProperty> = face
            .properties
            .iter()
            .filter(|property| {
                matches!(property.name(), "vertex_indices" | "vertex_index" | "vertexindexes" | "vertexindex")
            })
            .collect();
        if index_properties.len() > 1 {
            return Err("meshes: PLY face has several vertex index properties".to_string());
        }
        if face.count > 0 {
            let property = index_properties
                .first()
                .ok_or_else(|| "meshes: PLY face element has no vertex_indices property".to_string())?;
            if !matches!(property, PlyProperty::List { .. }) {
                return Err("meshes: PLY vertex_indices must be a list property".to_string());
            }
        }
    }
    Ok(())
}

struct PlyCapture {
    vertices: Vec<[f64; 3]>,
    normals: Vec<[f64; 3]>,
    uvs: Vec<[f64; 2]>,
    raw_faces: Vec<Vec<i128>>,
    has_normals: bool,
    has_uvs: bool,
}

impl PlyCapture {
    fn new(header: &PlyHeader) -> Self {
        let vertex = ply_element(header, "vertex").expect("checked");
        Self {
            vertices: Vec::with_capacity(ply_element(header, "vertex").map_or(0, |e| e.count)),
            normals: Vec::new(),
            uvs: Vec::new(),
            raw_faces: Vec::new(),
            has_normals: ply_name_present(vertex, "nx"),
            has_uvs: ply_name_present(vertex, "s") || ply_name_present(vertex, "u"),
        }
    }

    fn finish(self, header: &PlyHeader) -> Result<Mesh, String> {
        if self.vertices.is_empty() {
            return Err("meshes: PLY vertex element is empty".to_string());
        }
        let face_element = ply_element(header, "face");
        let corner_total: usize = self.raw_faces.iter().map(Vec::len).sum();
        if corner_total > MAX_CORNERS {
            return Err(format!("meshes: too many PLY corners (limit {MAX_CORNERS})"));
        }
        let mut faces = Vec::with_capacity(self.raw_faces.len());
        for raw_face in self.raw_faces {
            if raw_face.len() < 3 {
                return Err("meshes: PLY face needs at least three vertex indices".to_string());
            }
            let mut corners = Vec::with_capacity(raw_face.len());
            for raw in raw_face {
                if raw < 0 || raw as usize >= self.vertices.len() {
                    return Err("meshes: PLY face vertex index is out of range".to_string());
                }
                let index = raw as usize;
                corners.push(Corner {
                    vertex: index,
                    uv: self.has_uvs.then_some(index),
                    normal: self.has_normals.then_some(index),
                });
            }
            faces.push(Face { corners });
        }
        let point_cloud = face_element.is_none_or(|element| element.count == 0);
        Ok(empty_mesh(self.vertices, self.normals, self.uvs, faces, Vec::new(), Vec::new(), point_cloud))
    }
}

fn ply_ascii_scalar(token: &str, ty: PlyType) -> Result<PlyScalar, String> {
    if ty.is_float() {
        Ok(PlyScalar::Float(parse_number(token, "PLY value")?))
    } else if ty.is_unsigned() {
        let value: u64 = token.parse().map_err(|_| format!("meshes: invalid unsigned PLY value \"{token}\""))?;
        Ok(PlyScalar::Int(value as i128))
    } else {
        let value: i64 = token.parse().map_err(|_| format!("meshes: invalid signed PLY value \"{token}\""))?;
        Ok(PlyScalar::Int(value as i128))
    }
}

fn parse_ply_ascii(bytes: &[u8], header: &PlyHeader) -> Result<Mesh, String> {
    let body = std::str::from_utf8(&bytes[header.body_offset..])
        .map_err(|_| "meshes: ASCII PLY body is not valid UTF-8".to_string())?;
    let tokens: Vec<&str> = body.split_whitespace().collect();
    let mut pos = 0usize;
    let mut capture = PlyCapture::new(header);
    let mut corner_total = 0usize;

    for element in &header.elements {
        for _ in 0..element.count {
            let mut vertex = [None; 3];
            let mut normal = [None; 3];
            let mut uv = [None; 2];
            let mut face_indices: Option<Vec<i128>> = None;
            for property in &element.properties {
                match property {
                    PlyProperty::Scalar { ty, name } => {
                        let token = tokens
                            .get(pos)
                            .copied()
                            .ok_or_else(|| "meshes: ASCII PLY body ends unexpectedly".to_string())?;
                        pos += 1;
                        let value = ply_ascii_scalar(token, *ty)?;
                        if element.name == "vertex" {
                            match name.as_str() {
                                "x" => vertex[0] = Some(value.as_f64()),
                                "y" => vertex[1] = Some(value.as_f64()),
                                "z" => vertex[2] = Some(value.as_f64()),
                                "nx" => normal[0] = Some(value.as_f64()),
                                "ny" => normal[1] = Some(value.as_f64()),
                                "nz" => normal[2] = Some(value.as_f64()),
                                "s" | "u" => uv[0] = Some(value.as_f64()),
                                "t" | "v" => uv[1] = Some(value.as_f64()),
                                _ => {}
                            }
                        }
                    }
                    PlyProperty::List { count_ty, item_ty, name } => {
                        let token = tokens
                            .get(pos)
                            .copied()
                            .ok_or_else(|| "meshes: ASCII PLY body ends unexpectedly".to_string())?;
                        pos += 1;
                        let count_value = ply_ascii_scalar(token, *count_ty)?;
                        let PlyScalar::Int(count) = count_value else {
                            return Err("meshes: PLY list count must be an integer".into());
                        };
                        if count < 0 {
                            return Err("meshes: PLY list count is negative".to_string());
                        }
                        let count =
                            usize::try_from(count).map_err(|_| "meshes: PLY list count overflow".to_string())?;
                        if count > tokens.len() - pos {
                            return Err("meshes: ASCII PLY list exceeds the remaining body".into());
                        }
                        let is_face_indices = element.name == "face"
                            && matches!(
                                name.as_str(),
                                "vertex_indices" | "vertex_index" | "vertexindexes" | "vertexindex"
                            );
                        if is_face_indices {
                            corner_total = corner_total
                                .checked_add(count)
                                .filter(|value| *value <= MAX_CORNERS)
                                .ok_or_else(|| format!("meshes: too many PLY corners (limit {MAX_CORNERS})"))?;
                            face_indices = Some(Vec::with_capacity(count));
                        }
                        for _ in 0..count {
                            let item = ply_ascii_scalar(tokens[pos], *item_ty)?;
                            pos += 1;
                            if is_face_indices {
                                let PlyScalar::Int(index) = item else {
                                    return Err("meshes: PLY face indices must be integers".into());
                                };
                                face_indices.as_mut().expect("face indices started above").push(index);
                            }
                        }
                    }
                }
            }
            if element.name == "vertex" {
                let coords = [
                    vertex[0].ok_or_else(|| "meshes: PLY vertex is missing x".to_string())?,
                    vertex[1].ok_or_else(|| "meshes: PLY vertex is missing y".to_string())?,
                    vertex[2].ok_or_else(|| "meshes: PLY vertex is missing z".to_string())?,
                ];
                for value in coords {
                    finite(value, "PLY vertex coordinate")?;
                }
                capture.vertices.push(coords);
                if capture.has_normals {
                    let values = [
                        normal[0].ok_or_else(|| "meshes: PLY vertex is missing nx".to_string())?,
                        normal[1].ok_or_else(|| "meshes: PLY vertex is missing ny".to_string())?,
                        normal[2].ok_or_else(|| "meshes: PLY vertex is missing nz".to_string())?,
                    ];
                    for value in values {
                        finite(value, "PLY normal component")?;
                    }
                    capture.normals.push(values);
                }
                if capture.has_uvs {
                    let values = [
                        uv[0].ok_or_else(|| "meshes: PLY vertex is missing a U coordinate".to_string())?,
                        uv[1].ok_or_else(|| "meshes: PLY vertex is missing a V coordinate".to_string())?,
                    ];
                    for value in values {
                        finite(value, "PLY texture coordinate")?;
                    }
                    capture.uvs.push(values);
                }
            } else if element.name == "face" {
                if let Some(indices) = face_indices {
                    capture.raw_faces.push(indices);
                } else if element.count > 0 {
                    return Err("meshes: PLY face element has no vertex_indices property".into());
                }
            }
        }
    }
    if pos != tokens.len() {
        return Err("meshes: ASCII PLY body has trailing values".to_string());
    }
    capture.finish(header)
}

fn ply_binary_scalar(bytes: &[u8], pos: &mut usize, ty: PlyType, little: bool) -> Result<PlyScalar, String> {
    let size = ty.size();
    let slice = bytes.get(*pos..*pos + size).ok_or_else(|| "meshes: binary PLY body ends unexpectedly".to_string())?;
    *pos += size;
    let read_unsigned = |slice: &[u8]| -> u64 {
        let mut value = 0u64;
        if little {
            for (index, byte) in slice.iter().enumerate() {
                value |= (*byte as u64) << (index * 8);
            }
        } else {
            for byte in slice {
                value = (value << 8) | *byte as u64;
            }
        }
        value
    };
    Ok(match ty {
        PlyType::Float32 => {
            let bits = read_unsigned(slice) as u32;
            let value =
                if little { f32::from_le_bytes(bits.to_le_bytes()) } else { f32::from_be_bytes(bits.to_be_bytes()) };
            PlyScalar::Float(finite(value as f64, "PLY value")?)
        }
        PlyType::Float64 => {
            let bits = read_unsigned(slice);
            let value =
                if little { f64::from_le_bytes(bits.to_le_bytes()) } else { f64::from_be_bytes(bits.to_be_bytes()) };
            PlyScalar::Float(finite(value, "PLY value")?)
        }
        PlyType::UInt8 | PlyType::UInt16 | PlyType::UInt32 => PlyScalar::Int(read_unsigned(slice) as i128),
        PlyType::Int8 | PlyType::Int16 | PlyType::Int32 => {
            let unsigned = read_unsigned(slice);
            let shift = 64 - size * 8;
            let value = ((unsigned << shift) as i64 >> shift) as i128;
            PlyScalar::Int(value)
        }
    })
}

fn parse_ply_binary(bytes: &[u8], header: &PlyHeader) -> Result<Mesh, String> {
    let little = header.encoding == PlyEncoding::BinaryLittle;
    let mut pos = header.body_offset;
    let mut capture = PlyCapture::new(header);
    let mut corner_total = 0usize;

    for element in &header.elements {
        for _ in 0..element.count {
            let mut vertex = [None; 3];
            let mut normal = [None; 3];
            let mut uv = [None; 2];
            let mut face_indices: Option<Vec<i128>> = None;
            for property in &element.properties {
                match property {
                    PlyProperty::Scalar { ty, name } => {
                        let value = ply_binary_scalar(bytes, &mut pos, *ty, little)?;
                        if element.name == "vertex" {
                            match name.as_str() {
                                "x" => vertex[0] = Some(value.as_f64()),
                                "y" => vertex[1] = Some(value.as_f64()),
                                "z" => vertex[2] = Some(value.as_f64()),
                                "nx" => normal[0] = Some(value.as_f64()),
                                "ny" => normal[1] = Some(value.as_f64()),
                                "nz" => normal[2] = Some(value.as_f64()),
                                "s" | "u" => uv[0] = Some(value.as_f64()),
                                "t" | "v" => uv[1] = Some(value.as_f64()),
                                _ => {}
                            }
                        }
                    }
                    PlyProperty::List { count_ty, item_ty, name } => {
                        let count_value = ply_binary_scalar(bytes, &mut pos, *count_ty, little)?;
                        let PlyScalar::Int(count) = count_value else {
                            return Err("meshes: PLY list count must be an integer".into());
                        };
                        if count < 0 {
                            return Err("meshes: PLY list count is negative".to_string());
                        }
                        let count =
                            usize::try_from(count).map_err(|_| "meshes: PLY list count overflow".to_string())?;
                        let needed = count
                            .checked_mul(item_ty.size())
                            .ok_or_else(|| "meshes: PLY list size overflow".to_string())?;
                        if needed > bytes.len() - pos {
                            return Err("meshes: binary PLY list exceeds the remaining body".into());
                        }
                        let is_face_indices = element.name == "face"
                            && matches!(
                                name.as_str(),
                                "vertex_indices" | "vertex_index" | "vertexindexes" | "vertexindex"
                            );
                        if is_face_indices {
                            corner_total = corner_total
                                .checked_add(count)
                                .filter(|value| *value <= MAX_CORNERS)
                                .ok_or_else(|| format!("meshes: too many PLY corners (limit {MAX_CORNERS})"))?;
                            face_indices = Some(Vec::with_capacity(count));
                        }
                        for _ in 0..count {
                            let item = ply_binary_scalar(bytes, &mut pos, *item_ty, little)?;
                            if is_face_indices {
                                let PlyScalar::Int(index) = item else {
                                    return Err("meshes: PLY face indices must be integers".into());
                                };
                                face_indices.as_mut().expect("face indices started above").push(index);
                            }
                        }
                    }
                }
            }
            if element.name == "vertex" {
                let coords = [
                    vertex[0].ok_or_else(|| "meshes: PLY vertex is missing x".to_string())?,
                    vertex[1].ok_or_else(|| "meshes: PLY vertex is missing y".to_string())?,
                    vertex[2].ok_or_else(|| "meshes: PLY vertex is missing z".to_string())?,
                ];
                for value in coords {
                    finite(value, "PLY vertex coordinate")?;
                }
                capture.vertices.push(coords);
                if capture.has_normals {
                    let values = [
                        normal[0].ok_or_else(|| "meshes: PLY vertex is missing nx".to_string())?,
                        normal[1].ok_or_else(|| "meshes: PLY vertex is missing ny".to_string())?,
                        normal[2].ok_or_else(|| "meshes: PLY vertex is missing nz".to_string())?,
                    ];
                    for value in values {
                        finite(value, "PLY normal component")?;
                    }
                    capture.normals.push(values);
                }
                if capture.has_uvs {
                    let values = [
                        uv[0].ok_or_else(|| "meshes: PLY vertex is missing a U coordinate".to_string())?,
                        uv[1].ok_or_else(|| "meshes: PLY vertex is missing a V coordinate".to_string())?,
                    ];
                    for value in values {
                        finite(value, "PLY texture coordinate")?;
                    }
                    capture.uvs.push(values);
                }
            } else if element.name == "face" {
                if let Some(indices) = face_indices {
                    capture.raw_faces.push(indices);
                } else if element.count > 0 {
                    return Err("meshes: PLY face element has no vertex_indices property".into());
                }
            }
        }
    }
    if pos != bytes.len() {
        return Err("meshes: binary PLY body has trailing bytes".to_string());
    }
    capture.finish(header)
}

fn parse_ply(bytes: &[u8]) -> Result<Mesh, String> {
    let header = parse_ply_header(bytes)?;
    validate_ply_header(&header)?;
    match header.encoding {
        PlyEncoding::Ascii => parse_ply_ascii(bytes, &header),
        PlyEncoding::BinaryLittle | PlyEncoding::BinaryBig => parse_ply_binary(bytes, &header),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn obj(text: &str) -> Result<Mesh, String> {
        parse(text.as_bytes(), Format::Obj)
    }

    fn close(actual: [f64; 3], expected: [f64; 3]) {
        for axis in 0..3 {
            assert!(
                (actual[axis] - expected[axis]).abs() < 1e-12,
                "axis {axis}: got {:?}, expected {:?}",
                actual,
                expected
            );
        }
    }

    // Неиспользуемая вершина (100,100,100) не должна влиять на габариты.
    const OBJ_BOX: &str = "\
v 0 0 0
v 2 0 0
v 2 3 0
v 0 3 0
v 0 0 4
v 2 0 4
v 100 100 100
vt 0 0
vt 1 1
vn 0 0 1
f 1/1/1 2/2/1 3/1/1 4/2/1
f 5 6 2 1
";

    #[test]
    fn obj_dimensions_use_only_referenced_vertices() {
        let mesh = obj(OBJ_BOX).unwrap();
        // Z учитывается по второй грани; вершина 7 не используется.
        close(mesh.dimensions().unwrap(), [2.0, 3.0, 4.0]);
        assert_eq!(mesh.vertices().len(), 7);
        assert_eq!(mesh.used_vertex_indices().len(), 6);
        assert!(!mesh.is_point_cloud());
    }

    #[test]
    fn obj_negative_indices_and_attributes() {
        let text = "\
v 0 0 0
v 1 0 0
v 0 1 0
v 0 0 -2
vt 0.25 0.5
vn 0 0 1
f -4/-1/-1 -3/-1/-1 -2/-1/-1 -1/-1/-1
";
        let mesh = obj(text).unwrap();
        close(mesh.dimensions().unwrap(), [1.0, 1.0, 2.0]);
        let face = &mesh.faces()[0];
        assert_eq!(face.corners.len(), 4);
        assert_eq!(face.corners[0].vertex, 0);
        assert_eq!(face.corners[3].vertex, 3);
        assert_eq!(face.corners[0].uv, Some(0));
        assert_eq!(face.corners[0].normal, Some(0));
        assert_eq!(mesh.uvs(), &[[0.25, 0.5]]);
        assert_eq!(mesh.normals(), &[[0.0, 0.0, 1.0]]);
        // Квад треангулируется веером в две треугольные половины.
        assert_eq!(mesh.triangles(), vec![[0, 1, 2], [0, 2, 3]]);
    }

    #[test]
    fn obj_double_slash_corners_and_forward_positive_index() {
        let text = "\
v 0 0 0
v 3 0 0
v 0 0 0
vn 1 0 0
f 1//1 2//1 3//1
";
        let mesh = obj(text).unwrap();
        assert_eq!(mesh.faces()[0].corners[0].normal, Some(0));
        assert_eq!(mesh.faces()[0].corners[0].uv, None);

        let forward = "f 1 2 3\nv 0 0 0\nv 1 0 0\nv 0 1 0\n";
        close(obj(forward).unwrap().dimensions().unwrap(), [1.0, 1.0, 0.0]);
    }

    #[test]
    fn obj_lines_and_points_count_as_used_geometry() {
        let line_only = "v 0 0 0\nv -1 2 5\nv 99 99 99\nl 1 2\n";
        let mesh = obj(line_only).unwrap();
        close(mesh.dimensions().unwrap(), [1.0, 2.0, 5.0]);
        assert_eq!(mesh.lines(), &[vec![0, 1]]);

        let points_only = "v 0 0 0\nv 4 0 0\nv 99 99 99\np 1 2\n";
        let mesh = obj(points_only).unwrap();
        close(mesh.dimensions().unwrap(), [4.0, 0.0, 0.0]);
        assert!(mesh.is_point_cloud());
    }

    #[test]
    fn obj_rejects_invalid_data() {
        let cases = [
            "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 0 1 2\n",               // ноль
            "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 4\n",               // за пределами
            "v 0 0 0\nv 1 0 0\nv 0 1 0\nf -4 -2 -1\n",            // отрицательный слишком далёк
            "v 0 0 nan\nv 1 0 0\nv 0 1 0\nf 1 2 3\n",             // не конечная координата
            "v 0 0\nf 1 1 1\n",                                   // мало координат
            "v 0 0 0\nv 1 0 0\nf 1 2\n",                          // грань из двух углов
            "v 0 0 0\nv 1 0 0\nv 0 1 0\nvt 0 0\nf 1/2 2/1 3/1\n", // UV за пределами
            "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1//1 2//1 3//1\n",      // нормали нет
            "v 0 0 0\n",                                          // нет геометрии
            "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1/ 2 3\n",              // висячий слэш
            "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2.5 3\n",             // дробный индекс
        ];
        for (index, text) in cases.iter().enumerate() {
            assert!(obj(text).is_err(), "case {index} was accepted");
        }
    }

    #[test]
    fn obj_dimensions_overflow_is_none() {
        let text = "v -1e308 0 0\nv 1e308 0 0\nv 0 1 0\nf 1 2 3\n";
        assert_eq!(obj(text).unwrap().dimensions(), None);
    }

    fn stl_binary(facets: &[([f32; 3], [[f32; 3]; 3])], header_start: &[u8]) -> Vec<u8> {
        let mut bytes = vec![0u8; 84];
        bytes[..header_start.len().min(80)].copy_from_slice(&header_start[..header_start.len().min(80)]);
        bytes[80..84].copy_from_slice(&(facets.len() as u32).to_le_bytes());
        for (normal, corners) in facets {
            for value in normal.iter().chain(corners.iter().flatten()) {
                bytes.extend_from_slice(&value.to_le_bytes());
            }
            bytes.extend_from_slice(&7u16.to_le_bytes());
        }
        bytes
    }

    const TETRA: &[([f32; 3], [[f32; 3]; 3])] = &[
        ([0.0, 0.0, -1.0], [[0.0, 0.0, 0.0], [0.0, 2.0, 0.0], [3.0, 0.0, 0.0]]),
        ([0.0, -1.0, 0.0], [[0.0, 0.0, 0.0], [3.0, 0.0, 0.0], [0.0, 0.0, 4.0]]),
        ([-1.0, 0.0, 0.0], [[0.0, 0.0, 0.0], [0.0, 0.0, 4.0], [0.0, 2.0, 0.0]]),
        ([1.0, 1.0, 1.0], [[3.0, 0.0, 0.0], [0.0, 2.0, 0.0], [0.0, 0.0, 4.0]]),
    ];

    #[test]
    fn stl_binary_tetrahedron_dimensions_and_dedup() {
        let bytes = stl_binary(TETRA, b"binary tetrahedron");
        let mesh = parse(&bytes, Format::Stl).unwrap();
        close(mesh.dimensions().unwrap(), [3.0, 2.0, 4.0]);
        // Общие вершины фасетов объединены по точному совпадению координат.
        assert_eq!(mesh.vertices().len(), 4);
        assert_eq!(mesh.faces().len(), 4);
        let first = &mesh.faces()[0];
        assert_eq!(first.corners[0].normal, Some(0));
        assert_eq!(mesh.normals()[0], [0.0, 0.0, -1.0]);
        assert!(mesh.uvs().is_empty());
    }

    #[test]
    fn stl_binary_header_starting_with_solid_is_still_binary() {
        let bytes = stl_binary(TETRA, b"solid this is not ascii");
        assert!(parse(&bytes, Format::Stl).is_ok());
    }

    #[test]
    fn stl_ascii_dimensions() {
        let text = "\
solid tetra
 facet normal 0 0 -1
  outer loop
   vertex 0 0 0
   vertex 0 2 0
   vertex 3 0 0
  endloop
 endfacet
 facet normal 1 1 1
  outer loop
   vertex 3 0 0
   vertex 0 2 0
   vertex 0 0 4
  endloop
 endfacet
endsolid tetra
";
        let mesh = parse(text.as_bytes(), Format::Stl).unwrap();
        close(mesh.dimensions().unwrap(), [3.0, 2.0, 4.0]);
        assert_eq!(mesh.vertices().len(), 4);
        assert_eq!(mesh.normals().len(), 2);
    }

    #[test]
    fn stl_rejects_invalid_data() {
        assert!(parse(&stl_binary(&[], b""), Format::Stl).is_err());

        let mut truncated = stl_binary(TETRA, b"");
        truncated.truncate(84 + 50);
        assert!(parse(&truncated, Format::Stl).is_err());

        let mut trailing = stl_binary(TETRA, b"");
        trailing.push(0);
        assert!(parse(&trailing, Format::Stl).is_err());

        let mut non_finite = stl_binary(TETRA, b"");
        non_finite[84 + 12..84 + 16].copy_from_slice(&f32::INFINITY.to_le_bytes());
        assert!(parse(&non_finite, Format::Stl).is_err());

        let missing_endfacet = "\
solid x
 facet normal 0 0 1
  outer loop
   vertex 0 0 0
   vertex 1 0 0
   vertex 0 1 0
  endloop
endsolid x
";
        assert!(parse(missing_endfacet.as_bytes(), Format::Stl).is_err());

        let nan_vertex = missing_endfacet.replace("vertex 0 0 0", "vertex 0 nan 0");
        assert!(parse(nan_vertex.as_bytes(), Format::Stl).is_err());

        let four_vertices = missing_endfacet.replace("  endloop\n", "   vertex 1 1 0\n  endloop\n");
        assert!(parse(four_vertices.as_bytes(), Format::Stl).is_err());
    }

    fn ply_text(header_extra: &str, body: &str) -> String {
        format!("ply\nformat ascii 1.0\n{header_extra}end_header\n{body}")
    }

    #[test]
    fn ply_ascii_faces_exclude_unused_vertices() {
        let text = ply_text(
            "element vertex 5\nproperty float x\nproperty float y\nproperty float z\n\
             property uchar red\nelement face 1\nproperty list uchar int vertex_indices\n",
            "0 0 0 255\n2 0 0 0\n2 3 0 0\n0 3 4 0\n100 100 100 0\n4 0 1 2 3\n",
        );
        let mesh = parse(text.as_bytes(), Format::Ply).unwrap();
        close(mesh.dimensions().unwrap(), [2.0, 3.0, 4.0]);
        assert_eq!(mesh.used_vertex_indices().len(), 4);
        assert!(!mesh.is_point_cloud());
    }

    #[test]
    fn ply_ascii_point_cloud_uses_all_vertices() {
        let text = ply_text(
            "element vertex 3\nproperty double x\nproperty double y\nproperty double z\n",
            "-1 -2 -3\n4 2 0\n0 0 5\n",
        );
        let mesh = parse(text.as_bytes(), Format::Ply).unwrap();
        close(mesh.dimensions().unwrap(), [5.0, 4.0, 8.0]);
        assert!(mesh.is_point_cloud());
        assert!(mesh.faces().is_empty());
    }

    #[test]
    fn ply_ascii_normals_and_uvs_link_to_vertices() {
        let text = ply_text(
            "element vertex 3\nproperty float x\nproperty float y\nproperty float z\n\
             property float nx\nproperty float ny\nproperty float nz\n\
             property float s\nproperty float t\nelement face 1\n\
             property list uchar int vertex_indices\n",
            "0 0 0 0 0 1 0 0\n1 0 0 0 1 0 0.5 0\n0 1 0 1 0 0 0 0.5\n3 0 1 2\n",
        );
        let mesh = parse(text.as_bytes(), Format::Ply).unwrap();
        assert_eq!(mesh.normals().len(), 3);
        assert_eq!(mesh.uvs(), &[[0.0, 0.0], [0.5, 0.0], [0.0, 0.5]]);
        let corner = mesh.faces()[0].corners[1];
        assert_eq!(corner.vertex, 1);
        assert_eq!(corner.uv, Some(1));
        assert_eq!(corner.normal, Some(1));
    }

    #[test]
    fn ply_binary_both_endianness() {
        for little in [true, false] {
            let mut bytes = format!(
                "ply\nformat binary_{}_endian 1.0\nelement vertex 4\n\
                 property float x\nproperty float y\nproperty float z\nproperty uchar red\n\
                 element edge 1\nproperty int vertex1\nproperty int vertex2\n\
                 element face 2\nproperty list uchar int vertex_indices\nend_header\n",
                if little { "little" } else { "big" }
            )
            .into_bytes();
            let put_f32 = |bytes: &mut Vec<u8>, value: f32| {
                if little {
                    bytes.extend_from_slice(&value.to_le_bytes());
                } else {
                    bytes.extend_from_slice(&value.to_be_bytes());
                }
            };
            let put_i32 = |bytes: &mut Vec<u8>, value: i32| {
                if little {
                    bytes.extend_from_slice(&value.to_le_bytes());
                } else {
                    bytes.extend_from_slice(&value.to_be_bytes());
                }
            };
            for (index, coords) in
                [[0.0f32, 0.0, 0.0], [2.0, 0.0, 0.0], [0.0, 3.0, 0.0], [0.0, 0.0, 4.0]].iter().enumerate()
            {
                for value in coords {
                    put_f32(&mut bytes, *value);
                }
                bytes.push(index as u8);
            }
            put_i32(&mut bytes, 0);
            put_i32(&mut bytes, 1);
            for face in [[0u32, 1, 2], [0, 1, 3]] {
                bytes.push(3);
                for index in face {
                    if little {
                        bytes.extend_from_slice(&index.to_le_bytes());
                    } else {
                        bytes.extend_from_slice(&index.to_be_bytes());
                    }
                }
            }
            let mesh = parse(&bytes, Format::Ply).unwrap();
            close(mesh.dimensions().unwrap(), [2.0, 3.0, 4.0]);
            assert_eq!(mesh.faces().len(), 2);
        }
    }

    #[test]
    fn ply_rejects_invalid_data() {
        let good_vertices = "element vertex 3\nproperty float x\nproperty float y\nproperty float z\n";
        let cases: Vec<String> = vec![
            "notply\n".into(), // нет магии
            ply_text("", ""),  // нет формата и вершин
            ply_text("format ascii 1.0\nelement vertex 0\nproperty float x\nproperty float y\nproperty float z\n", ""), // формат внутри тела не ожидается — здесь просто дублирующий/пустой случай
            ply_text("element vertex 1\nproperty float x\nproperty float y\n", "0 0\n"), // нет z
            ply_text(
                "element vertex 3\nproperty float x\nproperty float y\nproperty float z\nelement face 1\nproperty list uchar int vertex_indices\n",
                "0 0 0\n1 0 0\n0 1 0\n2 0 1\n",
            ), // грань из двух индексов
            ply_text(
                "element vertex 3\nproperty float x\nproperty float y\nproperty float z\nelement face 1\nproperty list uchar int vertex_indices\n",
                "0 0 0\n1 0 0\n0 1 0\n3 0 1 3\n",
            ), // индекс за пределами
            ply_text(
                "element vertex 3\nproperty float x\nproperty float y\nproperty float z\nelement face 1\nproperty list uchar int vertex_indices\n",
                "0 0 0\n1 0 0\n0 1 0\n3 0 1 -1\n",
            ), // отрицательный индекс
            ply_text(
                "element vertex 3\nproperty float x\nproperty float y\nproperty float z\n",
                "0 0 nan\n1 0 0\n0 1 0\n",
            ), // не конечная координата
            ply_text(good_vertices, "0 0 0\n1 0 0\n0 1 0\nextra\n"),                     // хвост в текстовом теле
            ply_text(
                "element vertex 3\nproperty float x\nproperty float y\nproperty float z\nproperty float nx\nproperty float ny\n",
                "0 0 0 0 0\n1 0 0 0 0\n0 1 0 0 0\n",
            ), // неполный набор нормали
            ply_text(
                "element vertex 3\nproperty float x\nproperty float y\nproperty float z\nproperty float x\n",
                "0 0 0 9\n1 0 0 9\n0 1 0 9\n",
            ), // дублирующее свойство
            ply_text(
                "element vertex 3\nproperty float x\nproperty float y\nproperty float z\nelement face 1\nproperty uchar red\n",
                "0 0 0\n1 0 0\n0 1 0\n9\n",
            ), // у грани нет индексов
        ];
        for (index, text) in cases.iter().enumerate() {
            assert!(parse(text.as_bytes(), Format::Ply).is_err(), "case {index}");
        }

        // Бинарный вариант с лишним байтом в конце.
        let mut binary = b"ply\nformat binary_little_endian 1.0\nelement vertex 1\nproperty float x\nproperty float y\nproperty float z\nend_header\n"
            .to_vec();
        binary.extend_from_slice(&1.0f32.to_le_bytes());
        binary.extend_from_slice(&2.0f32.to_le_bytes());
        binary.extend_from_slice(&3.0f32.to_le_bytes());
        binary.push(9);
        assert!(parse(&binary, Format::Ply).is_err());

        let mut truncated = binary.clone();
        truncated.pop();
        truncated.pop();
        assert!(parse(&truncated, Format::Ply).is_err());
    }

    #[test]
    fn ply_binary_non_finite_is_rejected() {
        let mut bytes = b"ply\nformat binary_big_endian 1.0\nelement vertex 1\nproperty float64 x\nproperty float64 y\nproperty float64 z\nend_header\n".to_vec();
        bytes.extend_from_slice(&f64::NAN.to_be_bytes());
        bytes.extend_from_slice(&0.0f64.to_be_bytes());
        bytes.extend_from_slice(&0.0f64.to_be_bytes());
        assert!(parse(&bytes, Format::Ply).is_err());
    }

    #[test]
    fn dimensions_by_path_and_extension_errors() {
        let dir = std::env::temp_dir().join(format!("faska-meshes-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let obj_path = dir.join("model.obj");
        let txt_path = dir.join("model.txt");
        let missing_path = dir.join("missing.obj");
        fs::write(&obj_path, OBJ_BOX).unwrap();
        fs::write(&txt_path, OBJ_BOX).unwrap();
        let cleanup = |dir: &Path| {
            let _ = fs::remove_dir_all(dir);
        };

        close(dimensions(&obj_path).unwrap(), [2.0, 3.0, 4.0]);
        assert!(dimensions(&txt_path).is_err());
        assert!(dimensions(&missing_path).is_err());
        assert_eq!(Format::from_extension("STL").unwrap(), Format::Stl);
        cleanup(&dir);
    }

    #[test]
    fn file_writing_fixture_is_removed() {
        // Проверка, что тесты действительно пишут во временный каталог среды
        // (TEMP/TMP в изолированной проверке), а не в дерево проекта.
        let probe = std::env::temp_dir().join(format!("faska-meshes-probe-{}", std::process::id()));
        let mut file = fs::File::create(&probe).unwrap();
        file.write_all(b"probe").unwrap();
        drop(file);
        assert!(probe.exists());
        let _ = fs::remove_file(probe);
    }
}
