//! Строка сравнения и панели над нативным окном и справа от него.

use super::*;
use crate::capture;
use faska::compare::PickError;
use faska::shell::{ExplorerAction, RevealError, ShellError, supported_extensions};
use tools::{Dimensions, Message};

pub(super) fn capture_message(t: &Text, result: Result<(), capture::Error>) -> &'static str {
    match result {
        Ok(()) => t.capture_ready,
        Err(capture::Error::Capture) => t.capture_failed,
        Err(capture::Error::Changed) => t.capture_changed,
        Err(capture::Error::File) => t.capture_file,
        Err(capture::Error::Exists) => t.capture_exists,
        Err(capture::Error::Clipboard) => t.capture_buffer,
    }
}

fn value(x: f64, lang: Lang) -> String {
    let s = if x != 0. && !(0.001..1e7).contains(&x.abs()) {
        format!("{x:.3e}")
    } else {
        format!("{x:.3}").trim_end_matches('0').trim_end_matches('.').to_owned()
    };
    if lang == Lang::En { s } else { s.replace('.', ",") }
}

pub(super) fn distance(t: &Text, length: f64, lang: Lang) -> String {
    format!("≈ {} {}", value(length, lang), t.units)
}

fn group() -> Div {
    div().flex_none().w_full().flex().flex_col().gap(px(sizes::GAP_Y))
}

