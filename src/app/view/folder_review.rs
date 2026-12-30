//! Проверка папки занимает место сетки, не меняя раскладку сцены.
use super::*;
use crate::app::game::Notice;
use anvil_gpui::Progress;
use anvil_gpui::gpui::{AnyElement, uniform_list};
use batch::Page;
use faska::review::display::{amount, number};
use faska::review::folder::{Filter, Model, Run};
use faska::review::{Limit, Policy, Profile, ProfileError};
use library::band;
use std::ops::Range;

fn column() -> Div {
    div().w_full().flex().flex_col().gap(px(sizes::GAP_Y))
}

fn fill() -> Div {
    div().flex_1().min_w(px(0.)).overflow_hidden()
}

pub(super) fn count_of(t: &Text, count: usize, total: usize, ru: bool) -> String {
    let count = number(&count.to_string(), ru);
    let total = number(&total.to_string(), ru);
    format!("{count} {} {total}", t.of)
}

fn progress(t: &Text, run: &Run, ru: bool) -> String {
    format!("{} {}", t.batch_done, count_of(t, run.counts().processed, run.models().len(), ru))
}

fn profile(t: &Text, rules: Profile, ru: bool) -> String {
    let limits = Limit::ALL
        .into_iter()
        .filter_map(|l| rules.limits[l as usize].map(|n| format!("{} ≤ {}", l.label(ru), number(&n.to_string(), ru))));
    let policies = Policy::ALL.into_iter().filter(|&p| rules.policies[p as usize]).map(|p| p.label(ru).to_owned());
    let parts = limits.chain(policies).collect::<Vec<_>>();
    if parts.is_empty() { t.batch_rules.to_owned() } else { parts.join("  ·  ") }
}

fn scope(t: &Text, query: &str) -> String {
    if query.trim().is_empty() { t.batch_all.to_owned() } else { format!("{}: «{}»", t.search, query) }
}

fn notice(t: &Text, message: Notice) -> &'static str {
    match message {
        Notice::Saved => t.batch_saved,
        Notice::File => t.check_write_failed,
        Notice::Exists => t.capture_exists,
        _ => t.check_failed,
    }
}

impl Viewer {
    pub(super) fn batch_commands(&self, p: Palette, t: &Text, ru: bool, cx: &Context<Self>) -> Div {
        let blocked = self.batch_block(t);
        let description = blocked.map_or_else(
            || format!("{}: {}", t.batch_included, number(&self.library.eligible.to_string(), ru)),
            str::to_owned,
        );
        let title = blocked
            .map_or_else(|| format!("{} · Ctrl+G", t.batch_prepare), |why| format!("{} · {why}", t.batch_prepare));
        let mut line = band(p)
            .child(
                Button::secondary_at(p, "batch-prepare".into(), title)
                    .label(t.batch_prepare)
                    .focus(self.h(batch::PREPARE))
                    .disabled(blocked.is_some())
                    .on_click(cx, Self::batch_prepare),
            )
            .child(fill().child(note(p, "batch-available", description).truncate(true)));
        if let Some(run) = &self.batch.run {
            let source = run.root.display().to_string();
            let title = format!("{} · {} · Ctrl+Shift+G", t.batch_back, source);
            line = line
                .child(fill().child(mono(p, "batch-last", source).truncate(true)))
                .child(mono(p, "batch-position", progress(t, run, ru)).color(p.text))
                .child(
                    Button::secondary_at(p, "batch-last-open".into(), title)
                        .label(t.batch_back)
                        .focus(self.h(batch::SUMMARY))
                        .on_click(cx, Self::batch_summary),
                );
        }
        line
    }

