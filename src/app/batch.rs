//! Сетка, подготовка и сводка используют одно окно. У сводки собственные
//! поиск, прокрутка и выбор. Отчёт привязан к конкретному открытию стороны A.

use super::*;
use anvil_gpui::Palette;
use anvil_gpui::gpui::{ScrollStrategy, UniformListScrollHandle};
use faska::review::folder::{Filter, Run, Scope};
use game::Notice;

pub(super) const PREPARE: usize = locator::END;
pub(super) const SUMMARY: usize = PREPARE + 1;
pub(super) const GRID: usize = SUMMARY + 1;
pub(super) const INFO: usize = GRID + 1;
pub(super) const RETRY: usize = INFO + 1;
pub(super) const START: usize = RETRY + 1;
pub(super) const CANCEL: usize = START + 1;
pub(super) const SAVE: usize = CANCEL + 1;
pub(super) const QUERY: usize = SAVE + 1;
pub(super) const FILTER: usize = QUERY + 1;
pub(super) const LIST: usize = FILTER + Filter::ALL.len();
pub(super) const RECHECK: usize = LIST + 1;
pub(super) const OPEN: usize = RECHECK + 1;
pub(super) const RETURN: usize = OPEN + 1;
pub(super) const END: usize = RETURN + 1;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Page {
    Grid,
    Prepare,
    Summary,
}

struct Link {
    run: u64,
    index: usize,
    loading: Option<u64>,
}

pub(super) struct Batch {
    pub page: Page,
    pub run: Option<Run>,
    pub search: Entity<TextInput>,
    pub scroll: UniformListScrollHandle,
    pub explain: bool,
    pub saving: bool,
    pub message: Option<Notice>,
    pub failed_start: bool,
    link: Option<Link>,
    grid_focus: Option<FocusHandle>,
}

impl Batch {
    pub fn new(handles: &[FocusHandle], p: Palette, t: &text::Text, cx: &mut Context<Viewer>) -> Self {
        let weak = cx.weak_entity();
        let submit = weak.clone();
        let search = cx.new(|_| {
            TextInput::search(p, t.batch_search, t.name_label, t.clear_search, handles[QUERY].clone())
                .element_id("batch-search".into())
                .shortcut(&["Ctrl", "F"])
                .on_change(move |s, _, cx| {
                    let weak = weak.clone();
                    let query = s.to_owned();
                    cx.defer(move |cx| {
                        let _ = weak.update(cx, |v, cx| {
                            if let Some(run) = &mut v.batch.run
                                && run.query() != query
                                && v.batch.search.read(cx).text_value() == query
                            {
                                run.show(run.filter(), query);
                                v.batch.reveal();
                                cx.notify();
                            }
                        });
                    });
                })
                .on_submit(move |_, w, cx| {
                    let weak = submit.clone();
                    w.defer(cx, move |w, cx| {
                        let _ = weak.update(cx, |v, cx| v.focus_batch_list(w, cx));
                    });
                })
        });
        Self {
            page: Page::Grid,
            run: None,
            search,
            scroll: UniformListScrollHandle::default(),
            explain: false,
            saving: false,
            message: None,
            failed_start: false,
            link: None,
            grid_focus: None,
        }
    }

    pub fn busy(&self) -> bool {
        self.run.as_ref().and_then(Run::current).is_some()
    }

    pub fn linked(&self) -> bool {
        self.link.is_some()
    }

    pub fn accept_load(&mut self, side: Side, seq: u64) {
        if let Some(link) = &mut self.link
            && side == Side::A
            && link.loading == Some(seq)
        {
            link.loading = None;
        }
    }

    pub fn reveal(&self) {
        if let Some(run) = &self.run
            && let Some(i) = run.selected()
            && let Ok(pos) = run.visible().binary_search(&i)
        {
            self.scroll.scroll_to_item(pos, ScrollStrategy::Nearest);
        }
    }
}

