//! Воспроизводимый замер рендера без интерфейса. Метка кадра — возврат
//! SwapBuffers скрытого окна, а не момент физического обновления экрана.

use crate::camera::CamState;
use crate::f3d::{Api, Engine};
use crate::wgl::GlWindow;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn frame(engine: &Engine, window: &GlWindow) -> Result<Instant, &'static str> {
    if !engine.render() || !window.present() {
        return Err("render or SwapBuffers failed");
    }
    Ok(Instant::now())
}

fn open(engine: &Engine, window: &GlWindow, path: &Path) -> Result<(CamState, f64), &'static str> {
    let start = Instant::now();
    engine.clear_scene();
    if !engine.add_file(path) {
        return Err("load failed");
    }
    let state = engine.home(false);
    let shown = frame(engine, window)?;
    Ok((state, (shown - start).as_secs_f64() * 1000.0))
}

fn p95(samples: &mut [f64]) -> f64 {
    samples.sort_unstable_by(f64::total_cmp);
    samples[(samples.len() * 95).div_ceil(100) - 1]
}

fn measure(engine: &Engine, window: &GlWindow, path: &Path) -> Result<(), &'static str> {
    let (_, first) = open(engine, window, path)?;
    let mut repeats = [0.0; 5];
    for sample in &mut repeats {
        *sample = open(engine, window, path)?.1;
    }
    let base = engine.get_state();
    println!("file=\"{}\" first_frame_ms={first:.3} repeats_ms={repeats:.3?}", path.display());
    repeats.sort_unstable_by(f64::total_cmp);
    println!("median_frame_ms={:.3}", repeats[2]);
    for run in 1..=3 {
        engine.apply_state(&base);
        let start = frame(engine, window)?;
        let mut previous = start;
        let mut samples = Vec::new();
        while previous.duration_since(start) < Duration::from_secs(10) {
            window.pump();
            // Один оборот за 10 секунд независимо от производительности видеокарты.
            let phase = start.elapsed().as_secs_f64() * std::f64::consts::TAU / 10.0;
            let mut state = base;
            state.orbit(100.0 * phase, 30.0 * phase.sin());
            engine.apply_state(&state);
            let now = frame(engine, window)?;
            samples.push((now - previous).as_secs_f64() * 1000.0);
            previous = now;
        }
        println!(
            "rotation={run} frames={} seconds={:.3} p95_ms={:.3}",
            samples.len(),
            (previous - start).as_secs_f64(),
            p95(&mut samples)
        );
    }
    Ok(())
}

fn run_files(files: &[PathBuf], w: i32, h: i32) -> Result<i32, String> {
    let window = GlWindow::new(0, w, h, None)?;
    let engine = Engine::create_external_wgl(Api::load()?).ok_or("F3D engine initialization failed")?;
    engine.set_size(w, h);
    engine.set_light_intensity(1.25);
    println!("f3d={} viewport={w}x{h} hidden=1 {}", engine.version(), window.driver());
    let mut status = 0;
    for path in files {
        if let Err(error) = measure(&engine, &window, path) {
            eprintln!("file=\"{}\" error=\"{error}\"", path.display());
            status = 1;
        }
    }
    Ok(status)
}

pub fn run(files: &[PathBuf], w: i32, h: i32) -> i32 {
    let rc = run_files(files, w, h).unwrap_or_else(|error| {
        eprintln!("bench: {error}");
        2
    });
    let _ = std::io::stdout().flush();
    rc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentile_uses_nearest_rank() {
        let mut samples: Vec<f64> = (1..=100).rev().map(f64::from).collect();
        assert_eq!(p95(&mut samples), 95.0);
        assert_eq!(p95(&mut [1.5]), 1.5);
    }

    #[test]
    #[ignore = "Requires a Windows desktop with WGL and F3D 3.5"]
    fn wgl_surface_zoom_and_history() {
        let _guard = crate::f3d::f3d_lock();
        let dir = std::env::temp_dir().join(format!("f3d-ui-depth-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let fixture = dir.join("перекрытие.obj");
        // Два непрозрачных прямоугольника на разной глубине.
        std::fs::write(
            &fixture,
            "v -2 -1 0.8\nv 2 -1 0.8\nv 2 1 0.8\nv -2 1 0.8\n\
            v 0.6 -0.4 1.45\nv 1.8 -0.4 1.45\nv 1.8 0.7 1.45\nv 0.6 0.7 1.45\n\
            f 1 2 3 4\nf 5 6 7 8\n",
        )
        .unwrap();
        let window = GlWindow::new(0, 1920, 1200, None).unwrap();
        let engine = Engine::create_external_wgl(Api::load().unwrap()).unwrap();
        assert!(engine.supports(&fixture));
        assert!(engine.add_file(&fixture));
        for dpi in [96, 120, 144, 192] {
            let (w, h) = (960 * dpi / 96, 600 * dpi / 96);
            engine.set_size(w, h);
            for ortho in [false, true] {
                let home = engine.home(ortho);
                engine.apply_state(&home);
                frame(&engine, &window).unwrap();
                assert_eq!(engine.pick_surface(3, 3), None);
                for point in [[-0.5, 0.2, 0.8], [1.65, 0.3, 1.45]] {
                    let [x, y, _] = engine.display_from_world(point);
                    let (x, y) = (x.round() as i32, y.round() as i32);
                    let surface = engine.pick_surface(x, y).expect("opaque surface");
                    assert!((surface[2] - point[2]).abs() < 0.04, "dpi={dpi} ortho={ortho} hit={surface:?}");
                    let error = |world| {
                        let [px, py, _] = engine.display_from_world(world);
                        (px - x as f64).hypot(py - y as f64)
                    };
                    assert!(error(surface) < 0.01);
                    let mut zoomed = home;
                    zoomed.zoom_at_point(surface, 1.12_f64.powi(4));
                    engine.apply_state(&zoomed);
                    frame(&engine, &window).unwrap();
                    let drift = error(point);
                    println!("dpi={dpi} ortho={ortho} z={:.4} error_px={drift:.4}", surface[2]);
                    assert!(drift <= 2.0);
                    engine.apply_state(&home);
                    frame(&engine, &window).unwrap();
                    assert!(error(point) < 0.8);
                }
            }
        }
        drop(engine);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
