//! Контекст диагностики рисует только в задний буфер окна. Данные и состояние
//! исходных движков не меняются. Все текстуры принадлежат этому HGLRC.

use super::*;
use faska::surface::{Geometry, Images, Mode, Plane, Settings, Vertex};
use std::collections::HashMap;
use std::ffi::c_void;
mod highlight;

const DEPTH: u32 = 0x0B71;
const BLEND: u32 = 0x0BE2;
const TEST: u32 = 0x0BC0;
const FLOAT: u32 = 0x1406;
const BYTE: u32 = 0x1401;
const RGBA: u32 = 0x1908;
const ALPHA: u32 = 0x1906;
const COLOR_ARRAY: u32 = 0x8076;
const TEX_ARRAY: u32 = 0x8078;
const TRIANGLES: u32 = 4;
const STRIDE: i32 = std::mem::size_of::<Vertex>() as i32;

#[link(name = "opengl32")]
unsafe extern "system" {
    fn glClearColor(r: f32, g: f32, b: f32, a: f32);
    fn glClear(bits: u32);
    fn glMatrixMode(matrix: u32);
    fn glLoadMatrixd(matrix: *const f64);
    fn glFrustum(l: f64, r: f64, b: f64, t: f64, n: f64, f: f64);
    fn glDepthFunc(func: u32);
    fn glBlendFunc(src: u32, dst: u32);
    fn glAlphaFunc(func: u32, cutoff: f32);
    fn glColorMask(red: u8, green: u8, blue: u8, alpha: u8);
    fn glPixelStorei(p: u32, value: i32);
    fn glTexImage2D(
        target: u32,
        level: i32,
        inner: i32,
        w: i32,
        h: i32,
        border: i32,
        format: u32,
        kind: u32,
        pixels: *const c_void,
    );
    fn glEnableClientState(cap: u32);
    fn glDisableClientState(cap: u32);
    fn glVertexPointer(n: i32, kind: u32, stride: i32, ptr: *const c_void);
    fn glColorPointer(n: i32, kind: u32, stride: i32, ptr: *const c_void);
    fn glTexCoordPointer(n: i32, kind: u32, stride: i32, ptr: *const c_void);
    fn glDrawArrays(mode: u32, first: i32, count: i32);
    fn glPolygonMode(face: u32, mode: u32);
    fn glVertex3fv(ptr: *const f32);
    fn glVertex3d(x: f64, y: f64, z: f64);
    fn glPointSize(size: f32);
    fn glReadPixels(x: i32, y: i32, w: i32, h: i32, format: u32, kind: u32, ptr: *mut c_void);
}

pub struct Raster<'w> {
    context: GlContext<'w>,
    checker: u32,
    images: HashMap<Plane, u32>,
}

fn texture(size: (u32, u32), pixels: &[u8], format: u32, wrap: [u32; 2], nearest: bool) -> Option<u32> {
    let (w, h) = size;
    let bytes = (w as usize).checked_mul(h as usize)?.checked_mul(if format == ALPHA { 1 } else { 4 })?;
    if w == 0 || h == 0 || w > 16384 || h > 16384 || bytes != pixels.len() {
        return None;
    }
    let mut id = 0;
    unsafe {
        glGenTextures(1, &mut id);
        if id == 0 {
            return None;
        }
        glBindTexture(GL_TEXTURE_2D, id);
        glPixelStorei(0x0CF5, 1); // GL_UNPACK_ALIGNMENT
        for param in [0x2800, 0x2801] {
            glTexParameteri(GL_TEXTURE_2D, param, if nearest { 0x2600 } else { 0x2601 });
        }
        for (param, value) in [0x2802, 0x2803].into_iter().zip(wrap) {
            glTexParameteri(GL_TEXTURE_2D, param, if value == 0 { 0x2901 } else { value as i32 });
        }
        glTexImage2D(GL_TEXTURE_2D, 0, format as i32, w as i32, h as i32, 0, format, BYTE, pixels.as_ptr().cast());
        (glGetError() == 0).then_some(id)
    }
}

fn checker() -> Vec<u8> {
    let mut pixels = Vec::with_capacity(256 * 256 * 4);
    for y in 0..256 {
        for x in 0..256 {
            let rgb = if !(2..=253).contains(&x) {
                [238, 121, 61]
            } else if !(2..=253).contains(&y) {
                [45, 169, 221]
            } else if x % 32 == 0 || y % 32 == 0 {
                [96, 127, 146]
            } else if (x / 32 + y / 32) % 2 == 0 {
                [232, 236, 240]
            } else {
                [48, 65, 84]
            };
            pixels.extend(rgb);
            pixels.push(255);
        }
    }
    pixels
}

impl<'w> Raster<'w> {
    pub fn new(window: &'w GlWindow, mode: Mode, maps: &Images) -> Option<Self> {
        let context = window.context().ok()?;
        let checker = if mode == Mode::Checker { texture((256, 256), &checker(), RGBA, [0; 2], false)? } else { 0 };
        let mut images = HashMap::new();
        for (&plane, image) in maps {
            let id = texture((image.width, image.height), &image.plane, ALPHA, image.wrap, image.nearest)?;
            images.insert(plane, id);
        }
        Some(Self { context, checker, images })
    }

