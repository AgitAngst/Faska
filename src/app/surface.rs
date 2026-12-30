//! Выбор диагностического вида отделён от подтверждённого кадра.
//! Чтение, преобразование и декодирование карт идут вне очереди окна и F3D.

use super::*;
use crate::worker::{SurfaceData, SurfaceRequest};
use faska::surface::{Atlas, Error, Info, Mode as DisplayMode, Settings, Source};
use std::sync::atomic::{AtomicBool, Ordering};

pub(super) struct Inspector {
    pub tab: bool,
    pub shown: Settings,
    pub desired: Settings,
    pub info: Info,
    pub problem: Option<Error>,
    pub help: Option<DisplayMode>,
    pub slider: SliderState,
    pub busy: bool,
    pub(super) source: Option<Arc<Source>>,
    pending: Option<Arc<AtomicBool>>,
    generation: u64,
    drag: Option<(i32, i32)>,
}

impl Inspector {
    pub fn new() -> Self {
        Self {
            tab: false,
            shown: Settings::default(),
            desired: Settings::default(),
            info: Info::default(),
            problem: None,
            help: None,
            slider: SliderState::new(),
            busy: false,
            source: None,
            pending: None,
            generation: 0,
            drag: None,
        }
    }

    pub fn flat(&self) -> bool {
        self.shown.mode == DisplayMode::Flat
    }
    pub fn cancel(&mut self) {
        if let Some(flag) = self.pending.take() {
            flag.store(true, Ordering::Relaxed);
        }
        self.generation = self.generation.wrapping_add(1);
        self.busy = false;
        self.drag = None;
    }
}

impl Viewer {
    pub(super) fn leave_surface(&mut self) {
        self.surface.cancel();
        self.worker.send(Cmd::ClearSurface);
        self.surface.source = None;
        self.surface.desired = Settings::default();
        self.surface.shown = Settings::default();
        self.surface.problem = None;
        self.surface.info = Info::default();
        self.surface.help = None;
    }

    pub(super) fn surface_tab(&mut self, tab: bool, w: &mut Window, cx: &mut Context<Self>) {
        if !tab && self.surface.tab {
            self.leave_surface();
        }
        self.surface.tab = tab;
        self.surface.help = None;
        self.inspect_info = None;
        self.inspect_scroll.scroll_to_item(0);
        w.focus(&self.focus[view::VIEWPORT], cx);
        cx.notify();
    }

    pub(super) fn surface_loaded(&mut self, cx: &mut Context<Self>) {
        let mut choice = self.surface.desired;
        self.surface.cancel();
        self.surface.source = None;
        self.surface.shown = Settings::default();
        self.surface.problem = None;
        self.surface.info = Info::default();
        if self.mode == Mode::Inspect && choice.mode != DisplayMode::Model {
            choice.set = None;
            choice.flat = Atlas::default();
            self.request_surface(choice, cx);
        }
    }

    pub(super) fn show_surface(&mut self, mode: DisplayMode, cx: &mut Context<Self>) {
        if !self.can_navigate() || self.mode != Mode::Inspect {
            return;
        }
        self.surface.tab = true;
        let mut settings = self.surface.desired;
        settings.mode = mode;
        if mode == DisplayMode::Model {
            settings = Settings::default();
        }
        self.request_surface(settings, cx);
    }