    pub(super) fn report_origin(&self, p: Palette, t: &Text, cx: &Context<Self>) -> Div {
        let messages = self.batch_differences(t);
        let mut line = band(p).child(
            Button::secondary(p, "batch-return", t.batch_back)
                .focus(self.h(batch::RETURN))
                .on_click(cx, Self::batch_summary),
        );
        if !messages.is_empty() {
            line = line
                .child(Icon::Warning.element(px(18.), p.warning))
                .child(fill().child(note(p, "batch-differences", messages.join(" ")).color(p.text)));
        } else if let Some(run) = &self.batch.run {
            line = line.child(fill().child(mono(p, "report-folder", run.root.display().to_string()).truncate(true)));
        }
        line
    }

    fn batch_heading(&self, p: Palette, t: &Text, title: &'static str, cx: &Context<Self>) -> Div {
        band(p)
            .bg(p.card)
            .child(
                Button::secondary(p, "batch-grid", t.batch_grid)
                    .focus(self.h(batch::GRID))
                    .on_click(cx, Self::batch_grid),
            )
            .child(separator(p))
            .child(Title::sized(p, "batch-title", title, typography::CARD_TITLE.size))
            .child(IconButton::new(p, "batch-info", Icon::Info, t.batch_info).focus(self.h(batch::INFO)).on_click(
                cx,
                |v, _, cx| {
                    v.batch.explain ^= true;
                    cx.notify();
                },
            ))
    }

    pub(super) fn batch_view(&self, p: Palette, t: &'static Text, ru: bool, cx: &Context<Self>) -> Div {
        // Иначе Esc сначала очистит поле, даже когда открыт текст по ⓘ.
        let base = div().w_full().flex_1().min_h(px(0.)).flex().flex_col().capture_key_down(cx.listener(
            |v, e: &KeyDownEvent, w, cx| {
                if e.keystroke.key == "escape"
                    && !v.help.is_open()
                    && !v.closing
                    && !v.selecting
                    && v.batch_key(e, w, cx)
                {
                    cx.stop_propagation();
                }
            },
        ));
        if self.batch.page == Page::Prepare {
            let heading = self
                .batch_heading(p, t, t.batch_title, cx)
                .child(div().flex_1())
                .child(div().w(px(288.)).child(self.search.clone()));
            return base.child(heading).child(self.batch_proposal(p, t, ru, cx));
        }
        let Some(run) = &self.batch.run else { return base };
        let mut body = base.child(self.batch_progress(run, p, t, ru, cx));
        if let Some(index) = run.current()
            && run.models()[index].result.is_none()
        {
            body = body.child(Progress::determinate(
                p,
                "folder-progress",
                t.batch_running,
                run.counts().processed as f32 / run.models().len() as f32,
            ));
        }
        let policy = if run.fallback { t.batch_fallback.to_owned() } else { profile(t, run.profile, ru) };
        let source = format!("{}  ·  {}", scope(t, &run.search), policy);
        let mut meta = column()
            .flex_none()
            .px(px(sizes::BAR_PAD_X))
            .py(px(sizes::GAP_Y))
            .bg(p.surface)
            .child(note(p, "batch-policy", source).truncate(!self.batch.explain));
        if self.batch.explain {
            meta = meta.child(note(p, "batch-count-hint", t.batch_count_hint));
        }
        if run.interrupted() {
            meta = meta.child(note(p, "batch-interrupted", t.batch_interrupted).color(p.text));
        }
        if let Some(message) = self.batch.message {
            meta = meta.child(note(p, "batch-notice", notice(t, message)).color(p.text));
        }
        body = body.child(meta).child(self.batch_filters(run, p, t, ru, cx));
        if run.visible().is_empty() {
            body.child(div().flex_1().flex().items_center().justify_center().child(note(p, "batch-none", t.batch_none)))
        } else {
            body.child(table_heading(p, t))
                .child(self.batch_list(run, p, t, ru, cx))
                .child(self.batch_selection(run, p, t, ru, cx))
        }
    }