    pub fn draw(
        &self,
        geo: &Geometry,
        settings: Settings,
        view: View,
        size: (i32, i32),
        transparent: bool,
    ) -> Option<()> {
        Frame::len(size, 4)?;
        if !self.context.activate() {
            return None;
        }
        let bg = view.background.map(|v| v as f32);
        let v = geo.vertices.first()?;
        unsafe {
            glViewport(0, 0, size.0, size.1);
            glDisable(0x0BD0); // GL_DITHER
            glClearColor(bg[0], bg[1], bg[2], if transparent { 0. } else { 1. });
            glClear(0x4100);
            glEnableClientState(0x8074);
            glVertexPointer(3, FLOAT, STRIDE, v.xyz.as_ptr().cast());
            glColorPointer(4, FLOAT, STRIDE, v.color.as_ptr().cast());
            glTexCoordPointer(2, FLOAT, STRIDE, v.uv.as_ptr().cast());
            glMatrixMode(0x1701);
            glLoadIdentity();
        }
        if settings.mode == Mode::Flat {
            flat(geo, settings, size, bg);
        } else {
            project(view.camera, size);
            match settings.mode {
                Mode::Normals => normals(geo, view.camera),
                Mode::Checker => self.checkerboard(geo),
                Mode::Alpha => self.alpha(geo, v)?,
                _ => return None,
            }
        }
        unsafe {
            glDisableClientState(0x8074);
            glDisableClientState(COLOR_ARRAY);
            glDisableClientState(TEX_ARRAY);
            glDisable(GL_TEXTURE_2D);
            glDisable(DEPTH);
            (glGetError() == 0).then_some(())
        }
    }

    /// Читаем до SwapBuffers, только в момент запроса снимка.
    pub fn read(&self, size: (i32, i32)) -> Option<Frame> {
        let mut frame = Frame::rgba(size)?;
        if !self.context.activate() {
            return None;
        }
        unsafe {
            glReadPixels(0, 0, size.0, size.1, RGBA, BYTE, frame.data.as_mut_ptr().cast());
            (glGetError() == 0).then_some(frame)
        }
    }

    fn checkerboard(&self, geo: &Geometry) {
        unsafe {
            glBindTexture(GL_TEXTURE_2D, self.checker);
            glEnableClientState(TEX_ARRAY);
            for batch in &geo.batches {
                if batch.paint.no_uv {
                    glDisable(GL_TEXTURE_2D);
                    glColor3fv([0.52, 0.32, 0.48].as_ptr());
                } else {
                    glEnable(GL_TEXTURE_2D);
                    glColor3fv([1.; 3].as_ptr());
                }
                glDrawArrays(TRIANGLES, batch.first as i32, batch.count as i32);
            }
        }
    }

    /// Сначала чёрная непрозрачная поверхность заполняет глубину. На ней
    /// рисуем либо значение альфы серым, либо белый пиксель при прохождении
    /// порога. Альфа самого снимка остаётся 1 даже для чёрных областей.
    fn alpha(&self, geo: &Geometry, v: &Vertex) -> Option<()> {
        unsafe {
            glColor3fv([0.; 3].as_ptr());
            glDrawArrays(TRIANGLES, 0, geo.vertices.len() as i32);
            glDepthFunc(0x0202); // GL_EQUAL
            glColorMask(1, 1, 1, 0);
            glEnableClientState(COLOR_ARRAY);
            glEnableClientState(TEX_ARRAY);
            for batch in &geo.batches {
                let paint = batch.paint;
                if let Some(key) = paint.planes[0] {
                    glEnable(GL_TEXTURE_2D);
                    glBindTexture(GL_TEXTURE_2D, *self.images.get(&key)?);
                } else {
                    glDisable(GL_TEXTURE_2D);
                }
                if let Some(threshold) = paint.mask {
                    glEnable(TEST);
                    glAlphaFunc(0x0206, threshold); // GL_GEQUAL
                } else {
                    glEnable(BLEND);
                    glBlendFunc(0x0302, 0); // GL_SRC_ALPHA, GL_ZERO
                }
                glDrawArrays(TRIANGLES, batch.first as i32, batch.count as i32);
                glDisable(TEST);
                glDisable(BLEND);
                if let Some(key) = paint.planes[1] {
                    // У OBJ/FBX отдельная карта непрозрачности умножает базовую альфу.
                    glEnable(GL_TEXTURE_2D);
                    glBindTexture(GL_TEXTURE_2D, *self.images.get(&key)?);
                    glTexCoordPointer(2, FLOAT, STRIDE, v.extra.as_ptr().cast());
                    glDisableClientState(COLOR_ARRAY);
                    glColor3fv([1.; 3].as_ptr());
                    glEnable(BLEND);
                    glBlendFunc(0, 0x0302); // GL_ZERO, GL_SRC_ALPHA
                    glDrawArrays(TRIANGLES, batch.first as i32, batch.count as i32);
                    glDisable(BLEND);
                    glEnableClientState(COLOR_ARRAY);
                    glTexCoordPointer(2, FLOAT, STRIDE, v.uv.as_ptr().cast());
                }
            }
            glColorMask(1, 1, 1, 1);
        }
        Some(())
    }
}

