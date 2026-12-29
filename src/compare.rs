//! Одна раскладка для кадра WGL, навигации, измерений и снимков.
//! Координаты окна — физические пиксели от левого верхнего угла.

use crate::camera::{CamState, V3};
use std::ops::{Index, IndexMut};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Side {
    #[default]
    A,
    B,
}

impl Side {
    pub const BOTH: [Self; 2] = [Self::A, Self::B];

    pub fn other(self) -> Self {
        match self {
            Self::A => Self::B,
            Self::B => Self::A,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::A => "A",
            Self::B => "B",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pair<T>(pub T, pub T);

impl<T: Default> Default for Pair<T> {
    fn default() -> Self {
        Self(T::default(), T::default())
    }
}

impl<T> Index<Side> for Pair<T> {
    type Output = T;

    fn index(&self, side: Side) -> &T {
        match side {
            Side::A => &self.0,
            Side::B => &self.1,
        }
    }
}

impl<T> IndexMut<Side> for Pair<T> {
    fn index_mut(&mut self, side: Side) -> &mut T {
        match side {
            Side::A => &mut self.0,
            Side::B => &mut self.1,
        }
    }
}

impl<T> Pair<T> {
    pub fn swap(&mut self) {
        std::mem::swap(&mut self.0, &mut self.1);
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Display {
    #[default]
    Beside,
    Wipe,
    Full(Side),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Comparison {
    pub display: Display,
    /// Доля ширины в десятитысячных части кадра, сохраняется при смене вида.
    pub divider: u16,
    pub selected: Side,
}

impl Default for Comparison {
    fn default() -> Self {
        Self { display: Display::Beside, divider: 5000, selected: Side::A }
    }
}

impl Comparison {
    pub fn select(&mut self, side: Side) {
        self.selected = side;
        if matches!(self.display, Display::Full(_)) {
            self.display = Display::Full(side);
        }
    }

    pub fn drag_to(&mut self, x: i32, width: i32) {
        let w = i64::from(width.max(1));
        self.divider = ((i64::from(x) * 10_000 + w / 2) / w).clamp(0, 10_000) as u16;
    }

    pub fn layout(self, size: (i32, i32), paired: bool) -> Layout {
        let (width, height) = (size.0.max(0), size.1.max(0));
        let display = if paired && width >= 4 { self.display } else { Display::Full(Side::A) };
        let split = match display {
            Display::Beside => width / 2,
            Display::Wipe => ((i64::from(width) * i64::from(self.divider.min(10_000)) + 5000) / 10_000) as i32,
            Display::Full(Side::A) => width,
            Display::Full(Side::B) => 0,
        };
        Layout { width, height, display, split }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    pub width: i32,
    pub height: i32,
    pub display: Display,
    pub split: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pane {
    /// Левая граница кадра до отсечения. При шторке обе проекции начинаются с нуля.
    pub origin: i32,
    pub width: i32,
    pub height: i32,
    /// Видимый полуинтервал в координатах всего окна.
    pub left: i32,
    pub right: i32,
}

impl Pane {
    pub fn aspect(self) -> f64 {
        f64::from(self.width) / f64::from(self.height.max(1))
    }

    pub fn project(self, camera: CamState, point: V3) -> Option<[f64; 2]> {
        let (x, y) = camera.project(point, self.aspect())?;
        let p = [x * f64::from(self.width) + f64::from(self.origin), y * f64::from(self.height)];
        p.iter().all(|v| v.is_finite()).then_some(p)
    }
}

impl Layout {
    pub fn pane(self, side: Side) -> Pane {
        let (left, right) = if side == Side::A { (0, self.split) } else { (self.split, self.width) };
        let (origin, width) = if self.display == Display::Beside { (left, right - left) } else { (0, self.width) };
        Pane { origin, width, height: self.height, left, right }
    }

    pub fn hit(self, x: i32, y: i32) -> Option<(Side, i32, i32)> {
        if !(0..self.width).contains(&x) || !(0..self.height).contains(&y) {
            return None;
        }
        let side = if x < self.split { Side::A } else { Side::B };
        Some((side, x - self.pane(side).origin, self.height - 1 - y))
    }

    pub fn focal_point(self, cam: CamState, x: i32, y: i32) -> Option<V3> {
        let (side, local, bottom) = self.hit(x, y)?;
        let pane = self.pane(side);
        Some(cam.point_on_focal_plane(
            f64::from(local) / f64::from(pane.width),
            1.0 - f64::from(bottom) / f64::from(pane.height),
            pane.aspect(),
        ))
    }

    pub fn divider_hit(self, x: i32, scale: f32) -> bool {
        self.display == Display::Wipe && x.abs_diff(self.split) <= (6.0 * scale).ceil() as u32
    }

    pub fn aim(self, side: Side, previous: Option<(i32, i32)>, delta: (i32, i32)) -> (i32, i32) {
        let pane = self.pane(side);
        let (x, y) = previous.unwrap_or_else(|| (pane.left.midpoint(pane.right), self.height / 2));
        (
            x.saturating_add(delta.0).clamp(0, (self.width - 1).max(0)),
            y.saturating_add(delta.1).clamp(0, (self.height - 1).max(0)),
        )
    }
}

/// Идентификатор — поколение геометрии, следует за файлом при обмене A/B.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Segment {
    pub version: u64,
    pub first: V3,
    pub last: Option<V3>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickError {
    Background,
    OtherModel,
    Stale,
}

impl Segment {
    pub fn pick(
        current: &mut Option<Self>,
        requested: u64,
        visible: Option<u64>,
        point: Option<V3>,
    ) -> Result<(), PickError> {
        if visible != Some(requested) {
            return Err(PickError::Stale);
        }
        let point = point.filter(|p| p.iter().all(|v| v.is_finite())).ok_or(PickError::Background)?;
        if let Some(line) = current
            && line.last.is_none()
        {
            if line.version != requested {
                return Err(PickError::OtherModel);
            }
            line.last = Some(point);
        } else {
            *current = Some(Self { version: requested, first: point, last: None });
        }
        Ok(())
    }

    pub fn length(self) -> Option<f64> {
        let [x, y, z] = self.last?;
        let d = (x - self.first[0]).hypot(y - self.first[1]).hypot(z - self.first[2]);
        d.is_finite().then_some(d)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_width_until_two_models_are_ready() {
        let mut pair = Pair(Some("one"), None);
        let compare = Comparison { display: Display::Full(Side::B), ..Default::default() };
        let layout = compare.layout((801, 500), pair.1.is_some());
        assert_eq!(layout.hit(800, 0), Some((Side::A, 800, 499)));
        pair[Side::B] = Some("two");
        pair.swap();
        assert_eq!(pair.0, Some("two"));
        assert_eq!(pair.1, Some("one"));
        assert_eq!(compare.layout((801, 500), true).hit(0, 499), Some((Side::B, 0, 0)));
    }

    #[test]
    fn all_pixels_have_one_owner_at_every_scale() {
        for dpi in [96, 120, 144, 192] {
            let w = (800 * dpi / 96) + 1;
            let h = 600 * dpi / 96;
            let mut c = Comparison::default();
            let half = c.layout((w, h), true);
            assert_eq!(half.hit(w / 2 - 1, 0), Some((Side::A, w / 2 - 1, h - 1)));
            assert_eq!(half.hit(w / 2, h - 1), Some((Side::B, 0, 0)));
            assert_eq!(half.pane(Side::B).width, w / 2 + 1);
            assert_eq!(half.hit(w, 1), None);
            assert_eq!(half.hit(2, -1), None);
            assert_eq!(half.aim(Side::B, None, (0, 0)).0, (w / 2).midpoint(w));
            assert_eq!(half.aim(Side::A, None, (w, -h)), (w - 1, 0));
            c.display = Display::Wipe;
            for x in [-12, 0, 1, w / 3, w - 1, w, w + 12] {
                c.drag_to(x, w);
                let l = c.layout((w, h), true);
                assert_eq!(l.split, x.clamp(0, w));
                assert!(l.divider_hit(l.split + 5 * dpi / 96, dpi as f32 / 96.));
                for i in 0..w {
                    let (side, local, _) = l.hit(i, 0).unwrap();
                    assert_eq!(local, i);
                    assert_eq!(side == Side::A, i < x);
                    assert_eq!(l.pane(side).width, w);
                }
            }
        }
    }

    #[test]
    fn segment_follows_geometry_and_rejects_delayed_picks() {
        let mut line = None;
        let first = [0., 0., 0.];
        let second = [3., 4., 0.];
        Segment::pick(&mut line, 7, Some(7), Some(first)).unwrap();
        assert_eq!(Segment::pick(&mut line, 7, Some(7), None), Err(PickError::Background));
        assert_eq!(Segment::pick(&mut line, 8, Some(8), Some(second)), Err(PickError::OtherModel));
        assert_eq!(Segment::pick(&mut line, 7, Some(9), Some(second)), Err(PickError::Stale));
        assert_eq!(line.unwrap().last, None);
        Segment::pick(&mut line, 7, Some(7), Some(second)).unwrap();
        assert_eq!(line.unwrap().length(), Some(5.0));
        let layout = Comparison::default().layout((1201, 600), true);
        let mut cam = CamState::new([0., 0., 10.], first, [0., 1., 0.], 40.);
        for ortho in [true, false] {
            cam.orthographic = ortho;
            let p = layout.focal_point(cam, 792, 247).unwrap();
            let pane = layout.pane(Side::B);
            cam.zoom_at_point(p, 1.5);
            let [x, y] = pane.project(cam, p).unwrap();
            assert!((x - 792.).abs() < 1e-8 && (y - 248.).abs() < 1e-8);
        }
    }
}
