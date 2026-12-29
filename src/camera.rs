//! Чистая математика камеры: орбита, сдвиг, приближение к указателю, стандартные
//! виды. К полям `f3d_camera_state_t` добавлена проекция. Высота ортографического
//! кадра равна высоте перспективного кадра на плоскости фокуса.

pub type V3 = [f64; 3];

/// Мировые оси X, Y, Z.
pub const WORLD_AXES: [V3; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CamState {
    pub position: V3,
    pub focal: V3,
    pub up: V3,
    /// Вертикальный угол обзора, градусы.
    pub angle: f64,
    pub orthographic: bool,
}

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
pub fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
pub(crate) fn neg(a: V3) -> V3 {
    [-a[0], -a[1], -a[2]]
}
pub fn scale(a: V3, s: f64) -> V3 {
    [a[0] * s, a[1] * s, a[2] * s]
}
pub(crate) fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn len(a: V3) -> f64 {
    dot(a, a).sqrt()
}
/// Единичный вектор от фокуса к камере.
pub fn direction(position: V3, focal: V3) -> V3 {
    norm(sub(position, focal))
}

fn norm(a: V3) -> V3 {
    let l = len(a);
    if l < 1e-12 { [0.0, 0.0, 1.0] } else { scale(a, 1.0 / l) }
}

/// Поворот вокруг оси на угол (радианы), формула Родрига.
fn rotate(v: V3, axis: V3, ang: f64) -> V3 {
    let (s, c) = ang.sin_cos();
    let ax = norm(axis);
    add(add(scale(v, c), scale(cross(ax, v), s)), scale(ax, dot(ax, v) * (1.0 - c)))
}

impl CamState {
    pub fn new(position: V3, focal: V3, up: V3, angle: f64) -> Self {
        Self { position, focal, up: norm(up), angle, orthographic: false }
    }

    /// При листании исходный вид всегда остаётся у нового файла.
    pub fn for_file(self, pin: Option<Self>) -> Self {
        pin.unwrap_or(self)
    }

    pub fn half_height(&self) -> f64 {
        self.distance() * (self.angle.to_radians() * 0.5).tan()
    }

    /// Перемещаем обе точки вместе: фокус оказывается в центре без крена.
    pub fn focus_on(&mut self, point: V3) {
        self.position = add(point, sub(self.position, self.focal));
        self.focal = point;
    }

    /// Расстояние от камеры до точки фокуса.
    pub fn distance(&self) -> f64 {
        len(sub(self.position, self.focal))
    }

    /// Направление взгляда камеры (от позиции к фокусу).
    pub fn forward(&self) -> V3 {
        norm(sub(self.focal, self.position))
    }

    /// Ось «вправо» экрана.
    pub fn right(&self) -> V3 {
        norm(cross(self.forward(), self.up))
    }

    /// Истинный «верх» экрана (перпендикулярен направлению и оси вправо).
    pub fn true_up(&self) -> V3 {
        cross(self.right(), self.forward())
    }

    /// Вращение вокруг точки фокуса: dx — вправо, dy — вниз (пиксели указателя).
    pub fn orbit(&mut self, dx_px: f64, dy_px: f64) {
        let k = 0.01;
        let offset = sub(self.position, self.focal);
        // Оси снимаем до перемещения: после сдвига позиции они пересчитались бы.
        let right = self.right();
        let up_axis = self.true_up();
        let moved = rotate(offset, up_axis, dx_px * k);
        let moved = rotate(moved, right, dy_px * k);
        if len(moved) < 1e-9 {
            return;
        }
        self.position = add(self.focal, moved);
        self.up = norm(rotate(self.up, up_axis, dx_px * k));
        self.up = norm(rotate(self.up, right, dy_px * k));
    }

    /// Сдвиг изображения: указатель на dx/dy пикселей утаскивает картинку за собой.
    /// Высота области в пикселях нужна для масштаба «мир на пиксель».
    pub fn pan(&mut self, dx_px: f64, dy_px: f64, viewport_h_px: f64) {
        let world_per_px = 2.0 * self.half_height() / viewport_h_px.max(1.0);
        let shift = add(scale(self.right(), -dx_px * world_per_px), scale(self.true_up(), dy_px * world_per_px));
        self.position = add(self.position, shift);
        self.focal = add(self.focal, shift);
    }

    /// Луч из камеры через точку области (nx, ny — доли размера, ny сверху).
    pub fn ray(&self, nx: f64, ny: f64, aspect: f64) -> (V3, V3) {
        let fwd = self.forward();
        let right = self.right();
        let up = self.true_up();
        let tan_half = (self.angle.to_radians() * 0.5).tan();
        let offset = add(scale(right, (2.0 * nx - 1.0) * tan_half * aspect), scale(up, (1.0 - 2.0 * ny) * tan_half));
        if self.orthographic {
            (add(self.position, scale(offset, self.distance())), fwd)
        } else {
            (self.position, norm(add(fwd, offset)))
        }
    }

    /// Приближение вокруг заданной мировой точки (например, точки на поверхности
    /// под указателем): сама точка остаётся на месте, камера приближается к ней.
    pub fn zoom_at_point(&mut self, point: V3, factor: f64) {
        let f = factor.clamp(0.05, 20.0);
        let distance = self.distance() / f;
        if !distance.is_finite() || !(1e-9..=1e15).contains(&distance) {
            return;
        }
        self.position = add(point, scale(sub(self.position, point), 1.0 / f));
        self.focal = add(point, scale(sub(self.focal, point), 1.0 / f));
    }

    /// Точка под указателем на плоскости фокуса, когда под ним пустой фон.
    pub fn point_on_focal_plane(&self, nx: f64, ny: f64, aspect: f64) -> V3 {
        let (origin, dir) = self.ray(nx, ny, aspect);
        let denom = dot(dir, self.forward());
        if denom.abs() < 1e-9 {
            return self.focal;
        }
        let t = dot(sub(self.focal, origin), self.forward()) / denom;
        add(origin, scale(dir, t))
    }

    pub fn zoom_at(&mut self, nx: f64, ny: f64, aspect: f64, factor: f64) {
        self.zoom_at_point(self.point_on_focal_plane(nx, ny, aspect), factor);
    }

    /// Стандартный вид сбоку: `dir` — единичный вектор от фокуса к камере.
    pub fn set_view_direction(&mut self, dir: V3, up_hint: V3) {
        let dist = self.distance().max(1e-6);
        self.position = add(self.focal, scale(norm(dir), dist));
        // Вектор вверх — проекция подсказки на плоскость, перпендикулярную взгляду.
        let fwd = self.forward();
        let up = sub(up_hint, scale(fwd, dot(up_hint, fwd)));
        if len(up) > 1e-9 {
            self.up = norm(up);
        } else {
            // Подсказка параллельна взгляду: берём любую перпендикулярную ось.
            let alt = if fwd[1].abs() < 0.9 { [0.0, 1.0, 0.0] } else { [1.0, 0.0, 0.0] };
            self.up = norm(sub(alt, scale(fwd, dot(alt, fwd))));
        }
    }

    /// Проекция мировой точки в доли области. Точки за камерой не видны.
    pub fn project(&self, p: V3, aspect: f64) -> Option<(f64, f64)> {
        let rel = sub(p, self.position);
        let fwd = self.forward();
        let z = dot(rel, fwd);
        if z <= 1e-9 {
            return None;
        }
        let half = if self.orthographic { self.half_height() } else { z * (self.angle.to_radians() * 0.5).tan() };
        let nx = 0.5 + dot(rel, self.right()) / (2.0 * half * aspect);
        let ny = 0.5 - dot(rel, self.true_up()) / (2.0 * half);
        Some((nx, ny))
    }
}

/// Одно нажатие и перемещения до отпускания кнопки или потери захвата.
pub struct Gesture {
    pub pan: bool,
    pub last: (i32, i32),
    pub started: bool,
}

impl Gesture {
    pub fn move_to(
        &mut self,
        pos: (i32, i32),
        pan: bool,
        height: i32,
        cam: &mut CamState,
        history: &mut History,
    ) -> bool {
        let (dx, dy) = ((pos.0 - self.last.0) as f64, (pos.1 - self.last.1) as f64);
        if dx == 0.0 && dy == 0.0 {
            return false;
        }
        self.last = pos;
        if !self.started {
            history.record(*cam);
            self.started = true;
        }
        if self.pan || pan {
            cam.pan(dx, dy, height as f64);
        } else {
            cam.orbit(dx, dy);
        }
        true
    }
}

/// История ракурсов: снимок перед жестом, одно непрерывное движение — один шаг.
#[derive(Debug, Default)]
pub struct History {
    stack: Vec<CamState>,
}

impl History {
    pub fn record(&mut self, state: CamState) {
        if self.stack.last() != Some(&state) {
            self.stack.push(state);
            if self.stack.len() > 40 {
                self.stack.remove(0);
            }
        }
    }

    pub fn pop(&mut self) -> Option<CamState> {
        self.stack.pop()
    }

    pub fn clear(&mut self) {
        self.stack.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.stack.is_empty()
    }
}

/// Стандартные виды: направление от фокуса к камере и подсказка верха.
/// Спереди — камера смотрит вдоль −Z (как после вписывания GLB), сверху — вдоль −Y.
pub fn standard_view(state: &mut CamState, view: &str) {
    match view {
        "front" => state.set_view_direction([0.0, 0.0, 1.0], WORLD_AXES[1]),
        "right" => state.set_view_direction([1.0, 0.0, 0.0], WORLD_AXES[1]),
        "top" => state.set_view_direction([0.0, 1.0, 0.0], [0.0, 0.0, -1.0]),
        "iso" => state.set_view_direction([1.0, 1.0, 1.0], WORLD_AXES[1]),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home() -> CamState {
        CamState::new([0.0, 2.0, 10.0], [0.0, 0.0, 0.0], [0.0, 1.0, 0.0], 40.0)
    }

    #[test]
    fn orbit_keeps_distance_and_focal() {
        let mut c = home();
        let d0 = c.distance();
        c.orbit(120.0, -60.0);
        assert!((c.distance() - d0).abs() < 1e-9);
        assert_eq!(c.focal, [0.0, 0.0, 0.0]);
    }

    #[test]
    fn zoom_at_keeps_cursor_point() {
        let mut c = home();
        let (nx, ny, aspect) = (0.78, 0.3, 16.0 / 9.0);
        let (origin, dir) = c.ray(nx, ny, aspect);
        // Точка на плоскости фокуса под указателем.
        let denom = dot(dir, c.forward());
        let t = dot(sub(c.focal, origin), c.forward()) / denom;
        let point = add(origin, scale(dir, t));
        let before = c.project(point, aspect).unwrap();
        c.zoom_at(nx, ny, aspect, 2.5);
        let after = c.project(point, aspect).unwrap();
        assert!((before.0 - after.0).abs() < 1e-6 && (before.1 - after.1).abs() < 1e-6, "{before:?} -> {after:?}");
        assert!(c.distance() < home().distance());
    }

    #[test]
    fn pan_moves_both_points_and_keeps_orientation() {
        let mut c = home();
        let (pos, up) = (c.position, c.up);
        c.pan(50.0, 20.0, 600.0);
        assert_ne!(c.position, pos);
        assert_eq!(c.up, up);
        assert!((c.distance() - home().distance()).abs() < 1e-9);
    }

    #[test]
    fn standard_views_point_camera() {
        let mut c = home();
        standard_view(&mut c, "front");
        assert!(c.position[2] > 9.9 && c.position[0].abs() < 1e-9);
        standard_view(&mut c, "top");
        assert!(c.position[1] > 9.9);
        assert!(dot(c.forward(), [0.0, -1.0, 0.0]).abs() > 0.999);
        standard_view(&mut c, "right");
        assert!(c.position[0] > 9.9);
        standard_view(&mut c, "iso");
        let f = c.forward();
        assert!(f[0] < -0.5 && f[2] < -0.5 && f[1] < 0.0);
    }

    #[test]
    fn zoom_at_surface_point_keeps_it_projected() {
        // Точка поверхности вне плоскости фокуса: приближение вокруг неё не двигает её проекцию.
        let mut c = home();
        let aspect = 16.0 / 9.0;
        let point = [1.5, -0.5, 2.0];
        let before = c.project(point, aspect).unwrap();
        c.zoom_at_point(point, 2.0);
        let after = c.project(point, aspect).unwrap();
        assert!((before.0 - after.0).abs() < 1e-6 && (before.1 - after.1).abs() < 1e-6);
    }

    #[test]
    fn near_edge_zoom_and_focus_at_every_scale() {
        for orthographic in [false, true] {
            for dpi in [96, 120, 144, 192] {
                let mut c = home();
                c.orthographic = orthographic;
                c.orbit(35.0, 25.0);
                c.pan(30.0, -18.0, 720.0);
                let (w, h) = (1280.0 * dpi as f64 / 96.0, 720.0 * dpi as f64 / 96.0);
                let (origin, dir) = c.ray(0.93, 0.13, w / h);
                let point = add(origin, scale(dir, 7.0));
                for factor in [1.12, 1.12, 2.0, 0.4] {
                    c.zoom_at_point(point, factor);
                    let (x, y) = c.project(point, w / h).unwrap();
                    assert!(((x - 0.93) * w).hypot((y - 0.13) * h) <= 2.0);
                }
                c.focus_on(point);
                c.orbit(-42.0, 16.0);
                let (x, y) = c.project(point, w / h).unwrap();
                assert!((x - 0.5).hypot(y - 0.5) < 1e-8);
            }
        }
    }

    #[test]
    fn pin_preserves_zoom_and_projection_and_leaves_new_home_intact() {
        let mut old = home();
        old.orthographic = true;
        old.orbit(25.0, 10.0);
        old.zoom_at_point([0.4, 0.3, 1.0], 1.7);
        let mut next = home();
        next.focus_on([-10.0, 15.0, 2.0]);
        assert_eq!(next.for_file(Some(old)), old);
        assert_eq!(next.for_file(None), next);
        assert_ne!(next.half_height(), old.half_height());
    }

    #[test]
    fn drag_is_one_undo_even_with_an_initial_stationary_move() {
        let mut cam = home();
        let mut history = History::default();
        let mut gesture = Gesture { last: (40, 30), pan: false, started: false };
        assert!(!gesture.move_to((40, 30), false, 720, &mut cam, &mut history));
        assert!(history.is_empty());
        for i in 1..20 {
            assert!(gesture.move_to((40 + i, 30 + i), false, 720, &mut cam, &mut history));
        }
        assert_ne!(cam, home());
        assert_eq!(history.pop(), Some(home()));
        assert!(history.is_empty());
    }

    #[test]
    fn standard_views_are_independent_of_previous_roll() {
        let mut cam = home();
        cam.set_view_direction(WORLD_AXES[0], WORLD_AXES[0]);
        assert!(dot(cam.up, cam.forward()).abs() < 1e-9);
        standard_view(&mut cam, "top");
        standard_view(&mut cam, "right");
        assert_eq!(cam.up, WORLD_AXES[1]);
    }

    #[test]
    fn history_dedupes_caps_and_pops() {
        let mut h = History::default();
        let a = home();
        h.record(a);
        h.record(a);
        assert_eq!(h.pop(), Some(a));
        assert!(h.pop().is_none());
        for i in 0..50 {
            h.record(CamState::new([i as f64, 0.0, 0.0], [0.0; 3], [0.0, 1.0, 0.0], 40.0));
        }
        assert_eq!(h.pop().unwrap().position[0], 49.0);
        h.clear();
        assert!(h.is_empty());
    }

    #[test]
    fn orbit_round_trip_returns() {
        // Обратный жест по одной оси точен; смешанный — нет (вращения не коммутируют),
        // поэтому проверяем оси по отдельности.
        let start = home();
        let mut c = start;
        c.orbit(80.0, 0.0);
        c.orbit(-80.0, 0.0);
        for i in 0..3 {
            assert!(
                (c.position[i] - start.position[i]).abs() < 1e-6,
                "ось {i} после dx: {:?} vs {:?}",
                c.position,
                start.position
            );
        }
        let mut c = start;
        c.orbit(0.0, 40.0);
        c.orbit(0.0, -40.0);
        for i in 0..3 {
            assert!(
                (c.position[i] - start.position[i]).abs() < 1e-6,
                "ось {i} после dy: {:?} vs {:?}",
                c.position,
                start.position
            );
        }
    }
}
