//! Время и частоту шага вводят независимо. При работе с текстом перемотка
//! не захватывает стрелки и пробел, а показ кадров не меняет выделение.

use super::*;
use anvil_gpui::Palette;
use faska::animation::{Action, Track};

pub(super) const TIME: usize = 101;
pub(super) const FPS: usize = 102;
pub(super) const FILTER: usize = 103;
pub(super) const PAGE: usize = 8;
pub(super) const FIRST: usize = 120;

pub(super) struct Transport {
    pub time: Entity<TextInput>,
    pub fps: Entity<TextInput>,
    pub search: Entity<TextInput>,
    pub page: usize,
    pub query: String,
    pub error: Option<usize>,
    pub slider: SliderState,
    pub speed: SliderState,
}

pub(super) fn decimal(n: f64, lang: Lang) -> String {
    let value = format!("{n:.4}");
    let value = value.trim_end_matches('0').trim_end_matches('.');
    if lang == Lang::Ru { value.replace('.', ",") } else { value.to_owned() }
}

impl Transport {
    pub fn new(focus: &[FocusHandle], p: Palette, t: &text::Text, cx: &mut Context<Viewer>) -> Self {
        let mut input = |index: usize, id: &'static str, label: &'static str| {
            let weak = cx.weak_entity();
            cx.new(|_| {
                TextInput::new(p, label, focus[index].clone()).mono(true).element_id(id.into()).on_submit(
                    move |_, w, cx| {
                        let weak = weak.clone();
                        w.defer(cx, move |w, cx| {
                            let _ = weak.update(cx, |v, cx| v.apply_transport(index, w, cx));
                        });
                    },
                )
            })
        };
        let time = input(TIME, "motion-time", t.time_input);
        let fps = input(FPS, "motion-fps", t.fps_input);
        let weak = cx.weak_entity();
        let on_change = weak.clone();
        let search = cx.new(|_| {
            TextInput::search(p, t.clip_search, t.clip_search, t.clear_search, focus[FILTER].clone())
                .element_id("clip-search".into())
                .on_change(move |value, _, cx| {
                    // Сброс при открытии панели тоже вызывает on_change из обновления Viewer.
                    let on_change = on_change.clone();
                    let query = value.trim().to_lowercase();
                    cx.defer(move |cx| {
                        let _ = on_change.update(cx, |v, cx| {
                            v.transport.query = query;
                            v.transport.page = 0;
                            cx.notify();
                        });
                    });
                })
                .on_submit(move |_, w, cx| {
                    let weak = weak.clone();
                    w.defer(cx, move |w, cx| {
                        let _ = weak.update(cx, |v, cx| {
                            let side = v.selected_side();
                            let track = &v.motion.player.tracks[side];
                            if let Some(&i) = v.transport.ids(track).first() {
                                v.playback(Action::Select(side, vec![i]));
                                w.focus(&v.focus[view::VIEWPORT], cx);
                            }
                        });
                    });
                })
        });
        Self {
            time,
            fps,
            search,
            error: None,
            page: 0,
            query: String::new(),
            slider: SliderState::new(),
            speed: SliderState::new(),
        }
    }

    pub fn localize(&self, p: Palette, t: &text::Text, cx: &mut Context<Viewer>) {
        for (input, label) in [(&self.time, t.time_input), (&self.fps, t.fps_input), (&self.search, t.clip_search)] {
            input.update(cx, |i, cx| {
                i.set_palette(p, cx);
                i.set_localization(label, label, cx);
                i.set_clear_name(t.clear_search, cx);
            });
        }
    }

    pub fn ids(&self, track: &Track) -> Vec<usize> {
        (0..track.count)
            .filter(|&i| {
                track.count <= 6
                    || self.query.is_empty()
                    || track.named(i).is_some_and(|name| name.to_lowercase().contains(&self.query))
                    || (i + 1).to_string().contains(&self.query)
            })
            .collect()
    }
}

impl Viewer {
    pub(super) fn has_motion(&self) -> bool {
        self.scene.is_some()
            && Side::BOTH.iter().any(|&s| {
                (s == Side::A || self.mode == Mode::Compare)
                    && (self.motion.player.tracks[s].count > 0 || self.motion.player.tracks[s].unavailable)
            })
    }

    pub(super) fn motion_key(&mut self, key: &str, shift: bool) -> bool {
        let player = &self.motion.player;
        if !self.has_motion() || !self.can_navigate() || self.tools.measuring || player.active().range() <= 0. {
            return false;
        }
        let action = match (key, shift) {
            ("space", false) => Action::Play(!self.motion.player.playing),
            ("space", true) => Action::Stop,
            ("up" | "down", false) => Action::Step(key == "up"),
            ("up" | "down", true) => {
                let forward = key == "up";
                if player.active().neighbour(player.time(player.leader), forward).is_none() {
                    return true;
                }
                Action::Key(forward)
            }
            _ => return false,
        };
        self.playback(action);
        true
    }

    pub(super) fn refresh_transport(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.tools.panel != Some(tools::Panel::Animation)
            || self.motion.player.playing
            || self.focus[TIME].is_focused(w)
        {
            return;
        }
        let player = &self.motion.player;
        let next = decimal(player.time(player.leader), KitSettings::of(cx).language);
        if self.transport.time.read(cx).text_value() != next {
            self.transport.time.update(cx, |input, cx| {
                input.set_value(&next, w, cx);
                input.set_error(false, cx);
            });
            if self.transport.error == Some(TIME) {
                self.transport.error = None;
            }
        }
    }

    pub(super) fn reset_transport(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let player = &self.motion.player;
        let time = decimal(player.time(player.leader), KitSettings::of(cx).language);
        let fps = player.fps.to_string();
        for (input, value) in
            [(&self.transport.time, time), (&self.transport.fps, fps), (&self.transport.search, String::new())]
        {
            input.update(cx, |i, cx| {
                i.set_value(&value, w, cx);
                i.set_error(false, cx);
            });
        }
        self.transport.error = None;
        self.transport.page = 0;
        self.transport.query.clear();
    }

    pub(super) fn apply_transport(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        if self.tools.panel != Some(tools::Panel::Animation)
            || self.motion.player.active().range() <= 0.
            || !self.can_navigate()
        {
            return;
        }
        let time = index == TIME;
        let input = if time { &self.transport.time } else { &self.transport.fps };
        let value = input.read(cx).text_value().trim();
        let track = self.motion.player.active();
        let action = if time {
            value
                .replace(',', ".")
                .parse::<f64>()
                .ok()
                .filter(|t| t.is_finite())
                .map(|v| {
                    if value.replace(',', ".") == decimal(track.start, Lang::En) {
                        track.start
                    } else if value.replace(',', ".") == decimal(track.end, Lang::En) {
                        track.end
                    } else {
                        v
                    }
                })
                .filter(|t| (track.start..=track.end).contains(t))
                .map(Action::Seek)
        } else {
            value.parse::<u32>().ok().filter(|n| (1..=1000).contains(n)).map(Action::Fps)
        };
        self.transport.error = action.is_none().then_some(index);
        for (i, field) in [(TIME, &self.transport.time), (FPS, &self.transport.fps)] {
            field.update(cx, |v, cx| v.set_error(self.transport.error == Some(i), cx));
        }
        if let Some(action) = action {
            self.playback(action);
            w.focus(&self.focus[view::VIEWPORT], cx);
        } else {
            w.focus(&self.focus[index], cx);
        }
        cx.notify();
    }
}