impl Viewer {
    pub(in crate::app) fn track_tools_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        for index in (56..=59)
            .chain(63..=65)
            .chain(68..tools::BOOK_FIRST + tools::PAGE)
            .chain(100..180)
            .chain(explorer::OPEN..=explorer::REMOVE)
            .chain(super::locator::SHOW..super::locator::END)
        {
            cx.on_focus(&self.focus[index], window, move |this, w, cx| {
                if w.last_input_was_keyboard() && this.tools.panel.is_some() {
                    let scroll = &this.tools.scroll;
                    let offset = usize::from(this.tools.explain);
                    match index {
                        56..=59 => scroll.scroll_to_item(offset + index - 56),
                        63..=65 => scroll.scroll_to_item(offset + index - 63),
                        74..=75 => {
                            let pos = this
                                .tools
                                .filtered_books()
                                .iter()
                                .position(|b| Some(b.id) == this.tools.selected_book)
                                .unwrap_or_default();
                            scroll.scroll_to_item(offset + 2 + pos % tools::PAGE);
                        }
                        76..=77 => scroll.scroll_to_bottom(),
                        100..=135 => this.focus_transport(index, offset),
                        136 => scroll.scroll_to_item(4 + usize::from(this.has_motion())),
                        137..=179 => scroll.scroll_to_item(this.game.focus_row(index) + offset),
                        explorer::OPEN => scroll.scroll_to_item(5 + usize::from(this.has_motion())),
                        explorer::REVEAL => scroll.scroll_to_item(offset),
                        explorer::REFRESH => scroll.scroll_to_item(offset + 1),
                        explorer::APPLY => scroll.scroll_to_item(offset + 2),
                        explorer::REMOVE => scroll.scroll_to_item(offset + 3),
                        super::locator::SHOW.. => scroll.scroll_to_item(this.game.focus_row(index) + offset),
                        tools::BOOK_FIRST.. => scroll.scroll_to_item(offset + 2 + index - tools::BOOK_FIRST),
                        _ => scroll.scroll_to_item(0),
                    }
                    cx.on_next_frame(w, |_, _, cx| cx.notify());
                }
            })
            .detach();
        }
    }

    pub(super) fn comparison_bar(&self, p: Palette, t: &Text, cx: &Context<Self>) -> Div {
        let paired = self.other.is_some();
        let can_open = self.fatal.is_none() && !self.selecting && !self.closing;
        let files =
            |side| {
                let (id, name, choose, button, focus, select) = match side {
                    Side::A => ("select-a", t.side_a, t.choose_a, "choose-a", 47, 66),
                    Side::B => ("select-b", t.side_b, t.choose_b, "choose-b", 48, 67),
                };
                let scene = self.scene_for(side);
                let mut slot = row().flex_1().min_w(px(0.)).gap(px(sizes::GAP_Y));
                if let Some(scene) = scene {
                    slot = slot
                        .child(
                            Toggle::new(p, id, name, self.selected_side() == side)
                                .focus(self.h(select))
                                .label(side.label())
                                .on_click(cx, move |v, w, cx| {
                                    v.select_side(side, cx);
                                    w.focus(&v.h(VIEWPORT), cx);
                                }),
                        )
                        .child(
                            div().min_w(px(0.)).flex_1().overflow_hidden().child(
                                mono(p, format!("{id}-file"), file_name(&scene.path)).color(p.text).truncate(true),
                            ),
                        )
                        .child(
                            IconButton::new(p, button, Icon::Folder, choose)
                                .focus(self.h(focus))
                                .disabled(!can_open)
                                .on_click(cx, move |v, _, cx| v.open_dialog_on(side, cx)),
                        );
                } else {
                    slot = slot.child(
                        Button::secondary(p, button, choose)
                            .focus(self.h(focus))
                            .disabled(!can_open)
                            .on_click(cx, move |v, _, cx| v.open_dialog_on(side, cx)),
                    );
                    if side == Side::A {
                        slot = slot.child(
                            div()
                                .min_w(px(0.))
                                .flex_1()
                                .overflow_hidden()
                                .child(note(p, "first-a", t.first_in_a).truncate(true)),
                        );
                    }
                }
                slot
            };
        let layout = Segmented::new(
            p,
            "compare-layout",
            t.compare_layout,
            vec![
                SegmentedOption::new(Display::Beside, t.beside).disabled(!paired),
                SegmentedOption::new(Display::Wipe, t.wipe).disabled(!paired),
                SegmentedOption::new(Display::Full(Side::A), t.solo_a).label("A").disabled(!paired),
                SegmentedOption::new(Display::Full(Side::B), t.solo_b).label("B").disabled(!paired),
            ],
            self.comparison.display,
        )
        .focus_handles((50..54).map(|i| self.h(i)).collect())
        .on_change(cx, |v, display, w, cx| {
            v.show_comparison(display, cx);
            if !w.last_input_was_keyboard() {
                w.focus(&v.h(VIEWPORT), cx);
            }
        });
        let mut bar = row()
            .id("comparison-bar")
            .role(Role::Toolbar)
            .aria_label(t.compare_files)
            .flex_none()
            .h(px(46.))
            .w_full()
            .child(
                row()
                    .id("pair")
                    .role(Role::Region)
                    .aria_label(t.select_side)
                    .flex_1()
                    .min_w(px(0.))
                    .child(files(Side::A))
                    .child(separator(p))
                    .child(files(Side::B)),
            )
            .child(
                Button::secondary(p, "swap", t.swap)
                    .focus(self.h(49))
                    .disabled(!paired || self.tools.pending())
                    .on_click(cx, |v, w, cx| {
                        v.swap_models(cx);
                        w.focus(&v.h(VIEWPORT), cx);
                    }),
            )
            .child(separator(p))
            .child(layout);
        if paired && self.comparison.display == Display::Wipe {
            let percent = f32::from(self.comparison.divider) / 100.;
            bar = bar.child(
                div().w(px(148.)).flex_none().child(
                    Slider::new(p, "divider", t.wipe_position, percent, 0.0..=100.0)
                        .step(1.)
                        .page(10.)
                        .text(format!("{percent:.0} %"))
                        .focus(self.h(54))
                        .state(self.divider_slider.clone())
                        .on_change(cx, |v, value, _, cx| {
                            v.end_visit();
                            v.invalidate_navigation();
                            v.comparison.divider = (value * 100.).round().clamp(0., 10_000.) as u16;
                            v.worker.send(Cmd::Compare(Some(v.comparison)));
                            cx.notify();
                        }),
                ),
            );
        }
        bar = bar.child(IconButton::new(p, "comparison-help", Icon::Info, t.compare_help).focus(self.h(55)).on_click(
            cx,
            |v, _, cx| {
                v.tools.compare_info ^= true;
                cx.notify();
            },
        ));
        let mut area = div()
            .w_full()
            .flex_none()
            .px(px(sizes::BAR_PAD_X))
            .bg(p.surface)
            .border_b_1()
            .border_color(p.border)
            .child(bar);
        if self.tools.compare_info {
            area = area.child(div().pb(px(sizes::GAP_Y)).child(note(p, "comparison-info", t.compare_info)));
        }
        area
    }

    pub(super) fn tools_panel(
        &self,
        p: Palette,
        t: &Text,
        lang: Lang,
        panel: Panel,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let (title, label, explanation) = match panel {
            Panel::Tools => (t.tools, t.watch_help, t.watch_info),
            Panel::Measure => (t.measure, t.measure_help, t.measure_info),
            Panel::Capture => (t.capture, t.capture_help, t.capture_info),
            Panel::Bookmarks => (t.bookmarks, t.book_help, t.book_info),
            Panel::Animation => (t.animation, t.motion_help, t.motion_info),
            Panel::Review if self.locator.visit.is_some() => (t.game_check, t.locate_help, t.locate_info),
            Panel::Review => (t.game_check, t.game_help, t.game_info),
            Panel::Explorer => (t.explorer, t.explorer_help, t.explorer_info),
        };
        let mut header = row().flex_none();
        if panel != Panel::Tools {
            header = header.child(
                IconButton::new(p, "tool-back", Icon::ArrowLeft, t.back_tools)
                    .focus(self.h(60))
                    .disabled(self.tools.capturing)
                    .on_click(cx, |v, w, cx| v.set_panel(Some(Panel::Tools), w, cx)),
            );
        }
        header =
            header.child(div().flex_1().child(Title::sized(p, "tool-title", title, typography::DIALOG_TITLE.size)));
        let info = IconButton::new(p, "tool-help", Icon::Info, label).focus(self.h(62)).on_click(cx, |v, _, cx| {
            v.game.why = None;
            v.tools.explain ^= true;
            v.tools.scroll.scroll_to_item(0);
            cx.notify();
        });
        let mut body = Vec::new();
        if self.tools.explain && panel != Panel::Tools {
            body.push(group().child(note(p, "tool-info", explanation)));
        }
        if panel == Panel::Tools {
            let mut watch = group().child(
                row()
                    .child(
                        div().flex_1().child(
                            Switch::new(p, "watch", t.watch, self.tools.watch.is_some())
                                .focus(self.h(56))
                                .on_click(cx, |v, _, cx| v.toggle_watch(cx)),
                        ),
                    )
                    .child(info),
            );
            if self.tools.explain {
                watch = watch.child(note(p, "watch-info", explanation));
            }
            body.push(watch);
            for (target, name, id, index) in [
                (Panel::Bookmarks, t.bookmarks, "bookmarks", 57),
                (Panel::Measure, t.measure, "measure", 58),
                (Panel::Capture, t.capture, "capture", 59),
                (Panel::Animation, t.animation, "motion", 100),
                (Panel::Review, t.game_check, "review", 136),
                (Panel::Explorer, t.explorer, "explorer", explorer::OPEN),
            ] {
                if target == Panel::Animation && !self.has_motion() {
                    continue;
                }
                body.push(
                    group().child(
                        Button::secondary(p, id, name)
                            .focus(self.h(index))
                            .on_click(cx, move |v, w, cx| v.set_panel(Some(target), w, cx)),
                    ),
                );
            }
            if let Some(scene) = self.selected_scene() {
                let label = if self.mode == Mode::Compare { self.selected_side().label() } else { t.name_label };
                body.push(
                    group()
                        .mt(px(sizes::GAP_Y))
                        .pt(px(sizes::SIDE_PAD_Y))
                        .border_t_1()
                        .border_color(p.border)
                        .child(note(p, "tools-file", label))
                        .child(mono(p, "tools-path", scene.path.display().to_string()).color(p.text)),
                );
            }
        } else {
            header = header.child(info);
            body.extend(match panel {
                Panel::Measure => self.measure_fields(p, t, lang, cx),
                Panel::Capture => self.capture_fields(p, t, cx),
                Panel::Bookmarks => self.book_fields(p, t, cx),
                Panel::Animation => self.animation_fields(p, t, lang, cx),
                Panel::Review => self.review_fields(p, t, lang, cx),
                Panel::Explorer => self.explorer_fields(p, t, cx),
                Panel::Tools => unreachable!(),
            });
        }
        header = header.child(
            IconButton::new(p, "tool-close", Icon::Close, t.close_tools)
                .focus(self.h(61))
                .disabled(self.tools.capturing)
                .on_click(cx, |v, w, cx| v.set_panel(None, w, cx)),
        );
        if let Some(message) = self.tools.message {
            let text = match message {
                Message::InvalidName => t.book_bad_name,
                Message::Profile => t.profile_error,
                Message::BookLimit => t.book_limit,
                Message::BookBusy => t.book_busy,
                Message::BookChanged => t.book_changed,
                Message::BookDamaged => t.book_damaged,
                Message::Saved => t.book_saved,
                Message::Renamed => t.book_renamed,
                Message::Removed => t.book_removed,
                Message::Capture(result) => capture_message(t, result),
            };
            let status = group().child(note(p, "tool-status", text));
            if panel == Panel::Bookmarks {
                body.insert(0, status);
            } else {
                body.push(status);
            }
        }
        div()
            .id("tool-panel")
            .role(Role::Region)
            .aria_label(title)
            .w(px(sizes::SIDE_PANEL_W + if panel == Panel::Review { sizes::FIELD_LABEL_W } else { 0. }))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(sizes::GAP_Y))
            .px(px(sizes::SIDE_PAD_X))
            .py(px(sizes::SIDE_PAD_Y))
            .bg(p.surface)
            .border_l_1()
            .border_color(p.border)
            .child(header)
            .child(
                div()
                    .id("tool-scroll")
                    .flex_1()
                    .min_h(px(0.))
                    .flex()
                    .flex_col()
                    .gap(px(sizes::GAP_Y))
                    .overflow_y_scroll()
                    .track_scroll(&self.tools.scroll)
                    .children(body),
            )
    }

    fn explorer_fields(&self, p: Palette, t: &Text, cx: &Context<Self>) -> Vec<Div> {
        let data = &self.explorer;
        let scene = self.selected_scene();
        let mut source = group();
        if let Some(scene) = scene {
            let name = if self.mode == Mode::Compare {
                format!("{}: {}", self.selected_side().label(), file_name(&scene.path))
            } else {
                file_name(&scene.path)
            };
            source = source.child(mono(p, "original-name", name).color(p.text).truncate(true));
        } else {
            source = source.child(note(p, "no-original", t.choose_model));
        }
        source = source.child(
            row().child(Icon::External.element(px(16.), p.weak)).child(
                Button::secondary(p, "explorer-reveal", t.explorer_reveal)
                    .focus(self.h(explorer::REVEAL))
                    .disabled(scene.is_none() || data.revealing)
                    .on_click(cx, |v, _, cx| v.reveal_file(cx)),
            ),
        );
        if let Some((path, error)) = &data.reveal
            && scene.is_some_and(|s| s.path == *path)
        {
            let reason = match error {
                RevealError::Missing => t.explorer_missing,
                RevealError::Shell => t.explorer_reveal_failed,
            };
            source = source.child(note(p, "reveal-failed", reason));
        }

        let state = data.state.as_ref();
        let installed = state.is_some_and(|s| !s.installed.is_empty());
        let conflict = state.is_some_and(|s| !s.conflicts.is_empty());
        let enabled = supported_extensions(self.extensions.iter().map(String::as_str));
        let mut menu = group().mt(px(sizes::GAP_Y)).pt(px(sizes::GAP_Y)).border_t_1().border_color(p.border).child(
            row()
                .justify_between()
                .child(Title::sized(p, "explorer-menu", t.explorer_menu, typography::BODY.size))
                .child(
                    IconButton::new(p, "explorer-refresh", Icon::Refresh, t.explorer_refresh)
                        .focus(self.h(explorer::REFRESH))
                        .disabled(data.busy)
                        .on_click(cx, |v, _, cx| v.explorer_action(None, cx)),
                ),
        );
        if data.busy {
            menu = menu.child(row().child(Spinner::new(p, "explorer-working", t.loading)).child(t.loading));
        } else if let Some(state) = state {
            let message = if state.moved {
                t.explorer_moved
            } else if data.applied == Some(ExplorerAction::Update) {
                t.explorer_updated
            } else if installed {
                t.explorer_on
            } else {
                t.explorer_off
            };
            menu = menu.child(note(p, "explorer-state", message));
            let formats = if installed { &state.installed } else { &enabled };
            if !formats.is_empty() {
                menu = menu.child(mono(p, "explorer-formats", formats.join(" ")).color(p.text));
            }
            if conflict {
                menu = menu
                    .child(note(p, "explorer-conflict", t.explorer_conflict))
                    .child(mono(p, "explorer-foreign", state.conflicts.join(" ")).color(p.text));
            }
        }
        if let Some(error) = &data.error {
            let text = match error {
                ShellError::Moved | ShellError::Conflict(_) | ShellError::NotInstalled | ShellError::Changed => {
                    t.explorer_changed
                }
                ShellError::Readers | ShellError::InvalidExtension(_) => t.explorer_readers,
                ShellError::InvalidExePath => t.explorer_exe,
                ShellError::Registry(_) => t.explorer_failed,
                ShellError::RollbackFailed => t.explorer_partial,
            };
            menu = menu.child(note(p, "explorer-error", text));
        } else if enabled.is_empty() && !data.busy {
            menu = menu.child(note(p, "explorer-no-formats", t.explorer_readers));
        }
        menu = menu.child(note(p, "explorer-account", t.explorer_user));
        let (action, label) = if installed {
            (ExplorerAction::Update, t.explorer_update)
        } else {
            (ExplorerAction::Install, t.explorer_install)
        };
        vec![
            source,
            menu,
            group().child(
                Button::secondary(p, "explorer-apply", label)
                    .focus(self.h(explorer::APPLY))
                    .disabled(state.is_none() || data.busy || conflict || enabled.is_empty())
                    .on_click(cx, move |v, _, cx| v.explorer_action(Some(action), cx)),
            ),
            group().child(
                Button::ghost(p, "explorer-remove", t.explorer_remove)
                    .focus(self.h(explorer::REMOVE))
                    .disabled(data.busy || !installed)
                    .on_click(cx, |v, _, cx| v.explorer_action(Some(ExplorerAction::Remove), cx)),
            ),
        ]
    }

    fn measure_fields(&self, p: Palette, t: &Text, lang: Lang, cx: &Context<Self>) -> Vec<Div> {
        let mut body = Vec::new();
        let enabled = self.tools.measuring;
        let label = if enabled { t.measure_stop } else { t.measure_distance };
        body.push(
            group().child(
                Toggle::new(p, "measure-distance", label, enabled)
                    .focus(self.h(63))
                    .disabled(!self.can_navigate())
                    .on_click(cx, |v, w, cx| v.toggle_measure(w, cx)),
            ),
        );
        body.push(
            group().child(
                Button::secondary(p, "measure-clear", t.measure_clear)
                    .focus(self.h(64))
                    .disabled(self.tools.line.is_none() && self.tools.pick_error.is_none())
                    .on_click(cx, |v, w, cx| {
                        v.clear_measurement();
                        w.focus(&v.h(VIEWPORT), cx);
                        cx.notify();
                    }),
            ),
        );
        let Some(scene) = self.selected_scene() else {
            body.push(group().child(note(p, "measure-empty", t.choose_model)));
            return body;
        };
        if enabled {
            let hint = match self.tools.pick_error {
                Some(PickError::Stale) => t.measure_stale,
                Some(PickError::Background) => t.measure_miss,
                Some(PickError::OtherModel) => t.measure_other,
                None if self.tools.line.is_some_and(|l| l.last.is_none()) => t.measure_second,
                None => t.measure_first,
            };
            body.push(group().child(note(p, "pick-hint", hint)));
        }
        if let Some(line) = self.tools.line
            && let Some(length) = line.length()
        {
            let mut text = distance(t, length, lang);
            if self.mode == Mode::Compare
                && let Some(owner) =
                    Side::BOTH.into_iter().find(|s| self.scene_for(*s).is_some_and(|m| m.version == line.version))
            {
                text = format!("{}: {text}", owner.label());
            }
            body.push(group().child(Title::sized_at(p, "distance".into(), text, typography::DIALOG_TITLE.size)));
        }
        let mut bounds = group()
            .pt(px(sizes::SIDE_PAD_Y))
            .border_t_1()
            .border_color(p.border)
            .child(Title::sized(p, "dimensions", t.dimensions, typography::CARD_TITLE.size))
            .child(mono(p, "dimensions-file", file_name(&scene.path)).color(p.weak));
        match self.tools.dimensions.get(&scene.version).copied().unwrap_or(Dimensions::Reading) {
            Dimensions::Reading => bounds = bounds.child(Spinner::new(p, "dimensions-read", t.loading)),
            Dimensions::Unsupported => bounds = bounds.child(note(p, "dimensions-unsupported", t.no_geometry)),
            Dimensions::Incomplete => bounds = bounds.child(note(p, "dimensions-partial", t.partial_geometry)),
            Dimensions::Size(size) => {
                for (axis, x) in ["X", "Y", "Z"].into_iter().zip(size) {
                    bounds = bounds.child(
                        row()
                            .justify_between()
                            .child(axis)
                            .child(mono(p, format!("size-{axis}"), value(x, lang)).with_label(axis).color(p.text)),
                    );
                }
                bounds = bounds.child(note(p, "model-units", t.units));
            }
        }
        body.push(bounds);
        body
    }

    fn capture_fields(&self, p: Palette, t: &Text, cx: &Context<Self>) -> Vec<Div> {
        let disabled = !self.can_navigate() || self.tools.capturing;
        let mut body = vec![
            group().child(
                Switch::new(p, "transparent", t.transparent_bg, self.tools.alpha)
                    .focus(self.h(63))
                    .disabled(disabled)
                    .on_click(cx, |v, _, cx| {
                        v.tools.alpha ^= true;
                        cx.notify();
                    }),
            ),
            group().child(
                Button::secondary(p, "save-png", t.save_png)
                    .focus(self.h(64))
                    .disabled(disabled)
                    .on_click(cx, |v, _, cx| v.capture(true, cx)),
            ),
            group().child(
                Button::secondary(p, "copy-image", t.copy_image)
                    .focus(self.h(65))
                    .disabled(disabled)
                    .on_click(cx, |v, _, cx| v.capture(false, cx)),
            ),
        ];
        if self.tools.capturing {
            body.push(row().child(Spinner::new(p, "capture-wait", t.capture_wait)).child(t.capture_wait));
        } else if self.scene.is_none() {
            body.push(group().child(note(p, "capture-empty", t.choose_model)));
        }
        body
    }

    fn book_fields(&self, p: Palette, t: &Text, cx: &Context<Self>) -> Vec<Div> {
        let mut body = Vec::new();
        if self.tools.books_busy {
            body.push(row().child(Spinner::new(p, "books-busy", t.loading)).child(t.loading));
            return body;
        }
        if self.tools.profile_unavailable {
            body.push(
                group().child(
                    Button::secondary(p, "retry-books", t.retry)
                        .focus(self.h(68))
                        .on_click(cx, |v, _, cx| v.refresh_books(cx)),
                ),
            );
            return body;
        }
        let action = self.tools.action;
        if action != BookAction::List {
            let deleting = matches!(action, BookAction::Delete(_));
            if deleting {
                body.push(group().child(Title::sized(p, "remove-title", t.remove_book, typography::CARD_TITLE.size)));
            }
            if let BookAction::Edit(id) | BookAction::Delete(id) = action
                && let Some(book) = self.tools.books.iter().find(|b| b.id == id)
            {
                body.push(
                    group()
                        .child(note(p, "book-confirm-name", book.name.clone()))
                        .child(mono(p, "book-confirm-file", book.path.display().to_string()).color(p.text)),
                );
            }
            if deleting {
                body.push(group().child(note(p, "remove-warning", t.remove_info)));
            } else {
                body.push(group().child(note(p, "name-label", t.book_name)).child(self.tools.name.clone()));
            }
            let confirm = if deleting {
                Button::danger(p, "confirm-remove", t.confirm_remove)
            } else {
                Button::primary(p, "save-book", t.save)
            };
            body.push(
                row()
                    .flex_none()
                    .justify_end()
                    .child(
                        Button::ghost(p, "cancel-book", t.cancel)
                            .focus(self.h(73))
                            .on_click(cx, |v, w, cx| v.book_action(BookAction::List, w, cx)),
                    )
                    .child(
                        confirm.focus(self.h(72)).disabled(action == BookAction::Add && !self.can_navigate()).on_click(
                            cx,
                            |v, w, cx| {
                                let name = v.tools.name.read(cx).text_value().to_owned();
                                v.save_book(&name, w, cx);
                            },
                        ),
                    ),
            );
            return body;
        }
        body.push(group().child(self.tools.filter.clone()));
        body.push(
            group().child(
                Button::secondary(p, "new-book", t.new_book)
                    .focus(self.h(68))
                    .disabled(!self.can_navigate())
                    .on_click(cx, |v, w, cx| v.book_action(BookAction::Add, w, cx)),
            ),
        );
        let books = self.tools.filtered_books();
        let pages = books.len().div_ceil(tools::PAGE);
        let page = self.tools.book_page.min(pages.saturating_sub(1));
        if books.is_empty() {
            let hint = if self.tools.books.is_empty() { t.book_empty } else { t.nothing_found };
            body.push(group().child(note(p, "empty-books", hint)));
        }
        for (i, book) in books.iter().skip(page * tools::PAGE).take(tools::PAGE).enumerate() {
            let id = book.id;
            let selected = self.tools.selected_book == Some(id);
            let mut block = group()
                .border_l_2()
                .border_color(if selected { p.accent } else { p.surface })
                .bg(if selected { p.card } else { p.surface })
                .px(px(sizes::GAP_Y))
                .child(
                    Button::ghost_at(
                        p,
                        format!("book-{id}").into(),
                        format!("{} — {}", book.name, book.path.display()),
                    )
                    .label(book.name.clone())
                    .focus(self.h(tools::BOOK_FIRST + i))
                    .on_click(cx, move |v, w, cx| v.open_book(id, w, cx)),
                )
                .child(
                    mono(p, format!("book-file-{id}"), book.path.display().to_string())
                        .color(p.weak)
                        .truncate(!selected),
                );
            if selected {
                if matches!(self.load, LoadState::Error(_)) && self.requested.as_ref() == Some(&book.path) {
                    block = block.child(note(p, "book-missing", t.book_missing));
                }
                block = block.child(
                    row()
                        .justify_end()
                        .child(
                            IconButton::new(p, "edit-book", Icon::Pencil, t.rename)
                                .focus(self.h(74))
                                .on_click(cx, move |v, w, cx| v.book_action(BookAction::Edit(id), w, cx)),
                        )
                        .child(
                            IconButton::new(p, "remove-book", Icon::Trash, t.remove)
                                .focus(self.h(75))
                                .on_click(cx, move |v, w, cx| v.book_action(BookAction::Delete(id), w, cx)),
                        ),
                );
            }
            body.push(block);
        }
        if pages > 1 {
            let turn = |v: &mut Viewer, to: usize, w: &mut Window, cx: &mut Context<Viewer>| {
                v.tools.book_page = to;
                v.tools.scroll.scroll_to_item(0);
                w.focus(&v.h(tools::BOOK_FIRST), cx);
                cx.notify();
            };
            body.push(
                row()
                    .justify_between()
                    .flex_none()
                    .child(
                        IconButton::new(p, "prev-books", Icon::ArrowLeft, t.previous_page)
                            .focus(self.h(76))
                            .disabled(page == 0)
                            .on_click(cx, move |v, w, cx| turn(v, page.saturating_sub(1), w, cx)),
                    )
                    .child(
                        div()
                            .id("books-page")
                            .role(Role::Label)
                            .aria_value(format!("{} {} {pages}", page + 1, t.of))
                            .child(format!("{} {} {pages}", page + 1, t.of)),
                    )
                    .child(
                        IconButton::new(p, "next-books", Icon::ArrowRight, t.next_page)
                            .focus(self.h(77))
                            .disabled(page + 1 == pages)
                            .on_click(cx, move |v, w, cx| turn(v, page + 1, w, cx)),
                    ),
            );
        }
        body
    }
}
