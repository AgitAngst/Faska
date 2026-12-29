//! Нативный вывод. Каждый движок работает в своём контексте одного окна.
//! Вызовы из потока рендера, включая уничтожение Layer, защищены F3D_LOCK.

use crate::camera::CamState;
use crate::f3d::{Api, Engine, Frame};
use crate::inspect::Appearance;
use crate::wgl::{GlContext, GlWindow};
use faska::compare::{Display, Layout, Pair, Pane, Segment, Side};
use std::cell::Cell;
use std::path::Path;

mod diagnostic;
pub use diagnostic::Raster;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct View {
    pub camera: CamState,
    pub appearance: Appearance,
    pub background: [f64; 3],
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct Guides {
    pub line: Option<Segment>,
    pub aim: Option<(i32, i32)>,
    pub accent: [f32; 3],
    pub scale: f32,
}

#[derive(Clone, Copy, PartialEq)]
struct Key {
    size: (i32, i32),
    view: View,
}

pub struct Layer<'a> {
    // Порядок уничтожения полей важен: сначала движок, затем HGLRC.
    engine: Engine,
    context: GlContext<'a>,
    pub version: u64,
    applied: Cell<Option<Key>>,
    window: &'a GlWindow,
    texture: Cell<u32>,
    cached: Cell<Option<Key>>,
}

impl Drop for Layer<'_> {
    fn drop(&mut self) {
        if self.texture.get() != 0 && self.window.activate() {
            unsafe { glDeleteTextures(1, &self.texture.get()) };
        }
        if !self.context.activate() {
            eprintln!("Unable to restore WGL context for scene teardown");
        }
    }
}

impl<'a> Layer<'a> {
    pub fn new(window: &'a GlWindow) -> Result<Self, String> {
        let context = window.context()?;
        let engine = Engine::create_external_wgl(Api::load()?).ok_or("Cannot create external WGL engine")?;
        Ok(Self {
            engine,
            context,
            window,
            version: 0,
            applied: Cell::new(None),
            texture: Cell::new(0),
            cached: Cell::new(None),
        })
    }

    pub fn engine(&self) -> Option<&Engine> {
        self.context.activate().then_some(&self.engine)
    }

    pub fn load(
        &mut self,
        path: &Path,
        version: u64,
        appearance: Appearance,
        pane: Pane,
        ortho: bool,
    ) -> Option<CamState> {
        self.version = version;
        self.invalidate();
        let engine = self.engine()?;
        engine.set_size(pane.width, pane.height);
        if !engine.load_model(path, appearance) {
            return None;
        }
        Some(engine.home(ortho))
    }

    pub fn invalidate(&self) {
        self.applied.set(None);
        self.cached.set(None);
    }

    fn apply(&self, key: Key) -> Option<&Engine> {
        let engine = self.engine()?;
        if self.applied.get() != Some(key) {
            let (w, h) = key.size;
            engine.set_size(w, h);
            engine.set_background(key.view.background);
            engine.apply_appearance(key.view.appearance);
            engine.apply_state(&key.view.camera);
            self.applied.set(Some(key));
        }
        Some(engine)
    }

    pub fn fit(&self, pane: Pane, view: View) -> Option<CamState> {
        let engine = self.apply(Key { size: (pane.width, pane.height), view })?;
        self.applied.set(None);
        Some(engine.fit(&view.camera))
    }

    fn cache_texture(&self, pane: Pane, view: View) -> Option<()> {
        let key = Key { size: (pane.width, pane.height), view };
        if self.cached.get() == Some(key) {
            return Some(());
        }
        if !self.apply(key)?.render() || !self.window.activate() {
            return None;
        }
        // У HGLRC общий задний буфер окна. Текстуры принадлежат только
        // контексту совмещения; объекты и настройки VTK разделять не нужно.
        unsafe {
            if self.texture.get() == 0 {
                let mut texture = 0;
                glGenTextures(1, &mut texture);
                if texture == 0 {
                    return None;
                }
                self.texture.set(texture);
            }
            glBindTexture(GL_TEXTURE_2D, self.texture.get());
            if self.cached.get().is_some_and(|old| old.size == key.size) {
                glCopyTexSubImage2D(GL_TEXTURE_2D, 0, 0, 0, 0, 0, pane.width, pane.height);
            } else {
                glTexParameteri(GL_TEXTURE_2D, 0x2801, 0x2600); // GL_NEAREST
                glTexParameteri(GL_TEXTURE_2D, 0x2800, 0x2600);
                glCopyTexImage2D(GL_TEXTURE_2D, 0, 0x8058, 0, 0, pane.width, pane.height, 0);
            }
            if glGetError() != 0 {
                self.cached.set(None);
                return None;
            }
        }
        self.cached.set(Some(key));
        Some(())
    }
}