impl Viewer {
    pub(super) fn batch_block(&self, t: &text::Text) -> Option<&'static str> {
        if self.batch.saving {
            Some(t.check_saving)
        } else if self.batch.busy() {
            Some(t.batch_running)
        } else if self.showing_favorites() {
            Some(t.batch_favorites)
        } else if self.folder.is_none() {
            Some(t.folder_first)
        } else if self.library.reading {
            Some(t.batch_reading)
        } else if self.library.eligible == 0 {
            Some(t.batch_empty)
        } else if self.game.profile_busy {
            Some(t.batch_profile_busy)
        } else {
            None
        }
    }

    pub(super) fn batch_prepare(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.mode != Mode::Folder || self.batch_block(text::get(KitSettings::of(cx).language)).is_some() {
            return;
        }
        self.batch.grid_focus = w.focused(cx);
        self.batch.page = Page::Prepare;
        self.batch.explain = false;
        self.batch.failed_start = false;
        self.library.confirm_clear = false;
        if !self.game.loaded {
            self.load_limits(cx);
        }
        w.focus(&self.focus[GRID], cx);
        cx.notify();
    }

    pub(super) fn batch_start(&mut self, fallback: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.closing
            || self.mode != Mode::Folder
            || self.batch.page != Page::Prepare
            || self.batch_block(text::get(KitSettings::of(cx).language)).is_some()
            || !self.game.loaded
            || fallback != self.game.template.is_err()
            || self.query != self.search.read(cx).text_value()
        {
            return;
        }
        let Some(root) = self.folder.clone() else { return };
        let scope = Scope::from_grid(&root, &self.folder_entries, &self.library.matches, self.showing_favorites());
        let id = self.batch.run.as_ref().map_or(1, |run| run.id.wrapping_add(1));
        self.ensure_review_service();
        let run = self
            .game
            .service
            .as_ref()
            .and_then(|service| Run::start(service, id, root, self.query.clone(), scope, self.game.template.ok()));
        if let Some(run) = run {
            self.batch.run = Some(run);
            self.batch.message = None;
            self.batch.scroll = UniformListScrollHandle::default();
            self.batch.search.update(cx, |field, cx| field.set_value("", w, cx));
            self.batch.page = Page::Summary;
            self.batch.explain = false;
            w.focus(&self.focus[LIST], cx);
        } else {
            self.batch.failed_start = true;
        }
        cx.notify();
    }

    pub(super) fn batch_grid(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.batch.page = Page::Grid;
        self.batch.explain = false;
        let focus = self
            .batch
            .grid_focus
            .take()
            .filter(|h| *h != self.focus[view::FOLDER] || !self.library.matches.is_empty())
            .filter(|h| {
                *h != self.focus[PREPARE] || self.batch_block(text::get(KitSettings::of(cx).language)).is_none()
            });
        w.focus(focus.as_ref().unwrap_or(&self.search_focus), cx);
        cx.notify();
    }

    pub(super) fn batch_summary(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(run) = &self.batch.run else { return };
        let from_report =
            self.batch.link.as_ref().is_some_and(|link| link.run == run.id && run.selected() == Some(link.index));
        if self.mode == Mode::Folder && self.batch.page == Page::Grid {
            self.batch.grid_focus = w.focused(cx);
        }
        self.set_mode(Mode::Folder, w, cx);
        self.batch.explain = false;
        self.batch.page = Page::Summary;
        if from_report {
            w.focus(&self.focus[OPEN], cx);
        } else {
            self.focus_batch_list(w, cx);
        }
        cx.notify();
    }

    pub(super) fn receive_batch(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let (Some(run), Some(service)) = (&mut self.batch.run, &self.game.service) else { return };
        let old = run.selected();
        let busy = run.current().is_some();
        run.receive(service);
        if !busy || self.mode != Mode::Folder || self.batch.page != Page::Summary || self.help.is_open() {
            return;
        }
        let changed = old != run.selected();
        let focused = w.focused(cx);
        if (run.current().is_none() && focused.as_ref() == Some(&self.focus[CANCEL]))
            || (changed && [LIST, RECHECK, OPEN].iter().any(|&i| focused.as_ref() == Some(&self.focus[i])))
        {
            self.focus_batch_list(w, cx);
        } else if changed {
            self.batch.reveal();
        }
    }

    pub(super) fn batch_cancel(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let (Some(run), Some(service)) = (&mut self.batch.run, &self.game.service) {
            run.cancel(service);
            self.focus_batch_list(w, cx);
            cx.notify();
        }
    }

    pub(super) fn batch_recheck(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.closing || self.batch.busy() || self.batch.saving {
            return;
        }
        self.ensure_review_service();
        let Some(run) = &mut self.batch.run else { return };
        let Some(index) = run.selected().filter(|&i| run.models()[i].result.is_some()) else { return };
        let ok = self.game.service.as_ref().is_some_and(|s| run.recheck(index, s));
        self.batch.message = (!ok).then_some(Notice::Failed);
        self.focus_batch_list(w, cx);
        cx.notify();
    }

    pub(super) fn batch_export(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.closing || self.selecting || self.batch.saving {
            return;
        }
        let Some(run) = &self.batch.run else { return };
        let Some(data) = run.export(KitSettings::of(cx).language == Lang::Ru) else { return };
        // На время записи Anvil исключает обе кнопки из дерева фокуса.
        // После закрытия диалога должны сразу работать Esc и Ctrl+F.
        if self.focus[SAVE].is_focused(w) || self.focus[RECHECK].is_focused(w) {
            self.focus_batch_list(w, cx);
        }
        self.batch.saving = true;
        self.batch.message = None;
        self.save_json(
            run.root.clone(),
            "folder-review.json",
            move || data.json(),
            |v, message| {
                v.batch.saving = false;
                v.batch.message = message;
            },
            cx,
        );
    }

    pub(super) fn batch_filter(&mut self, filter: Filter, cx: &mut Context<Self>) {
        if let Some(run) = &mut self.batch.run {
            run.show(filter, run.query().to_owned());
            self.batch.reveal();
            cx.notify();
        }
    }

    pub(super) fn focus_batch_list(&self, w: &mut Window, cx: &mut Context<Self>) {
        if self.batch.page == Page::Summary
            && let Some(run) = &self.batch.run
        {
            let target = if run.selected().is_some() { LIST } else { FILTER + run.filter() as usize };
            self.batch.reveal();
            w.focus(&self.focus[target], cx);
            cx.notify();
        }
    }

    pub(super) fn select_batch_row(&mut self, id: u64, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(run) = &mut self.batch.run
            && self.batch.page == Page::Summary
            && run.id == id
        {
            run.select(index);
            self.focus_batch_list(w, cx);
        }
    }

    pub(super) fn batch_report(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.batch.page != Page::Summary || self.closing || self.tools.capturing || self.fatal.is_some() {
            return;
        }
        let Some(run) = &self.batch.run else { return };
        let Some(index) = run.selected().filter(|&i| run.models()[i].result.is_some()) else { return };
        let id = run.id;
        let path = run.models()[index].path.clone();
        self.set_mode(Mode::View, w, cx);
        // Обычное открытие карточки вправе оставить уже показанную версию.
        // Переход к отчёту всегда заново читает модель и её зависимости.
        self.open_on(Side::A, path, None, cx);
        self.batch.link = Some(Link { run: id, index, loading: Some(self.seq) });
        self.set_panel(Some(tools::Panel::Review), w, cx);
        self.game.section = game::Section::Findings;
        w.focus(&self.focus[game::TABS + 1], cx);
        cx.notify();
    }

    pub(super) fn follow_batch_load(&mut self, side: Side, path: &Path, seq: u64) {
        if side == Side::A
            && let Some(link) = &mut self.batch.link
        {
            if self.batch.run.as_ref().is_some_and(|run| run.id == link.run && run.models()[link.index].path == path) {
                link.loading = Some(seq);
            } else {
                self.batch.link = None;
            }
        }
    }

    pub(super) fn leave_batch_report(&mut self) {
        if let Some(link) = self.batch.link.take()
            && let Some(seq) = link.loading
            && self.tools.pending.0.as_ref().is_some_and(|pending| pending.seq == seq)
            && self.worker.cancel_unpublished(Side::A, seq, self.seq + 1)
        {
            self.seq += 1;
            self.tools.pending.0 = None;
            self.update_load_status();
        }
    }

    pub(super) fn batch_differences(&self, t: &text::Text) -> Vec<&'static str> {
        let mut text = Vec::new();
        let (Some(link), Some(run)) = (&self.batch.link, &self.batch.run) else { return text };
        if link.run != run.id || link.loading.is_some() {
            return text;
        }
        let model = &run.models()[link.index];
        let previous = model.result.as_ref().and_then(|r| r.fingerprint);
        let current = self
            .review_source(Side::A)
            .filter(|s| s.rejected.is_some() || self.scene.as_ref().is_some_and(|a| a.path == model.path))
            .and_then(|s| s.snapshot)
            .and_then(|s| s.copy_fingerprint());
        match (previous, current) {
            (Some(a), Some(b)) if a != b => text.push(t.batch_changed),
            (None, _) | (_, None) => text.push(t.batch_unknown),
            _ => {}
        }
        if !self.game.profile_busy && self.game.template.unwrap_or_default() != run.profile {
            text.push(t.batch_limits_changed);
        }
        text
    }

    pub(super) fn batch_key(&mut self, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let k = &event.keystroke;
        let key = k.key.to_lowercase();
        let key = key.as_str();
        if self.batch.linked() && k.modifiers.alt && key == "left" {
            self.batch_summary(w, cx);
            return true;
        }
        if self.mode != Mode::Folder {
            return false;
        }
        let ctrl = k.modifiers.control && !k.modifiers.alt;
        if self.batch.page == Page::Grid {
            if ctrl && matches!(key, "g" | "п") {
                if k.modifiers.shift || self.batch.busy() {
                    self.batch_summary(w, cx);
                } else {
                    self.batch_prepare(w, cx);
                }
                return true;
            }
            return false;
        }
        if key == "escape" {
            if self.batch.explain {
                self.batch.explain = false;
                w.focus(&self.focus[INFO], cx);
                cx.notify();
            } else {
                self.batch_grid(w, cx);
            }
            return true;
        }
        if ctrl && matches!(key, "d" | "в") {
            if k.modifiers.shift {
                self.choose_source(true, w, cx);
            }
            return true;
        }
        if self.batch.page == Page::Prepare {
            return key == "down" && w.focused(cx).as_ref() == Some(&self.search_focus);
        }
        if ctrl && matches!(key, "f" | "а" | "k" | "л" | "к") {
            w.focus(&self.focus[QUERY], cx);
            return true;
        }
        if ctrl && k.modifiers.shift && matches!(key, "s" | "ы") {
            self.batch_export(w, cx);
            return true;
        }
        if w.focused(cx).as_ref() == Some(&self.focus[QUERY]) && matches!(key, "down" | "enter") {
            self.focus_batch_list(w, cx);
            return true;
        }
        if w.focused(cx).as_ref() != Some(&self.focus[LIST]) {
            return false;
        }
        let Some(run) = &self.batch.run else { return false };
        let Some(pos) = run.selected().and_then(|i| run.visible().binary_search(&i).ok()) else { return false };
        let last = run.visible().len() - 1;
        let next = match key {
            "up" => pos.saturating_sub(1),
            "down" => (pos + 1).min(last),
            "pageup" => pos.saturating_sub(5),
            "pagedown" => (pos + 5).min(last),
            "home" => 0,
            "end" => last,
            "enter" => {
                self.batch_report(w, cx);
                return true;
            }
            _ => return false,
        };
        self.select_batch_row(run.id, run.visible()[next], w, cx);
        true
    }
}
