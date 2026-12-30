//! Один неподвижный срез сцены. Метка берёт вершины прямо из того же
//! массива, который рисует окружение. Перелистывание не требует `Source`.
use super::{Atlas, Error, MAX_WORK, Pose, Source, cross, unit, uv_at};
use crate::asset::{MAX_EXAMPLES, Places, Target};
use crate::camera::{CamState, V3, add, dot, scale};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    Surface(Error),
    Instance,
    Index,
    Coordinate,
    Changed,
}

impl From<Error> for Failure {
    fn from(value: Error) -> Self {
        Self::Surface(value)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Choice {
    pub place: usize,
    pub instance: usize,
    pub second: bool,
    pub uv: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Focus {
    pub choice: Choice,
    pub camera: CamState,
    pub atlas: Atlas,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Face {
    pub number: usize,
    pub triangle: u32,
    pub corners: [usize; 3],
}

#[derive(Clone, Copy, Debug)]
pub struct Location {
    pub face: Face,
    pub pair: Option<Face>,
    pub edge: Option<[usize; 2]>,
}

#[derive(Debug)]
pub struct Instance {
    pub node: usize,
    start: usize,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Vertex {
    pub xyz: [f32; 3],
    pub color: [u8; 4],
}

#[derive(Debug)]
pub struct Highlight {
    pub places: Arc<Places>,
    pub locations: Vec<Location>,
    pub instances: Vec<Instance>,
    pub vertices: Vec<Vertex>,
    pub uv: Vec<[f32; 2]>,
    extent: f64,
}

/// Вырожденный треугольник также представляет отрезок или точку.
pub type Triangle = [V3; 3];

#[derive(Debug, Clone, Copy)]
pub struct Mark {
    pub primary: Triangle,
    pub companion: Option<Triangle>,
}

impl Source {
    pub fn highlight(
        &self,
        places: Arc<Places>,
        indices: &[usize],
        time: f64,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Highlight, Failure> {
        if cancelled() {
            return Err(Error::Cancelled.into());
        }
        if !time.is_finite() || (!self.asset.clips.is_empty() && indices.is_empty()) {
            return Err(Error::Pose.into());
        }
        let mesh = self.asset.meshes.get(places.mesh).ok_or(Failure::Index)?;
        let primitive = mesh.primitives.get(places.primitive).ok_or(Failure::Index)?;
        if primitive.incomplete || places.examples.is_empty() || places.examples.len() > MAX_EXAMPLES {
            return Err(Error::Geometry.into());
        }
        if !self.asset.nodes.iter().any(|n| n.active && n.mesh == Some(places.mesh)) {
            return Err(Failure::Instance);
        }
        let pair = matches!(places.target, Target::Duplicate | Target::Overlap);
        let mut wanted = Vec::new();
        for e in &places.examples {
            wanted.push(e.triangle);
            if pair {
                wanted.push(e.other);
            }
        }
        wanted.sort_unstable();
        wanted.dedup();
        let mut faces = Vec::with_capacity(wanted.len());
        let mut cost = MAX_WORK;
        let pose = Pose::new(self, indices, time)?;
        let mut vertices = Vec::new();
        let mut uv = Vec::new();
        let mut instances = Vec::new();
        let mut lo = [f64::INFINITY; 3];
        let mut hi = [f64::NEG_INFINITY; 3];
        for (node, n) in self.asset.nodes.iter().enumerate().filter(|(_, n)| n.active) {
            let Some(mi) = n.mesh else { continue };
            let mesh = self.asset.meshes.get(mi).ok_or(Failure::Index)?;
            for (pi, p) in mesh.primitives.iter().enumerate() {
                if cancelled() {
                    return Err(Error::Cancelled.into());
                }
                if p.incomplete {
                    continue;
                }
                let selected = (mi, pi) == (places.mesh, places.primitive);
                let resolve = selected && instances.is_empty();
                if selected {
                    instances.push(Instance { node, start: vertices.len() });
                }
                for (id, (face, corners)) in p.triangles().enumerate() {
                    if id.is_multiple_of(1024) && cancelled() {
                        return Err(Error::Cancelled.into());
                    }
                    if resolve && wanted.get(faces.len()).is_some_and(|&t| t as usize == id) {
                        let original = if p.source_corners.is_empty() {
                            corners
                        } else {
                            let [a, b, c] = corners.map(|c| p.source_corners.get(c).copied().ok_or(Failure::Index));
                            [a?, b?, c?]
                        };
                        faces.push(Face { number: face, triangle: wanted[faces.len()], corners: original });
                    }
                    let mut xyz = [[0.; 3]; 3];
                    for (v, c) in xyz.iter_mut().zip(corners) {
                        p.position_index(c).ok_or(Failure::Index)?;
                        let pt = pose
                            .point(self, node, p, c, &mut cost)
                            .map_err(|e| if e == Error::Geometry { Failure::Coordinate } else { e.into() })?;
                        *v = pt.xyz;
                        for k in 0..3 {
                            lo[k] = lo[k].min(v[k]);
                            hi[k] = hi[k].max(v[k]);
                        }
                        // Одна развёртка проверенного примитива для всех его экземпляров.
                        if resolve && let Some(set) = places.set {
                            let value = uv_at(p, pt.slot, set).ok_or(Error::Uv)?;
                            uv.push(value.map(|x| x as f32));
                        }
                    }
                    let [a, b, c] = xyz;
                    let normal = unit(cross(add(b, scale(a, -1.)), add(c, scale(a, -1.))));
                    let light = normal.map_or(0., |n| dot(n, [0.35, 0.75, 0.55]).abs().min(1.));
                    let shade = (91. + 102. * light) as u8;
                    let color = [shade, shade + 6, shade + 13, 255];
                    vertices.extend(xyz.map(|pt| Vertex { xyz: pt.map(|x| x as f32), color }));
                }
            }
        }
        if cancelled() {
            return Err(Error::Cancelled.into());
        }
        if faces.len() != wanted.len() {
            return Err(Failure::Index);
        }
        let get = |id| wanted.binary_search(&id).map(|i| faces[i]).map_err(|_| Failure::Index);
        let mut locations = Vec::new();
        for e in &places.examples {
            let face = get(e.triangle)?;
            let edge = if places.target == Target::Edge {
                let k = e.other as usize;
                if k >= 3 {
                    return Err(Failure::Index);
                }
                Some([face.corners[k], face.corners[(k + 1) % 3]])
            } else {
                None
            };
            locations.push(Location { face, pair: pair.then(|| get(e.other)).transpose()?, edge });
        }
        let extent = (0..3).map(|i| hi[i] - lo[i]).fold(0., f64::max);
        Ok(Highlight { places, locations, instances, vertices, uv, extent })
    }
}

impl Highlight {
    pub fn mark(&self, choice: Choice) -> Result<Mark, Failure> {
        let place = self.locations.get(choice.place).ok_or(Failure::Index)?;
        let instance = self.instances.get(choice.instance).ok_or(Failure::Instance)?;
        let points = |face: Face| -> Result<Triangle, Failure> {
            let i = face.triangle as usize * 3;
            if choice.uv {
                let tri = self.uv.get(i..i + 3).ok_or(Error::Uv)?;
                Ok(std::array::from_fn(|j| [f64::from(tri[j][0]), f64::from(tri[j][1]), 0.]))
            } else {
                let i = instance.start + i;
                let tri = self.vertices.get(i..i + 3).ok_or(Failure::Index)?;
                Ok(std::array::from_fn(|j| tri[j].xyz.map(f64::from)))
            }
        };
        let mut primary = points(place.face)?;
        let mut companion = place.pair.map(points).transpose()?;
        if place.edge.is_some() {
            let k = self.places.examples[choice.place].other as usize;
            primary = [primary[k], primary[(k + 1) % 3], primary[(k + 1) % 3]];
        }
        if choice.second {
            std::mem::swap(&mut primary, companion.as_mut().ok_or(Failure::Index)?);
        }
        Ok(Mark { primary, companion })
    }

    pub fn focus(&self, choice: Choice, mut camera: CamState, size: (i32, i32)) -> Result<Focus, Failure> {
        let points = self.mark(Choice { uv: false, ..choice })?.primary;
        let (center, radius) = bounds(&points);
        let aspect = f64::from(size.0.max(1)) / f64::from(size.1.max(1));
        let tan = (camera.angle.to_radians() * 0.5).tan() * aspect.min(1.);
        let radius = if radius > 0. { radius } else { self.extent.max(1e-6) * 0.03 };
        // Сфера помещается после любого поворота. В перспективе ближайшая
        // вершина может оказаться на радиус ближе плоскости фокуса.
        let distance = if camera.orthographic { (1.25 / tan).max(1.1) } else { 1. + 1.25 / tan };
        let distance = (distance * radius).max(1e-8);
        let dir = camera.forward();
        camera.focal = center;
        camera.position = add(center, scale(dir, -distance));
        if !camera.distance().is_finite() || camera.distance() < 1e-9 {
            return Err(Failure::Coordinate);
        }
        Ok(Focus { choice, camera, atlas: Atlas::default() })
    }
}

fn bounds(points: &[V3]) -> (V3, f64) {
    let center = std::array::from_fn(|i| {
        let axis = points.iter().map(|p| p[i]);
        (axis.clone().fold(f64::INFINITY, f64::min) + axis.fold(f64::NEG_INFINITY, f64::max)) * 0.5
    });
    let radius = points
        .iter()
        .map(|&p| {
            let v = add(p, scale(center, -1.));
            dot(v, v)
        })
        .fold(0., f64::max)
        .sqrt();
    (center, radius)
}

impl Mark {
    /// Центр и половина размера по меньшей стороне. Обе грани пары видны
    /// целиком при начальном масштабе, в том числе за пределами квадрата.
    pub fn uv_frame(&self, atlas: Atlas) -> ([f64; 2], f64) {
        let other = self.companion.unwrap_or(self.primary);
        let points = [self.primary, other];
        let (center, radius) = bounds(points.as_flattened());
        let half = if radius == 0. { 0.05 } else { radius * 1.25 } / atlas.zoom;
        (std::array::from_fn(|i| center[i] - 2. * half * atlas.offset[i]), half)
    }
}