fn project(c: CamState, (w, h): (i32, i32)) {
    let aspect = f64::from(w) / f64::from(h);
    let distance = c.distance().max(1e-12);
    let near = distance * 0.0001;
    let far = distance * 10000.;
    let [x, y, z] = [c.right(), c.true_up(), c.forward().map(|v| -v)];
    let translation = |axis: [f64; 3]| -axis.iter().zip(c.position).map(|(v, p)| v * p).sum::<f64>();
    let matrix = [
        x[0],
        y[0],
        z[0],
        0.,
        x[1],
        y[1],
        z[1],
        0.,
        x[2],
        y[2],
        z[2],
        0.,
        translation(x),
        translation(y),
        translation(z),
        1.,
    ];
    unsafe {
        if c.orthographic {
            let b = c.half_height();
            glOrtho(-b * aspect, b * aspect, -b, b, -far, far);
        } else {
            let b = near * (c.angle.to_radians() * 0.5).tan();
            glFrustum(-b * aspect, b * aspect, -b, b, near, far);
        }
        glMatrixMode(0x1700);
        glLoadMatrixd(matrix.as_ptr());
        glEnable(DEPTH);
        glDepthFunc(0x0203); // GL_LEQUAL
    }
}

fn normals(geo: &Geometry, c: CamState) {
    let step = geo.vertices.len().div_ceil(20_000);
    let length = c.half_height() * 0.095;
    unsafe {
        glEnableClientState(COLOR_ARRAY);
        glDrawArrays(TRIANGLES, 0, geo.vertices.len() as i32);
        glDisableClientState(COLOR_ARRAY);
        glLineWidth(1.5);
        glPointSize(4.);
        for kind in [1, 0] {
            glBegin(kind);
            for v in geo.vertices.iter().step_by(step) {
                if v.extra[0] == 0. {
                    continue;
                }
                let color = if v.extra[0] > 0. { [0.1, 0.95, 0.85] } else { [1., 0.65, 0.16] };
                glColor3fv(color.as_ptr());
                if kind == 1 {
                    glVertex3fv(v.xyz.as_ptr());
                }
                let tip = |i: usize| f64::from(v.xyz[i]) + length * (2. * f64::from(v.color[i]) - 1.);
                glVertex3d(tip(0), tip(1), tip(2));
            }
            glEnd();
        }
    }
}

fn flat(geo: &Geometry, s: Settings, (w, h): (i32, i32), bg: [f32; 3]) {
    let [lo, hi] = geo.bounds;
    let [w, h] = [f64::from(w), f64::from(h)];
    let px = (w / (hi[0] - lo[0])).min(h / (hi[1] - lo[1])) * 0.86 * s.flat.zoom;
    let center = |i: usize| (lo[i] + hi[i]) * 0.5 - s.flat.offset[i] * w.min(h) / px;
    let (x, y) = (center(0), center(1));
    let (a, b) = (w / (2. * px), h / (2. * px));
    uv_grid(x, y, a, b, bg);
    unsafe {
        glDrawArrays(TRIANGLES, 0, geo.vertices.len() as i32);
        glPolygonMode(0x0408, 0x1B02);
    }
}

fn uv_grid(x: f64, y: f64, a: f64, b: f64, bg: [f32; 3]) {
    let dark = bg[0] + bg[1] + bg[2] < 1.5;
    unsafe {
        glOrtho(x - a, x + a, y - b, y + b, -1., 1.);
        glMatrixMode(0x1700);
        glLoadIdentity();
        glDisable(DEPTH);
        glLineWidth(1.);
        glColor3fv(if dark { [0.24, 0.29, 0.34] } else { [0.75, 0.79, 0.83] }.as_ptr());
        glBegin(1);
        for i in 1..8 {
            let f = f64::from(i) / 8.;
            glVertex2d(0., f);
            glVertex2d(1., f);
            glVertex2d(f, 0.);
            glVertex2d(f, 1.);
        }
        glEnd();
        glColor3fv(if dark { [0.86, 0.56, 0.2] } else { [0.67, 0.32, 0.07] }.as_ptr());
        glLineWidth(4.);
        glBegin(2);
        for (u, v) in [(0., 0.), (1., 0.), (1., 1.), (0., 1.)] {
            glVertex2d(u, v);
        }
        glEnd();
        glLineWidth(1.5);
        glColor3fv(if dark { [0.38, 0.81, 1.] } else { [0.01, 0.26, 0.64] }.as_ptr());
        glPolygonMode(0x0408, 0x1B01);
    }
}
