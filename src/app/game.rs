//! Проверяем показанную версию или последнюю неудачную попытку. Профиль,
//! язык и отбор меняют представление уже готового отчёта.
use super::*;
use crate::capture;
use anvil_gpui::Palette;
use faska::asset::Status;
use faska::review::{self, Evaluation, Limit, Profile, ProfileError, Results, Service, Source};

pub(super) const TABS: usize = 137;
pub(super) const QUERY: usize = 148;
pub(super) const FIRST: usize = 156;
pub(super) const PAGE: usize = 8;
pub(super) const LIMITS: usize = 164;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Section {
    Summary,
    Findings,
    Profile,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Notice {
    Failed,
    Cancelled,
    Copied,
    Clipboard,
    Saved,
    Exists,
    File,
    LimitsSaved,
}

pub(super) struct Game {
    pub generation: u64,
    pub why: Option<usize>,
    pub service: Option<Service>,
    pub checking: bool,
    pub rejected: bool,
    pub results: Results,
    pub scores: Pair<Evaluation>,
    pub section: Section,
    pub side: Side,
    pub search: Entity<TextInput>,
    query: String,
    pub filter: Option<Status>,
    pub reasons: bool,
    pub selected: HashSet<usize>,
    pub page: usize,
    pub template: Result<Profile, ProfileError>,
    pub editing: Profile,
    pub fields: [Entity<TextInput>; 6],
    pub problem: Option<ProfileError>,
    pub profile_busy: bool,
    pub profile_writing: bool,
    pub saving: bool,
    pub message: Option<Notice>,
    pub loaded: bool,
    positions: [Cell<usize>; view::FOCUS_COUNT - TABS],
}

impl Game {
    pub fn new(handles: &[FocusHandle], p: Palette, t: &text::Text, cx: &mut Context<Viewer>) -> Self {
        let weak = cx.weak_entity();
        let search = cx.new(|_| {
            TextInput::search(p, t.check_search, t.check_search, t.clear_search, handles[QUERY].clone())
                .element_id("report-query".into())
                .on_change(move |s, _, cx| {
                    // При повторном открытии set_value вызывается из самого Viewer.
                    let weak = weak.clone();
                    let query = review::display::search_key(s);
                    cx.defer(move |cx| {
                        let _ = weak.update(cx, |v, cx| {
                            v.game.query = query;
                            v.game.reset_selection();
                            cx.notify();
                        });
                    });
                })
        });
        let ru = KitSettings::of(cx).language == Lang::Ru;
        let fields = Limit::ALL.map(|l| {
            let weak = cx.weak_entity();
            cx.new(|_| {
                TextInput::new(p, l.label(ru), handles[LIMITS + l as usize].clone())
                    .element_id(format!("budget-{}", l.key()).into())
                    .placeholder(t.check_unlimited)
                    .mono(true)
                    .on_submit(move |_, w, cx| {
                        let weak = weak.clone();
                        w.defer(cx, move |w, cx| {
                            let _ = weak.update(cx, |v, cx| v.save_limits(false, w, cx));
                        });
                    })
            })
        });
        Self {
            generation: 0,
            why: None,
            service: None,
            checking: false,
            rejected: false,
            results: Pair::default(),
            scores: Pair::default(),
            section: Section::Summary,
            side: Side::A,
            search,
            query: String::new(),
            filter: None,
            reasons: true,
            selected: HashSet::new(),
            page: 0,
            template: Ok(Profile::default()),
            editing: Profile::default(),
            fields,
            problem: None,
            profile_busy: false,
            profile_writing: false,
            saving: false,
            message: None,
            loaded: false,
            positions: std::array::from_fn(|_| Cell::new(0)),
        }
    }

    pub fn at(&self, first: usize, count: usize, row: usize) {
        for i in first..first + count {
            self.positions[i - TABS].set(row);
        }
    }

    pub fn focus_row(&self, index: usize) -> usize {
        self.positions[index - TABS].get()
    }

    pub fn localize(&mut self, p: Palette, t: &text::Text, lang: Lang, cx: &mut Context<Viewer>) {
        self.search.update(cx, |i, cx| {
            i.set_palette(p, cx);
            i.set_localization(t.check_search, t.check_search, cx);
            i.set_clear_name(t.clear_search, cx);
        });
        for l in Limit::ALL {
            self.fields[l as usize].update(cx, |i, cx| {
                i.set_palette(p, cx);
                i.set_localization(l.label(lang == Lang::Ru), t.check_unlimited, cx);
            });
        }
    }

    pub fn reset_selection(&mut self) {
        self.why = None;
        self.page = 0;
        self.selected.clear();
        self.message = None;
    }

    pub fn clear(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        if self.checking
            && let Some(service) = &self.service
        {
            service.cancel();
        }
        self.checking = false;
        self.results = Pair::default();
        self.scores = Pair::default();
        self.reset_selection();
    }

    pub fn swap(&mut self) {
        self.results.swap();
        self.scores.swap();
        self.side = self.side.other();
        self.reset_selection();
    }

    pub fn rescore(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.reset_selection();
        let profile = self.template.unwrap_or_default();
        for s in Side::BOTH {
            self.scores[s] = self.results[s].as_ref().map(|r| Evaluation::new(r, &profile)).unwrap_or_default();
        }
    }

    pub fn filtered(&self, ru: bool) -> Vec<usize> {
        self.scores[self.side]
            .rows
            .iter()
            .enumerate()
            .filter_map(|(i, r)| {
                if self.filter.is_some_and(|filter| filter != r.status) {
                    return None;
                }
                review::display::matches(r, &self.query, ru).then_some(i)
            })
            .collect()
    }
}

impl Viewer {
    pub(super) fn open_review(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.game.side =
            self.failure_side().filter(|&s| s == Side::A || self.mode == Mode::Compare).unwrap_or(self.selected_side());
        self.game.section = Section::Summary;
        self.game.filter = None;
        self.game.reset_selection();
        self.game.search.update(cx, |i, cx| i.set_value("", w, cx));
        self.game.query.clear();
        if !self.game.loaded {
            self.load_limits(cx);
        }
        if self.game.results.0.is_none() && self.game.results.1.is_none() && !self.game.checking {
            self.review_after_load();
        }
    }

    pub(super) fn review_after_load(&mut self) {
        self.end_visit();
        self.game.clear();
        self.game.rejected =
            self.tools.errors.0.is_some() || (self.mode == Mode::Compare && self.tools.errors.1.is_some());
        if self.tools.panel == Some(tools::Panel::Review) && !self.tools.pending() {
            self.game.side = self
                .failure_side()
                .filter(|&s| s == Side::A || self.mode == Mode::Compare)
                .unwrap_or(self.selected_side());
            self.run_review();
        }
    }

    pub(super) fn review_source(&self, side: Side) -> Option<Source> {
        if side == Side::B && self.mode != Mode::Compare {
            return None;
        }
        if self.game.rejected
            && let Some((error, _, pending)) = &self.tools.errors[side]
        {
            // Ошибка может указывать на карту, имя в заголовке берём только из запроса.
            return Some(Source::new(pending.seq, &pending.path, Some(*error), self.tools.rejected[side].clone()));
        }
        let scene = self.scene_for(side)?;
        Some(Source::new(scene.version, &scene.path, None, Some(scene.source.clone())))
    }

    pub(super) fn run_review(&mut self) {
        if self.tools.pending() || self.closing {
            return;
        }
        self.end_visit();
        self.game.clear();
        let inputs = Pair(self.review_source(Side::A), self.review_source(Side::B));
        if inputs.0.is_none() && inputs.1.is_none() {
            return;
        }
        if inputs[self.game.side].is_none() {
            self.game.side = self.game.side.other();
        }
        self.ensure_review_service();
        self.game.checking = self.game.service.as_ref().is_some_and(|service| service.submit(inputs));
        if !self.game.checking {
            self.game.message = Some(Notice::Failed);
        }
    }

    pub(super) fn ensure_review_service(&mut self) {
        if self.game.service.as_ref().is_some_and(Service::stopped) {
            if let (Some(run), Some(service)) = (&mut self.batch.run, &self.game.service) {
                run.receive(service);
            }
            self.receive_review();
            self.game.service = None;
        }
        if self.game.service.is_none() && !self.closing {
            let events = self.worker.event_sender();
            self.game.service = Service::notifying(move || {
                let _ = events.send(Evt::ReviewReady);
            })
            .ok();
        }
    }

    pub(super) fn receive_review(&mut self) {
        if let Some(results) = self.game.service.as_ref().and_then(Service::receive) {
            self.game.checking = false;
            self.game.results = results;
            self.game.rescore();
        } else if self.game.checking && self.game.service.as_ref().is_some_and(Service::stopped) {
            self.game.checking = false;
            self.game.message = Some(Notice::Failed);
        }
    }

    pub(super) fn game_text_focused(&self, w: &Window, cx: &Context<Self>) -> bool {
        let focused = w.focused(cx);
        self.tools.panel == Some(tools::Panel::Review)
            && (LIMITS..LIMITS + 6).chain([QUERY]).any(|i| focused.as_ref() == Some(&self.focus[i]))
    }

    pub(super) fn review_section(&mut self, section: Section, w: &mut Window, cx: &mut Context<Self>) {
        self.end_visit();
        self.game.why = None;
        self.game.section = section;
        self.game.message = None;
        self.tools.scroll.scroll_to_item(0);
        let target = match section {
            Section::Summary => TABS,
            Section::Findings => QUERY,
            Section::Profile if self.game.profile_busy => TABS + 2,
            Section::Profile => LIMITS,
        };
        w.focus(&self.focus[target], cx);
        cx.notify();
    }

    pub(super) fn fill_limits(&mut self, profile: Profile, w: &mut Window, cx: &mut Context<Self>) {
        self.game.editing = profile;
        self.game.problem = None;
        for (input, limit) in self.game.fields.iter().zip(profile.limits) {
            input.update(cx, |i, cx| {
                i.set_value(&limit.map(|n| n.to_string()).unwrap_or_default(), w, cx);
                i.set_error(false, cx);
            });
        }
        cx.notify();
    }

    pub(super) fn load_limits(&mut self, cx: &mut Context<Self>) {
        self.profile_io(None, cx);
    }

    pub(super) fn save_limits(&mut self, repair: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.closing
            || self.game.profile_busy
            || self.tools.panel != Some(tools::Panel::Review)
            || self.game.section != Section::Profile
        {
            return;
        }
        if let Err(e) = self.game.template
            && !(repair && e == ProfileError::Damaged)
        {
            self.game.problem = Some(e);
            self.tools.scroll.scroll_to_item(0);
            cx.notify();
            return;
        }
        let mut profile = self.game.editing;
        self.game.problem = None;
        for limit in Limit::ALL {
            let field = &self.game.fields[limit as usize];
            let result = profile.set(limit, field.read(cx).text_value());
            field.update(cx, |i, cx| i.set_error(result.is_err(), cx));
            if let Err(error) = result
                && self.game.problem.is_none()
            {
                self.game.problem = Some(error);
                w.focus(&self.focus[LIMITS + limit as usize], cx);
                self.tools
                    .scroll
                    .scroll_to_item(self.game.focus_row(LIMITS + limit as usize) + usize::from(self.tools.explain));
            }
        }
        if self.game.problem.is_none() {
            self.profile_io(Some(profile), cx);
        }
        cx.notify();
    }

    fn profile_io(&mut self, next: Option<Profile>, cx: &mut Context<Self>) {
        if self.closing || self.game.profile_busy {
            return;
        }
        self.game.profile_busy = true;
        self.game.profile_writing = next.is_some();
        self.game.message = None;
        let expected = self.game.template;
        let live = self.worker.event_sender();
        let task = cx.background_executor().spawn(async move {
            let _live = live;
            let folder = tools::profile().ok_or(ProfileError::Storage)?;
            if let Some(value) = next {
                value.save(&folder, expected)?;
                Ok(value)
            } else {
                Profile::load(&folder)
            }
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |v, w, cx| {
                if v.closing {
                    return;
                }
                v.game.profile_busy = false;
                v.game.profile_writing = false;
                v.game.loaded = true;
                if result.is_ok() || next.is_none() {
                    v.end_visit();
                    v.game.template = result;
                    v.fill_limits(result.unwrap_or_default(), w, cx);
                    v.game.rescore();
                    if next.is_some() {
                        v.game.message = Some(Notice::LimitsSaved);
                    }
                } else {
                    v.game.problem = result.err();
                }
                if v.tools.panel == Some(tools::Panel::Review) && v.game.section == Section::Profile {
                    v.tools.scroll.scroll_to_item(0);
                    w.focus(&v.focus[if next.is_some() { TABS + 2 } else { LIMITS }], cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn copy_review(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.game.section != Section::Findings || self.game.selected.is_empty() {
            return;
        }
        let ru = KitSettings::of(cx).language == Lang::Ru;
        let rows = &self.game.scores[self.game.side].rows;
        let selected = self.game.filtered(ru).into_iter().filter(|i| self.game.selected.contains(i)).map(|i| &rows[i]);
        let text = review::selected_text(selected, ru);
        if text.is_empty() {
            return;
        }
        let owner = anvil_gpui::taskbar::window_handle(w).unwrap_or(0);
        self.game.message =
            Some(if capture::copy_text(owner, &text).is_ok() { Notice::Copied } else { Notice::Clipboard });
        self.tools.scroll.scroll_to_item(0);
        cx.notify();
    }

    pub(super) fn export_review(&mut self, cx: &mut Context<Self>) {
        if self.closing || self.selecting || self.game.saving || self.game.profile_busy {
            return;
        }
        let Some(result) = &self.game.results[self.game.side] else { return };
        let default =
            format!("{}-review.json", Path::new(&result.file).file_stem().unwrap_or_default().to_string_lossy());
        let side = self.game.side;
        let path = if result.rejected {
            self.tools.errors[side].as_ref().map(|(_, _, p)| p.path.as_path())
        } else {
            self.scene_for(side).map(|s| s.path.as_path())
        };
        let directory = path
            .filter(|p| faska::resources::local_path(p))
            .and_then(Path::parent)
            .map(Path::to_owned)
            .or_else(tools::profile)
            .unwrap_or_else(|| PathBuf::from("."));
        let profile = self.game.template.unwrap_or_default();
        let results = self.game.results.clone();
        let ru = KitSettings::of(cx).language == Lang::Ru;
        self.game.saving = true;
        self.game.message = None;
        self.save_json(
            directory,
            &default,
            move || review::export(&results, &profile, ru),
            |v, message| {
                v.game.saving = false;
                v.game.message = message;
                if v.tools.panel == Some(tools::Panel::Review) {
                    v.tools.scroll.scroll_to_item(0);
                }
            },
            cx,
        );
    }

    pub(super) fn save_json(
        &mut self,
        directory: PathBuf,
        default: &str,
        serialize: impl FnOnce() -> Vec<u8> + Send + 'static,
        finish: impl FnOnce(&mut Viewer, Option<Notice>) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.selecting = true;
        self.invalidate_navigation();
        self.update_visibility();
        let prompt = cx.prompt_for_new_path(&directory, Some(default));
        let live = self.worker.event_sender();
        cx.spawn(async move |this, cx| {
            let output = prompt.await;
            let _ = this.update(cx, |v, cx| {
                v.selecting = false;
                v.update_visibility();
                cx.notify();
            });
            let message = match output {
                Ok(Ok(Some(file))) => Some(
                    cx.background_executor()
                        .spawn(async move {
                            let _live = live;
                            match capture::write_json(file, &serialize()) {
                                Ok(()) => Notice::Saved,
                                Err(capture::Error::Exists) => Notice::Exists,
                                Err(_) => Notice::File,
                            }
                        })
                        .await,
                ),
                Ok(Ok(None)) => None,
                _ => Some(Notice::File),
            };
            let _ = this.update(cx, |v, cx| {
                finish(v, message);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}