    fn batch_proposal(&self, p: Palette, t: &Text, ru: bool, cx: &Context<Self>) -> Div {
        let n = self.library.eligible;
        let found = self.library.matches.len();
        let blocked = self.batch_block(t);
        let mut card = column()
            .max_w(px(760.))
            .flex_none()
            .px(px(sizes::BAR_PAD_X))
            .py(px(sizes::BAR_PAD_X))
            .rounded(px(sizes::RADIUS_CARD))
            .bg(p.card)
            .border_1()
            .border_color(p.border)
            .child(
                Title::sized_at(p, "scope-name".into(), scope(t, &self.query), typography::DIALOG_TITLE.size)
                    .truncate(true),
            )
            .child(
                mono(p, "scope-folder", self.folder.as_deref().unwrap_or(Path::new("")).display().to_string())
                    .truncate(true),
            );
        let mut counts = row().w_full().py(px(sizes::GAP_X)).gap(px(sizes::BAR_PAD_X));
        for (i, (label, value)) in
            [(t.batch_included, n), (t.batch_found, found), (t.batch_excluded, found.saturating_sub(n))]
                .into_iter()
                .enumerate()
        {
            let value = number(&value.to_string(), ru);
            counts = counts.child(
                div().flex_1().flex().flex_col().child(note(p, ("scope-label", i), label)).child(
                    div()
                        .id(("scope-value", i))
                        .role(Role::Label)
                        .aria_value(format!("{label}: {value}"))
                        .font(typography::DIALOG_TITLE.font())
                        .text_size(typography::DIALOG_TITLE.size_px())
                        .child(value),
                ),
            );
        }
        card = card.child(counts).child(note(p, "scope-formats", t.batch_formats)).child(
            div()
                .w_full()
                .border_t_1()
                .border_color(p.border)
                .mt(px(sizes::GAP_Y))
                .pt(px(sizes::GAP_X))
                .child(Title::sized(p, "scope-profile", t.check_local, typography::BODY.size)),
        );
        let mut actions = row().w_full().flex_wrap().pt(px(sizes::GAP_X)).justify_end();
        if !self.game.profile_busy {
            match self.game.template {
                Ok(rules) => {
                    card = card.child(note(p, "scope-policy", profile(t, rules, ru)).color(p.text));
                    actions = actions.child(
                        Button::primary(p, "batch-start", t.batch_start)
                            .focus(self.h(batch::START))
                            .disabled(blocked.is_some())
                            .on_click(cx, |v, w, cx| v.batch_start(false, w, cx)),
                    );
                }
                Err(error) => {
                    let message = match error {
                        ProfileError::Newer => t.batch_profile_newer,
                        ProfileError::Damaged => t.batch_profile_damaged,
                        _ => t.check_profile_error,
                    };
                    card = card.child(
                        row()
                            .child(Icon::Warning.element(px(18.), p.warning))
                            .child(fill().child(note(p, "scope-profile-error", message).color(p.text))),
                    );
                    actions = actions
                        .child(
                            Button::secondary(p, "batch-bypass", t.batch_without)
                                .focus(self.h(batch::START))
                                .disabled(blocked.is_some())
                                .on_click(cx, |v, w, cx| v.batch_start(true, w, cx)),
                        )
                        .child(Button::primary(p, "batch-reload", t.retry).focus(self.h(batch::RETRY)).on_click(
                            cx,
                            |v, w, cx| {
                                w.focus(&v.h(batch::GRID), cx);
                                v.load_limits(cx);
                            },
                        ));
                }
            }
        }
        if self.batch.explain {
            card = card.child(note(p, "scope-about", t.batch_hint));
        }
        if self.batch.run.is_some() {
            card = card.child(note(p, "scope-replaces", t.batch_replace));
        }
        if let Some(why) = blocked.or(self.batch.failed_start.then_some(t.check_failed)) {
            card = card.child(note(p, "scope-blocked", why).color(p.text));
        }
        div().flex_1().min_h(px(0.)).flex().flex_col().px(px(sizes::BAR_PAD_X)).py(px(sizes::BAR_PAD_X)).child(
            div()
                .id("batch-scope")
                .overflow_y_scroll()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .child(card.child(actions)),
        )
    }

