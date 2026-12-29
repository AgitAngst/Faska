//! Поза для диагностической геометрии. Порядок вершин и независимых углов
//! совпадает с исходником; каналы не меняют исходные данные проверки.

use super::*;
use crate::asset::{Channel, IDENTITY, Matrix};
use crate::game_gltf::{multiply, trs_matrix};

fn unit4(q: [f64; 4]) -> Option<[f64; 4]> {
    let len = q.iter().map(|x| x * x).sum::<f64>().sqrt();
    (len > 0. && len.is_finite()).then(|| q.map(|x| x / len))
}

/// glTF 2: кватернионы интерполируются по кратчайшей дуге. В кубическом
/// сплайне длина интервала относится к касательной, но не к самому значению.
fn sample(c: &Channel, time: f64) -> Option<Vec<f64>> {
    let width = c.components;
    let cube = c.interpolation == "CUBICSPLINE";
    let stride = width.checked_mul(if cube { 3 } else { 1 })?;
    if !(1..=4096).contains(&width) || c.times.is_empty() || c.times.len().checked_mul(stride)? != c.values.len() {
        return None;
    }
    let i = c.times.partition_point(|t| *t <= time).saturating_sub(1);
    let j = (i + 1).min(c.times.len() - 1);
    let dt = c.times[j] - c.times[i];
    let t = if dt > 0. { ((time - c.times[i]) / dt).clamp(0., 1.) } else { 0. };
    let at = |n: usize| {
        let start = n * stride + usize::from(cube) * width;
        &c.values[start..start + width]
    };
    let (a, b) = (at(i), at(j));
    if t == 0. || c.interpolation == "STEP" {
        return Some(a.to_vec());
    }
    if cube {
        let t2 = t * t;
        let t3 = t2 * t;
        return Some(
            (0..width)
                .map(|k| {
                    let out = c.values[i * stride + 2 * width + k];
                    let input = c.values[j * stride + k];
                    (2. * t3 - 3. * t2 + 1.) * a[k]
                        + (t3 - 2. * t2 + t) * dt * out
                        + (3. * t2 - 2. * t3) * b[k]
                        + (t3 - t2) * dt * input
                })
                .collect(),
        );
    }
    if c.interpolation != "LINEAR" {
        return None;
    }
    let (mut left, mut right) = (1. - t, t);
    if c.path == "rotation" {
        let dot = a.iter().zip(b).map(|(x, y)| x * y).sum::<f64>();
        if dot.abs() < 0.9995 {
            let angle = dot.abs().acos();
            left = (left * angle).sin() / angle.sin();
            right = (right * angle).sin() / angle.sin();
        }
        if dot < 0. {
            right = -right;
        }
    }
    Some(a.iter().zip(b).map(|(x, y)| x * left + y * right).collect())
}

pub(super) struct Pose {
    world: Vec<Matrix>,
    weights: Vec<Vec<f64>>,
    fbx: Option<ufbx::SceneRoot>,
}

impl Pose {
    pub fn new(source: &Source, indices: &[usize], time: f64) -> Result<Self, Error> {
        let asset = &source.asset;
        if let Some(scene) = &source.fbx {
            let anim = match indices {
                [] => &scene.anim,
                [i] => &scene.anim_stacks.get(*i).ok_or(Error::Pose)?.anim,
                _ => return Err(Error::Pose),
            };
            let opts = ufbx::EvaluateOpts {
                evaluate_skinning: true,
                evaluate_caches: false,
                load_external_files: false,
                temp_allocator: ufbx::AllocatorOpts { memory_limit: 512 * 1024 * 1024, ..Default::default() },
                result_allocator: ufbx::AllocatorOpts { memory_limit: 1024 * 1024 * 1024, ..Default::default() },
                open_file_cb: ufbx::OpenFileCb::Ref(&|_, _| None),
                ..Default::default()
            };
            let posed = scene.evaluate(anim, time, opts).map_err(|_| Error::Pose)?;
            return Ok(Self { world: Vec::new(), weights: Vec::new(), fbx: Some(posed) });
        }
        let mut pose = Self {
            world: asset.nodes.iter().map(|n| n.world).collect(),
            weights: asset.locals.iter().map(|l| l.weights.clone()).collect(),
            fbx: None,
        };
        if indices.is_empty() {
            return Ok(pose);
        }
        if asset.locals.len() != asset.nodes.len() || !time.is_finite() {
            return Err(Error::Pose);
        }
        let mut locals = asset.locals.clone();
        for &index in indices {
            let clip = asset.clips.get(index).ok_or(Error::Pose)?;
            for c in &clip.channels {
                let id = c.node.ok_or(Error::Pose)?;
                let local = locals.get_mut(id).ok_or(Error::Pose)?;
                let value = sample(c, time).ok_or(Error::Pose)?;
                if !value.iter().all(|x| x.is_finite()) {
                    return Err(Error::Pose);
                }
                match c.path.as_str() {
                    "translation" => local.translation = value.try_into().map_err(|_| Error::Pose)?,
                    "rotation" => {
                        local.rotation = unit4(value.try_into().map_err(|_| Error::Pose)?).ok_or(Error::Pose)?
                    }
                    "scale" => local.scale = value.try_into().map_err(|_| Error::Pose)?,
                    "weights" => {
                        pose.weights[id] = value;
                        continue;
                    }
                    _ => return Err(Error::Pose),
                }
                local.matrix = trs_matrix(local.translation, local.rotation, local.scale);
            }
        }
        // Порядок узлов произвольный. Никакой рекурсии даже при повреждённом графе.
        let mut state = vec![0u8; asset.nodes.len()];
        let mut path = Vec::new();
        for first in 0..asset.nodes.len() {
            let mut id = first;
            let mut parent = loop {
                match state.get(id) {
                    Some(2) => break pose.world[id],
                    Some(0) => {}
                    _ => return Err(Error::Pose),
                }
                state[id] = 1;
                path.push(id);
                let Some(next) = asset.nodes[id].parent else { break IDENTITY };
                id = next;
            };
            while let Some(index) = path.pop() {
                parent = multiply(parent, locals[index].matrix);
                pose.world[index] = parent;
                state[index] = 2;
            }
        }
        Ok(pose)
    }

