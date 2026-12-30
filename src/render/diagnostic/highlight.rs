//! Контур проверяется по буферу глубины этой же позы. Скрытые участки
//! рисуются штрихами, у совпавшей пары видны обе полосы.
use super::*;
use faska::surface::highlight::{Focus, Highlight, Triangle, Vertex as Neutral};

const OFFSET_FILL: u32 = 0x8037;
const STIPPLE: u32 = 0x0B24;
const LEQUAL: u32 = 0x0203;
const GREATER: u32 = 0x0204;
const INK: [f32; 3] = [0.05, 0.08, 0.12];
const PRIMARY: [f32; 3] = [1., 0.76, 0.12];
const COMPANION: [f32; 3] = [0.14, 0.9, 1.];

#[link(name = "opengl32")]
unsafe extern "system" {
    fn glPolygonOffset(factor: f32, units: f32);
    fn glDepthMask(enabled: u8);
    fn glLineStipple(factor: i32, pattern: u16);
}

impl Raster<'_> {
    pub fn highlight(
        &self,
        data: &Highlight,
        focus: Focus,
        size: (i32, i32),
        background: [f64; 3],
        transparent: bool,
        dpi: f32,
    ) -> Option<()> {
        Frame::len(size, 4)?;
        let mark = data.mark(focus.choice).ok()?;
        if !self.context.activate() {
            return None;
        }
        let bg = background.map(|v| v as f32);
        let (w, h) = (f64::from(size.0), f64::from(size.1));
        let flat = focus.choice.uv;
        let (center, half) = mark.uv_frame(focus.atlas);
        let [x, y] = center;
        let pixel = 2. * half / w.min(h);
        let project_to_screen = |[a, b, c]: [f64; 3]| {
            if flat {
                Some([(a - x) / pixel, (b - y) / pixel])
            } else {
                focus.camera.project([a, b, c], w / h).map(|(u, v)| [u * w, v * h])
            }
        };
        unsafe {
            glViewport(0, 0, size.0, size.1);
            glDisable(0x0BD0);
            glClearColor(bg[0], bg[1], bg[2], if transparent { 0. } else { 1. });
            glClear(0x4100);
            glMatrixMode(0x1701);
            glLoadIdentity();
            glEnableClientState(0x8074);
            if flat {
                uv_grid(x, y, w * pixel / 2., h * pixel / 2., bg);
                glVertexPointer(2, FLOAT, 0, data.uv.as_ptr().cast());
                glDrawArrays(TRIANGLES, 0, data.uv.len() as i32);
                glPolygonMode(0x0408, 0x1B02);
            } else {
                project(focus.camera, size);
                let first = data.vertices.first()?;
                let stride = size_of::<Neutral>() as i32;
                glVertexPointer(3, FLOAT, stride, first.xyz.as_ptr().cast());
                glColorPointer(4, BYTE, stride, first.color.as_ptr().cast());
                glEnableClientState(COLOR_ARRAY);
                glEnable(OFFSET_FILL);
                glPolygonOffset(1., 2.);
                glDrawArrays(TRIANGLES, 0, data.vertices.len() as i32);
                glDisable(OFFSET_FILL);
                glDisableClientState(COLOR_ARRAY);
            }
            glDisableClientState(0x8074);
            glDepthMask(0);
        }
        let scale = dpi.clamp(1., 4.);
        if let Some(triangle) = mark.companion {
            outline(triangle, &project_to_screen, flat, COMPANION, 9., scale);
        }
        outline(mark.primary, &project_to_screen, flat, PRIMARY, 3., scale);
        unsafe {
            glDepthMask(1);
            glDisable(DEPTH);
            glDepthFunc(LEQUAL);
            (glGetError() == 0).then_some(())
        }
    }
}

/// При вырождении проекции берём крайние вершины. На точке оставляем
/// различимую метку даже у треугольника, смотрящего точно в камеру ребром.
fn shape(triangle: Triangle, screen: &impl Fn([f64; 3]) -> Option<[f64; 2]>) -> (u32, Triangle) {
    let [Some(a), Some(b), Some(c)] = triangle.map(screen) else { return (2, triangle) };
    let mut longest = 0.;
    let mut ends = (0, 1);
    let projected = [a, b, c];
    for (i, j) in [(0, 1), (1, 2), (2, 0)] {
        let len = (projected[i][0] - projected[j][0]).hypot(projected[i][1] - projected[j][1]);
        if len > longest {
            longest = len;
            ends = (i, j);
        }
    }
    let area = ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])).abs();
    if longest < 1.5 {
        (0, triangle)
    } else if area < longest {
        (1, [triangle[ends.0], triangle[ends.1], triangle[ends.1]])
    } else {
        (2, triangle)
    }
}

fn outline(
    triangle: Triangle,
    project: &impl Fn([f64; 3]) -> Option<[f64; 2]>,
    flat: bool,
    color: [f32; 3],
    width: f32,
    scale: f32,
) {
    let (kind, points) = shape(triangle, project);
    for hidden in [true, false] {
        if hidden && flat {
            continue;
        }
        unsafe {
            if hidden {
                glDepthFunc(GREATER);
                glEnable(STIPPLE);
                glLineStipple((2. * scale).round() as i32, 0x0f0f);
            } else {
                glDisable(STIPPLE);
                glDepthFunc(LEQUAL);
            }
            for (ink, width) in [(INK, width + 3.), (color, width)] {
                glColor3fv(ink.as_ptr());
                glLineWidth(width * scale);
                glPointSize((width + if kind == 0 { 7. } else { 3. }) * scale);
                glBegin(kind);
                for &[x, y, z] in &points[..kind as usize + 1] {
                    glVertex3d(x, y, z);
                }
                glEnd();
                if kind == 1 {
                    glBegin(0);
                    for &[x, y, z] in &points[..2] {
                        glVertex3d(x, y, z);
                    }
                    glEnd();
                }
            }
        }
    }
}
