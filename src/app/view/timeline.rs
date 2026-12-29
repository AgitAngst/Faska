//! Шкала занимает одну строку над лентой. Список клипов и точный ввод
//! открываются в существующей правой колонке, вне прямоугольника WGL.

use super::*;
use crate::app::transport::{self, FIRST, FPS, TIME, decimal};
use anvil_gpui::ListRow;
use faska::animation::{Action, ChannelLimit, Problem, Repeat, Track};

fn column() -> Div {
    div().flex_none().flex().flex_col().gap(px(sizes::GAP_Y))
}

fn clip_name(track: &Track, id: usize) -> String {
    let mut name = format!("#{}", id + 1);
    if let Some(source) = track.named(id) {
        name.push(' ');
        name.extend(source.chars().filter(|c| !c.is_control()));
    }
    name
}

fn problem(t: &Text, error: Problem) -> &'static str {
    match error {
        Problem::Unavailable => t.no_playback,
        Problem::Removed => t.lost_clip,
        Problem::Frame => t.frame_failed,
        Problem::Selection => t.bad_motion,
    }
}

fn limitation(t: &Text, limit: ChannelLimit) -> &'static str {
    match limit {
        ChannelLimit::FbxMorph => t.fbx_morph,
        ChannelLimit::UnknownProperty => t.partial_clip,
    }
}

impl Viewer {
    pub(super) fn timeline(&self, p: Palette, t: &Text, lang: Lang, cx: &Context<Self>) -> Div {
        let player = &self.motion.player;
        let track = player.active();
        let ready = self.can_navigate() && track.range() > 0. && !self.tools.capturing;
        let running = player.playing;
        let (icon, name) = if running { (Icon::Pause, t.pause) } else { (Icon::Play, t.play) };
        let mut bar = row()
            .flex_none()
            .w_full()
            .h(px(46.))
            .bg(p.card)
            .border_t_1()
            .border_color(p.border)
            .px(px(sizes::BAR_PAD_X))
            .child(Button::secondary(p, "animation-panel", t.animation).focus(self.h(92)).on_click(cx, |v, w, cx| {
                v.set_panel((v.tools.panel != Some(Panel::Animation)).then_some(Panel::Animation), w, cx)
            }));
        let warning = player.problem.map(|error| problem(t, error)).or_else(|| {
            Side::BOTH.into_iter().find_map(|side| {
                if side == Side::B && self.mode != Mode::Compare {
                    return None;
                }
                player.tracks[side].selected_limit().map(|(_, limit)| limitation(t, limit))
            })
        });
        if let Some(warning) = warning {
            bar = bar.child(
                IconButton::new(p, "motion-error", Icon::Warning, warning)
                    .focus(self.h(93))
                    .on_click(cx, |v, w, cx| v.set_panel(Some(Panel::Animation), w, cx)),
            );
        }
        let title = match &*track.selected {
            [id] => clip_name(track, *id),
            [] => t.no_playback.to_owned(),
            ids => format!("{}: {}", t.clips, ids.len()),
        };
        bar = bar.child(div().flex_none().w(px(125.)).child(mono(p, "clip-title", title).truncate(true).color(p.text)));
        for (index, id, icon, name, command) in [
            (94, "motion-play", icon, name, Action::Play(!running)),
            (95, "motion-stop", Icon::Stop, t.stop, Action::Stop),
            (96, "motion-prev", Icon::ArrowLeft, t.frame_back, Action::Step(false)),
            (97, "motion-next", Icon::ArrowRight, t.frame_next, Action::Step(true)),
        ] {
            bar = bar.child(IconButton::new(p, id, icon, name).focus(self.h(index)).disabled(!ready).on_click(
                cx,
                move |v, w, cx| {
                    v.playback(command.clone());
                    if !w.last_input_was_keyboard() {
                        w.focus(&v.h(VIEWPORT), cx);
                    }
                },
            ));
        }
        let marks = track.clone();
        let ticks = canvas(
            |_, _, _| (),
            move |bounds, _, w, _| {
                if marks.range() <= 0. || marks.keys.is_empty() {
                    return;
                }
                let width = (f32::from(bounds.size.width) - 16.).max(1.);
                let mut builder = PathBuilder::fill();
                let mut left = -3.;
                // Не более одной отметки в двух логических пикселях. Поиск
                // следующей группы не обходит все ключи при каждой перерисовке.
                let mut index = 0;
                while let Some(t) = marks.keys.get(index) {
                    let x = width * marks.phase(*t) as f32;
                    if x - left >= 2. {
                        let a = bounds.origin.x + px(8. + x);
                        let b = bounds.origin.y;
                        builder.add_polygon(
                            &[point(a, b), point(a + px(1.), b), point(a + px(1.), b + px(4.)), point(a, b + px(4.))],
                            true,
                        );
                        left = x;
                    }
                    let target = marks.start + marks.range() * f64::from((x + 2.) / width);
                    index = (index + 1).max(marks.keys.partition_point(|&t| t < target));
                }
                if let Ok(path) = builder.build() {
                    w.paint_path(path, Hsla::from(p.weak));
                }
            },
        )
        .w_full()
        .h(px(4.));
        let number = |v| decimal(v, lang);
        let side = if self.mode == Mode::Compare { format!("{}  ", player.leader.label()) } else { String::new() };
        bar.child(separator(p))
            .child(mono(p, "clip-start", number(track.start)))
            .child(
                div()
                    .flex_1()
                    .min_w(px(70.))
                    .flex()
                    .flex_col()
                    .child(
                        Slider::new(p, "clip-position", t.timeline, player.phase as f32, 0.0..=1.0)
                            .step(0.0001)
                            .page(0.05)
                            .state(self.transport.slider.clone())
                            .focus(self.h(98))
                            .disabled(!ready)
                            .on_change(cx, |v, f, _, _| v.playback(Action::Phase(f64::from(f.clamp(0., 1.))))),
                    )
                    .child(ticks),
            )
            .child(mono(p, "clip-end", number(track.end)))
            .child(separator(p))
            .child(
                div().w(px(135.)).flex_none().child(
                    mono(p, "clip-current", format!("{side}{} {}", number(player.time(player.leader)), t.time_unit))
                        .color(p.text)
                        .truncate(true),
                ),
            )
            .child(mono(p, "clip-rate", format!("{}×", number(player.speed))))
    }

