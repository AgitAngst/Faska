//! Сетка строит только видимые ряды. У ленты одна страница по ширине окна.
//! Ключи и пиксели у обоих представлений общие.

use super::*;
use crate::app::library::{CANCEL_CLEAR, MAX_VISIBLE};
use anvil_gpui::gpui::{AnyElement, App, Bounds, ScrollEvent, UniformListDecoration, WeakEntity, uniform_list};
use faska::library::{DEFAULT_CACHE_LIMIT_BYTES, Error};
use std::ops::Range;

/// Отдельный вызов после измерения строки: пробный запрос первой строки
/// от uniform_list не должен перенаправлять очередь в начало папки.
struct Visible(WeakEntity<Viewer>);

impl UniformListDecoration for Visible {
    fn compute(
        &self,
        rows: Range<usize>,
        _: Bounds<Pixels>,
        _: Point<Pixels>,
        _: Pixels,
        _: usize,
        w: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let _ = self.0.update(cx, |v, _| {
            let columns = v.library.columns;
            let range = rows.start * columns..(rows.end * columns).min(v.library.matches.len());
            let paths = range.take(MAX_VISIBLE).filter_map(|i| v.matched(i).map(|e| e.path.clone())).collect();
            v.visible_cards(paths, w);
        });
        div().size(px(0.)).into_any_element()
    }
}

pub(super) fn band(p: Palette) -> Div {
    row()
        .flex_none()
        .w_full()
        .px(px(sizes::BAR_PAD_X))
        .py(px(sizes::GAP_Y))
        .bg(p.surface)
        .border_b_1()
        .border_color(p.border)
}

impl Viewer {
    pub(super) fn favorite_toggle(&self, p: Palette, t: &Text, cx: &Context<Self>) -> impl IntoElement {
        let target = self.favorite_target();
        let saved = target.is_some_and(|path| self.is_favorite(path));
        Toggle::new(p, "favorite-model", if saved { t.favorite_remove } else { t.favorite_add }, saved)
            .focus(self.h(264))
            .label(if saved { t.favorite_on } else { t.favorite_off })
            .disabled(target.is_none() || self.library.busy)
            .on_click(cx, |v, _, cx| v.toggle_favorite(cx))
    }

    pub(super) fn library_notice(&self, p: Palette, t: &Text, cx: &Context<Self>) -> Option<Div> {
        if let Some(error) = &self.library.error {
            let text = match error {
                Error::Corrupt | Error::UnsupportedVersion { .. } => t.favorites_damaged,
                Error::Conflict => t.favorites_busy,
                Error::LimitExceeded => t.favorites_full,
                _ => t.favorites_error,
            };
            Some(
                band(p)
                    .child(Icon::Warning.element(px(18.), p.danger))
                    .child(div().flex_1().child(note(p, "favorite-failure", text)))
                    .child(
                        Button::secondary(p, "retry-favorites", t.retry)
                            .focus(self.h(273))
                            .on_click(cx, |v, _, cx| v.read_favorites(None, cx)),
                    )
                    .child(
                        IconButton::new(p, "hide-favorites-warning", Icon::Close, t.dismiss)
                            .focus(self.h(274))
                            .on_click(cx, |v, _, cx| {
                                v.library.error = None;
                                cx.notify();
                            }),
                    ),
            )
        } else if self.library.cache_error || self.library.progress.unavailable {
            Some(
                band(p)
                    .child(Icon::Warning.element(px(18.), p.danger))
                    .child(div().flex_1().child(note(p, "cache-failure", t.cache_error)))
                    .child(
                        Button::secondary(p, "retry-cache", t.retry)
                            .focus(self.h(273))
                            .disabled(self.library.cache_busy)
                            .on_click(cx, |v, _, cx| {
                                v.library.cache_error = false;
                                v.queue_thumbnails();
                                v.cache_operation(false, cx);
                            }),
                    ),
            )
        } else {
            None
        }
    }