/// Ссылками можно собрать кандидата для первого кадра, не извлекая рабочую
/// версию из пары. При ошибке, отмене или проигранном запросе она остаётся жива.
pub struct Composition<'a, 'w> {
    pub layers: Pair<Option<&'a Layer<'w>>>,
    pub view: View,
    pub layout: Layout,
}

impl Composition<'_, '_> {
    pub fn pick(&self, x: i32, y: i32) -> Option<[f64; 3]> {
        let (side, local, bottom) = self.layout.hit(x, y)?;
        let pane = self.layout.pane(side);
        let engine = self.layers[side]?.apply(Key { size: (pane.width, pane.height), view: self.view })?;
        engine.pick_surface(local, bottom)
    }

    pub fn snapshot(&self, alpha: bool) -> Option<(Frame, Vec<u8>)> {
        let mut dest = Frame::rgba((self.layout.width, self.layout.height))?;
        for side in Side::BOTH {
            let pane = self.layout.pane(side);
            if pane.left < pane.right {
                let size = (pane.width, pane.height);
                let src = self.layers[side]?.apply(Key { size, view: self.view })?.capture(size, alpha)?;
                copy_pixels(&mut dest, pane, &src);
            }
        }
        let png = self.layers.0?.engine()?.encode_png(&dest)?;
        Some((dest, png))
    }

    /// Полноэкранный вид — прямой рендер. Для шторки и двух половин
    /// сохраняем исходные кадры и отсекаем нужные столбцы без растяжения.
    pub fn draw(&self, window: &GlWindow, guides: Guides) -> Option<()> {
        let layout = self.layout;
        let size = (layout.width, layout.height);
        Frame::len(size, 4)?;
        if let Display::Full(side) = layout.display {
            if !self.layers[side]?.apply(Key { size, view: self.view })?.render() {
                return None;
            }
            if guides.line.is_none() && guides.aim.is_none() {
                return Some(());
            }
        } else {
            // Подготавливаем оба кадра до рисования: F3D может использовать
            // задний буфер при получении второго изображения.
            for side in Side::BOTH {
                self.layers[side]?.cache_texture(layout.pane(side), self.view)?;
            }
        }
        if !window.activate() {
            return None;
        }
        begin(layout);
        if !matches!(layout.display, Display::Full(_)) {
            for side in Side::BOTH {
                let pane = layout.pane(side);
                if pane.right > pane.left {
                    blit(pane, self.layers[side]?.texture.get());
                }
            }
        }
        self.overlay(guides);
        (unsafe { glGetError() } == 0).then_some(())
    }

    pub fn draw_guides(&self, window: &GlWindow, guides: Guides) -> Option<()> {
        if guides.line.is_some() || guides.aim.is_some() {
            if !window.activate() {
                return None;
            }
            begin(self.layout);
            self.overlay(guides);
            if unsafe { glGetError() } != 0 {
                return None;
            }
        }
        Some(())
    }

    fn overlay(&self, guides: Guides) {
        let layout = self.layout;
        let h = layout.height;
        let scale = guides.scale.clamp(1., 4.);
        let color = guides.accent;
        if !matches!(layout.display, Display::Full(_)) {
            let x = f64::from(layout.split.clamp(0, layout.width - 1)) + 0.5;
            let line = [[x, 0.], [x, h as f64]];
            stroke(line, 2.0 * scale, [0.08; 3]);
            stroke(line, scale, if layout.display == Display::Wipe { color } else { [0.82; 3] });
        }
        if let Some(segment) = guides.line {
            for side in Side::BOTH {
                let pane = layout.pane(side);
                if !self.layers[side].is_some_and(|layer| layer.version == segment.version) || pane.left >= pane.right {
                    continue;
                }
                let first = pane.project(self.view.camera, segment.first);
                let last = segment.last.and_then(|p| pane.project(self.view.camera, p));
                unsafe {
                    glEnable(GL_SCISSOR_TEST);
                    glScissor(pane.left, 0, pane.right - pane.left, h);
                }
                if let (Some(a), Some(b)) = (first, last) {
                    stroke([a, b], 4.0 * scale, [0.; 3]);
                    stroke([a, b], 2.0 * scale, color);
                }
                for point in [first, last].into_iter().flatten() {
                    disc(point, 6. * scale, [0.; 3]);
                    disc(point, 5. * scale, [1.; 3]);
                    disc(point, 3. * scale, color);
                }
                unsafe { glDisable(GL_SCISSOR_TEST) };
            }
        }
        if let Some((x, y)) = guides.aim {
            let (x, y, r) = (x as f64 + 0.5, y as f64 + 0.5, f64::from(10. * scale));
            for (width, rgb) in [(3. * scale, [0.; 3]), (scale, [1.; 3])] {
                stroke([[x - r, y], [x + r, y]], width, rgb);
                stroke([[x, y - r], [x, y + r]], width, rgb);
            }
        }
    }
}