    pub(super) fn request_surface(&mut self, settings: Settings, cx: &mut Context<Self>) {
        let Some(scene) = &self.scene else { return };
        let version = scene.version;
        let snapshot = scene.source.clone();
        let source = self.surface.source.clone();
        let player = self.motion.player.clone();
        if self.surface.shown.mode != settings.mode {
            self.invalidate_navigation();
        }
        let drag = self.surface.drag;
        self.surface.cancel();
        if settings.mode == DisplayMode::Flat {
            self.surface.drag = drag;
        }
        let id = self.surface.generation;
        self.surface.desired = settings;
        self.surface.busy = true;
        self.surface.problem = None;
        cx.notify();
        let request = SurfaceRequest { id, version, settings, prepared: None };
        let prev = self.surface.shown;
        if !settings.mode.derived() || (prev.mode == settings.mode && prev.set == settings.set) {
            self.worker.send(Cmd::Surface(request));
            return;
        }
        let flag = Arc::new(AtomicBool::new(false));
        self.surface.pending = Some(flag.clone());
        let live = self.worker.event_sender();
        let work = cx.background_executor().spawn(async move {
            let _live = live;
            let cancelled = || flag.load(Ordering::Relaxed);
            let source = if let Some(src) = source { src } else { Arc::new(Source::load(&snapshot, &cancelled)?) };
            if cancelled() {
                return Err(Error::Cancelled);
            }
            let data = SurfaceData::prepare(source.clone(), settings, &player, &cancelled);
            Ok((source, data))
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |v, cx| {
                if v.closing || v.surface.generation != id || v.versions().0 != Some(version) {
                    return;
                }
                v.surface.pending = None;
                let data = result.and_then(|(source, data)| {
                    v.surface.info.sets = source.info.sets;
                    v.surface.source = Some(source);
                    data
                });
                match data {
                    Ok(data) => {
                        v.worker.send(Cmd::Surface(SurfaceRequest { prepared: Some(Box::new(data)), ..request }))
                    }
                    Err(e) => {
                        v.surface.busy = false;
                        v.surface.problem = Some(e);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn accept_surface(
        &mut self,
        id: u64,
        version: u64,
        settings: Settings,
        result: Result<Info, Error>,
        cx: &mut Context<Self>,
    ) {
        if self.versions().0 != Some(version) || self.mode != Mode::Inspect {
            return;
        }
        if id != 0 && id != self.surface.generation {
            return;
        }
        self.surface.shown = settings;
        self.surface.busy = false;
        self.surface.problem = result.err();
        if let Ok(info) = result {
            self.surface.desired = settings;
            self.surface.info = info;
            if let Some(source) = &self.surface.source {
                self.surface.info.sets = source.info.sets;
            }
        }
        cx.notify();
    }

    pub(super) fn flat_input(&mut self, input: InputEvent, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.surface.flat() {
            return false;
        }
        let mut next = self.surface.desired;
        if next.mode != DisplayMode::Flat {
            next = self.surface.shown;
        }
        match input {
            InputEvent::Down { x, y, .. } => {
                w.focus(&self.focus[view::VIEWPORT], cx);
                self.surface.drag = Some((x, y));
                return true;
            }
            InputEvent::Move { x, y, .. } => {
                let Some((xx, yy)) = self.surface.drag else {
                    return true;
                };
                self.surface.drag = Some((x, y));
                next.flat.pan([f64::from(x - xx), f64::from(y - yy)], self.size());
            }
            InputEvent::Wheel { delta, x, y } => {
                next.flat.zoom_at(1.2f64.powf(f64::from(delta) / 120.), [f64::from(x), f64::from(y)], self.size())
            }
            InputEvent::Up => {
                self.surface.drag = None;
                return true;
            }
            InputEvent::DoubleClick { .. } => next.flat = Atlas::default(),
        }
        self.request_surface(next, cx);
        true
    }

    pub(super) fn surface_key(&mut self, key: &str, shift: bool, cx: &mut Context<Self>) -> bool {
        if self.mode != Mode::Inspect || self.tools.panel.is_some() || !self.can_navigate() {
            return false;
        }
        let chosen = match key {
            "n" | "т" => DisplayMode::Normals,
            "u" | "г" => DisplayMode::Checker,
            "l" | "д" => DisplayMode::Flat,
            "a" | "ф" => DisplayMode::Alpha,
            "o" | "щ" => DisplayMode::Opacity,
            "0" => DisplayMode::Model,
            "v" | "м" if self.surface.shown.mode.uv() => {
                let sets: Vec<_> = self.surface.info.uv_sets().collect();
                if let Some(i) = sets.iter().position(|s| Some(*s) == self.surface.shown.set) {
                    let id = if shift { (i + sets.len() - 1) % sets.len() } else { (i + 1) % sets.len() };
                    self.request_surface(
                        Settings { set: Some(sets[id]), flat: Default::default(), ..self.surface.shown },
                        cx,
                    );
                }
                return true;
            }
            _ if self.surface.flat() => {
                let mut s = self.surface.shown;
                let size = self.size();
                let center = [f64::from(size.0) * 0.5, f64::from(size.1) * 0.5];
                let step = if shift { 100. } else { 24. };
                match key {
                    "home" | "enter" => s.flat = Atlas::default(),
                    "+" | "=" | "pageup" => s.flat.zoom_at(1.25, center, size),
                    "-" | "pagedown" => s.flat.zoom_at(0.8, center, size),
                    "left" => s.flat.pan([-step, 0.], size),
                    "right" => s.flat.pan([step, 0.], size),
                    "up" => s.flat.pan([0., -step], size),
                    "down" => s.flat.pan([0., step], size),
                    "1" | "3" | "7" | "9" | "5" | "backspace" => return true,
                    _ => return false,
                }
                self.request_surface(s, cx);
                return true;
            }
            _ => return false,
        };
        self.inspect_scroll.scroll_to_item(0);
        self.show_surface(chosen, cx);
        true
    }
}
