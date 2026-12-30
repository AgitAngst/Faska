//! Смена содержимого на границе кадра. Кандидат с собственным движком
//! не трогает показанную сцену, даже если чтение F3D оборвалось.

use super::*;
use std::rc::Rc;

mod diagnostic;
mod highlight;
mod playback;
use diagnostic::Diagnostic;

struct Model<'w> {
    layer: Layer<'w>,
    // Файлы живут до освобождения движка.
    scene: Scene,
}

type Models<'w> = Pair<Option<Rc<Model<'w>>>>;

#[cfg(test)]
mod tests;

pub(super) struct Deck<'w> {
    window: &'w GlWindow,
    tx: &'w Sender<Evt>,
    models: Models<'w>,
    first: Option<Layer<'w>>,
    pub size: (i32, i32),
    pub comparison: Option<Comparison>,
    pub view: View,
    pub guides: Guides,
    pub motion: Motion,
    diagnostic: Option<Diagnostic<'w>>,
    highlight: Option<highlight::Overlay<'w>>,
}

impl Drop for Deck<'_> {
    fn drop(&mut self) {
        let _guard = f3d_lock();
        self.models = Pair::default();
        self.diagnostic = None;
        self.highlight = None;
        self.first = None;
    }
}

impl<'w> Deck<'w> {
    pub fn new(window: &'w GlWindow, tx: &'w Sender<Evt>) -> Result<Self, String> {
        let _guard = f3d_lock();
        let layer = Layer::new(window)?;
        let engine = layer.engine().ok_or("WGL context is unavailable")?;
        let _ = tx.send(Evt::Version(engine.version()));
        let _ = tx.send(Evt::Readers(engine.reader_extensions()));
        Ok(Self {
            window,
            tx,
            models: Pair::default(),
            first: Some(layer),
            size: (0, 0),
            comparison: None,
            view: View {
                camera: CamState::new([0., 0., 1.], [0.; 3], [0., 1., 0.], 30.),
                appearance: Appearance::default(),
                background: [0.1; 3],
            },
            guides: Guides::default(),
            motion: Motion::default(),
            diagnostic: None,
            highlight: None,
        })
    }

    pub fn has_model(&self) -> bool {
        self.models.0.is_some()
    }

    pub fn swap(&mut self) {
        if self.models.1.is_some() {
            self.models.swap();
            self.motion.player.swap();
            self.report_motion();
        }
    }

    fn layout(&self, paired: bool) -> Layout {
        self.comparison.unwrap_or_default().layout(self.size, paired && self.comparison.is_some())
    }

