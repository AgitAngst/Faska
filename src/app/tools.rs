//! Команды окна, которые работают с показанными версиями A и B.

use super::*;
use crate::capture::{self, Target};
use crate::render::{Guides, View};
use crate::worker::{ResultView, Stamp};
use anvil_gpui::Palette;
use faska::bookmarks::{Bookmark, Error as BookError, Store};
use faska::compare::PickError;
use faska::watch::Watcher;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Panel {
    Tools,
    Bookmarks,
    Measure,
    Capture,
    Animation,
    Review,
    Explorer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BookAction {
    List,
    Add,
    Edit(u64),
    Delete(u64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Message {
    InvalidName,
    Profile,
    BookDamaged,
    BookBusy,
    BookChanged,
    BookLimit,
    Saved,
    Removed,
    Renamed,
    Capture(Result<(), capture::Error>),
}

impl From<BookError> for Message {
    fn from(error: BookError) -> Self {
        match error {
            BookError::InvalidName => Self::InvalidName,
            BookError::UnsupportedVersion { .. } | BookError::Corrupt => Self::BookDamaged,
            BookError::Conflict => Self::BookBusy,
            BookError::NotFound { .. } => Self::BookChanged,
            BookError::LimitExceeded => Self::BookLimit,
            _ => Self::Profile,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Dimensions {
    Reading,
    Unsupported,
    Incomplete,
    Size([f64; 3]),
}

#[derive(Debug)]
pub(super) struct Pending {
    pub seq: u64,
    pub view: LoadView,
    pub path: PathBuf,
}

pub(super) struct Tools {
    pub panel: Option<Panel>,
    pub scroll: ScrollHandle,
    pub explain: bool,
    pub compare_info: bool,
    pub pending: Pair<Option<Pending>>,
    pub watch: Option<Watcher>,
    watch_session: u64,
    dirty: HashSet<u64>,
    missing: HashMap<u64, PathBuf>,
    pub errors: Pair<Option<(LoadError, PathBuf, Pending)>>,
    pub rejected: Pair<Option<faska::resources::Snapshot>>,
    pub measuring: bool,
    pub line: Option<Segment>,
    pub aim: Option<(i32, i32)>,
    pub pick: Option<u64>,
    pub pick_error: Option<PickError>,
    pub dimensions: HashMap<u64, Dimensions>,
    pub guides: Guides,
    pub alpha: bool,
    pub capturing: bool,
    pub message: Option<Message>,
    pub name: Entity<TextInput>,
    pub filter: Entity<TextInput>,
    pub filter_text: String,
    pub books: Vec<Bookmark>,
    pub action: BookAction,
    pub selected_book: Option<u64>,
    pub book_page: usize,
    pub profile_unavailable: bool,
    pub books_busy: bool,
}

pub(super) const PAGE: usize = 12;
pub(super) const NAME: usize = 70;
pub(super) const SEARCH: usize = 71;
pub(super) const BOOK_FIRST: usize = 80;

pub(super) fn profile() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from).filter(|p| p.is_absolute()).map(|p| p.join("Faska"))
}

impl Tools {
    pub fn new(focus: &[FocusHandle], palette: Palette, t: &text::Text, cx: &mut Context<Viewer>) -> Self {
        let current = cx.weak_entity();
        let name = cx.new(|_| {
            TextInput::new(palette, t.book_name, focus[NAME].clone())
                .element_id("book-name".into())
                .placeholder(t.book_example)
                .on_submit(move |value, window, cx| {
                    let value = value.to_owned();
                    let current = current.clone();
                    window.defer(cx, move |w, cx| {
                        let _ = current.update(cx, |view, cx| view.save_book(&value, w, cx));
                    });
                })
        });
        let current = cx.weak_entity();
        let filter = cx.new(|_| {
            TextInput::search(palette, t.find_book, t.find_ph, t.clear_search, focus[SEARCH].clone())
                .element_id("book-filter".into())
                .on_change({
                    let current = current.clone();
                    move |value, _, cx| {
                        let filter = value.to_owned();
                        let current = current.clone();
                        cx.defer(move |cx| {
                            let _ = current.update(cx, |v, cx| {
                                v.tools.filter_text = filter;
                                v.tools.book_page = 0;
                                v.tools.scroll.scroll_to_item(0);
                                cx.notify();
                            });
                        });
                    }
                })
                .on_submit(move |_, window, cx| {
                    let current = current.clone();
                    window.defer(cx, move |w, cx| {
                        let _ = current.update(cx, |v, cx| {
                            if let Some(id) = v.tools.filtered_books().first().map(|b| b.id) {
                                v.open_book(id, w, cx);
                            }
                        });
                    });
                })
        });
        Self {
            panel: None,
            scroll: ScrollHandle::default(),
            explain: false,
            compare_info: false,
            pending: Pair::default(),
            watch: None,
            watch_session: 0,
            missing: HashMap::new(),
            errors: Pair::default(),
            rejected: Pair::default(),
            dirty: HashSet::new(),
            measuring: false,
            line: None,
            aim: None,
            pick: None,
            pick_error: None,
            dimensions: HashMap::new(),
            guides: Guides::default(),
            alpha: false,
            capturing: false,
            message: None,
            name,
            filter,
            filter_text: String::new(),
            books: Vec::new(),
            action: BookAction::List,
            selected_book: None,
            book_page: 0,
            profile_unavailable: false,
            books_busy: false,
        }
    }

    pub fn filtered_books(&self) -> Vec<&Bookmark> {
        let needle = self.filter_text.trim().to_lowercase();
        self.books
            .iter()
            .filter(|b| {
                needle.is_empty()
                    || b.name.to_lowercase().contains(&needle)
                    || b.path.to_string_lossy().to_lowercase().contains(&needle)
            })
            .collect()
    }

    pub fn pending(&self) -> bool {
        self.pending.0.is_some() || self.pending.1.is_some()
    }
}

impl Viewer {
    pub(super) fn scene_for(&self, side: Side) -> Option<&Scene> {
        match side {
            Side::A => self.scene.as_ref(),
            Side::B => self.other.as_ref(),
        }
    }

    pub(super) fn selected_side(&self) -> Side {
        if self.mode == Mode::Compare && self.other.is_some() { self.comparison.selected } else { Side::A }
    }

    pub(super) fn selected_scene(&self) -> Option<&Scene> {
        self.scene_for(self.selected_side())
    }

    pub(super) fn versions(&self) -> Pair<Option<u64>> {
        Pair(self.scene.as_ref().map(|s| s.version), self.other.as_ref().map(|s| s.version))
    }

    pub(super) fn layout(&self) -> Layout {
        self.comparison.layout(self.size(), self.mode == Mode::Compare && self.other.is_some())
    }

    pub(super) fn sync_comparison(&mut self, cx: &mut Context<Self>) {
        self.end_visit();
        self.worker.send(Cmd::Compare((self.mode == Mode::Compare).then_some(self.comparison)));
        if let Some(path) = self.selected_scene().map(|scene| scene.path.clone()) {
            self.index_folder(&path, cx);
            if self.load == LoadState::Ready {
                self.requested = Some(path);
            }
            self.reset_folder_selection();
            self.scroll_strip_to_active();
        }
        cx.notify();
    }

    pub(super) fn show_comparison(&mut self, display: Display, cx: &mut Context<Self>) {
        if self.other.is_none() {
            return;
        }
        self.invalidate_navigation();
        self.comparison.display = display;
        if let Display::Full(side) = display {
            self.comparison.selected = side;
        }
        self.sync_comparison(cx);
    }

    pub(super) fn select_side(&mut self, side: Side, cx: &mut Context<Self>) {
        if self.scene_for(side).is_some() {
            self.invalidate_navigation();
            self.comparison.select(side);
            self.sync_comparison(cx);
        }
    }

    pub(super) fn swap_models(&mut self, cx: &mut Context<Self>) {
        if self.other.is_none() || self.tools.pending() || self.mode != Mode::Compare {
            return;
        }
        self.end_visit();
        self.invalidate_navigation();
        let state = self.scene.as_ref().unwrap().state;
        std::mem::swap(&mut self.scene, &mut self.other);
        self.motion.player.swap();
        self.scene.as_mut().unwrap().state = state;
        self.tools.errors.swap();
        self.tools.rejected.swap();
        self.game.swap();
        if self.game.checking {
            self.run_review();
        }
        self.worker.send(Cmd::Swap);
        self.sync_comparison(cx);
    }

    pub(super) fn open_on(&mut self, side: Side, path: PathBuf, bookmark: Option<CamState>, cx: &mut Context<Self>) {
        self.leave_batch_report();
        let side = if self.scene.is_none() { Side::A } else { side };
        let keep_pair = self.mode == Mode::Compare;
        if !keep_pair {
            self.cancel_load(Side::B);
        }
        if side == Side::B && self.other.is_some() {
            self.select_side(side, cx);
        }
        let state = self.scene.as_ref().map(|s| s.state);
        let pin = bookmark.or_else(|| state.filter(|_| self.pin || keep_pair));
        let orthographic = pin.or(state).is_some_and(|c| c.orthographic);
        self.start_load(side, path, LoadView::Open { pin, orthographic, keep_pair }, cx);
    }

    fn cancel_load(&mut self, side: Side) {
        if self.tools.pending[side].take().is_some() {
            self.seq += 1;
            self.worker.send(Cmd::Cancel { side, seq: self.seq });
        }
    }

    pub(super) fn reload(&mut self, side: Side, automatic: bool, cx: &mut Context<Self>) {
        if let Some(path) = self.scene_for(side).map(|s| s.path.clone())
            && !self.closing
            && self.fatal.is_none()
        {
            self.start_load(side, path, LoadView::Reload { automatic }, cx);
        }
    }

    pub(super) fn failure_side(&self) -> Option<Side> {
        Side::BOTH
            .into_iter()
            .filter_map(|side| self.tools.errors[side].as_ref().map(|e| (e.2.seq, side)))
            .max_by_key(|e| e.0)
            .map(|e| e.1)
    }

    pub(super) fn retry_load(&mut self, cx: &mut Context<Self>) {
        if let Some(side) = self.failure_side()
            && let Some((_, _, pending)) = &self.tools.errors[side]
        {
            let (path, view) = (pending.path.clone(), pending.view);
            match view {
                LoadView::RestoreMaterial(_) => {
                    if let Some(scene) = &self.scene {
                        self.appearance.clay = false;
                        self.start_load(side, path, LoadView::RestoreMaterial(scene.state), cx);
                    }
                }
                LoadView::Reload { .. } => self.reload(side, false, cx),
                _ => self.start_load(side, path, view, cx),
            }
        }
    }

    pub(super) fn update_load_status(&mut self) {
        if let Some(pending) = Side::BOTH.iter().filter_map(|s| self.tools.pending[*s].as_ref()).max_by_key(|p| p.seq) {
            self.requested = Some(pending.path.clone());
            self.load = LoadState::Loading;
        } else if let Some(side) = self.failure_side()
            && let Some((error, path, _)) = &self.tools.errors[side]
        {
            self.requested = Some(path.clone());
            self.load = LoadState::Error(*error);
        } else {
            self.load = LoadState::Ready;
            self.requested = self.selected_scene().map(|s| s.path.clone());
        }
    }

    pub(super) fn dismiss_error(&mut self, cx: &mut Context<Self>) {
        if let Some(side) = self.failure_side() {
            if side == Side::A {
                self.leave_batch_report();
            }
            self.tools.errors[side] = None;
            self.tools.rejected[side] = None;
        }
        self.update_load_status();
        self.review_after_load();
        if let Some(path) = self.selected_scene().map(|s| s.path.clone()) {
            self.index_folder(&path, cx);
        }
    }

    pub(super) fn finish_load(&mut self, result: ResultView, cx: &mut Context<Self>) {
        let side = result.side;
        if self.tools.pending[side].as_ref().is_none_or(|p| p.seq != result.seq) {
            return;
        }
        let pending = self.tools.pending[side].take().unwrap();
        self.batch.accept_load(side, result.seq);
        let reload = matches!(pending.view, LoadView::Reload { .. });
        let old = self.versions();
        let (previous, prior_camera) = (self.scene_for(side).map(|s| s.version), self.scene.as_ref().map(|s| s.state));
        Pair(self.scene, self.other) = result.scenes;
        self.accept_motion(result.motion);
        if self.tools.panel == Some(Panel::Animation) && !self.has_motion() {
            self.tools.panel = None;
        }
        self.transport.page = 0;
        self.appearance = result.appearance;
        self.tools.rejected[side] = result.rejected;
        if let Some((error, path)) = result.error {
            if reload && let Some(version) = self.scene_for(side).map(|s| s.version) {
                let new_path = self.tools.missing.get(&version) != Some(&path);
                self.tools.missing.insert(version, path.clone());
                if new_path {
                    self.watch_side(side);
                }
                if let Some(watch) = &self.tools.watch {
                    watch.retry(version);
                }
            }
            self.tools.errors[side] = Some((error, path, pending));
        } else {
            if let LoadView::Open { keep_pair, .. } = pending.view {
                if !keep_pair {
                    self.history.clear();
                    self.tools.errors.1 = None;
                    self.tools.rejected.1 = None;
                    self.comparison = Comparison::default();
                } else {
                    if let Some(cam) = prior_camera
                        && self.scene.as_ref().is_some_and(|s| s.state != cam)
                    {
                        self.history.record(cam);
                    }
                    self.comparison.select(side);
                }
            }
            self.tools.errors[side] = None;
            if let Some(id) = previous {
                self.tools.missing.remove(&id);
            }
        }
        let versions = self.versions();
        if old.0 != versions.0 {
            self.surface_loaded(cx);
        }
        for s in Side::BOTH {
            if old[s] != versions[s] {
                if let Some(id) = old[s] {
                    if let Some(watch) = &self.tools.watch {
                        watch.forget(id);
                    }
                    self.tools.dimensions.remove(&id);
                    self.tools.dirty.remove(&id);
                    self.tools.missing.remove(&id);
                    if self.tools.line.is_some_and(|line| line.version == id) {
                        self.clear_measurement();
                    }
                }
                if let Some(current) = self.scene_for(s) {
                    let (path, bytes, version) = (current.path.clone(), current.bytes, current.version);
                    if let Some(entry) = self.folder_entries.iter_mut().find(|e| e.path == path) {
                        entry.bytes = bytes;
                    }
                    if reload {
                        // Карта может быть общей для нескольких моделей в списке.
                        self.queue_thumbnails();
                    }
                    self.watch_side(s);
                    if self.tools.watch.is_some() && self.scene_for(s).is_some_and(|m| m.source.path() != path) {
                        self.tools.dirty.insert(version);
                    }
                    self.read_dimensions(s, cx);
                }
            }
        }
        self.update_load_status();
        self.review_after_load();
        self.sync_comparison(cx);
    }

    fn watch_side(&self, side: Side) {
        if let Some(watch) = &self.tools.watch
            && let Some(scene) = self.scene_for(side)
        {
            let mut paths = scene.source.sources().to_vec();
            if let Some(path) = self.tools.missing.get(&scene.version)
                && faska::resources::local_path(path)
                && scene.path.parent().is_some_and(|root| path.starts_with(root))
                && !paths.contains(path)
            {
                paths.push(path.clone());
            }
            watch.watch(scene.version, paths);
        }
    }

    pub(super) fn toggle_watch(&mut self, cx: &mut Context<Self>) {
        self.tools.watch_session += 1;
        let session = self.tools.watch_session;
        self.tools.dirty.clear();
        if self.tools.watch.take().is_some() {
            for side in Side::BOTH {
                if self.tools.pending[side]
                    .as_ref()
                    .is_some_and(|p| matches!(p.view, LoadView::Reload { automatic: true }))
                {
                    self.cancel_load(side);
                }
            }
            self.update_load_status();
        } else {
            self.tools.watch = Some(Watcher::new());
            for side in Side::BOTH {
                self.watch_side(side);
                if let Some(id) = self.versions()[side] {
                    self.tools.dirty.insert(id);
                }
            }
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_millis(80)).await;
                    if !this
                        .update(cx, |v, cx| {
                            if v.tools.watch_session != session || v.closing {
                                return false;
                            }
                            v.check_watches(cx);
                            true
                        })
                        .unwrap_or(false)
                    {
                        break;
                    }
                }
            })
            .detach();
        }
        cx.notify();
    }

    fn check_watches(&mut self, cx: &mut Context<Self>) {
        let Some(watch) = &self.tools.watch else { return };
        while let Some(id) = watch.try_recv() {
            self.tools.dirty.insert(id);
        }
        if self.tools.pending()
            || self.selecting
            || self.help.is_open()
            || self.tools.capturing
            || self.gesture.is_some()
            || self.dragging_divider
            || self.pick_size.is_some()
        {
            return;
        }
        for side in Side::BOTH {
            if let Some(id) = self.versions()[side]
                && self.tools.dirty.remove(&id)
            {
                self.reload(side, true, cx);
            }
        }
        self.tools.dirty.clear();
    }

    fn read_dimensions(&mut self, side: Side, cx: &mut Context<Self>) {
        let Some(scene) = self.scene_for(side) else { return };
        let (id, source) = (scene.version, scene.source.clone());
        self.tools.dimensions.insert(id, Dimensions::Reading);
        // Не завершаем процесс, пока фоновый читатель удерживает копию.
        let reader = self.worker.event_sender();
        let task = cx.background_executor().spawn(async move {
            let _reader = reader;
            let source = source;
            let path = source.path();
            let ext = path.extension().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
            let result = match ext.as_str() {
                "glb" | "gltf" => faska::gltf::dimensions(path),
                "ply" | "stl" | "obj" => faska::meshes::dimensions(path),
                _ => return Dimensions::Unsupported,
            };
            match result {
                Ok(d) if d.iter().all(|x| x.is_finite() && *x >= 0.) => Dimensions::Size(d),
                _ => Dimensions::Incomplete,
            }
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |v, cx| {
                if let Some(entry) = v.tools.dimensions.get_mut(&id) {
                    *entry = result;
                    if v.tools.panel == Some(Panel::Measure) {
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    pub(super) fn clear_measurement(&mut self) {
        self.invalidate_navigation();
        self.tools.line = None;
        self.tools.pick_error = None;
    }

    pub(super) fn accept_motion(&mut self, next: crate::worker::Motion) {
        if (self.motion.player.phase != next.player.phase
            || Side::BOTH
                .iter()
                .any(|&side| self.motion.player.tracks[side].selected != next.player.tracks[side].selected))
            && (self.tools.line.is_some() || self.tools.pick.is_some())
        {
            self.clear_measurement();
        }
        self.motion = next;
    }

    pub(super) fn playback(&mut self, action: faska::animation::Action) {
        use faska::animation::Action;
        if self.closing || self.selecting || self.tools.pending() || self.tools.capturing {
            return;
        }
        self.end_visit();
        if matches!(action, Action::Play(true)) {
            self.tools.measuring = false;
            self.tools.aim = None;
        }
        let seek = matches!(action, Action::Phase(_) | Action::Seek(_)).then(|| {
            self.seek = self.seek.wrapping_add(1);
            self.seek
        });
        self.worker.send(Cmd::Playback { versions: self.versions(), seek, action });
    }

    pub(super) fn toggle_measure(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.can_navigate() {
            return;
        }
        self.invalidate_navigation();
        self.tools.measuring = !self.tools.measuring;
        if self.tools.measuring {
            self.playback(faska::animation::Action::Play(false));
        }
        self.tools.aim = self.tools.measuring.then(|| self.layout().aim(self.selected_side(), None, (0, 0)));
        self.tools.pick_error = None;
        if !self.tools.measuring && self.tools.line.is_some_and(|l| l.last.is_none()) {
            self.tools.line = None;
        }
        w.focus(&self.focus[view::VIEWPORT], cx);
        cx.notify();
    }

    pub(super) fn measure_at(&mut self, x: i32, y: i32) {
        let Some((side, _, _)) = self.layout().hit(x, y) else {
            return;
        };
        self.tools.aim = Some((x, y));
        self.tools.pick = self.versions()[side];
        self.request_pick(x, y);
    }

    pub(super) fn measure_key(&mut self, key: &str, shift: bool) -> bool {
        if !self.tools.measuring || !self.can_navigate() {
            return false;
        }
        let step = if shift { 10 } else { 1 };
        let delta = match key {
            "left" => (-step, 0),
            "right" => (step, 0),
            "up" => (0, -step),
            "down" => (0, step),
            "enter" | "space" => (0, 0),
            "delete" => {
                self.clear_measurement();
                return true;
            }
            _ => return false,
        };
        let (x, y) = self.layout().aim(self.selected_side(), self.tools.aim, delta);
        self.tools.aim = Some((x, y));
        if delta == (0, 0) {
            self.invalidate_navigation();
            self.measure_at(x, y);
        }
        true
    }

    pub(super) fn send_guides(&mut self, p: Palette, w: &Window) {
        let guides = Guides {
            line: self.tools.line,
            aim: self.tools.aim,
            accent: [p.accent.r, p.accent.g, p.accent.b],
            scale: w.scale_factor(),
        };
        if self.tools.guides != guides {
            self.tools.guides = guides;
            self.worker.send(Cmd::Guides(guides));
        }
    }

    fn stamp(&self) -> Option<Stamp> {
        Some(Stamp {
            versions: self.versions(),
            layout: self.layout(),
            view: View { camera: self.scene.as_ref()?.state, appearance: self.appearance, background: self.last_bg? },
            pose: (!self.motion.player.playing).then_some(self.motion.pose),
            surface: self.surface.shown,
            highlight: self.locator.stamp(),
        })
    }

    pub(super) fn capture(&mut self, to_file: bool, cx: &mut Context<Self>) {
        if !self.can_navigate() || self.tools.capturing || self.locator.busy() {
            return;
        }
        let Some(stamp) = self.stamp() else {
            return;
        };
        let seq = self.seq;
        let alpha = self.tools.alpha;
        self.tools.message = None;
        self.tools.capturing = true;
        self.invalidate_navigation();
        if to_file {
            let side = stamp.highlight.map_or(Side::A, |s| s.ticket.side);
            let path = self.scene_for(side).unwrap().path.clone();
            let name = format!("{}-view.png", path.file_stem().unwrap_or_default().to_string_lossy());
            self.selecting = true;
            self.update_visibility();
            let rx = cx.prompt_for_new_path(path.parent().unwrap_or(Path::new(".")), Some(&name));
            cx.spawn(async move |this, cx| {
                let result = rx.await;
                let _ = this.update(cx, |v, cx| {
                    v.selecting = false;
                    v.update_visibility();
                    match result {
                        Ok(Ok(Some(path))) => {
                            let target = Target::File(capture::png_path(path));
                            v.worker.send(Cmd::Capture { seq, stamp: Box::new(stamp), target, alpha });
                        }
                        Ok(Ok(None)) => v.tools.capturing = false,
                        _ => v.finish_capture(Err(capture::Error::File), cx),
                    }
                    cx.notify();
                });
            })
            .detach();
        } else {
            self.worker.send(Cmd::Capture { seq, stamp: Box::new(stamp), target: Target::Clipboard, alpha });
        }
        cx.notify();
    }

    pub(super) fn finish_capture(&mut self, result: Result<(), capture::Error>, cx: &mut Context<Self>) {
        self.tools.capturing = false;
        self.tools.message = Some(Message::Capture(result));
        cx.notify();
    }

    pub(super) fn set_panel(&mut self, next: Option<Panel>, w: &mut Window, cx: &mut Context<Self>) {
        if self.tools.capturing {
            return;
        }
        if next != Some(Panel::Review) {
            self.leave_batch_report();
        }
        self.end_visit();
        self.game.why = None;
        self.invalidate_navigation();
        if next == Some(Panel::Measure) && self.surface.flat() {
            self.leave_surface();
        }
        if next != Some(Panel::Measure) {
            self.tools.measuring = false;
            self.tools.aim = None;
            if self.tools.line.is_some_and(|l| l.last.is_none()) {
                self.clear_measurement();
            }
        }
        self.only = false;
        if self.tools.panel == Some(Panel::Review) && next != self.tools.panel && self.game.checking {
            self.game.clear();
        }
        self.tools.panel = next;
        self.tools.message = None;
        self.tools.explain = false;
        self.tools.scroll = ScrollHandle::default();
        if next == Some(Panel::Animation) {
            self.reset_transport(w, cx);
        }
        if next == Some(Panel::Review) {
            self.open_review(w, cx);
        }
        if next == Some(Panel::Explorer) {
            self.explorer.reveal = None;
            self.explorer_action(None, cx);
        }
        if next == Some(Panel::Bookmarks) {
            self.tools.action = BookAction::List;
            self.refresh_books(cx);
        }
        let target = match next {
            Some(Panel::Bookmarks) => SEARCH,
            Some(Panel::Tools) => 56,
            Some(Panel::Animation) => transport::TIME,
            Some(Panel::Review) => game::TABS,
            Some(Panel::Explorer) => explorer::REFRESH,
            _ => view::VIEWPORT,
        };
        w.focus(&self.focus[target], cx);
        cx.notify();
    }

    pub(super) fn refresh_books(&mut self, cx: &mut Context<Self>) {
        self.run_book(BookAction::List, String::new(), cx);
    }

    pub(super) fn open_book(&mut self, id: u64, w: &mut Window, cx: &mut Context<Self>) {
        if self.tools.books_busy || self.closing || self.fatal.is_some() {
            return;
        }
        let Some(book) = self.tools.books.iter().find(|b| b.id == id) else {
            return;
        };
        self.tools.selected_book = Some(id);
        self.tools.message = None;
        let (path, cam) = (book.path.clone(), book.camera);
        let side = self.selected_side();
        if self.scene_for(side).is_some_and(|scene| scene.path == path)
            && !self.tools.pending()
            && faska::resources::local_path(&path)
            && path.is_file()
            && self.tools.errors[side].is_none()
        {
            self.apply_camera(cam, cx);
            self.tools.errors[side] = None;
            self.update_load_status();
        } else {
            self.open_on(side, path, Some(cam), cx);
        }
        w.focus(&self.focus[view::VIEWPORT], cx);
        cx.notify();
    }

    pub(super) fn book_action(&mut self, action: BookAction, w: &mut Window, cx: &mut Context<Self>) {
        if self.tools.books_busy {
            return;
        }
        let name = match action {
            BookAction::Edit(id) => {
                self.tools.books.iter().find(|b| b.id == id).map(|b| b.name.clone()).unwrap_or_default()
            }
            _ => String::new(),
        };
        self.tools.action = action;
        self.tools.message = None;
        self.tools.name.update(cx, |input, cx| input.set_value(&name, w, cx));
        self.tools.name.update(cx, |input, cx| input.set_error(false, cx));
        let target = match action {
            BookAction::Add | BookAction::Edit(_) => NAME,
            BookAction::Delete(_) => 73,
            BookAction::List => SEARCH,
        };
        self.tools.scroll.scroll_to_item(0);
        w.focus(&self.focus[target], cx);
        cx.notify();
    }

    pub(super) fn save_book(&mut self, name: &str, w: &mut Window, cx: &mut Context<Self>) {
        if self.tools.books_busy || self.tools.action == BookAction::List || self.tools.panel != Some(Panel::Bookmarks)
        {
            return;
        }
        let name = name.trim();
        if !matches!(self.tools.action, BookAction::Delete(_)) && (name.is_empty() || name.chars().count() > 120) {
            self.tools.message = Some(Message::InvalidName);
            self.tools.name.update(cx, |input, cx| input.set_error(true, cx));
            w.focus(&self.focus[NAME], cx);
            cx.notify();
            return;
        }
        self.run_book(self.tools.action, name.to_owned(), cx);
    }

    /// Даже ожидание записи из другого процесса не должно останавливать окно.
    fn run_book(&mut self, action: BookAction, name: String, cx: &mut Context<Self>) {
        if self.tools.books_busy || self.closing || (action == BookAction::Add && !self.can_navigate()) {
            return;
        }
        let path = self.selected_scene().map(|s| s.path.clone());
        let camera = self.scene.as_ref().map(|s| s.state);
        self.tools.books_busy = true;
        self.tools.message = None;
        let live = self.worker.event_sender();
        let task = cx.background_executor().spawn(async move {
            let _live = live;
            let store = Store::new(profile().ok_or(Message::Profile)?);
            let (selected, message) = match action {
                BookAction::List => (None, None),
                BookAction::Add => {
                    let book = store.add(&name, &path.ok_or(Message::Profile)?, camera.ok_or(Message::Profile)?)?;
                    (Some(book.id), Some(Message::Saved))
                }
                BookAction::Edit(id) => {
                    store.rename(id, &name)?;
                    (Some(id), Some(Message::Renamed))
                }
                BookAction::Delete(id) => {
                    store.remove(id)?;
                    (None, Some(Message::Removed))
                }
            };
            Ok::<_, Message>((store.list()?, selected, message))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |v, w, cx| {
                v.tools.books_busy = false;
                if v.closing {
                    return;
                }
                let visible = v.tools.panel == Some(Panel::Bookmarks);
                match result {
                    Ok((books, selected, message)) => {
                        v.tools.books = books;
                        v.tools.profile_unavailable = false;
                        if visible && action != BookAction::List {
                            v.book_action(BookAction::List, w, cx);
                            v.tools.filter.update(cx, |input, cx| input.clear(w, cx));
                            v.tools.filter_text.clear();
                            v.tools.selected_book = selected;
                            v.tools.message = message;
                        }
                        if v.tools.selected_book.is_some_and(|id| !v.tools.books.iter().any(|b| b.id == id)) {
                            v.tools.selected_book = None;
                        }
                        if message.is_some() {
                            v.tools.book_page =
                                v.tools.books.iter().position(|b| Some(b.id) == selected).unwrap_or(0) / PAGE;
                        }
                        v.tools.book_page =
                            v.tools.book_page.min(v.tools.filtered_books().len().saturating_sub(1) / PAGE);
                    }
                    Err(message) => {
                        v.tools.profile_unavailable = action == BookAction::List
                            || matches!(message, Message::BookDamaged | Message::BookChanged);
                        if visible {
                            if v.tools.profile_unavailable {
                                v.tools.action = BookAction::List;
                                w.focus(&v.focus[68], cx);
                            }
                            v.tools.message = Some(message);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn tools_key(&mut self, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let k = &event.keystroke;
        let normalized = k.key.to_lowercase();
        let key = normalized.as_str();
        if self.mode == Mode::Folder {
            return false;
        }
        if key == "escape" && self.tools.measuring {
            self.toggle_measure(w, cx);
            return true;
        }
        if key == "escape" && self.tools.panel.is_some() && !self.only {
            if self.tools.explain {
                self.tools.explain = false;
                cx.notify();
            } else if self.locator.visit.is_some() {
                self.back_to_findings(w, cx);
            } else if self.tools.panel == Some(Panel::Review) && self.game.why.take().is_some() {
                cx.notify();
            } else if self.tools.panel == Some(Panel::Bookmarks) && self.tools.action != BookAction::List {
                self.book_action(BookAction::List, w, cx);
            } else {
                self.set_panel((self.tools.panel != Some(Panel::Tools)).then_some(Panel::Tools), w, cx);
            }
            return true;
        }
        if key == "escape" && self.mode == Mode::Compare && !self.only && self.tools.compare_info {
            self.tools.compare_info = false;
            w.focus(&self.focus[view::VIEWPORT], cx);
            cx.notify();
            return true;
        }
        if self.tools.panel == Some(Panel::Bookmarks) && k.modifiers.control && matches!(key, "f" | "а" | "k" | "л") {
            self.book_action(BookAction::List, w, cx);
            return true;
        }
        let focused = w.focused(cx);
        if self.tools.panel == Some(Panel::Review) && k.modifiers.control && !k.modifiers.alt {
            match key {
                "f" | "а" | "k" | "л" => {
                    self.review_section(game::Section::Findings, w, cx);
                    w.focus(&self.focus[game::QUERY], cx);
                    return true;
                }
                "s" | "ы" if k.modifiers.shift => {
                    self.export_review(cx);
                    return true;
                }
                "c" | "с" if !k.modifiers.shift && !self.game_text_focused(w, cx) => {
                    self.copy_review(w, cx);
                    return true;
                }
                _ => {}
            }
        }
        if self.tools.panel == Some(Panel::Animation)
            && k.modifiers.control
            && matches!(key, "f" | "а" | "k" | "л")
            && self.motion.player.tracks[self.selected_side()].count > 6
        {
            w.focus(&self.focus[transport::FILTER], cx);
            return true;
        }
        if self.game_text_focused(w, cx)
            || [NAME, SEARCH, transport::TIME, transport::FPS, transport::FILTER]
                .iter()
                .any(|i| focused.as_ref() == Some(&self.focus[*i]))
        {
            return false;
        }
        if key == "f5" && !self.tools.pending() {
            if self.tools.panel == Some(Panel::Review) && self.game.rejected && self.failure_side().is_some() {
                self.retry_load(cx);
            } else {
                self.reload(self.selected_side(), false, cx);
            }
            return true;
        }
        if !k.modifiers.control || k.modifiers.alt {
            return false;
        }
        match key {
            "o" | "щ" if k.modifiers.shift && self.mode == Mode::Compare => self.open_dialog_on(Side::B, cx),
            "b" | "и" => self.set_panel(Some(Panel::Bookmarks), w, cx),
            "m" | "ь" => self.set_panel(Some(Panel::Measure), w, cx),
            "j" | "о" if self.has_motion() => self.set_panel(Some(Panel::Animation), w, cx),
            "e" | "у" => {
                if self.tools.panel != Some(Panel::Explorer) {
                    self.set_panel(Some(Panel::Explorer), w, cx);
                }
                if k.modifiers.shift && self.tools.panel == Some(Panel::Explorer) {
                    self.reveal_file(cx);
                }
            }
            "g" | "п" => {
                self.set_panel(Some(Panel::Review), w, cx);
                if k.modifiers.shift && self.tools.panel == Some(Panel::Review) {
                    self.review_section(game::Section::Profile, w, cx);
                }
            }
            "s" | "ы" => self.capture(true, cx),
            "t" | "е" => self.set_panel(self.tools.panel.is_none().then_some(Panel::Tools), w, cx),
            "c" | "с" if k.modifiers.shift => self.capture(false, cx),
            _ => return false,
        }
        true
    }
}
