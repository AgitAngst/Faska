//! Переход от строки отчёта к временному виду и обратно. Обычные камеры,
//! история, раскладка и отбор результатов не меняются даже у стороны B.
use super::*;
use crate::worker::{HighlightRequest, HighlightStamp, Ticket};
use faska::asset::Places;
use faska::surface::highlight::{Choice, Failure, Focus, Highlight};
use faska::surface::{Atlas, Error, Source};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

pub(super) const SHOW: usize = explorer::REMOVE + 1;
pub(super) const BACK: usize = SHOW + game::PAGE;
pub(super) const RETRY: usize = BACK + 1;
pub(super) const PLACE: usize = RETRY + 1;
pub(super) const INSTANCE: usize = PLACE + 2;
pub(super) const MEMBER: usize = INSTANCE + 2;
pub(super) const SPACE: usize = MEMBER + 2;
pub(super) const END: usize = SPACE + 2;

#[derive(Default)]
pub(super) struct Locator {
    pub visit: Option<Visit>,
    next: u64,
    // Даже при быстрой отмене и повторе одновременно разбирается одна копия.
    preparing: Arc<Mutex<()>>,
}

pub(super) struct Visit {
    pub ticket: Ticket,
    pub row: usize,
    pub data: Option<Arc<Highlight>>,
    pub problem: Option<Failure>,
    pub history: History,
    pub desired: Option<Focus>,
    shown: Option<(HighlightStamp, Focus)>,
    places: Arc<Places>,
    revision: u64,
    pose: Option<u64>,
    start: Instant,
    cancelled: Arc<AtomicBool>,
    drag: Option<Gesture>,
    wheel: Option<Instant>,
}

impl Locator {
    pub fn shown(&self) -> Option<Focus> {
        self.visit.as_ref()?.shown.map(|(_, focus)| focus)
    }

    pub fn stamp(&self) -> Option<HighlightStamp> {
        self.visit.as_ref()?.shown.map(|(stamp, _)| stamp)
    }

    pub fn busy(&self) -> bool {
        self.visit
            .as_ref()
            .is_some_and(|v| v.problem.is_none() && v.shown.is_none_or(|(s, _)| s.revision != v.revision))
    }
}

impl Viewer {
    pub(super) fn can_locate(&self, row: usize) -> bool {
        let g = &self.game;
        !self.closing
            && !self.tools.pending()
            && !g.checking
            && !g.profile_busy
            && !self.surface.busy
            && self.tools.panel == Some(tools::Panel::Review)
            && g.section == game::Section::Findings
            && g.results[g.side]
                .as_ref()
                .is_some_and(|r| r.available && !r.rejected && self.versions()[g.side] == Some(r.version))
            && g.scores[g.side].rows.get(row).is_some_and(|r| r.places.is_some())
    }

    fn current_visit(&self, ticket: Ticket) -> bool {
        self.locator.visit.as_ref().is_some_and(|v| {
            v.ticket == ticket
                && ticket.seq == self.seq
                && ticket.side == self.game.side
                && ticket.report == self.game.generation
                && ticket.versions == self.versions()
                && self.can_locate(v.row)
                && v.pose.is_none_or(|p| p == self.motion.pose && !self.motion.player.playing)
        })
    }

    pub(super) fn end_visit(&mut self) {
        if let Some(old) = self.locator.visit.take() {
            old.cancelled.store(true, Ordering::Release);
            self.worker.send(Cmd::EndHighlight);
            self.invalidate_navigation();
            self.tools.explain = false;
        }
    }

    pub(super) fn locate(&mut self, row: usize, w: &mut Window, cx: &mut Context<Self>) {
        if !self.can_locate(row) || self.tools.capturing {
            return;
        }
        let Some(places) = self.game.scores[self.game.side].rows[row].places.clone() else { return };
        self.end_visit();
        self.invalidate_navigation();
        self.locator.next = self.locator.next.wrapping_add(1);
        let ticket = Ticket {
            id: self.locator.next,
            seq: self.seq,
            report: self.game.generation,
            side: self.game.side,
            versions: self.versions(),
        };
        self.locator.visit = Some(Visit {
            ticket,
            row,
            places,
            data: None,
            shown: None,
            desired: None,
            history: History::default(),
            revision: 0,
            pose: None,
            start: Instant::now(),
            problem: None,
            cancelled: Arc::default(),
            drag: None,
            wheel: None,
        });
        self.tools.explain = false;
        self.game.why = None;
        self.tools.message = None;
        self.tools.scroll.scroll_to_item(0);
        w.focus(&self.focus[BACK], cx);
        self.worker.send(Cmd::Freeze(ticket));
        cx.notify();
    }

