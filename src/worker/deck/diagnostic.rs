//! В «Осмотре» показана A. Для временного изменения прозрачности создаём
//! отдельный движок из её снимка. Возврат, выбор поверхности и отказ смены
//! вида всегда используют оставшийся в памяти обычный движок.

use super::*;
use crate::f3d::Frame;
use crate::render::Raster;
use faska::surface::{Error, Info, Mode, Settings};
use std::cell::RefCell;

enum Content<'w> {
    Mesh { data: RefCell<Box<SurfaceData>>, raster: Raster<'w> },
    Opacity { layer: Box<Layer<'w>>, selected: RefCell<Arc<[usize]>>, gltf: bool },
}

pub(super) struct Diagnostic<'w> {
    settings: Settings,
    content: Content<'w>,
}

impl<'w> Diagnostic<'w> {
    fn new(deck: &Deck<'w>, mut request: SurfaceRequest) -> Result<Self, Error> {
        let mut settings = request.settings;
        let content = if settings.mode == Mode::Opacity {
            let model = deck.models.0.as_ref().ok_or(Error::Geometry)?;
            let source = &model.scene.source;
            let path = source.path();
            if path == model.scene.path {
                return Err(Error::Unsupported);
            }
            let mut layer = Box::new(Layer::new(deck.window).map_err(|_| Error::Render)?);
            let pane = deck.composition().layout.pane(Side::A);
            layer
                .load(path, model.scene.version, deck.view.appearance, pane, deck.view.camera.orthographic)
                .ok_or(Error::Render)?;
            let gltf =
                path.extension().is_some_and(|e| e.eq_ignore_ascii_case("glb") || e.eq_ignore_ascii_case("gltf"));
            Content::Opacity { layer, selected: RefCell::default(), gltf }
        } else {
            let mut data = request.prepared.take().ok_or(Error::Geometry)?;
            if settings.mode.uv() && settings.set.is_none() {
                settings.set = data.geometry.info.uv_sets().next();
            }
            let raster = Raster::new(deck.window, settings.mode, &data.maps).ok_or(Error::Render)?;
            data.maps = Default::default();
            Content::Mesh { data: RefCell::new(data), raster }
        };
        Ok(Self { settings, content })
    }

    fn render(
        &self,
        deck: &Deck,
        player: &Player,
        capture: Option<bool>,
        guides: Guides,
    ) -> Result<Option<Frame>, Error> {
        let settings = self.settings;
        let track = &player.tracks.0;
        let time = player.time(Side::A);
        match &self.content {
            Content::Mesh { data, raster } => {
                let mut data = data.borrow_mut();
                if settings.mode != Mode::Flat && (data.time != time || data.indices != track.selected) {
                    let next = data.source.build(settings, &track.selected, time, &|| false)?;
                    data.geometry = next;
                    data.time = time;
                    data.indices = track.selected.clone();
                }
                raster
                    .draw(&data.geometry, settings, deck.view, deck.size, capture.unwrap_or(false))
                    .ok_or(Error::Render)?;
                if capture.is_some() {
                    return raster.read(deck.size).map(Some).ok_or(Error::Render);
                }
                if settings.mode == Mode::Flat {
                    return Ok(None);
                }
            }
            Content::Opacity { layer, selected, gltf } => {
                let engine = layer.engine().ok_or(Error::Render)?;
                if !track.selected.is_empty() {
                    if *selected.borrow() != track.selected {
                        engine.select(track.clone(), &track.selected, *gltf).ok_or(Error::Pose)?;
                        *selected.borrow_mut() = track.selected.clone();
                    }
                    engine.pose(time);
                }
                engine.set_size(deck.size.0, deck.size.1);
                engine.set_background(deck.view.background);
                engine.apply_appearance(deck.view.appearance);
                engine.apply_state(&deck.view.camera);
                engine.set_opacity(settings.opacity);
                if let Some(alpha) = capture {
                    let image = engine.capture(deck.size, alpha).ok_or(Error::Render)?;
                    if image.channels == 4 {
                        return Ok(Some(image));
                    }
                    // С обычным фоном F3D возвращает RGB, а PNG и DIB снимка
                    // используют единый кадр RGBA, как при обычном просмотре.
                    let mut rgba = Frame::rgba(deck.size).ok_or(Error::Limit)?;
                    crate::render::copy_pixels(&mut rgba, deck.composition().layout.pane(Side::A), &image);
                    return Ok(Some(rgba));
                }
                if !engine.render() {
                    return Err(Error::Render);
                }
            }
        }
        deck.composition().draw_guides(deck.window, guides).ok_or(Error::Render)?;
        Ok(None)
    }
}

