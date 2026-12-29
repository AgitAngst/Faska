//! Куб ориентации: ортографическая проекция граней и проверка попадания.
//! Рисование — в интерфейсе, здесь только геометрия (тестируемая без окна).

use crate::camera::{CamState, V3};

#[derive(Debug, Clone, PartialEq)]
pub struct CubeFace {
    /// Ось: 0 = X, 1 = Y, 2 = Z.
    pub axis: usize,
    /// Направление грани: +1 / −1.
    pub sign: i32,
    /// Углы грани в экранных координатах относительно центра куба (y вниз).
    pub points: [(f64, f64); 4],
}

impl CubeFace {
    pub fn centroid(&self) -> (f64, f64) {
        let mut x = 0.0;
        let mut y = 0.0;
        for p in self.points {
            x += p.0;
            y += p.1;
        }
        (x / 4.0, y / 4.0)
    }

    pub fn label(&self) -> String {
        let axis = ["X", "Y", "Z"][self.axis];
        if self.sign < 0 { format!("−{axis}") } else { axis.to_string() }
    }

    pub fn contains(&self, p: (f64, f64)) -> bool {
        // Выпуклый четырёхугольник: точка внутри, если все перекрестные произведения
        // одного знака.
        let mut sign = 0i32;
        for i in 0..4 {
            let a = self.points[i];
            let b = self.points[(i + 1) % 4];
            let cross = (b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0);
            let s = if cross > 1e-9 {
                1
            } else if cross < -1e-9 {
                -1
            } else {
                continue;
            };
            if sign == 0 {
                sign = s;
            } else if s != sign {
                return false;
            }
        }
        true
    }
}

const AXES: [V3; 3] = crate::camera::WORLD_AXES;

/// Видимые грани куба размером `size` px для камеры `cam`.
pub fn visible_faces(cam: &CamState, size: f64) -> Vec<CubeFace> {
    let right = cam.right();
    let up = cam.true_up();
    let to_camera = crate::camera::neg(cam.forward());
    let half = size / 2.0;
    let project = |d: V3| -> (f64, f64) { (crate::camera::dot(d, right) * half, -crate::camera::dot(d, up) * half) };
    let mut out = Vec::new();
    for axis in 0..3 {
        for sign in [1i32, -1i32] {
            let normal = crate::camera::scale(AXES[axis], sign as f64);
            if crate::camera::dot(normal, to_camera) <= 0.02 {
                continue;
            }
            let u = AXES[(axis + 1) % 3];
            let v = AXES[(axis + 2) % 3];
            let corners = [
                crate::camera::add(
                    crate::camera::add(normal, crate::camera::scale(u, -1.0)),
                    crate::camera::scale(v, -1.0),
                ),
                crate::camera::add(crate::camera::add(normal, u), crate::camera::scale(v, -1.0)),
                crate::camera::add(crate::camera::add(normal, u), v),
                crate::camera::add(crate::camera::add(normal, crate::camera::scale(u, -1.0)), v),
            ];
            out.push(CubeFace { axis, sign, points: corners.map(project) });
        }
    }
    out
}

/// Грань под точкой (относительно центра куба), если есть.
pub fn hit_face(faces: &[CubeFace], p: (f64, f64)) -> Option<CubeFace> {
    faces.iter().find(|f| f.contains(p)).cloned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::CamState;

    #[test]
    fn front_view_shows_only_z_face() {
        let cam = CamState::new([0.0, 0.0, 10.0], [0.0; 3], [0.0, 1.0, 0.0], 40.0);
        let faces = visible_faces(&cam, 64.0);
        assert_eq!(faces.len(), 1);
        assert_eq!((faces[0].axis, faces[0].sign), (2, 1));
        assert!(faces[0].contains((0.0, 0.0)));
        assert_eq!(hit_face(&faces, (0.0, 0.0)), Some(faces[0].clone()));
        assert_eq!(hit_face(&faces, (100.0, 0.0)), None);
    }

    #[test]
    fn iso_view_shows_three_faces() {
        let mut cam = CamState::new([0.0, 0.0, 10.0], [0.0; 3], [0.0, 1.0, 0.0], 40.0);
        crate::camera::standard_view(&mut cam, "iso");
        let faces = visible_faces(&cam, 64.0);
        assert_eq!(faces.len(), 3);
        // Центр каждой грани попадает в свою грань.
        for f in &faces {
            assert_eq!(hit_face(&faces, f.centroid()), Some(f.clone()));
        }
    }
}