    pub(super) fn cache_panel(&self, p: Palette, t: &Text, lang: Lang, cx: &Context<Self>) -> Div {
        let mut block = div().w_full().flex_none().flex().flex_col();
        let state = &self.library;
        if state.confirm_clear {
            return block.child(
                band(p)
                    .child(div().flex_1().child(note(p, "clear-what", t.cache_confirm)))
                    .child(Button::ghost(p, "cancel-clear", t.cancel).focus(self.h(CANCEL_CLEAR)).on_click(
                        cx,
                        |v, w, cx| {
                            v.library.confirm_clear = false;
                            w.focus(&v.h(271), cx);
                            cx.notify();
                        },
                    ))
                    .child(Button::danger(p, "clear-now", t.cache_do_clear).focus(self.h(272)).on_click(
                        cx,
                        |v, w, cx| {
                            w.focus(&v.h(267), cx);
                            v.cache_operation(true, cx);
                        },
                    )),
            );
        }
        let mut controls = band(p).child(Title::sized(p, "cache-title", t.cache_name, typography::BODY.size)).child(
            IconButton::new(p, "cache-info", Icon::Info, t.cache_info).focus(self.h(268)).on_click(cx, |v, _, cx| {
                v.library.cache_explain ^= true;
                cx.notify();
            }),
        );
        if state.cache_busy {
            controls = controls.child(Spinner::new(
                p,
                "reading-cache",
                if state.clearing { t.cache_clearing } else { t.loading },
            ));
        } else if let Some(stats) = state.stats {
            let size = |n| human_size(n, lang == Lang::En);
            let value = format!(
                "{} / {}  ·  {}: {}",
                size(stats.bytes),
                size(DEFAULT_CACHE_LIMIT_BYTES),
                t.cache_records,
                stats.entries
            );
            controls = controls.child(mono(p, "cache-size", value).color(p.text));
        }
        controls = controls
            .child(div().flex_1())
            .child(
                IconButton::new(p, "cache-recheck", Icon::Refresh, t.cache_read)
                    .focus(self.h(269))
                    .disabled(state.cache_busy)
                    .on_click(cx, |v, _, cx| v.cache_operation(false, cx)),
            )
            .child(
                Button::secondary(p, "clear-cache", t.cache_clear)
                    .focus(self.h(271))
                    .disabled(state.cache_busy)
                    .on_click(cx, |v, w, cx| {
                        v.library.confirm_clear = true;
                        w.focus(&v.h(CANCEL_CLEAR), cx);
                        cx.notify();
                    }),
            );
        block = block.child(controls);
        if state.cache_explain {
            block = block.child(band(p).child(note(p, "cache-details", t.cache_about)));
        }
        block
    }

    pub(super) fn folder_toolbar(&self, p: Palette, t: &Text, cx: &Context<Self>) -> impl IntoElement {
        let saved = self.showing_favorites();
        let selector = Segmented::new(
            p,
            "folder-source",
            t.folder_source,
            vec![SegmentedOption::new(false, t.folder), SegmentedOption::new(true, t.favorites).label(t.favorites)],
            saved,
        )
        .focus_handles(vec![self.h(265), self.h(266)])
        .on_change(cx, |v, saved, w, cx| v.choose_source(saved, w, cx));
        let mut label = div().min_w(px(0.)).flex_1().overflow_hidden();
        if let Some(folder) = self
            .favorite_target()
            .and_then(Path::parent)
            .filter(|_| saved)
            .or_else(|| self.folder.as_deref().filter(|_| !saved))
        {
            label = label.child(mono(p, "folder-path", folder.display().to_string()).color(p.weak).truncate(true));
        }
        let mut bar = band(p)
            .id("folder-toolbar")
            .role(Role::Toolbar)
            .aria_label(t.folder)
            .h(px(46.))
            .bg(p.card)
            .child(
                Button::secondary(p, "open", t.open)
                    .focus(self.h(6))
                    .disabled(self.fatal.is_some())
                    .on_click(cx, |v, _, cx| v.open_dialog(cx)),
            )
            .child(selector)
            .child(
                IconButton::new(p, "refresh-list", Icon::Refresh, t.refresh_folder)
                    .focus(self.h(REFRESH_FOLDER))
                    .disabled(if saved { self.library.busy } else { self.library.reading })
                    .on_click(cx, |v, _, cx| v.refresh_library(cx)),
            )
            .child(label);
        if !self.entries().is_empty() {
            let n = self.library.matches.len();
            let count = if n == self.entries().len() {
                n.to_string()
            } else {
                format!("{n} {} {}", t.of, self.entries().len())
            };
            bar = bar.child(note(p, "folder-count", count));
        }
        bar.child(self.favorite_toggle(p, t, cx))
            .child(
                Toggle::new(p, "manage-cache", t.cache_name, self.library.cache_open)
                    .label(t.cache)
                    .focus(self.h(267))
                    .on_click(cx, |v, _, cx| {
                        v.library.confirm_clear = false;
                        v.library.cache_open ^= true;
                        if v.library.cache_open {
                            v.cache_operation(false, cx);
                        }
                        cx.notify();
                    }),
            )
            .child(div().w(px(256.)).flex_none().child(self.search.clone()))
    }