    fn batch_progress(&self, run: &Run, p: Palette, t: &Text, ru: bool, cx: &Context<Self>) -> Div {
        let mut line = self
            .batch_heading(p, t, t.batch_summary, cx)
            .child(fill().child(mono(p, "batch-path", run.root.display().to_string()).truncate(true)))
            .child(mono(p, "batch-done", progress(t, run, ru)).color(p.text));
        if let Some(index) = run.current() {
            let model = &run.models()[index];
            let state = if run.stopping() {
                t.batch_stopping
            } else if model.result.is_some() {
                t.batch_rechecking
            } else {
                t.checking
            };
            line = line
                .when(run.stopping() || model.result.is_some(), |line| {
                    line.child(Spinner::new(p, "batch-working", state))
                })
                .child(fill().child(
                    note(p, "batch-current", format!("{} · {}", state, model.name())).color(p.text).truncate(true),
                ))
                .child(
                    Button::secondary(p, "batch-stop", t.cancel)
                        .focus(self.h(batch::CANCEL))
                        .disabled(run.stopping())
                        .on_click(cx, Self::batch_cancel),
                );
        } else {
            let state = if self.batch.saving {
                t.check_saving
            } else if run.remaining() == 0 {
                t.batch_completed
            } else {
                t.batch_cancelled
            };
            line = line.child(note(p, "batch-status", state).color(p.text)).child(
                Button::secondary(p, "batch-save", t.batch_export)
                    .focus(self.h(batch::SAVE))
                    .disabled(self.batch.saving)
                    .on_click(cx, Self::batch_export),
            );
        }
        line
    }

    fn batch_filters(&self, run: &Run, p: Palette, t: &Text, ru: bool, cx: &Context<Self>) -> Div {
        let c = run.counts();
        let options = Filter::ALL.map(|filter| {
            let (label, n) = match filter {
                Filter::All => (t.check_all, run.models().len()),
                Filter::Errors => (t.batch_errors, c.errors),
                Filter::Warnings => (t.batch_warnings, c.warnings),
                Filter::Skipped => (t.batch_skipped, c.skipped),
                Filter::Passed => (t.check_ready, c.passed),
                Filter::Unprocessed => (t.batch_missing, run.remaining()),
            };
            let n = number(&n.to_string(), ru);
            TabOption::new(format!("{label}: {n}")).label(format!("{label}  {n}"))
        });
        let filters = Tabs::new(p, "batch-filters", t.check_filter, options.into(), run.filter() as usize)
            .focus_handles((batch::FILTER..batch::LIST).map(|i| self.h(i)).collect())
            .on_select(cx, |v, i, _, cx| v.batch_filter(Filter::ALL[i], cx));
        band(p)
            .flex_wrap()
            .justify_between()
            .child(filters)
            .child(div().w(px(214.)).flex_none().child(self.batch.search.clone()))
    }

    fn batch_list(&self, run: &Run, p: Palette, t: &'static Text, ru: bool, cx: &Context<Self>) -> AnyElement {
        let id = run.id;
        let list = uniform_list(
            "batch-rows",
            run.visible().len(),
            cx.processor(move |v, rows: Range<usize>, _, cx| {
                let Some(run) = v.batch.run.as_ref().filter(|r| r.id == id) else { return Vec::new() };
                rows.filter_map(|pos| {
                    let i = *run.visible().get(pos)?;
                    Some(batch_row(run, i, p, t, ru, cx))
                })
                .collect()
            }),
        )
        .track_scroll(&self.batch.scroll)
        .size_full();
        div()
            .id("batch-list")
            .role(Role::Region)
            .aria_label(t.batch_summary)
            .track_focus(&self.focus[batch::LIST])
            .border_2()
            .border_color(p.bg)
            .focus_visible(move |style| style.border_color(p.accent_text))
            .flex_1()
            .min_h(px(0.))
            .w_full()
            .overflow_hidden()
            .child(list)
            .into_any_element()
    }