    pub fn point(
        &self,
        source: &Source,
        node: usize,
        p: &Primitive,
        corner: usize,
        cost: &mut usize,
    ) -> Result<Point, Error> {
        let asset = &source.asset;
        let mesh = asset.nodes[node].mesh.ok_or(Error::Geometry)?;
        let vi = p.position_index(corner).ok_or(Error::Geometry)?;
        let slot = if p.per_corner { corner } else { vi };
        let mut xyz = p.positions[vi];
        let mut normal = p.normals.get(slot).copied();
        let matrix = if let Some(scene) = &self.fbx {
            let n = scene.nodes.get(node).ok_or(Error::Pose)?;
            let m = n.mesh.as_ref().ok_or(Error::Pose)?;
            let idx = *p.source_corners.get(corner).ok_or(Error::Pose)?;
            let value = |v: &ufbx::VertexVec3| {
                let i = *v.indices.get(idx)? as usize;
                let point = v.values.get(i)?;
                Some([point.x, point.y, point.z])
            };
            if m.skinned_position.exists {
                xyz = value(&m.skinned_position).ok_or(Error::Pose)?;
                if normal.is_some() && m.skinned_normal.exists {
                    normal = value(&m.skinned_normal);
                }
            }
            if m.skinned_position.exists && !m.skinned_is_local {
                IDENTITY
            } else {
                crate::fbx::matrix(&n.geometry_to_world)
            }
        } else {
            let weights = self
                .weights
                .get(node)
                .filter(|w| !w.is_empty())
                .or_else(|| asset.mesh_weights.get(mesh))
                .map(Vec::as_slice)
                .unwrap_or_default();
            *cost = cost.checked_sub(weights.len()).ok_or(Error::Limit)?;
            for (&weight, morph) in weights.iter().zip(&p.morphs) {
                if weight == 0. {
                    continue;
                }
                if let Some(offset) = morph.positions.get(vi) {
                    xyz = add(xyz, scale(*offset, weight));
                }
                if let (Some(n), Some(offset)) = (normal, morph.normals.get(vi)) {
                    normal = Some(add(n, scale(*offset, weight)));
                }
            }
            if let Some(index) = asset.nodes[node].skin {
                let skin = asset.skins.get(index).ok_or(Error::Pose)?;
                let row = p.influences.get(slot).ok_or(Error::Pose)?;
                *cost = cost.checked_sub(row.len()).ok_or(Error::Limit)?;
                let mut blend = [0.; 16];
                let mut sum = 0.;
                for w in row {
                    if w.weight == 0. {
                        continue;
                    }
                    let joint = *skin.joints.get(w.joint).ok_or(Error::Pose)?;
                    let bind = skin.inverse_bind.get(w.joint).copied().unwrap_or(IDENTITY);
                    let matrix = multiply(*self.world.get(joint).ok_or(Error::Pose)?, bind);
                    for (dst, value) in blend.iter_mut().zip(matrix) {
                        *dst += value * w.weight;
                    }
                    sum += w.weight;
                }
                if sum > 0. { blend.map(|v| v / sum) } else { self.world[node] }
            } else {
                self.world[node]
            }
        };
        let columns = [0, 4, 8].map(|i| [matrix[i], matrix[i + 1], matrix[i + 2]]);
        let world = std::array::from_fn(|i| {
            matrix[12 + i] + columns[0][i] * xyz[0] + columns[1][i] * xyz[1] + columns[2][i] * xyz[2]
        });
        if !world.iter().all(|v| v.is_finite() && v.abs() < 1e30) {
            return Err(Error::Geometry);
        }
        // Обратная транспонированная матрица, включая знак отражения.
        let normal = normal.and_then(|n| {
            let [a, b, c] = columns;
            let cofactor = cross(b, c);
            let det = dot(a, cofactor);
            if det == 0. {
                return None;
            }
            let out = add(add(scale(cofactor, n[0]), scale(cross(c, a), n[1])), scale(cross(a, b), n[2]));
            unit(scale(out, det.signum()))
        });
        Ok(Point { xyz: world, slot, normal })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_step_short_rotation_and_scaled_tangents() {
        let mut c = Channel {
            path: "weights".into(),
            components: 1,
            times: vec![1., 3.],
            interpolation: "CUBICSPLINE".into(),
            values: vec![0., 0., 1., 0., 1., 0.],
            ..Default::default()
        };
        assert_eq!(sample(&c, 2.), Some(vec![0.75]));
        assert_eq!(sample(&c, 0.), Some(vec![0.]));
        assert_eq!(sample(&c, 5.), Some(vec![1.]));
        c.values = vec![4., 8.];
        c.interpolation = "STEP".into();
        assert_eq!(sample(&c, 2.), Some(vec![4.]));
        c.components = 4;
        c.path = "rotation".into();
        c.interpolation = "LINEAR".into();
        c.values = vec![0., 0., 0., 1., 0., 0., 0., -1.];
        assert_eq!(sample(&c, 2.), Some(vec![0., 0., 0., 1.]));
        c.values.pop();
        assert_eq!(sample(&c, 1.), None);
    }
}