    pub(super) fn focus_transport(&self, index: usize, offset: usize) {
        let scroll = &self.tools.scroll;
        if index == 100 {
            scroll.scroll_to_item(4);
            return;
        }
        if self.tools.panel != Some(Panel::Animation) {
            return;
        }
        let player = &self.motion.player;
        let track = &player.tracks[self.selected_side()];
        let at = match index {
            TIME | 104 => 1,
            FPS | 105 => 2,
            106..=107 => 3,
            108..=109 => 4,
            110 => 5,
            111 => 6,
            112..=114 => 7,
            115 => 8,
            transport::FILTER => 9,
            116..=117 => {
                scroll.scroll_to_bottom();
                return;
            }
            FIRST.. => 9 + usize::from(track.count > 6) + (index - FIRST) / 2,
            _ => 0,
        };
        scroll.scroll_to_item(offset + at);
    }

    pub(super) fn animation_fields(&self, p: Palette, t: &Text, lang: Lang, cx: &Context<Self>) -> Vec<Div> {
        let player = &self.motion.player;
        let leader = player.active();
        let side = self.selected_side();
        let track = &player.tracks[side];
        let ready = self.can_navigate() && !self.tools.capturing;
        let timed = ready && leader.range() > 0.;
        let mut description = column();
        if let Some(error) = player.problem {
            description = description.child(note(p, "motion-failure", problem(t, error)));
        }
        for s in Side::BOTH {
            if s == Side::B && (self.mode != Mode::Compare || self.other.is_none()) {
                continue;
            }
            let clip = &player.tracks[s];
            let info = if clip.unavailable {
                t.no_playback.into()
            } else if clip.count == 0 {
                t.no_motion.into()
            } else if clip.range() == 0. {
                t.zero_duration.into()
            } else {
                format!(
                    "{} {}   ({}–{})",
                    decimal(player.time(s), lang),
                    t.time_unit,
                    decimal(clip.start, lang),
                    decimal(clip.end, lang)
                )
            };
            let prefix = if self.mode == Mode::Compare { format!("{}   ", s.label()) } else { String::new() };
            description =
                description.child(mono(p, format!("motion-{}", s.label()), format!("{prefix}{info}")).color(p.text));
            // Длиннее всплывающей подсказки: в пояснении доступна прокрутка и чтение без мыши.
            if self.tools.explain
                && let [id] = &*clip.selected
                && clip.named(*id).is_some()
            {
                description = description.child(note(
                    p,
                    format!("motion-name-{}", s.label()),
                    format!("{prefix}{}", clip_name(clip, *id)),
                ));
            }
            if let Some((id, limit)) = clip.selected_limit() {
                description = description.child(note(
                    p,
                    format!("selected-warning-{}", s.label()),
                    format!("{prefix}#{}: {}", id + 1, limitation(t, limit)),
                ));
            }
        }
        let mut body = vec![description];
        for (index, field, label, error) in
            [(TIME, &self.transport.time, t.time_input, t.time_bad), (FPS, &self.transport.fps, t.fps_input, t.fps_bad)]
        {
            let label = if index == TIME && self.mode == Mode::Compare {
                format!("{}  {label}", player.leader.label())
            } else {
                label.to_owned()
            };
            let mut group = column().child(label.clone()).child(
                row().child(div().flex_1().min_w(px(0.)).child(field.clone())).child(
                    Button::secondary_at(p, format!("apply-{index}").into(), format!("{}: {label}", t.apply_value))
                        .label(t.apply_value)
                        .focus(self.h(index + 3))
                        .disabled(!timed)
                        .on_click(cx, move |v, w, cx| v.apply_transport(index, w, cx)),
                ),
            );
            if self.transport.error == Some(index) {
                group = group.child(note(p, "motion-input-error", error));
            }
            body.push(group);
        }
        body.push(
            row()
                .flex_none()
                .justify_between()
                .child(
                    Button::secondary(p, "motion-start", t.start_clip)
                        .disabled(!timed)
                        .focus(self.h(106))
                        .on_click(cx, |v, _, _| v.playback(Action::Phase(0.))),
                )
                .child(
                    Button::secondary(p, "motion-end", t.end_clip)
                        .disabled(!timed)
                        .focus(self.h(107))
                        .on_click(cx, |v, _, _| v.playback(Action::Phase(1.))),
                ),
        );
        let count = format!("{}: {}", t.keys, leader.keys.len());
        let mut keys =
            row().child(div().id("key-count").role(Role::Label).aria_value(count.clone()).flex_1().child(count));
        for (id, name, icon, forward, index) in [
            ("key-prev", t.key_back, Icon::ArrowLeft, false, 108),
            ("key-next", t.key_next, Icon::ArrowRight, true, 109),
        ] {
            keys = keys.child(
                IconButton::new(p, id, icon, name)
                    .focus(self.h(index))
                    .disabled(!timed || leader.neighbour(player.time(player.leader), forward).is_none())
                    .on_click(cx, move |v, _, _| v.playback(Action::Key(forward))),
            );
        }
        body.push(column().child(keys).when(leader.keys.is_empty(), |d| d.child(note(p, "no-keys", t.no_keys))));
        body.push(
            column().px(px(sizes::FOCUS_RING_W)).child(t.speed).child(
                Slider::new(p, "motion-speed", t.speed, player.speed as f32, 0.25..=4.)
                    .step(0.25)
                    .page(0.5)
                    .state(self.transport.speed.clone())
                    .focus(self.h(110))
                    .disabled(!timed)
                    .text(format!("{}×", decimal(player.speed, lang)))
                    .on_change(cx, |v, n, _, _| v.playback(Action::Speed(n.into()))),
            ),
        );
        body.push(
            column().child(
                Switch::new(p, "motion-reverse", t.reverse, player.reverse)
                    .focus(self.h(111))
                    .disabled(!timed)
                    .on_click(cx, |v, _, _| v.playback(Action::Reverse(!v.motion.player.reverse))),
            ),
        );
        body.push(
            column().child(t.repeat).child(
                Segmented::new(
                    p,
                    "motion-repeat",
                    t.repeat,
                    [(Repeat::Once, t.once), (Repeat::Loop, t.loop_clip), (Repeat::Bounce, t.bounce)]
                        .into_iter()
                        .map(|(mode, label)| SegmentedOption::new(mode, label).disabled(!timed))
                        .collect(),
                    player.repeat,
                )
                .full(true)
                .focus_handles((112..=114).map(|i| self.h(i)).collect())
                .on_change(cx, |v, mode, _, _| v.playback(Action::Repeat(mode))),
            ),
        );
        let label =
            if self.mode == Mode::Compare { format!("{} {}", t.clips, side.label()) } else { t.clips.to_owned() };
        body.push(
            row()
                .flex_none()
                .justify_between()
                .pt(px(sizes::GAP_Y))
                .border_t_1()
                .border_color(p.border)
                .child(div().id("clips-title").role(Role::Label).aria_value(label.clone()).child(label))
                .child(
                    Button::ghost(p, "all-clips", t.all_clips)
                        .disabled(!ready || track.count == 0)
                        .focus(self.h(115))
                        .on_click(cx, move |v, _, _| {
                            let ids = (0..v.motion.player.tracks[side].count).collect();
                            v.playback(Action::Select(side, ids));
                        }),
                ),
        );
        if track.count == 0 {
            body.push(column().child(note(
                p,
                "clips-empty",
                if track.unavailable { t.no_playback } else { t.no_motion },
            )));
            return body;
        }
        if track.count > 6 {
            body.push(column().child(self.transport.search.clone()));
        }
        let ids = self.transport.ids(track);
        let pages = ids.len().div_ceil(transport::PAGE);
        let page = self.transport.page.min(pages.saturating_sub(1));
        if ids.is_empty() {
            body.push(column().child(note(p, "clips-no-match", t.nothing_found)));
        }
        for (i, &id) in ids.iter().skip(page * transport::PAGE).take(transport::PAGE).enumerate() {
            let chosen = track.selected.contains(&id);
            let title = clip_name(track, id);
            let full = if chosen { format!("{}: {title}", t.clip_selected) } else { title.clone() };
            let (icon, hint) = if chosen { (Icon::Minus, t.clip_remove) } else { (Icon::Plus, t.clip_add) };
            let mut item = column().child(
                row()
                    .child(
                        div()
                            .id(("clip-hint", id))
                            .min_w(px(0.))
                            .flex_1()
                            .child(
                                ListRow::at(p, format!("clip-{id}").into(), full)
                                    .label(title.clone())
                                    .tooltip("")
                                    .selected(chosen)
                                    .height(sizes::CONTROL_H)
                                    .focus(self.h(FIRST + i * 2))
                                    .disabled(!ready)
                                    .on_click(cx, move |v, _, _| v.playback(Action::Select(side, vec![id]))),
                            )
                            .tooltip(caption::panel_hint(p, title.clone())),
                    )
                    .child(
                        IconButton::at(p, format!("mix-{id}").into(), icon, format!("{hint}: {title}"))
                            .tooltip(format!("{hint} #{}", id + 1))
                            .focus(self.h(FIRST + i * 2 + 1))
                            .disabled(!ready || (chosen && track.selected.len() == 1))
                            .on_click(cx, move |v, _, _| {
                                let mut list = v.motion.player.tracks[side].selected.to_vec();
                                if chosen {
                                    list.retain(|&j| j != id);
                                } else {
                                    list.push(id);
                                    list.sort_unstable();
                                    list.dedup();
                                }
                                v.playback(Action::Select(side, list));
                            }),
                    ),
            );
            if let Some(&Some(limit)) = track.limits.get(id) {
                item = item.child(div().px(px(sizes::GAP_X)).child(note(
                    p,
                    format!("clip-warning-{id}"),
                    limitation(t, limit),
                )));
            }
            body.push(item);
        }
        if pages > 1 {
            let go = |v: &mut Viewer, to, w: &mut Window, cx: &mut Context<Viewer>| {
                v.transport.page = to;
                w.focus(&v.h(FIRST), cx);
                v.focus_transport(FIRST, usize::from(v.tools.explain));
                cx.notify();
            };
            body.push(
                row()
                    .flex_none()
                    .justify_between()
                    .child(
                        IconButton::new(p, "clips-before", Icon::ArrowLeft, t.previous_page)
                            .focus(self.h(116))
                            .disabled(page == 0)
                            .on_click(cx, move |v, w, cx| go(v, page.saturating_sub(1), w, cx)),
                    )
                    .child(
                        div()
                            .id("clip-page")
                            .role(Role::Label)
                            .aria_value(format!("{} {} {pages}", page + 1, t.of))
                            .child(format!("{} / {pages}", page + 1)),
                    )
                    .child(
                        IconButton::new(p, "clips-after", Icon::ArrowRight, t.next_page)
                            .focus(self.h(117))
                            .disabled(page + 1 >= pages)
                            .on_click(cx, move |v, w, cx| go(v, page + 1, w, cx)),
                    ),
            );
        }
        body
    }
}