    fn batch_selection(&self, run: &Run, p: Palette, t: &Text, ru: bool, cx: &Context<Self>) -> Div {
        let Some(index) = run.selected() else { return div() };
        let model = &run.models()[index];
        let name = model.name();
        let mut detail = column().flex_1().min_w(px(0.)).child(mono(p, "batch-selected", name.clone()).color(p.text));
        if let Some(result) = &model.result {
            let full = if result.complete() { t.batch_complete } else { t.check_partial };
            let info = format!(
                "{}  ·  {}  ·  {}: {}  ·  {}: {}  ·  {}: {}",
                review::label(t, result.status),
                full,
                t.check_issues,
                number(&result.errors.to_string(), ru),
                t.batch_warnings_col,
                number(&result.warnings.to_string(), ru),
                t.check_skips,
                number(&result.skipped.to_string(), ru)
            );
            detail = detail.child(note(p, "batch-full", info));
            if let Some(issue) = &result.issue {
                detail = detail
                    .child(note(p, "batch-issue", format!("{} · {}", issue.code, issue.reason(ru))).color(p.text));
            }
        } else {
            detail = detail.child(note(p, "batch-not-checked", t.batch_missing));
        }
        let ready = model.result.is_some();
        band(p)
            .border_t_1()
            .bg(p.card)
            .child(detail)
            .child(
                Button::secondary_at(p, "batch-repeat".into(), format!("{}: {name}", t.batch_recheck))
                    .label(t.batch_recheck)
                    .focus(self.h(batch::RECHECK))
                    .disabled(!ready || run.current().is_some() || self.batch.saving)
                    .on_click(cx, Self::batch_recheck),
            )
            .child(
                Button::primary_at(p, "batch-report".into(), format!("{}: {name}", t.batch_open))
                    .label(t.batch_open)
                    .focus(self.h(batch::OPEN))
                    .disabled(!ready || self.tools.capturing || self.fatal.is_some())
                    .on_click(cx, Self::batch_report),
            )
    }
}

// Ширина числовых столбцов фиксирована, остаток отдаём имени файла.
const WIDTHS: [f32; 5] = [74., 86., 96., 136., 138.];

fn table_heading(p: Palette, t: &Text) -> Div {
    let mut header = band(p)
        .bg(p.card)
        .pl(px(sizes::BAR_PAD_X + 6.))
        .pr(px(sizes::BAR_PAD_X + 2.))
        .child(fill().child(note(p, "batch-name-col", t.name_label)))
        .child(div().flex_none().w(px(154.)).child(note(p, "batch-status-col", t.batch_status)));
    for (i, label) in [t.check_issues, t.batch_warnings_col, t.check_skips, t.batch_triangles, t.batch_texture]
        .into_iter()
        .enumerate()
    {
        header = header.child(row().w(px(WIDTHS[i])).flex_none().justify_end().child(note(p, ("batch-col", i), label)));
    }
    header
}

fn numbers(model: &Model, ru: bool) -> [String; 5] {
    let mut fields = std::array::from_fn(|_| "—".to_owned());
    if let Some(r) = &model.result {
        for (i, n) in [r.errors, r.warnings, r.skipped].into_iter().enumerate() {
            fields[i] = number(&n.to_string(), ru);
        }
        if let Some(m) = r.metrics {
            fields[3] =
                format!("{}{}", if m.estimated { "≈ " } else { "" }, amount(m.instance_triangles.into(), false, ru));
            fields[4] = amount(m.texture_memory.into(), true, ru);
        }
    }
    fields
}

