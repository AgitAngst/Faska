//! Геометрия диагностики. Снимок исходной модели общий с игровой проверкой.
//! Подготовка не вызывает F3D, не трогает камеру и не записывает промежуточные модели.

use crate::asset::{Alpha, Asset, Map, Material, Primitive, Texture};
use crate::camera::{V3, add, dot, scale};
use crate::resources::Snapshot;
use std::collections::HashMap;

mod pose;
use pose::Pose;
pub mod highlight;

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Model,
    Normals,
    Checker,
    Flat,
    Alpha,
    Opacity,
}

impl Mode {
    pub fn uv(self) -> bool {
        matches!(self, Self::Checker | Self::Flat)
    }
    pub fn derived(self) -> bool {
        !matches!(self, Self::Model | Self::Opacity)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub mode: Mode,
    pub set: Option<usize>,
    pub opacity: u8,
    pub flat: Atlas,
}

impl Default for Settings {
    fn default() -> Self {
        Self { mode: Mode::Model, set: None, opacity: 45, flat: Atlas::default() }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Atlas {
    /// Смещение от центра области в долях её меньшей стороны.
    pub offset: [f64; 2],
    pub zoom: f64,
}

impl Default for Atlas {
    fn default() -> Self {
        Self { offset: [0.; 2], zoom: 1. }
    }
}

impl Atlas {
    pub fn pan(&mut self, delta: [f64; 2], size: (i32, i32)) {
        let dim = f64::from(size.0.min(size.1).max(1));
        self.offset[0] += delta[0] / dim;
        self.offset[1] -= delta[1] / dim;
    }

    pub fn zoom_at(&mut self, factor: f64, pointer: [f64; 2], size: (i32, i32)) {
        let next = (self.zoom * factor).clamp(0.05, 1024.);
        let dim = f64::from(size.0.min(size.1).max(1));
        let anchor = [(pointer[0] - f64::from(size.0) * 0.5) / dim, (f64::from(size.1) * 0.5 - pointer[1]) / dim];
        for (value, target) in self.offset.iter_mut().zip(anchor) {
            *value = target + (*value - target) * (next / self.zoom);
        }
        self.zoom = next;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Unsupported,
    Geometry,
    Limit,
    Pose,
    Uv,
    Map,
    Render,
    Cancelled,
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Info {
    pub sets: u64,
    pub original: bool,
    pub calculated: bool,
    pub partial: bool,
}

impl Info {
    pub fn uv_sets(self) -> impl Iterator<Item = usize> {
        (0..64).filter(move |i| self.sets & (1 << i) != 0)
    }
}

pub struct Source {
    asset: Asset,
    fbx: Option<ufbx::SceneRoot>,
    pub info: Info,
}

impl std::fmt::Debug for Source {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Source").field("info", &self.info).finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug)]
struct Point {
    xyz: V3,
    normal: Option<V3>,
    slot: usize,
}

#[derive(Clone, Copy, Default, Debug)]
#[repr(C)]
pub struct Vertex {
    pub xyz: [f32; 3],
    pub color: [f32; 4],
    pub uv: [f32; 2],
    pub extra: [f32; 2],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Plane {
    pub texture: usize,
    pub channel: usize,
    pub invert: bool,
}

#[derive(Debug)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub wrap: [u32; 2],
    pub nearest: bool,
    pub plane: Vec<u8>,
}

pub type Images = HashMap<Plane, Image>;

#[derive(Debug, Copy, Clone, Default, PartialEq)]
pub struct Paint {
    pub mask: Option<f32>,
    pub planes: [Option<Plane>; 2],
    pub no_uv: bool,
}

#[derive(Debug, Copy, Clone)]
pub struct Batch {
    pub first: usize,
    pub count: usize,
    pub paint: Paint,
}

#[derive(Debug, Default)]
pub struct Geometry {
    pub vertices: Vec<Vertex>,
    pub batches: Vec<Batch>,
    pub bounds: [[f64; 2]; 2],
    pub info: Info,
}

fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn unit(v: V3) -> Option<V3> {
    let len = dot(v, v).sqrt();
    (len > 0. && len.is_finite()).then(|| scale(v, 1. / len))
}

fn uv_at(p: &Primitive, slot: usize, set: usize) -> Option<[f64; 2]> {
    p.uvs.get(set)?.get(slot).copied().filter(|p| p.iter().all(|n| n.is_finite() && n.abs() < 1e20))
}

fn mapped_uv(p: &Primitive, slot: usize, map: &Map, flip: bool) -> Result<[f32; 2], Error> {
    let mut uv = uv_at(p, slot, map.uv).ok_or(Error::Map)?;
    if let Some(t) = map.transform {
        let (sin, cos) = t.rotation.sin_cos();
        let (u, v) = (uv[0] * t.scale[0], uv[1] * t.scale[1]);
        uv = [t.offset[0] + u * cos - v * sin, t.offset[1] + u * sin + v * cos];
    }
    if flip {
        uv[1] = 1. - uv[1];
    }
    if !uv.iter().all(|n| n.is_finite() && n.abs() < 1e20) {
        return Err(Error::Map);
    }
    Ok(uv.map(|x| x as f32))
}

fn plane(map: &Map) -> Plane {
    let channel = match map.channels.as_str() {
        _ if map.usage == "baseColor" => 3,
        "g" | "G" => 1,
        "b" | "B" => 2,
        "m" | "M" | "a" | "A" => 3,
        _ => 0,
    };
    Plane { texture: map.texture, channel, invert: map.usage == "transparency" }
}

fn maps(mat: &Material) -> [Option<&Map>; 2] {
    [
        mat.maps.iter().find(|m| m.usage == "baseColor"),
        mat.maps.iter().find(|m| matches!(m.usage.as_str(), "opacity" | "transparency")),
    ]
}

const MAX_TRIANGLES: usize = 2_000_000;
const MAX_WORK: usize = 64_000_000;

impl Source {
    pub fn load(snapshot: &Snapshot, cancelled: &dyn Fn() -> bool) -> Result<Self, Error> {
        let path = snapshot.path();
        let (asset, fbx) = if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("fbx")) {
            let (asset, root) = crate::fbx::read_scene(path, cancelled).map_err(|_| Error::Geometry)?;
            (asset, Some(root))
        } else {
            let asset = crate::review::read(snapshot, cancelled).map_err(|e| match e {
                crate::review::Failure::Unsupported => Error::Unsupported,
                _ => Error::Geometry,
            })?;
            (asset, None)
        };
        Self::new(asset, fbx, cancelled)
    }

    fn new(asset: Asset, fbx: Option<ufbx::SceneRoot>, cancelled: &dyn Fn() -> bool) -> Result<Self, Error> {
        let mut info = Info::default();
        let mut count = 0usize;
        let mut cost = MAX_WORK;
        for node in asset.nodes.iter().filter(|n| n.active) {
            let Some(mesh) = node.mesh.and_then(|i| asset.meshes.get(i)) else { continue };
            for p in &mesh.primitives {
                if cancelled() {
                    return Err(Error::Cancelled);
                }
                cost = cost.checked_sub(1 + p.face_sizes.len()).ok_or(Error::Limit)?;
                let size = p.triangle_count();
                if p.incomplete || size == 0 {
                    info.partial = true;
                    continue;
                }
                count = count.checked_add(size).filter(|n| *n <= MAX_TRIANGLES).ok_or(Error::Limit)?;
                for (index, uv) in p.uvs.iter().take(64).enumerate() {
                    if uv.is_empty() || info.sets & (1 << index) != 0 {
                        continue;
                    }
                    cost = cost.checked_sub(uv.len()).ok_or(Error::Limit)?;
                    if uv.iter().any(|pair| pair.iter().all(|v| v.is_finite())) {
                        info.sets |= 1 << index;
                    }
                }
            }
        }
        if count == 0 {
            return Err(Error::Geometry);
        }
        Ok(Self { asset, fbx, info })
    }

    fn gltf(&self) -> bool {
        matches!(self.asset.format.as_str(), "glTF" | "GLB")
    }

    pub fn images(
        &self,
        geo: &Geometry,
        decode: impl Fn(&Texture) -> Option<Vec<u8>>,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Images, Error> {
        let mut result = Images::new();
        let mut left = 64usize * 1024 * 1024;
        for key in geo.batches.iter().flat_map(|batch| batch.paint.planes.into_iter().flatten()) {
            if result.contains_key(&key) {
                continue;
            }
            if cancelled() {
                return Err(Error::Cancelled);
            }
            let tex = self.asset.textures.get(key.texture).ok_or(Error::Map)?;
            if tex.missing || tex.damaged || tex.width == 0 || tex.height == 0 {
                return Err(Error::Map);
            }
            let len = (tex.width as usize).checked_mul(tex.height as usize).ok_or(Error::Limit)?;
            if len > 32 * 1024 * 1024 || tex.width.max(tex.height) > 16384 {
                return Err(Error::Limit);
            }
            left = left.checked_sub(len).ok_or(Error::Limit)?;
            let rgba = decode(tex).filter(|data| data.len() == len * 4).ok_or(Error::Map)?;
            let plane = rgba
                .as_chunks::<4>()
                .0
                .iter()
                .map(|pixel| {
                    let value = pixel[key.channel];
                    if key.invert { 255 - value } else { value }
                })
                .collect();
            result.insert(
                key,
                Image { width: tex.width, height: tex.height, wrap: tex.wrap, nearest: tex.nearest, plane },
            );
        }
        Ok(result)
    }

    pub fn build(
        &self,
        settings: Settings,
        indices: &[usize],
        time: f64,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Geometry, Error> {
        let mode = settings.mode;
        if !mode.derived() {
            return Err(Error::Unsupported);
        }
        let set = settings.set.or_else(|| self.info.uv_sets().next()).unwrap_or_default();
        if mode.uv() && !self.info.uv_sets().any(|i| i == set) {
            return Err(Error::Uv);
        }
        let mut cost = MAX_WORK;
        let mut geo = Geometry { bounds: [[0.; 2], [1.; 2]], info: self.info, ..Default::default() };
        let pose = if mode == Mode::Flat { None } else { Some(Pose::new(self, indices, time)?) };
        let mut any_uv = false;
        for (ni, n) in self.asset.nodes.iter().enumerate().filter(|(_, n)| n.active) {
            let Some(mi) = n.mesh else { continue };
            let Some(mesh) = self.asset.meshes.get(mi) else { continue };
            for p in &mesh.primitives {
                if p.incomplete {
                    continue;
                }
                for (face, corners) in p.triangles() {
                    if geo.vertices.len().is_multiple_of(3072) && cancelled() {
                        return Err(Error::Cancelled);
                    }
                    let mut points = [Point { xyz: [0.; 3], normal: None, slot: 0 }; 3];
                    for (v, c) in points.iter_mut().zip(corners) {
                        if let Some(pose) = &pose {
                            *v = pose.point(self, ni, p, c, &mut cost)?;
                        } else {
                            v.slot = if p.per_corner { c } else { p.position_index(c).ok_or(Error::Geometry)? };
                        }
                    }
                    let mut verts =
                        points.map(|pt| Vertex { xyz: pt.xyz.map(|x| x as f32), color: [1.; 4], ..Default::default() });
                    let mut paint = Paint::default();
                    if mode.uv() {
                        let coords = points.map(|pt| uv_at(p, pt.slot, set));
                        if coords.iter().any(Option::is_none) {
                            geo.info.partial = true;
                            if mode == Mode::Flat {
                                continue;
                            }
                            paint.no_uv = true;
                        } else {
                            any_uv = true;
                            for (v, uv) in verts.iter_mut().zip(coords.into_iter().flatten()) {
                                v.uv = uv.map(|n| n as f32);
                                if mode == Mode::Flat {
                                    v.xyz = [v.uv[0], v.uv[1], 0.];
                                }
                                for (i, val) in uv.into_iter().enumerate() {
                                    geo.bounds[0][i] = geo.bounds[0][i].min(val);
                                    geo.bounds[1][i] = geo.bounds[1][i].max(val);
                                }
                            }
                        }
                    } else if mode == Mode::Normals {
                        let [a, b, c] = points.map(|pt| pt.xyz);
                        let face = unit(cross(add(b, scale(a, -1.)), add(c, scale(a, -1.))));
                        for (v, pt) in verts.iter_mut().zip(points) {
                            geo.info.original |= pt.normal.is_some();
                            geo.info.calculated |= pt.normal.is_none() && face.is_some();
                            let Some(normal) = pt.normal.or(face) else {
                                geo.info.partial = true;
                                v.color = [0.5, 0.5, 0.5, 1.];
                                continue;
                            };
                            for (channel, n) in v.color.iter_mut().zip(normal) {
                                *channel = (0.5 * n + 0.5) as f32;
                            }
                            v.extra[0] = if pt.normal.is_some() { 1. } else { -1. };
                        }
                    } else {
                        let material = p.face_materials.get(face).copied().unwrap_or(p.material);
                        let material = if let Some(scene) = &self.fbx
                            && let Some(id) = material
                            && let Some(mesh) = scene.meshes.get(mi)
                        {
                            cost = cost.checked_sub(mesh.materials.len()).ok_or(Error::Limit)?;
                            mesh.materials
                                .iter()
                                .position(|m| m.element.typed_id as usize == id)
                                .and_then(|slot| n.materials.get(slot).copied())
                                .or(material)
                        } else {
                            material
                        };
                        let default = Material::default();
                        let mat = match material {
                            Some(id) => self.asset.materials.get(id).ok_or(Error::Map)?,
                            None => &default,
                        };
                        if !self.gltf() || mat.alpha != Alpha::Opaque {
                            cost = cost.checked_sub(mat.maps.len()).ok_or(Error::Limit)?;
                            let channels = maps(mat);
                            paint.planes = channels.map(|m| m.map(plane));
                            if mat.alpha == Alpha::Mask {
                                if !mat.cutoff.is_finite() {
                                    return Err(Error::Map);
                                }
                                paint.mask = Some(mat.cutoff as f32);
                            }
                            for (v, pt) in verts.iter_mut().zip(points) {
                                let alpha = p.colors.get(pt.slot).map_or(1., |c| c[3]) * mat.color[3];
                                if !alpha.is_finite() {
                                    return Err(Error::Map);
                                }
                                v.color[3] = alpha.clamp(0., 1.) as f32;
                                if let Some(map) = channels[0] {
                                    v.uv = mapped_uv(p, pt.slot, map, !self.gltf())?;
                                }
                                if let Some(map) = channels[1] {
                                    v.extra = mapped_uv(p, pt.slot, map, !self.gltf())?;
                                }
                            }
                        }
                    }
                    if let Some(prev) = geo.batches.last_mut().filter(|b| b.paint == paint) {
                        prev.count += 3;
                    } else {
                        if geo.batches.len() >= 100_000 {
                            return Err(Error::Limit);
                        }
                        geo.batches.push(Batch { first: geo.vertices.len(), count: 3, paint });
                    }
                    geo.vertices.extend(verts);
                }
            }
        }
        if mode.uv() && !any_uv {
            return Err(Error::Uv);
        }
        if geo.vertices.is_empty() || mode == Mode::Normals && !geo.info.original && !geo.info.calculated {
            return Err(Error::Geometry);
        }
        Ok(geo)
    }
}
