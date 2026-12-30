//! Правая колонка проверки: источник и версия всегда рядом с результатом.
use super::*;
use crate::app::game::{FIRST, LIMITS, Notice, PAGE, QUERY, Section, TABS};
use faska::asset::{Metrics, Status};
use faska::review::display::{amount, number, reading};
use faska::review::{Limit, Policy, ProfileError};
mod location;

fn column() -> Div {
    div().flex_none().w_full().flex().flex_col().gap(px(sizes::GAP_Y))
}

pub(super) fn label(t: &Text, status: Status) -> &'static str {
    match status {
        Status::Passed => t.check_ready,
        Status::Warning => t.check_warning,
        Status::Skipped => t.check_skipped,
        Status::Error => t.check_error,
        Status::NotApplicable => t.check_na,
    }
}

pub(super) fn tone(p: Palette, status: Status) -> Rgba {
    let color = match status {
        Status::Passed => p.success,
        Status::Error => p.danger,
        Status::Warning => p.warning,
        Status::Skipped | Status::NotApplicable => p.weak,
    };
    ensure_contrast(color, &[p.surface, p.card], 4.5)
}

fn sample(t: &Text, m: &Metrics, ru: bool) -> [(&'static str, u64); 19] {
    [
        (Limit::Triangles.label(ru), m.instance_triangles),
        (t.check_models, m.triangles),
        (t.check_vertices, m.instance_vertices),
        (t.check_points, m.vertices),
        (t.check_faces, m.faces),
        (t.check_instances, m.instances),
        (t.check_nodes, m.nodes),
        (t.check_meshes, m.meshes),
        (t.check_primitives, m.primitives),
        (Limit::Materials.label(ru), m.materials),
        (t.check_maps, m.textures),
        (t.check_map_uses, m.map_bindings),
        (Limit::Size.label(ru), m.max_texture_size),
        (Limit::Memory.label(ru), m.texture_memory),
        (t.check_bytes, m.texture_bytes),
        (t.check_uv, m.uv_sets),
        (t.check_detail, m.lod_chains),
        (Limit::Bones.label(ru), m.bones),
        (Limit::Influences.label(ru), m.max_influences),
    ]
}

impl Viewer {
    pub(super) fn review_fields(&self, p: Palette, t: &Text, lang: Lang, cx: &Context<Self>) -> Vec<Div> {
        if let Some(visit) = &self.locator.visit {
            return self.location_fields(visit, p, t, lang == Lang::Ru, cx);
        }
        let g = &self.game;
        let ru = lang == Lang::Ru;
        g.at(TABS, 3, 0);
        let mut body = vec![
            column().child(
                Segmented::new(
                    p,
                    "review-tabs",
                    t.game_sections,
                    vec![
                        SegmentedOption::new(Section::Summary, t.check_summary),
                        SegmentedOption::new(Section::Findings, t.check_rows),
                        SegmentedOption::new(Section::Profile, t.check_profile),
                    ],
                    g.section,
                )
                .full(true)
                .focus_handles((TABS..TABS + 3).map(|i| self.h(i)).collect())
                .on_change(cx, |v, tab, w, cx| v.review_section(tab, w, cx)),
            ),
        ];
        if let Some(message) = g.message {
            let text = match message {
                Notice::Failed => t.check_failed,
                Notice::Cancelled => t.check_cancelled,
                Notice::Copied => t.check_copied,
                Notice::Clipboard => t.capture_buffer,
                Notice::Saved => t.check_saved,
                Notice::File => t.check_write_failed,
                Notice::Exists => t.capture_exists,
                Notice::LimitsSaved => t.check_profile_saved,
            };
            body.push(column().child(note(p, "review-notice", text)));
        }
        if g.profile_busy || g.saving {
            body.push(column().child(Spinner::new(
                p,
                "review-io",
                if g.saving || g.profile_writing { t.check_saving } else { t.loading },
            )));
        }
        if let Some(problem) = g.problem.or_else(|| g.template.err()) {
            let text = match problem {
                ProfileError::Damaged => t.check_profile_damaged,
                ProfileError::Newer => t.check_profile_newer,
                ProfileError::Conflict => t.check_profile_conflict,
                ProfileError::Storage => t.check_profile_error,
                ProfileError::Range(_) => "",
            };
            if !text.is_empty() {
                let mut warning = column().child(note(p, "profile-error", text));
                if g.section == Section::Profile {
                    g.at(177, 1, body.len());
                    warning = warning.child(
                        Button::secondary(p, "profile-reload", t.check_profile_reload)
                            .focus(self.h(177))
                            .disabled(g.profile_busy)
                            .on_click(cx, |v, _, cx| v.load_limits(cx)),
                    );
                }
                body.push(warning);
            }
        }
        if g.section == Section::Profile {
            if !g.profile_busy {
                self.profile_fields(&mut body, p, t, ru, cx);
            }
            return body;
        }
        if self.tools.pending() {
            body.push(column().child(note(p, "review-loading", t.loading)));
            return body;
        }
        if self.tools.errors.0.is_some() || (self.mode == Mode::Compare && self.tools.errors.1.is_some()) {
            g.at(140, 1, body.len());
            body.push(
                column().child(
                    Switch::new(p, "review-failed-attempt", t.check_rejected_toggle, g.rejected)
                        .focus(self.h(140))
                        .disabled(self.scene.is_none())
                        .on_click(cx, |v, _, cx| {
                            v.game.rejected ^= true;
                            v.run_review();
                            cx.notify();
                        }),
                ),
            );
        }
        if g.checking {
            g.at(141, 1, body.len());
            body.push(row().flex_none().justify_between().child(Spinner::new(p, "reviewing", t.checking)).child(
                Button::secondary(p, "abort-review", t.cancel).focus(self.h(141)).on_click(cx, |v, w, cx| {
                    v.game.clear();
                    v.game.message = Some(Notice::Cancelled);
                    w.focus(&v.h(TABS), cx);
                    cx.notify();
                }),
            ));
            return body;
        }
        let Some(result) = &g.results[g.side] else {
            if self.scene.is_none() && self.failure_side().is_none() {
                body.push(column().child(note(p, "review-empty", t.empty)));
            } else {
                g.at(141, 1, body.len());
                body.push(column().child(Button::primary(p, "start-review", t.check_now).focus(self.h(141)).on_click(
                    cx,
                    |v, _, cx| {
                        v.run_review();
                        cx.notify();
                    },
                )));
            }
            return body;
        };
        let paired = g.results.0.is_some() && g.results.1.is_some();
        let score = &g.scores[g.side];
        let mut source = row().flex_none().justify_between();
        if paired {
            g.at(142, 2, body.len());
            source = source.child(
                Segmented::new(
                    p,
                    "review-side",
                    t.check_source,
                    vec![
                        SegmentedOption::new(Side::A, t.side_a).label("A"),
                        SegmentedOption::new(Side::B, t.side_b).label("B"),
                    ],
                    g.side,
                )
                .focus_handles(vec![self.h(142), self.h(143)])
                .on_change(cx, |v, side, _, cx| {
                    v.end_visit();
                    v.game.side = side;
                    v.game.reset_selection();
                    cx.notify();
                }),
            );
        }
        let state = if result.rejected { t.check_rejected } else { t.check_display };
        let version = format!("{state} · #{}", result.version);
        body.push(source.child(mono(p, "review-version", version).color(p.weak)));
        body.push(
            column().child(mono(p, "review-file", format!("{} · {}", g.side.label(), result.file)).color(p.text)),
        );
        let status = score.status();
        let mut headline = row()
            .flex_none()
            .justify_between()
            .child(mono(p, "review-status", label(t, status)).color(tone(p, status)));
        if score.skipped > 0 {
            headline = headline.child(note(p, "review-incomplete", t.check_partial));
        }
        body.push(headline);
        let counts = format!(
            "{}: {}  ·  {}: {}  ·  {}: {}",
            t.check_issues,
            number(&score.errors.to_string(), ru),
            t.check_warnings,
            number(&score.warnings.to_string(), ru),
            t.check_skips,
            number(&score.skipped.to_string(), ru)
        );
        body.push(column().child(note(p, "review-counts", counts)));
        g.at(144, 2, body.len());
        let mut actions = row().flex_none().justify_between().child(
            Button::secondary(p, "report-save", t.check_report)
                .focus(self.h(144))
                .disabled(g.saving || g.profile_busy)
                .on_click(cx, |v, _, cx| v.export_review(cx)),
        );
        if g.section == Section::Summary {
            actions = actions.child(Button::ghost(p, "review-again", t.check_again).focus(self.h(145)).on_click(
                cx,
                |v, w, cx| {
                    w.focus(&v.h(TABS), cx);
                    v.run_review();
                    cx.notify();
                },
            ));
            body.push(actions);
            if result.available {
                self.review_metrics(&mut body, p, t, ru);
            } else {
                body.push(column().child(note(p, "review-no-data", t.check_no_metrics)));
            }
        } else {
            let copy = format!("{} ({})", t.check_copy, g.selected.len());
            body.push(
                actions.child(
                    Button::secondary_at(p, "report-copy".into(), copy)
                        .focus(self.h(145))
                        .disabled(g.selected.is_empty())
                        .on_click(cx, |v, w, cx| v.copy_review(w, cx)),
                ),
            );
            self.findings(&mut body, p, t, ru, cx);
        }
        body
    }

    fn review_metrics(&self, body: &mut Vec<Div>, p: Palette, t: &Text, ru: bool) {
        let g = &self.game;
        let m = &g.results[g.side].as_ref().unwrap().report.metrics;
        let delta = match (&g.results.0, &g.results.1) {
            (Some(a), Some(b)) if a.available && b.available => Some((&a.report.metrics, &b.report.metrics)),
            _ => None,
        };
        if m.estimated || delta.is_some_and(|(a, b)| a.estimated || b.estimated) {
            body.push(column().child(note(p, "review-estimate", t.check_estimate)));
        }
        let profile = g.template.unwrap_or_default();
        let mut summary = column().border_t_1().border_color(p.border).pt(px(sizes::GAP_Y));
        if delta.is_some() {
            summary = summary.child(row().justify_between().child(t.check_local).child(t.check_difference));
        }
        let values = |m: &Metrics| sample(t, m, ru).into_iter().chain([(t.check_morphs, m.morphs), (t.clips, m.clips)]);
        let mut changes = delta.map(|(a, b)| values(a).zip(values(b)));
        for (i, (name, n)) in values(m).enumerate() {
            let memory = name == Limit::Memory.label(ru);
            let limit = Limit::ALL.into_iter().find(|l| l.label(ru) == name);
            let mut value = amount(n.into(), memory, ru);
            let mut color = p.text;
            if let Some(limit) = limit
                && let Some(bound) = profile.limits[limit as usize]
            {
                if limit.exceeded(m, bound) {
                    color = tone(p, Status::Warning);
                }
                value.push_str(&format!(" / {}", amount(bound.into(), false, ru)));
            }
            let mut metric = row()
                .justify_between()
                .child(div().flex_1().min_w(px(0.)).child(name))
                .child(mono(p, ("metric", i), value).with_label(name).color(color));
            if let Some(((_, a), (_, b))) = changes.as_mut().and_then(Iterator::next) {
                let shift = i128::from(b) - i128::from(a);
                let text = if shift == 0 {
                    "—".to_owned()
                } else {
                    format!("{}{}", if shift > 0 { "+" } else { "" }, amount(shift, memory, ru))
                };
                metric =
                    metric.child(mono(p, ("delta", i), text).with_label(&format!("{name}, {}", t.check_difference)));
            }
            summary = summary.child(metric);
        }
        body.push(summary);
    }

    fn findings(&self, body: &mut Vec<Div>, p: Palette, t: &Text, ru: bool, cx: &Context<Self>) {
        let g = &self.game;
        g.at(QUERY, 1, body.len());
        body.push(column().child(g.search.clone()));
        let mut filters =
            row().flex_wrap().flex_none().id("report-filters").role(Role::Group).aria_label(t.check_filter);
        g.at(149, 6, body.len());
        for (i, filter) in [
            None,
            Some(Status::Error),
            Some(Status::Warning),
            Some(Status::Skipped),
            Some(Status::Passed),
            Some(Status::NotApplicable),
        ]
        .into_iter()
        .enumerate()
        {
            let name = filter.map(|s| label(t, s)).unwrap_or(t.check_all);
            filters = filters.child(
                Toggle::at(p, format!("filter-{i}").into(), name, g.filter == filter)
                    .focus(self.h(149 + i))
                    .label(name)
                    .on_click(cx, move |v, _, cx| {
                        v.game.filter = filter;
                        v.game.reset_selection();
                        cx.notify();
                    }),
            );
        }
        body.push(column().child(filters));
        let filtered = g.filtered(ru);
        let pages = filtered.len().div_ceil(PAGE);
        let page = g.page.min(pages.saturating_sub(1));
        g.at(155, 1, body.len());
        let count = format!(
            "{} / {}",
            number(&filtered.len().to_string(), ru),
            number(&g.scores[g.side].rows.len().to_string(), ru)
        );
        body.push(
            row()
                .flex_none()
                .justify_between()
                .child(Switch::new(p, "show-reasons", t.check_why, g.reasons).focus(self.h(155)).on_click(
                    cx,
                    |v, _, cx| {
                        v.game.reasons ^= true;
                        cx.notify();
                    },
                ))
                .child(
                    div()
                        .id("result-count")
                        .role(Role::Label)
                        .aria_value(format!("{}: {count}", t.check_rows))
                        .child(count),
                ),
        );
        if filtered.is_empty() {
            body.push(column().child(note(p, "no-findings", t.nothing_found)));
        }
        for (slot, &i) in filtered.iter().skip(page * PAGE).take(PAGE).enumerate() {
            let r = &g.scores[g.side].rows[i];
            let caption = label(t, r.status);
            let chosen = g.selected.contains(&i);
            let action = if chosen { t.check_unselect } else { t.check_choose };
            let reason = if ru { &r.ru } else { &r.en };
            let value = reading(&r.value, &r.unit, ru);
            let value = if value.is_empty() { r.object.clone() } else { format!("{}  ·  {value}", r.object) };
            let msg = format!("{action}: {caption} · {} · {value} · {reason}", r.code);
            g.at(FIRST + slot, 1, body.len());
            let mut entry = column()
                .border_l_2()
                .border_color(tone(p, r.status))
                .pl(px(sizes::GAP_X))
                .bg(if chosen { p.card } else { p.surface })
                .child(
                    row()
                        .flex_wrap()
                        .justify_between()
                        .child(mono(p, format!("finding-code-{i}"), r.code.clone()).color(p.text))
                        .child(
                            Toggle::at(p, format!("select-row-{i}").into(), msg, chosen)
                                .label(caption)
                                .focus(self.h(FIRST + slot))
                                .on_click(cx, move |v, _, cx| {
                                    if !v.game.selected.remove(&i) {
                                        v.game.selected.insert(i);
                                    }
                                    v.game.message = None;
                                    cx.notify();
                                }),
                        ),
                )
                .child(mono(p, format!("finding-value-{i}"), value).color(p.weak));
            if g.reasons {
                entry = entry.child(note(p, format!("finding-why-{i}"), reason.clone()));
            }
            g.at(locator::SHOW + slot, 1, body.len());
            let hint = format!("{} · {}", r.code, r.object);
            if self.can_locate(i) {
                entry = entry.child(
                    row().child(
                        Button::secondary_at(p, format!("locate-{i}").into(), format!("{}: {hint}", t.locate))
                            .label(t.locate)
                            .focus(self.h(locator::SHOW + slot))
                            .disabled(self.tools.capturing)
                            .on_click(cx, move |v, w, cx| v.locate(i, w, cx)),
                    ),
                );
            } else {
                let reason = if g.results[g.side]
                    .as_ref()
                    .is_some_and(|r| r.rejected || Some(r.version) != self.versions()[g.side])
                {
                    t.locate_version
                } else if r.places.is_some() {
                    t.locate_wait
                } else if r.code.starts_with("budget.") {
                    t.locate_summary
                } else if r.status == Status::Skipped {
                    t.locate_skipped
                } else {
                    t.locate_none
                };
                entry = entry.child(
                    row()
                        .child(
                            IconButton::at(
                                p,
                                format!("why-location-{i}").into(),
                                Icon::Info,
                                format!("{}: {hint}", t.locate_why),
                            )
                            .focus(self.h(locator::SHOW + slot))
                            .on_click(cx, move |v, _, cx| {
                                v.tools.explain = false;
                                v.game.why = (v.game.why != Some(i)).then_some(i);
                                v.tools.scroll.scroll_to_item(v.game.focus_row(locator::SHOW + slot));
                                cx.notify();
                            }),
                        )
                        .when(g.why == Some(i), |d| d.child(div().flex_1().child(note(p, "no-location", reason)))),
                );
            }
            body.push(entry);
        }
        if pages > 1 {
            let go = |v: &mut Viewer, page, w: &mut Window, cx: &mut Context<Viewer>| {
                v.game.why = None;
                v.game.page = page;
                w.focus(&v.h(FIRST), cx);
                v.tools.scroll.scroll_to_item(v.game.focus_row(FIRST) + usize::from(v.tools.explain));
                cx.notify();
            };
            g.at(146, 2, body.len());
            body.push(
                row()
                    .flex_none()
                    .justify_between()
                    .child(
                        IconButton::new(p, "findings-before", Icon::ArrowLeft, t.previous_page)
                            .focus(self.h(146))
                            .disabled(page == 0)
                            .on_click(cx, move |v, w, cx| go(v, page.saturating_sub(1), w, cx)),
                    )
                    .child(
                        div()
                            .id("findings-page")
                            .role(Role::Label)
                            .aria_value(format!("{} {} {pages}", page + 1, t.of))
                            .child(format!("{} / {pages}", page + 1)),
                    )
                    .child(
                        IconButton::new(p, "findings-after", Icon::ArrowRight, t.next_page)
                            .focus(self.h(147))
                            .disabled(page + 1 >= pages)
                            .on_click(cx, move |v, w, cx| go(v, page + 1, w, cx)),
                    ),
            );
        }
    }

    fn profile_fields(&self, body: &mut Vec<Div>, p: Palette, t: &Text, ru: bool, cx: &Context<Self>) {
        let g = &self.game;
        let mut header = column().child(Title::sized(p, "profile-title", t.check_local, typography::CARD_TITLE.size));
        if self.tools.explain {
            header = header.child(note(p, "profile-hint", t.check_profile_hint));
        }
        body.push(header);
        for l in Limit::ALL {
            let i = l as usize;
            g.at(LIMITS + i, 1, body.len());
            let mut item = column().child(
                row()
                    .justify_between()
                    .child(l.label(ru))
                    .child(div().w(px(sizes::FIELD_LABEL_W + sizes::SIDE_PAD_X * 2.)).child(g.fields[i].clone())),
            );
            if g.problem == Some(ProfileError::Range(l)) {
                item = item.child(note(
                    p,
                    "budget-range",
                    format!("{} {}.", t.check_range, amount(l.max().into(), false, ru)),
                ));
            }
            body.push(item);
        }
        for rule in Policy::ALL {
            let i = rule as usize;
            g.at(170 + i, 1, body.len());
            body.push(
                column().child(
                    Switch::at(p, format!("rule-{}", rule.key()).into(), rule.label(ru), g.editing.policies[i])
                        .focus(self.h(170 + i))
                        .on_click(cx, move |v, _, cx| {
                            v.game.editing.policies[i] ^= true;
                            v.game.message = None;
                            cx.notify();
                        }),
                ),
            );
        }
        let repair = g.template == Err(ProfileError::Damaged);
        let submit = if repair {
            Button::danger(p, "profile-repair", t.check_profile_replace)
        } else {
            Button::primary(p, "profile-save", t.save)
        };
        g.at(175, 2, body.len());
        body.push(
            row()
                .flex_none()
                .justify_between()
                .child(Button::ghost(p, "profile-clear", t.check_profile_reset).focus(self.h(175)).on_click(
                    cx,
                    |v, w, cx| {
                        v.game.message = None;
                        v.fill_limits(Default::default(), w, cx);
                    },
                ))
                .child(
                    submit
                        .focus(self.h(176))
                        .disabled(g.template.is_err() && !repair)
                        .on_click(cx, move |v, w, cx| v.save_limits(repair, w, cx)),
                ),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anvil_gpui::{Accent, palette::contrast_ratio};

    #[test]
    fn status_text_contrast_on_both_backgrounds() {
        for dark in [true, false] {
            let p = Palette::new(dark, Accent::BLUE);
            for status in [Status::Passed, Status::Warning, Status::Error, Status::Skipped, Status::NotApplicable] {
                for bg in [p.surface, p.card] {
                    assert!(contrast_ratio(tone(p, status), bg) >= 4.5, "{status:?}, dark={dark}");
                }
            }
        }
    }
}