fn batch_row(run: &Run, i: usize, p: Palette, t: &Text, ru: bool, cx: &Context<Viewer>) -> AnyElement {
    let id = run.id;
    let model = &run.models()[i];
    let name = model.name();
    let selected = run.selected() == Some(i);
    let mut status = t.batch_missing;
    let mut color = p.weak;
    let mut second = "";
    let mut reason = "";
    if let Some(result) = &model.result {
        status = review::label(t, result.status);
        color = if selected { p.text } else { review::tone(p, result.status) };
        if !result.complete() {
            second = t.check_partial;
        }
        if let Some(issue) = &result.issue {
            reason = issue.reason(ru);
        }
    }
    if run.current() == Some(i) {
        second = if run.stopping() {
            t.batch_stopping
        } else if model.result.is_some() {
            t.batch_rechecking
        } else {
            t.checking
        };
    }
    let fields = numbers(model, ru);
    let labels =
        [t.check_issues, t.batch_warnings_col, t.check_skips, Limit::Triangles.label(ru), Limit::Memory.label(ru)];
    let mut title = format!("{name} · {status}");
    for part in [second, reason].into_iter().filter(|s| !s.is_empty()) {
        title.push_str(" · ");
        title.push_str(part);
    }
    let mut main = row()
        .w_full()
        .child(fill().child(Title::sized_at(p, ("batch-file", i).into(), name, typography::BODY.size).truncate(true)))
        .child(div().flex_none().w(px(154.)).child(note(p, ("batch-outcome", i), status).color(color)));
    for (j, value) in fields.into_iter().enumerate() {
        title.push_str(&format!(" · {}: {value}", labels[j]));
        main = main.child(
            row()
                .w(px(WIDTHS[j]))
                .flex_none()
                .justify_end()
                .child(mono(p, format!("batch-{i}-{j}"), value).with_label(labels[j]).color(p.text).truncate(true)),
        );
    }
    let mut sub = row().w_full();
    if !second.is_empty() {
        sub = sub.child(note(p, ("batch-detail", i), second).color(p.text));
    }
    if !reason.is_empty() {
        sub = sub.child(fill().child(note(p, ("batch-reason", i), reason.to_owned()).truncate(true)));
    }
    div()
        .id(("batch-model", i))
        .role(Role::ListItem)
        .aria_selected(selected)
        .aria_label(title)
        .cursor_pointer()
        .flex()
        .flex_col()
        .justify_center()
        .w_full()
        .h(px(54.))
        .px(px(sizes::BAR_PAD_X))
        .overflow_hidden()
        .border_b_1()
        .border_color(p.border)
        .bg(if selected { p.raised } else { p.surface })
        .hover(move |s| s.bg(p.card))
        .on_click(cx.listener(move |v, _, w, cx| v.select_batch_row(id, i, w, cx)))
        .on_a11y_action(AccessibleAction::Click, {
            let weak = cx.weak_entity();
            move |_, _, cx| {
                let _ = weak.update_in(cx, |v, w, cx| v.select_batch_row(id, i, w, cx));
            }
        })
        .child(
            div()
                .flex()
                .flex_col()
                .w_full()
                .pl(px(2.))
                .border_l_2()
                .border_color(if selected { p.accent_text } else { p.surface })
                .child(main)
                .child(sub),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use anvil_gpui::{Accent, palette::contrast_ratio};

    #[test]
    fn large_folder_counts_follow_the_window_language() {
        assert_eq!(count_of(text::get(Lang::Ru), 1_002, 10_000, true), "1\u{a0}002 из 10\u{a0}000");
        assert_eq!(count_of(text::get(Lang::En), 1_002, 10_000, false), "1,002 of 10,000");
    }

    #[test]
    fn folder_row_text_contrast_including_selection_and_hover() {
        for dark in [false, true] {
            let p = Palette::new(dark, Accent::BLUE);
            for bg in [p.surface, p.raised, p.card] {
                for fg in [p.text, p.weak] {
                    assert!(contrast_ratio(fg, bg) >= 4.5, "dark={dark}");
                }
            }
        }
    }
}