impl Deck<'_> {
    pub(super) fn surface(&self) -> Settings {
        self.diagnostic.as_ref().map(|d| d.settings).unwrap_or_default()
    }

    pub fn clear_surface(&mut self) -> bool {
        self.diagnostic.take().is_some()
    }

    pub fn draw_with(&self, player: &Player, guides: Guides) -> Option<()> {
        if let Some(diagnostic) = &self.diagnostic {
            diagnostic.render(self, player, None, guides).ok()?;
            Some(())
        } else {
            self.composition().draw(self.window, guides)
        }
    }

    pub(super) fn snapshot(&self, alpha: bool) -> Option<(Frame, Vec<u8>)> {
        if let Some(overlay) = &self.highlight {
            let frame = overlay.snapshot(self, alpha)?;
            let png = self.models[overlay.request.stamp.ticket.side].as_ref()?.layer.engine()?.encode_png(&frame)?;
            return Some((frame, png));
        }
        let Some(diagnostic) = &self.diagnostic else { return self.composition().snapshot(alpha) };
        let frame = diagnostic.render(self, &self.motion.player, Some(alpha), self.guides).ok()??;
        let png = self.models.0.as_ref()?.layer.engine()?.encode_png(&frame)?;
        Some((frame, png))
    }

    pub fn switch_surface(&mut self, request: SurfaceRequest, gate: &Latest, trace: &mut Trace) -> bool {
        let (id, version, settings) = (request.id, request.version, request.settings);
        let seq = gate.current();
        if self.stamp().versions.0 != Some(version) || self.comparison.is_some() || seq == STOP {
            return false;
        }
        let old = self.surface();
        let reuse = old.mode == settings.mode && old.set == settings.set && settings.mode != Mode::Model;
        let prepare = || {
            if reuse || settings.mode == Mode::Model { Ok(None) } else { Diagnostic::new(self, request).map(Some) }
        };
        let mut replacement = match prepare() {
            Ok(d) => d,
            Err(error) => {
                let _ = self.tx.send(Evt::Surface { id, version, settings: old, result: Err(error) });
                return false;
            }
        };
        if reuse {
            if let Some(d) = &mut self.diagnostic {
                d.settings = settings;
            }
        } else {
            std::mem::swap(&mut replacement, &mut self.diagnostic);
        }
        let result = if let Some(d) = &self.diagnostic {
            d.render(self, &self.motion.player, None, self.guides).map(|_| match &d.content {
                Content::Mesh { data, .. } => data.borrow().geometry.info,
                Content::Opacity { .. } => Info::default(),
            })
        } else {
            self.composition().draw(self.window, self.guides).map(|_| Info::default()).ok_or(Error::Render)
        }
        .and_then(|info| {
            if gate.current() != seq {
                Err(Error::Cancelled)
            } else if self.window.present() {
                Ok(info)
            } else {
                Err(Error::Render)
            }
        });
        if result.is_err() {
            if reuse {
                if let Some(d) = &mut self.diagnostic {
                    d.settings = old;
                }
            } else {
                self.diagnostic = replacement;
            }
        } else {
            trace.frame(seq, self.size, self.view.camera);
        }
        let settings = self.surface();
        trace.log("surface", seq, format_args!("{settings:?} result={result:?}"));
        let _ = self.tx.send(Evt::Surface { id, version, settings, result });
        result.is_ok()
    }
}