    fn compose<'a>(&self, models: &'a Models<'w>, view: View) -> Composition<'a, 'w> {
        Composition {
            view,
            layout: self.layout(models.1.is_some()),
            layers: Pair(models.0.as_ref().map(|m| &m.layer), models.1.as_ref().map(|m| &m.layer)),
        }
    }

    pub fn composition(&self) -> Composition<'_, 'w> {
        self.compose(&self.models, self.view)
    }

    pub fn stamp(&self) -> Stamp {
        let version = |s: Side| self.models[s].as_ref().map(|m| m.scene.version);
        Stamp {
            layout: self.layout(self.models.1.is_some()),
            view: self.view,
            versions: Pair(version(Side::A), version(Side::B)),
            pose: (!self.motion.player.playing).then_some(self.motion.pose),
            surface: self.surface(),
            highlight: self.highlight.as_ref().map(|h| h.request.stamp),
        }
    }

    /// Пока был открыт диалог или кодировался PNG, пользователь мог
    /// запросить другой файл. Записывать его по прежнему имени нельзя.
    pub fn capture(
        &self,
        latest: &Latest,
        seq: u64,
        expected: Stamp,
        alpha: bool,
    ) -> Result<(crate::f3d::Frame, Vec<u8>), capture::Error> {
        if !latest.matches_capture(seq, expected) || self.stamp() != expected {
            return Err(capture::Error::Changed);
        }
        let _guard = f3d_lock();
        let result = self.snapshot(alpha).ok_or(capture::Error::Capture);
        if latest.matches_capture(seq, expected) { result } else { Err(capture::Error::Changed) }
    }

    pub fn fit(&self) -> Option<CamState> {
        let pane = self.layout(self.models.1.is_some()).pane(Side::A);
        self.models.0.as_ref()?.layer.fit(pane, self.view)
    }

    fn report(&self, req: &Request, error: Option<(LoadError, PathBuf)>, rejected: Option<Snapshot>) {
        let scene =
            |side: Side| self.models[side].as_ref().map(|m| Scene { state: self.view.camera, ..m.scene.clone() });
        let _ = self.tx.send(Evt::Result(Box::new(ResultView {
            seq: req.seq,
            side: req.side,
            scenes: Pair(scene(Side::A), scene(Side::B)),
            appearance: self.view.appearance,
            motion: self.motion.clone(),
            error,
            rejected,
        })));
    }

    fn candidate(&mut self, req: &Request, data: Option<Snapshot>) -> Result<(Models<'w>, View, Motion), LoadError> {
        let mut next = self.models.clone();
        let mut motion = self.motion.clone();
        if matches!(req.view, LoadView::Open { keep_pair: false, .. }) {
            next.1 = None;
            motion.player.tracks.1 = Track::default();
        }
        if req.side == Side::B && next.0.is_none() {
            return Err(LoadError::Unavailable);
        }
        let mut view = View { appearance: req.appearance, ..self.view };
        let layout = self.layout(next.1.is_some() || req.side == Side::B);
        let restore = matches!(req.view, LoadView::RestoreMaterial(_));
        if !restore {
            motion.player.problem = None;
            if matches!(req.view, LoadView::Open { .. }) {
                motion.player.playing = false;
                if next[req.side.other()].is_none() || motion.player.tracks[req.side.other()].range() <= 0. {
                    motion.player.phase = 0.;
                    motion.player.leader = req.side;
                }
            }
        }
        for side in Side::BOTH {
            if side != req.side && !(restore && next[side].is_some()) {
                continue;
            }
            let previous = next[side].as_ref().map(|m| &m.scene);
            let (version, path, source) = if restore {
                let old = previous.ok_or(LoadError::Unavailable)?;
                (old.version, old.path.clone(), old.source.clone())
            } else {
                (req.seq, req.path.clone(), data.clone().ok_or(LoadError::Unavailable)?)
            };
            if side == req.side
                && !matches!(req.view, LoadView::Open { .. })
                && previous.is_none_or(|s| s.path != req.path)
            {
                return Err(LoadError::Unavailable);
            }
            let mut layer = match self.first.take() {
                Some(layer) => layer,
                None => Layer::new(self.window).map_err(|_| LoadError::Render)?,
            };
            if !layer.engine().ok_or(LoadError::Render)?.supports(source.path()) {
                return Err(LoadError::Unsupported);
            }
            let ortho = match req.view {
                LoadView::Open { orthographic, .. } => orthographic,
                _ => view.camera.orthographic,
            };
            let mut home = layer
                .load(source.path(), version, req.appearance, layout.pane(side), ortho)
                .ok_or(LoadError::Damaged)?;
            self.prepare_track(&mut motion.player, side, &layer, &source, req.view)?;
            match req.view {
                LoadView::Open { pin, .. } => view.camera = home.for_file(pin),
                LoadView::RestoreMaterial(state) => {
                    view.camera = state;
                    home = previous.ok_or(LoadError::Unavailable)?.home;
                }
                LoadView::Reload { .. } => {}
            }
            // Проверяем и сторону, которую сейчас полностью скрывает другая.
            if layout.pane(side).left == layout.pane(side).right {
                let engine = layer.engine().ok_or(LoadError::Render)?;
                engine.apply_state(&view.camera);
                if !engine.render() {
                    return Err(LoadError::Render);
                }
            }
            let scene = Scene { version, path, bytes: source.bytes(), source, state: view.camera, home };
            next[side] = Some(Rc::new(Model { layer, scene }));
        }
        motion.player.choose_leader(self.comparison.is_some() && next.1.is_some());
        motion.pose = motion.pose.wrapping_add(1);
        Ok((next, view, motion))
    }

    pub fn commit(&mut self, item: Prepared, latest: &Latest, trace: &mut Trace) -> bool {
        let Prepared { request: req, data } = item;
        let (seq, side) = (req.seq, req.side);
        if !latest.is(side, seq) {
            return false;
        }
        let restored = matches!(req.view, LoadView::RestoreMaterial(_));
        trace.log("load", seq, format_args!("side={side:?} restore_material={restored} {:?}", req.appearance));
        if matches!(req.view, LoadView::Reload { automatic: true })
            && let Ok(Some(snapshot)) = &data
            && let Some(old) = &self.models[side]
            && old.scene.path == req.path
            && old.scene.source.fingerprint() == snapshot.fingerprint()
            && old.scene.source.sources() == snapshot.sources()
        {
            trace.log("unchanged", seq, format_args!("side={side:?}"));
            latest.publish(side, seq, || self.report(&req, None, None));
            return false;
        }
        let rejected = match &data {
            Ok(snapshot) => snapshot.clone(),
            Err((_, _, snapshot)) => snapshot.clone(),
        };
        let result = data
            .map_err(|(e, p, _)| (e, p))
            .and_then(|snapshot| self.candidate(&req, snapshot).map_err(|e| (e, req.path.clone())));
        let error = match result {
            Err(error) => error,
            Ok((mut next, view, motion)) => {
                if !latest.is(side, seq) {
                    return false;
                }
                let changed = self.motion.player.phase != motion.player.phase;
                let other = side.other();
                let resync = changed && next[other].is_some() && !restored;
                let mut guides = self.guides;
                if changed {
                    guides.line = None;
                }
                if (!resync || Self::pose(&next, &motion.player, other).is_some())
                    && self.compose(&next, view).draw(self.window, guides).is_some()
                {
                    let mut previous_diagnostic = None;
                    let success = latest.publish(side, seq, || {
                        if !self.window.present() {
                            return false;
                        }
                        std::mem::swap(&mut self.models, &mut next);
                        self.view = view;
                        self.motion = motion;
                        self.guides = guides;
                        previous_diagnostic = self.diagnostic.take();
                        self.report(&req, None, None);
                        true
                    });
                    match success {
                        Some(true) => {
                            self.highlight = None;
                            trace.frame(seq, self.size, view.camera);
                            trace.log(
                                "loaded",
                                seq,
                                format_args!("side={side:?} elapsed_us={}", req.start.elapsed().as_micros()),
                            );
                            return true;
                        }
                        None => {
                            if resync {
                                Self::pose(&self.models, &self.motion.player, other);
                            }
                            return false;
                        }
                        Some(false) => {}
                    }
                }
                if resync {
                    Self::pose(&self.models, &self.motion.player, other);
                }
                (LoadError::Render, req.path.clone())
            }
        };
        trace.log("failed", seq, format_args!("error={:?} side={side:?} retained={}", error.0, self.has_model()));
        latest.publish(side, seq, || self.report(&req, Some(error), rejected));
        false
    }
}