    pub(super) fn prepare_visit(&mut self, ticket: Ticket, cx: &mut Context<Self>) {
        if !self.current_visit(ticket) || self.motion.player.playing {
            return;
        }
        let Some(scene) = self.scene_for(ticket.side) else { return };
        let snapshot = scene.source.clone();
        let source = if ticket.side == Side::A { self.surface.source.clone() } else { None };
        let visit = self.locator.visit.as_mut().unwrap();
        visit.pose = Some(self.motion.pose);
        let places = visit.places.clone();
        let flag = visit.cancelled.clone();
        let gate = self.locator.preparing.clone();
        let track = self.motion.player.tracks[ticket.side].clone();
        let time = self.motion.player.time(ticket.side);
        let live = self.worker.event_sender();
        let work = cx.background_executor().spawn(async move {
            let _live = live;
            let _guard = gate.lock().unwrap_or_else(|e| e.into_inner());
            let cancelled = || flag.load(Ordering::Acquire);
            if cancelled() {
                return Err(Error::Cancelled.into());
            }
            if track.unavailable {
                return Err(Error::Pose.into());
            }
            let source = match source {
                Some(source) => source,
                None => Arc::new(Source::load(&snapshot, &cancelled)?),
            };
            source.highlight(places, &track.selected, time, &cancelled)
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |v, cx| {
                if !v.current_visit(ticket) {
                    return;
                }
                let Some(camera) = v.scene.as_ref().map(|s| s.state) else { return };
                let size = v.size();
                let visit = v.locator.visit.as_mut().unwrap();
                match result.and_then(|h| {
                    let focus = h.focus(Choice::default(), camera, size)?;
                    visit.data = Some(Arc::new(h));
                    Ok(focus)
                }) {
                    Ok(focus) => v.request_focus(focus),
                    Err(e) => {
                        // После отказа остаётся обычный кадр. Снимаем резерв
                        // запроса паузы, чтобы его снова можно было сохранить.
                        visit.problem = Some(e);
                        v.worker.send(Cmd::EndHighlight);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn request_focus(&mut self, focus: Focus) {
        let Some(v) = &mut self.locator.visit else { return };
        let (Some(data), Some(pose)) = (&v.data, v.pose) else { return };
        if self.closing || pose != self.motion.pose || self.tools.pending() {
            return;
        }
        v.revision = v.revision.wrapping_add(1);
        v.problem = None;
        v.desired = Some(focus);
        let stamp = HighlightStamp { ticket: v.ticket, pose, revision: v.revision };
        let start = if v.revision == 1 { v.start } else { Instant::now() };
        self.worker.send(Cmd::Highlight(Box::new(HighlightRequest { stamp, focus, data: data.clone(), start })));
    }

    pub(super) fn confirm_visit(
        &mut self,
        stamp: HighlightStamp,
        result: Result<Focus, Failure>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.current_visit(stamp.ticket) || self.motion.pose != stamp.pose {
            return;
        }
        let v = self.locator.visit.as_mut().unwrap();
        if v.shown.is_some_and(|(s, _)| s.revision > stamp.revision) {
            return;
        }
        if let Ok(focus) = result {
            if v.shown.is_none() && !self.help.is_open() {
                self.tools.scroll.scroll_to_item(0);
                w.focus(&self.focus[BACK], cx);
            }
            v.shown = Some((stamp, focus));
        }
        if stamp.revision == v.revision {
            v.problem = result.err();
        }
        cx.notify();
    }

    pub(super) fn retry_visit(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(v) = &self.locator.visit else { return };
        if let Some(focus) = v.desired {
            w.focus(&self.focus[BACK], cx);
            self.request_focus(focus);
            cx.notify();
        } else {
            self.locate(v.row, w, cx);
        }
    }

    pub(super) fn back_to_findings(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.locator.visit.as_ref().map(|v| v.row) else { return };
        self.end_visit();
        let rows = self.game.filtered(KitSettings::of(cx).language == Lang::Ru);
        let target = if let Some(index) = rows.iter().position(|&i| i == row) {
            self.game.page = index / game::PAGE;
            SHOW + index % game::PAGE
        } else {
            game::QUERY
        };
        w.focus(&self.focus[target], cx);
        cx.on_next_frame(w, move |v, w, cx| {
            if v.tools.panel == Some(tools::Panel::Review) && w.focused(cx).as_ref() == Some(&v.focus[target]) {
                v.tools.scroll.scroll_to_item(v.game.focus_row(target));
                cx.notify();
            }
        });
        cx.notify();
    }

    pub(super) fn choose_location(&mut self, choice: Choice, cx: &mut Context<Self>) {
        let size = self.size();
        let Some(mut next) = self.locator.shown() else { return };
        let Some(v) = &mut self.locator.visit else { return };
        let Some(data) = &v.data else { return };
        let old = next.choice;
        if choice == old {
            return;
        }
        if choice.place != old.place || choice.instance != old.instance || choice.second != old.second {
            let Ok(mut fit) = data.focus(choice, next.camera, size) else { return };
            if choice.place == old.place {
                fit.atlas = next.atlas;
            }
            next = fit;
            v.history.clear();
        } else {
            next.choice = choice;
        }
        v.wheel = None;
        v.drag = None;
        self.request_focus(next);
        cx.notify();
    }

    pub(super) fn refit_visit(&mut self, home: bool) {
        let size = self.size();
        let Some(mut next) = self.locator.shown() else { return };
        let Some(v) = &mut self.locator.visit else { return };
        if next.choice.uv {
            next.atlas = Atlas::default();
        } else {
            let base = if home { self.scene.as_ref().unwrap().state } else { next.camera };
            let Some(data) = &v.data else { return };
            let Ok(fit) = data.focus(next.choice, base, size) else { return };
            v.history.record(next.camera);
            next.camera = fit.camera;
        }
        self.request_focus(next);
    }

    pub(super) fn adjust_visit(&mut self, direction: Option<&str>) {
        let Some(mut next) = self.locator.shown() else { return };
        if next.choice.uv {
            return;
        }
        self.locator.visit.as_mut().unwrap().history.record(next.camera);
        if let Some(name) = direction {
            standard_view(&mut next.camera, name);
        } else {
            next.camera.orthographic ^= true;
        }
        self.request_focus(next);
    }

    pub(super) fn visit_key(&mut self, key: &str) -> bool {
        let Some(mut next) = self.locator.shown().filter(|f| f.choice.uv) else { return false };
        let size = self.size();
        let center = [f64::from(size.0) / 2., f64::from(size.1) / 2.];
        match key {
            "left" => next.atlas.pan([-24., 0.], size),
            "right" => next.atlas.pan([24., 0.], size),
            "up" => next.atlas.pan([0., -24.], size),
            "down" => next.atlas.pan([0., 24.], size),
            "pageup" => next.atlas.zoom_at(1.25, center, size),
            "pagedown" => next.atlas.zoom_at(0.8, center, size),
            _ => return false,
        }
        self.request_focus(next);
        true
    }

    pub(super) fn visit_input(&mut self, input: InputEvent, w: &mut Window, cx: &mut Context<Self>) {
        let size = self.size();
        let Some(shown) = self.locator.shown() else { return };
        let v = self.locator.visit.as_mut().unwrap();
        let mut next = v.desired.filter(|f| f.choice == shown.choice && v.problem.is_none()).unwrap_or(shown);
        if v.desired.is_some_and(|f| f.choice != shown.choice) && v.problem.is_none() {
            return;
        }
        match input {
            InputEvent::Down { button, x, y, shift } => {
                w.focus(&self.focus[view::VIEWPORT], cx);
                v.drag = Some(Gesture { pan: shift || button == MouseButton::Middle, last: (x, y), started: false });
                v.wheel = None;
                return;
            }
            InputEvent::Up => {
                v.drag = None;
                return;
            }
            InputEvent::DoubleClick { .. } => {
                self.refit_visit(false);
                return;
            }
            InputEvent::Move { x, y, middle, shift } => {
                let Some(gesture) = &mut v.drag else { return };
                if next.choice.uv {
                    next.atlas.pan([f64::from(x - gesture.last.0), f64::from(y - gesture.last.1)], size);
                    gesture.last = (x, y);
                } else if !gesture.move_to((x, y), middle || shift, size.1, &mut next.camera, &mut v.history) {
                    return;
                }
            }
            InputEvent::Wheel { delta, x, y } => {
                let factor = 1.2f64.powf(f64::from(delta) / 120.);
                let (x, y) = (f64::from(x), f64::from(y));
                if next.choice.uv {
                    next.atlas.zoom_at(factor, [x, y], size);
                } else {
                    if v.wheel.is_none_or(|t| t.elapsed() >= Duration::from_millis(300)) {
                        v.history.record(next.camera);
                    }
                    v.wheel = Some(Instant::now());
                    let (width, height) = (f64::from(size.0.max(1)), f64::from(size.1.max(1)));
                    next.camera.zoom_at(x / width, y / height, width / height, factor);
                }
            }
        }
        self.request_focus(next);
    }
}
