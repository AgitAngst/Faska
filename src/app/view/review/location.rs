//! В правой колонке меняется только содержимое отчёта. Номера и кнопки
//! зависят от последнего показанного кадра, включая отказ при перелистывании.
use super::*;
use crate::app::locator::*;
use faska::asset::Target;
use faska::surface::Error;
use faska::surface::highlight::{Face, Failure};

fn problem(t: &Text, failure: Failure) -> &'static str {
    match failure {
        Failure::Instance => t.locate_no_node,
        Failure::Coordinate => t.locate_coord,
        Failure::Index => t.locate_index,
        Failure::Changed => t.locate_version,
        Failure::Surface(e) => match e {
            Error::Unsupported => t.surface_unsupported,
            Error::Geometry => t.surface_geometry,
            Error::Pose => t.surface_pose,
            Error::Limit => t.surface_limit,
            Error::Uv => t.surface_uv,
            Error::Map => t.surface_map,
            Error::Cancelled | Error::Render => t.locate_render,
        },
    }
}

impl Viewer {
    pub(super) fn location_fields(
        &self,
        visit: &Visit,
        p: Palette,
        t: &Text,
        ru: bool,
        cx: &Context<Self>,
    ) -> Vec<Div> {
        let g = &self.game;
        let side = visit.ticket.side;
        let shown = self.locator.shown();
        let busy = self.locator.busy();
        let back = if shown.is_none() && busy { t.cancel } else { t.locate_back };
        g.at(BACK, 1, 0);
        let mut body = vec![
            row()
                .flex_none()
                .justify_between()
                .child(
                    Button::secondary(p, "location-back", back)
                        .focus(self.h(BACK))
                        .on_click(cx, |v, w, cx| v.back_to_findings(w, cx)),
                )
                .child(
                    mono(
                        p,
                        "location-version",
                        format!("{} · #{}", side.label(), visit.ticket.versions[side].unwrap_or_default()),
                    )
                    .color(p.text),
                ),
        ];
        if let Some(e) = visit.problem {
            g.at(RETRY, 1, body.len());
            body.push(
                column().child(note(p, "location-error", problem(t, e)).color(tone(p, Status::Error))).child(
                    row().child(
                        Button::secondary(p, "location-retry", t.retry)
                            .focus(self.h(RETRY))
                            .on_click(cx, |v, w, cx| v.retry_visit(w, cx)),
                    ),
                ),
            );
        } else if shown.is_none() {
            body.push(row().flex_none().child(Spinner::new(p, "location-loading", t.locate_preparing)).child(note(
                p,
                "location-preparing",
                t.locate_preparing,
            )));
        }
        let Some(r) = g.scores[side].rows.get(visit.row) else { return body };
        body.push(
            column()
                .border_l_2()
                .border_color(tone(p, r.status))
                .pl(px(sizes::GAP_X))
                .child(mono(p, "location-code", r.code.clone()).color(p.text))
                .child(mono(p, "location-source", r.object.clone()).color(p.weak)),
        );
        let (Some(focus), Some(data)) = (shown, &visit.data) else { return body };
        let choice = focus.choice;
        let location = &data.locations[choice.place];
        let format = |i: usize| number(&i.to_string(), ru);
        for (index, name, prev, next, i, count) in [
            (PLACE, t.locate_place, t.locate_prev, t.locate_next, choice.place, data.locations.len()),
            (INSTANCE, t.locate_instance, t.instance_prev, t.instance_next, choice.instance, data.instances.len()),
        ] {
            let value = format!("{}: {} {} {}", name, format(i + 1), t.of, format(count));
            let mut pager = row().flex_none().justify_between();
            g.at(index, 2, body.len());
            for forward in [false, true] {
                let n = index + usize::from(forward);
                let enabled = if forward { i + 1 < count } else { i > 0 };
                let (icon, hint) = if forward { (Icon::ArrowRight, next) } else { (Icon::ArrowLeft, prev) };
                // В используемом наборе у недоступной кнопки нет свойства
                // IsEnabled в UI Automation. Причину сообщаем в имени.
                let hint = if !enabled {
                    format!("{hint}: {}", if forward { t.locate_end } else { t.locate_start })
                } else {
                    hint.to_owned()
                };
                let id = if index == PLACE { "place" } else { "instance" };
                if forward {
                    pager = pager.child(mono(p, format!("location-{id}"), value.clone()).color(p.text));
                }
                pager = pager.child(
                    IconButton::at(p, format!("location-step-{n}").into(), icon, hint)
                        .focus(self.h(n))
                        .disabled(!enabled || busy)
                        .on_click(cx, move |v, w, cx| {
                            if !enabled {
                                return;
                            }
                            let dest = if forward { i + 1 } else { i - 1 };
                            let mut change = choice;
                            if index == PLACE {
                                change.place = dest;
                                change.second = false;
                            } else {
                                change.instance = dest;
                            }
                            v.choose_location(change, cx);
                            if dest == 0 || dest + 1 == count {
                                w.focus(&v.h(index + usize::from(!forward)), cx);
                            }
                        }),
                );
            }
            body.push(pager);
            if index == PLACE && data.places.total > count as u64 {
                let text = format!(
                    "{}: {} {} {}",
                    t.locate_sample,
                    format(count),
                    t.of,
                    number(&data.places.total.to_string(), ru)
                );
                body.push(column().child(note(p, "location-sample", text)));
            }
            if index == PLACE
                && data.places.target == Target::Overlap
                && let Some(skip) = g.scores[side]
                    .rows
                    .iter()
                    .find(|row| row.code == "surface.uv_overlap_skipped" && row.object == r.object)
            {
                let reason = if ru { &skip.ru } else { &skip.en };
                body.push(column().child(note(p, "location-skipped", reason.clone())));
            }
        }
        if data.places.target == Target::Overlap {
            g.at(MEMBER, 2, body.len());
            body.push(
                column().child(
                    Segmented::new(
                        p,
                        "location-member",
                        t.locate_member,
                        vec![SegmentedOption::new(false, t.locate_first), SegmentedOption::new(true, t.locate_second)],
                        choice.second,
                    )
                    .full(true)
                    .focus_handles(vec![self.h(MEMBER), self.h(MEMBER + 1)])
                    .on_change(cx, move |v, second, _, cx| {
                        v.choose_location(faska::surface::highlight::Choice { second, ..choice }, cx)
                    }),
                ),
            );
        }
        if data.places.set.is_some() {
            g.at(SPACE, 2, body.len());
            body.push(
                column().child(
                    Segmented::new(
                        p,
                        "location-space",
                        t.locate_view,
                        vec![SegmentedOption::new(false, "3D"), SegmentedOption::new(true, "UV")],
                        choice.uv,
                    )
                    .full(true)
                    .focus_handles(vec![self.h(SPACE), self.h(SPACE + 1)])
                    .on_change(cx, move |v, uv, _, cx| {
                        v.choose_location(faska::surface::highlight::Choice { uv, ..choice }, cx)
                    }),
                ),
            );
        }
        let face = |f: Face| {
            format!("{} {} · {} {}", t.locate_face, format(f.number), t.locate_tri, format(f.triangle as usize))
        };
        let mut details = column()
            .border_t_1()
            .border_color(p.border)
            .pt(px(sizes::GAP_Y))
            .child(mono(
                p,
                "location-node",
                format!("{} {}", t.locate_node, format(data.instances[choice.instance].node)),
            ))
            .child(mono(p, "location-face", face(location.face)).color(if choice.second { p.weak } else { p.text }));
        if let Some(pair) = location.pair {
            details =
                details.child(mono(p, "location-pair", face(pair)).color(if choice.second { p.text } else { p.weak }));
        }
        if let Some([a, b]) = location.edge {
            details =
                details.child(mono(p, "location-edge", format!("{}: {} → {}", t.locate_edge, format(a), format(b))));
        }
        body.push(details);
        body.push(column().child(note(p, "location-reason", if ru { r.ru.clone() } else { r.en.clone() })));
        if let Some(result) = &g.results[side] {
            body.push(column().child(mono(p, "location-file", result.file.clone())));
            if g.scores[side].skipped != 0 {
                body.push(column().child(note(p, "location-partial", t.check_partial)));
            }
        }
        body
    }
}