pub(crate) fn copy_pixels(dest: &mut Frame, pane: Pane, image: &Frame) {
    let stride = dest.size.0 as usize * 4;
    let channels = image.channels;
    let start = (pane.left - pane.origin) as usize * channels;
    let len = (pane.right - pane.left) as usize;
    for (row, output) in image.data.chunks_exact(pane.width as usize * channels).zip(dest.data.chunks_exact_mut(stride))
    {
        let src = &row[start..start + len * channels];
        let out = &mut output[pane.left as usize * 4..pane.right as usize * 4];
        if channels == 4 {
            out.copy_from_slice(src);
        } else {
            for (p, d) in src.as_chunks::<3>().0.iter().zip(out.as_chunks_mut::<4>().0) {
                d[..3].copy_from_slice(p);
            }
        }
    }
}

const GL_SCISSOR_TEST: u32 = 0x0C11;
const GL_TEXTURE_2D: u32 = 0x0DE1;

#[link(name = "opengl32")]
unsafe extern "system" {
    fn glViewport(x: i32, y: i32, width: i32, height: i32);
    fn glLoadIdentity();
    fn glOrtho(left: f64, right: f64, bottom: f64, top: f64, near: f64, far: f64);
    fn glGenTextures(n: i32, ids: *mut u32);
    fn glDeleteTextures(n: i32, ids: *const u32);
    fn glBindTexture(target: u32, id: u32);
    fn glTexParameteri(target: u32, name: u32, value: i32);
    fn glCopyTexImage2D(target: u32, level: i32, format: u32, x: i32, y: i32, w: i32, h: i32, border: i32);
    fn glCopyTexSubImage2D(target: u32, level: i32, dx: i32, dy: i32, x: i32, y: i32, w: i32, h: i32);
    fn glTexCoord2d(u: f64, v: f64);
    fn glEnable(cap: u32);
    fn glDisable(cap: u32);
    fn glScissor(x: i32, y: i32, width: i32, height: i32);
    fn glBegin(mode: u32);
    fn glEnd();
    fn glColor3fv(rgb: *const f32);
    fn glVertex2d(x: f64, y: f64);
    fn glLineWidth(width: f32);
    fn glGetError() -> u32;
}

fn begin(layout: Layout) {
    // Контекст совмещения принадлежит только нам; F3D работает в других HGLRC.
    unsafe {
        glViewport(0, 0, layout.width, layout.height);
        glLoadIdentity();
        glOrtho(0., layout.width as f64, layout.height as f64, 0., -1., 1.);
        glDisable(0x0BD0); // GL_DITHER
    }
}

fn blit(pane: Pane, texture: u32) {
    let u = |x| f64::from(x - pane.origin) / f64::from(pane.width);
    unsafe {
        glEnable(GL_TEXTURE_2D);
        glBindTexture(GL_TEXTURE_2D, texture);
        glColor3fv([1.; 3].as_ptr());
        glBegin(7); // GL_QUADS
        for (x, y) in [(pane.left, 0), (pane.left, 1), (pane.right, 1), (pane.right, 0)] {
            glTexCoord2d(u(x), f64::from(1 - y));
            glVertex2d(f64::from(x), f64::from(y * pane.height));
        }
        glEnd();
        glDisable(GL_TEXTURE_2D);
    }
}

fn stroke(line: [[f64; 2]; 2], width: f32, color: [f32; 3]) {
    unsafe {
        glLineWidth(width);
        glColor3fv(color.as_ptr());
        glBegin(1); // GL_LINES
        for [x, y] in line {
            glVertex2d(x, y);
        }
        glEnd();
    }
}

fn disc([x, y]: [f64; 2], radius: f32, color: [f32; 3]) {
    unsafe {
        glColor3fv(color.as_ptr());
        glBegin(6); // GL_TRIANGLE_FAN
        glVertex2d(x, y);
        for i in 0..=24 {
            let (s, c) = (std::f64::consts::TAU * f64::from(i) / 24.).sin_cos();
            glVertex2d(x + c * f64::from(radius), y + s * f64::from(radius));
        }
        glEnd();
    }
}

#[cfg(test)]
#[path = "render/tests.rs"]
mod tests;