    pub(super) fn folder_grid(
        &mut self,
        p: Palette,
        t: &'static Text,
        lang: Lang,
        w: &mut Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let saved = self.showing_favorites();
        let count = self.library.matches.len();
        if count == 0 {
            self.visible_cards(vec![], w);
            if (saved && self.library.busy) || (!saved && self.library.reading) {
                return div()
                    .flex_1()
                    .flex()
                    .justify_center()
                    .items_center()
                    .child(Spinner::new(p, "reading-folder", t.loading))
                    .into_any_element();
            }
            let (title, hint, open) = if !self.entries().is_empty() {
                (t.nothing_found, t.adjust_search, false)
            } else if saved {
                (t.favorites_empty, t.favorites_first, true)
            } else {
                (if self.folder.is_none() { t.folder } else { t.folder_empty }, t.folder_first, true)
            };
            return self.folder_message(p, t, cx, title, hint, open).into_any_element();
        }
        let size = w.viewport_size();
        let columns = (((f32::from(size.width) - 24.) / 188.) as usize).clamp(1, 12);
        if self.library.columns != columns {
            self.library.columns = columns;
            self.scroll_to_selection();
        }
        let height = (if saved { 198.0_f32 } else { 178.0_f32 }).max(f32::from(size.height) / 11.);
        let list = uniform_list(
            "folder-rows",
            count.div_ceil(columns),
            cx.processor(move |v, rows: Range<usize>, _, cx| {
                rows.map(|r| {
                    let mut line = div().w_full().h(px(height)).flex().flex_row().items_start().gap(px(12.)).pt(px(8.));
                    for i in r * columns..((r + 1) * columns).min(count) {
                        if let Some(entry) = v.matched(i) {
                            line = line.child(v.card(
                                p,
                                t,
                                lang == Lang::En,
                                &entry.path,
                                entry.bytes,
                                v.active_path() == Some(&entry.path),
                                i == v.folder_sel,
                                false,
                                cx,
                            ));
                        }
                    }
                    line
                })
                .collect()
            }),
        )
        .track_scroll(&self.library.scroll)
        .with_decoration(Visible(cx.weak_entity()))
        .size_full();
        div()
            .id("folder-scroll")
            .role(Role::Region)
            .aria_label(if saved { t.favorites } else { t.folder })
            .track_focus(&self.focus[FOLDER])
            .border_2()
            .border_color(p.bg)
            .focus_visible(move |style| style.border_color(p.accent_text))
            .on_mouse_down(MouseButton::Left, cx.listener(|v, _: &MouseDownEvent, w, cx| w.focus(&v.h(FOLDER), cx)))
            .flex_1()
            .min_h(px(0.))
            .w_full()
            .overflow_hidden()
            .px(px(sizes::BAR_PAD_X))
            .child(list)
            .into_any_element()
    }

    fn shift_strip(&mut self, delta: isize, cx: &mut Context<Self>) {
        let last = self.folder_entries.len().saturating_sub(self.library.strip_count);
        self.library.strip_from = self.library.strip_from.saturating_add_signed(delta).min(last);
        cx.notify();
    }

    pub(super) fn ribbon(&mut self, p: Palette, t: &Text, lang: Lang, w: &mut Window, cx: &Context<Self>) -> Div {
        let len = self.folder_entries.len();
        let width = f32::from(w.viewport_size().width);
        let buttons = len > ((width - 16.) / 136.) as usize;
        let count = (((width - if buttons { 92. } else { 16. }) / 136.) as usize).clamp(1, MAX_VISIBLE);
        if self.library.strip_count != count {
            self.library.strip_count = count;
            self.scroll_strip_to_active();
        }
        let start = self.library.strip_from.min(len.saturating_sub(count));
        let end = (start + count).min(len);
        self.library.strip_from = start;
        self.visible_cards(self.folder_entries[start..end].iter().map(|e| e.path.clone()).collect(), w);
        let mut strip = row().id("ribbon-scroll").flex_1().min_w(px(0.)).overflow_hidden().on_scroll(cx.listener(
            |v, e: &ScrollEvent, _, cx| {
                let d = e.delta.pixel_delta(px(16.));
                let sign = if d.x.abs() > d.y.abs() { d.x } else { d.y };
                if sign != px(0.) {
                    v.shift_strip(if sign < px(0.) { 1 } else { -1 }, cx);
                }
            },
        ));
        for entry in &self.folder_entries[start..end] {
            strip = strip.child(self.card(
                p,
                t,
                lang == Lang::En,
                &entry.path,
                entry.bytes,
                self.active_path() == Some(&entry.path),
                false,
                true,
                cx,
            ));
        }
        let mut bar =
            row().flex_none().w_full().px(px(12.)).py(px(8.)).bg(p.surface).border_t_1().border_color(p.border);
        if buttons {
            bar = bar.child(
                IconButton::new(p, "strip-back", Icon::ArrowLeft, t.strip_prev)
                    .focus(self.h(276))
                    .disabled(start == 0)
                    .on_click(cx, move |v, _, cx| v.shift_strip(-(count as isize), cx)),
            );
        }
        bar = bar.child(strip);
        if buttons {
            bar = bar.child(
                IconButton::new(p, "strip-forward", Icon::ArrowRight, t.strip_next)
                    .focus(self.h(277))
                    .disabled(end == len)
                    .on_click(cx, move |v, _, cx| v.shift_strip(count as isize, cx)),
            );
        }
        bar
    }
}
