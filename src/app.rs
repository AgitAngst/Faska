//! Состояние окна и его режимов, команды и обработка результатов потока F3D.

mod batch;
mod explorer;
mod game;
mod library;
mod locator;
mod surface;
mod text;
mod tools;
mod transport;
mod view;

use self::tools::Tools;
use crate::camera::{CamState, Gesture, History, V3, standard_view};
use crate::files;
use crate::inspect::Appearance;
use crate::thumbs::ThumbService;
use crate::worker::{Cmd, Evt, InputEvent, LoadError, LoadView, MouseButton, Request, Scene, WorkerHandle};
use anvil_gpui::a11y::tab_stop_handle;
use anvil_gpui::gpui::prelude::*;
use anvil_gpui::gpui::{
    Bounds, ElementId, Entity, FocusHandle, KeyDownEvent, PathPromptOptions, Pixels, Rgba, ScrollHandle, Subscription,
    Window,
};
use anvil_gpui::{DialogState, KitSettings, Lang, RasterIcon, SliderState, TextInput, install_key_guard};
use faska::compare::{Comparison, Display, Layout, Pair, Segment, Side};
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

pub(super) fn window_title(lang: Lang) -> &'static str {
    text::get(lang).title
}

#[derive(Clone, Copy, PartialEq)]
enum LoadState {
    Ready,
    Loading,
    Error(LoadError),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    View,
    Folder,
    Inspect,
    Compare,
}

#[derive(Clone, Copy, PartialEq)]
enum InspectKind {
    Appearance,
    Edges,
    Grid,
    Light,
}

#[derive(Clone, Copy)]
struct Wheel {
    at: (i32, i32),
    size: (i32, i32),
    last: Instant,
    factor: f64,
    anchor: Option<V3>,
}

impl Wheel {
    fn continues(&self, at: (i32, i32), size: (i32, i32)) -> bool {
        self.at == at && self.size == size && self.last.elapsed() < Duration::from_millis(300)
    }
}

pub struct Viewer {
    worker: WorkerHandle,
    closing: bool,
    fatal: Option<String>,
    version: String,
    extensions: Arc<HashSet<String>>,
    folder: Option<PathBuf>,
    siblings: Vec<PathBuf>,
    folder_entries: Vec<files::Entry>,
    mode: Mode,
    appearance: Appearance,
    surface: surface::Inspector,
    inspect_info: Option<InspectKind>,
    inspect_scroll: ScrollHandle,
    slider_state: SliderState,
    ribbon: bool,
    query: String,
    folder_sel: usize,
    thumbs: HashMap<PathBuf, RasterIcon>,
    thumb_failed: HashSet<PathBuf>,
    library: library::Library,
    thumb_generation: u64,
    thumb_bg: [f64; 3],
    thumb_service: Option<ThumbService>,
    search: Entity<TextInput>,
    search_focus: FocusHandle,
    search_applied: Option<(Lang, Rgba, Rgba, Rgba)>,
    scene: Option<Scene>,
    other: Option<Scene>,
    comparison: Comparison,
    divider_slider: SliderState,
    dragging_divider: bool,
    tools: Tools,
    explorer: explorer::Explorer,
    game: game::Game,
    batch: batch::Batch,
    locator: locator::Locator,
    motion: crate::worker::Motion,
    transport: transport::Transport,
    seek: u64,
    requested: Option<PathBuf>,
    load: LoadState,
    seq: u64,
    revision: u64,
    pick_size: Option<(i32, i32)>,
    history: History,
    gesture: Option<Gesture>,
    wheel: Option<Wheel>,
    pin: bool,
    only: bool,
    info: bool,
    selecting: bool,
    help: DialogState,
    help_scroll: ScrollHandle,
    _key_guard: Subscription,
    focus: [FocusHandle; view::FOCUS_COUNT],
    last_bg: Option<[f64; 3]>,
    rect: Rc<Cell<[i32; 4]>>,
    cube_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
}

impl Viewer {
    pub fn with(
        mut worker: WorkerHandle,
        window: &mut Window,
        initial: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) -> Self {
        let inbox = worker.take_events().expect("render events");
        let help = DialogState::new();
        let settings0 = KitSettings::of(cx);
        let palette0 = settings0.palette(window);
        let text0 = text::get(settings0.language);
        let search_focus = tab_stop_handle(cx);
        let focus = std::array::from_fn(|_| tab_stop_handle(cx));
        let tools = Tools::new(&focus, palette0, text0, cx);
        let this_weak = cx.weak_entity();
        let search = cx.new(|_cx| {
            TextInput::search(palette0, text0.search, text0.search_ph, text0.clear_search, search_focus.clone())
                .element_id(ElementId::from("folder-search"))
                .shortcut(&["Ctrl", "F"])
                .on_change({
                    let weak = this_weak.clone();
                    move |value, window, cx| {
                        let weak = weak.clone();
                        let query = value.to_owned();
                        window.defer(cx, move |_, cx| {
                            let _ = weak.update(cx, |view, cx| {
                                if view.query != query {
                                    view.query = query;
                                    view.reset_folder_selection();
                                    cx.notify();
                                }
                            });
                        });
                    }
                })
                .on_submit({
                    let weak = this_weak.clone();
                    move |value, _window, cx| {
                        let _ = weak.update_in(cx, |view, window, cx| {
                            view.query = value.to_owned();
                            view.reset_folder_selection();
                            if view.batch.page == batch::Page::Prepare {
                                window.focus(&view.focus[batch::GRID], cx);
                            } else {
                                view.open_first_filtered(window, cx);
                            }
                        });
                    }
                })
        });
        let mut view = Self {
            worker,
            closing: false,
            fatal: None,
            version: String::new(),
            extensions: Arc::default(),
            folder: None,
            siblings: Vec::new(),
            folder_entries: Vec::new(),
            mode: Mode::View,
            appearance: Appearance::default(),
            surface: surface::Inspector::new(),
            locator: locator::Locator::default(),
            inspect_info: None,
            inspect_scroll: ScrollHandle::default(),
            slider_state: SliderState::new(),
            ribbon: true,
            query: String::new(),
            folder_sel: 0,
            thumbs: HashMap::new(),
            thumb_failed: HashSet::new(),
            library: library::Library::default(),
            thumb_generation: 0,
            thumb_bg: [0.93, 0.94, 0.96],
            thumb_service: None,
            search,
            search_focus,
            search_applied: None,
            scene: None,
            other: None,
            comparison: Comparison::default(),
            divider_slider: SliderState::new(),
            dragging_divider: false,
            tools,
            explorer: explorer::Explorer::default(),
            game: game::Game::new(&focus, palette0, text0, cx),
            batch: batch::Batch::new(&focus, palette0, text0, cx),
            motion: Default::default(),
            transport: transport::Transport::new(&focus, palette0, text0, cx),
            seek: 0,
            requested: None,
            load: LoadState::Ready,
            seq: 0,
            revision: 0,
            pick_size: None,
            history: History::default(),
            gesture: None,
            wheel: None,
            pin: false,
            only: false,
            info: false,
            selecting: false,
            _key_guard: install_key_guard(help.clone(), cx),
            help,
            help_scroll: ScrollHandle::default(),
            focus,
            last_bg: None,
            rect: Rc::new(Cell::new([0; 4])),
            cube_bounds: Rc::new(Cell::new(None)),
        };
        let this = cx.weak_entity();
        window.on_window_should_close(cx, move |_, cx| {
            this.update(cx, |view, cx| {
                if view.closing {
                    return false;
                }
                view.closing = true;
                view.end_visit();
                view.surface.cancel();
                view.tools.watch = None;
                view.tools.rejected = Pair::default();
                if let Some(service) = &view.game.service {
                    service.request_stop();
                }
                view.scene = None;
                view.other = None;
                // Поток миниатюр держит отправителя событий: без остановки
                // канал не отключится и окно не закроется.
                if let Some(service) = &view.thumb_service {
                    service.request_stop();
                }
                view.worker.release_event_sender();
                view.worker.send(Cmd::Shutdown);
                cx.notify();
                // Владелец окна нужен до освобождения контекста. Дождёмся
                // отключения канала, оставляя очередь сообщений Windows живой.
                false
            })
            .unwrap_or(true)
        });
        view.track_inspect_focus(window, cx);
        view.track_surface_focus(window, cx);
        view.track_tools_focus(window, cx);
        window.focus(&view.focus[view::VIEWPORT], cx);
        view.read_favorites(None, cx);
        spawn_events(inbox, cx);
        if let Some(path) = initial {
            view.request_load(path, cx);
        }
        view
    }

    fn size(&self) -> (i32, i32) {
        let [_, _, w, h] = self.rect.get();
        (w, h)
    }

    fn can_navigate(&self) -> bool {
        self.mode != Mode::Folder
            && self.scene.is_some()
            && self.load != LoadState::Loading
            && !self.help.is_open()
            && !self.selecting
            && !self.closing
            && self.fatal.is_none()
    }

    fn invalidate_navigation(&mut self) {
        self.revision += 1;
        self.pick_size = None;
        self.tools.pick = None;
        self.dragging_divider = false;
        self.gesture = None;
        self.wheel = None;
    }

    fn update_visibility(&self) {
        self.worker.send(Cmd::SetVisible(
            self.mode != Mode::Folder && !self.help.is_open() && !self.selecting && self.fatal.is_none(),
        ));
    }

    /// Перечисление файлов оставляем фоновому исполнителю. При листании
    /// той же папки стрелки используют готовый список даже во время чтения.
    fn index_folder(&mut self, path: &Path, cx: &mut Context<Self>) {
        let Some(dir) = path.parent() else { return };
        if self.extensions.is_empty() || self.folder.as_deref() == Some(dir) || !faska::resources::local_path(path) {
            return;
        }
        let folder = dir.to_owned();
        self.folder = Some(folder.clone());
        self.siblings.clear();
        self.folder_entries.clear();
        self.library.directory_id += 1;
        let id = self.library.directory_id;
        self.library.reading = true;
        if !self.showing_favorites() {
            self.library.matches.clear();
            self.library.eligible = 0;
            self.queue_thumbnails();
        }
        let exts = self.extensions.clone();
        let path = path.to_owned();
        let task = cx.background_executor().spawn(async move { files::entries(&path, &exts) });
        cx.spawn(async move |this, cx| {
            let list = task.await;
            let _ = this.update(cx, move |view, cx| {
                if !view.closing && view.library.directory_id == id && view.folder.as_ref() == Some(&folder) {
                    view.library.reading = false;
                    view.siblings = list.iter().map(|e| e.path.clone()).collect();
                    view.folder_entries = list;
                    view.scroll_strip_to_active();
                    if !view.showing_favorites() {
                        view.reset_folder_selection();
                        view.queue_thumbnails();
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn open_path(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if self.help.is_open() || self.selecting || self.closing || self.fatal.is_some() {
            return;
        }
        self.folder = None;
        if self.mode != Mode::Compare {
            self.set_mode(Mode::View, window, cx);
        }
        window.focus(&self.focus[view::VIEWPORT], cx);
        self.request_load(path, cx);
        self.update_visibility();
    }

    fn request_load(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.open_on(self.selected_side(), path, None, cx);
    }

    fn start_load(&mut self, side: Side, path: PathBuf, view: LoadView, cx: &mut Context<Self>) {
        self.end_visit();
        self.game.clear();
        let start = Instant::now();
        let path = std::path::absolute(&path).unwrap_or(path);
        self.seq += 1;
        self.follow_batch_load(side, &path, self.seq);
        self.invalidate_navigation();
        if side == self.selected_side() {
            self.index_folder(&path, cx);
        }
        self.requested = Some(path.clone());
        self.load = LoadState::Loading;
        self.tools.pending[side] = Some(tools::Pending { seq: self.seq, view, path: path.clone() });
        self.worker.send(Cmd::Load(Request { seq: self.seq, side, path, view, appearance: self.appearance, start }));
        cx.notify();
    }

    fn browse(&mut self, forward: bool, cx: &mut Context<Self>) {
        if let Some(base) =
            self.tools.pending[self.selected_side()].as_ref().map(|p| p.path.as_path()).or(self.active_path())
            && let Some(next) = files::neighbour(&self.siblings, base, forward)
            && next != base
        {
            self.request_load(next, cx);
        }
    }

    /// Путь показанной (или загружаемой) модели — общая отметка папки и ленты.
    pub(super) fn active_path(&self) -> Option<&Path> {
        self.selected_scene().map(|s| s.path.as_path()).or(self.requested.as_deref())
    }

    pub(super) fn set_mode(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode == mode || self.closing {
            return;
        }
        self.leave_batch_report();
        self.batch.page = batch::Page::Grid;
        self.batch.explain = false;
        self.end_visit();
        self.invalidate_navigation();
        self.game.clear();
        if self.mode == Mode::Inspect {
            self.leave_surface();
        }
        self.tools.panel = None;
        if self.tools.measuring && self.tools.line.is_some_and(|l| l.last.is_none()) {
            self.clear_measurement();
        }
        self.tools.measuring = false;
        self.tools.aim = None;
        let leaving_saved = self.showing_favorites();
        self.library.confirm_clear = false;
        self.mode = mode;
        self.sync_comparison(cx);
        match mode {
            Mode::Folder => {
                self.only = false;
                self.refresh_library(cx);
                window.focus(&self.search_focus, cx);
            }
            Mode::View | Mode::Inspect | Mode::Compare => {
                if leaving_saved {
                    self.reset_folder_selection();
                    self.queue_thumbnails();
                }
                self.scroll_strip_to_active();
                window.focus(&self.focus[view::VIEWPORT], cx);
            }
        }
        self.update_visibility();
        cx.notify();
    }

    pub(super) fn open_card(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if self.help.is_open() || self.selecting || self.closing || self.fatal.is_some() {
            return;
        }
        if self.mode != Mode::Compare {
            self.set_mode(Mode::View, window, cx);
        }
        if self.active_path() != Some(&path)
            || matches!(self.load, LoadState::Error(_))
            || self.tools.pending[self.selected_side()].is_some()
        {
            self.request_load(path, cx);
        }
        window.focus(&self.focus[view::VIEWPORT], cx);
        self.update_visibility();
        cx.notify();
    }

    fn open_first_filtered(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(first) = self.matched(0) {
            let path = first.path.clone();
            self.open_card(path, window, cx);
        }
    }

    fn open_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(entry) = self.matched(self.folder_sel) {
            self.open_card(entry.path.clone(), window, cx);
        }
    }

    fn folder_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.query.is_empty() {
            self.search.update(cx, |input, cx| input.clear(window, cx));
            self.query.clear();
            self.reset_folder_selection();
            cx.notify();
        } else {
            self.set_mode(Mode::View, window, cx);
        }
    }

    /// Клавиши сетки папки; работают только при фокусе на самой сетке,
    /// чтобы не отбирать стрелки у поля поиска и кнопок.
    fn folder_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if window.focused(cx) != Some(self.focus[view::FOLDER].clone()) {
            return false;
        }
        let len = self.library.matches.len();
        if len == 0 {
            return matches!(key, "left" | "right" | "up" | "down" | "home" | "end" | "enter");
        }
        let sel = self.folder_sel.min(len - 1);
        let next = match key {
            "left" => {
                if sel == 0 {
                    len - 1
                } else {
                    sel - 1
                }
            }
            "right" => (sel + 1) % len,
            "up" => (sel + len - self.library.columns.max(1).min(len)) % len,
            "down" => (sel + self.library.columns.max(1).min(len)) % len,
            "home" => 0,
            "end" => len - 1,
            "enter" => {
                self.open_selected(window, cx);
                return true;
            }
            _ => return false,
        };
        self.folder_sel = next;
        self.scroll_to_selection();
        cx.notify();
        true
    }

    fn apply_camera(&mut self, state: CamState, cx: &mut Context<Self>) {
        if !self.can_navigate() {
            return;
        }
        self.invalidate_navigation();
        if let Some(scene) = &mut self.scene
            && state != scene.state
        {
            self.history.record(scene.state);
            scene.state = state;
            self.send_camera();
            cx.notify();
        }
    }

    fn send_camera(&self) {
        if let Some(scene) = &self.scene
            && self.can_navigate()
        {
            self.worker.send(Cmd::Camera { seq: self.seq, state: scene.state });
        }
    }

    fn fit(&mut self) {
        if self.can_navigate() {
            if self.locator.visit.is_some() {
                self.refit_visit(false);
                return;
            }
            self.invalidate_navigation();
            self.worker.send(Cmd::Fit { seq: self.seq, revision: self.revision });
        }
    }

    fn go_home(&mut self, cx: &mut Context<Self>) {
        if self.locator.visit.is_some() {
            self.refit_visit(true);
            return;
        }
        if let Some(scene) = &self.scene {
            self.apply_camera(scene.home, cx);
        }
    }

    fn undo(&mut self, cx: &mut Context<Self>) {
        if !self.can_navigate() {
            return;
        }
        self.invalidate_navigation();
        if let Some(visit) = &mut self.locator.visit {
            if let Some(mut next) = visit.desired
                && !next.choice.uv
                && let Some(cam) = visit.history.pop()
            {
                next.camera = cam;
                self.request_focus(next);
                cx.notify();
            }
            return;
        }
        if let Some(prev) = self.history.pop()
            && let Some(scene) = &mut self.scene
        {
            scene.state = prev;
            cx.notify();
        }
        self.send_camera();
    }

    fn set_view(&mut self, name: &str, cx: &mut Context<Self>) {
        if self.locator.visit.is_some() {
            self.adjust_visit(Some(name));
            return;
        }
        if let Some(scene) = &self.scene {
            let mut cam = scene.state;
            standard_view(&mut cam, name);
            self.apply_camera(cam, cx);
        }
    }

    fn toggle_pin(&mut self, cx: &mut Context<Self>) {
        if self.can_navigate() && self.locator.visit.is_none() {
            self.pin = !self.pin;
            cx.notify();
        }
    }

    fn toggle_ortho(&mut self, cx: &mut Context<Self>) {
        if self.locator.visit.is_some() {
            self.adjust_visit(None);
            return;
        }
        if let Some(scene) = &self.scene {
            let mut cam = scene.state;
            cam.orthographic = !cam.orthographic;
            self.apply_camera(cam, cx);
        }
    }

    /// Для возврата материала используем обычную очередь загрузки: в ней уже
    /// есть индикатор, отмена устаревших запросов и восстановление после ошибки.
    fn set_appearance(&mut self, next: Appearance, window: &mut Window, cx: &mut Context<Self>) {
        if self.appearance == next || !self.can_navigate() {
            return;
        }
        let reload = self.appearance.needs_reload(next);
        self.appearance = next;
        if reload && let Some(scene) = &self.scene {
            window.focus(&self.focus[view::VIEWPORT], cx);
            self.start_load(Side::A, scene.path.clone(), LoadView::RestoreMaterial(scene.state), cx);
        } else {
            self.worker.send(Cmd::Appearance(next));
            cx.notify();
        }
    }

    fn toggle_only(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode == Mode::Folder {
            return;
        }
        self.invalidate_navigation();
        self.only = !self.only;
        window.focus(&self.focus[view::VIEWPORT], cx);
        cx.notify();
    }

    fn toggle_help(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.invalidate_navigation();
        if self.help.is_open() {
            self.help.complete(window, cx);
        } else {
            self.help_scroll.set_offset(Default::default());
            self.help.open(window, cx);
        }
        self.update_visibility();
        cx.notify();
    }

    fn open_dialog(&mut self, cx: &mut Context<Self>) {
        self.open_dialog_on(self.selected_side(), cx);
    }

    fn open_dialog_on(&mut self, side: Side, cx: &mut Context<Self>) {
        if self.selecting || self.help.is_open() || self.fatal.is_some() || self.closing {
            return;
        }
        self.invalidate_navigation();
        self.selecting = true;
        self.update_visibility();
        let prompt = text::get(KitSettings::of(cx).language).choose;
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(prompt.into()),
        });
        cx.spawn(async move |this, cx| {
            let result = rx.await;
            let _ = this.update_in(cx, |view, window, cx| {
                view.selecting = false;
                view.update_visibility();
                match result {
                    Ok(Ok(Some(paths))) => {
                        if let Some(first) = paths.into_iter().next() {
                            if view.mode == Mode::Compare {
                                view.open_on(side, first, None, cx);
                                window.focus(&view.focus[view::VIEWPORT], cx);
                            } else {
                                view.open_path(first, window, cx);
                            }
                        }
                    }
                    Ok(Ok(None)) => {}
                    _ => {
                        view.load = LoadState::Error(LoadError::Access);
                        view.requested = None;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn request_pick(&mut self, x: i32, y: i32) {
        self.revision += 1;
        let size = self.size();
        self.pick_size = Some(size);
        self.worker.send(Cmd::Pick { seq: self.seq, revision: self.revision, x, y, layout: self.layout() });
    }

    fn zoom(&mut self, delta: i16, x: i32, y: i32) -> bool {
        let size = self.size();
        if delta == 0 || !(0..size.0).contains(&x) || !(0..size.1).contains(&y) {
            return false;
        }
        let factor = 1.12_f64.powf(f64::from(delta) / 120.0);
        if let Some(wheel) = &mut self.wheel
            && wheel.continues((x, y), size)
        {
            wheel.last = Instant::now();
            if let (Some(anchor), Some(scene)) = (wheel.anchor, &mut self.scene) {
                scene.state.zoom_at_point(anchor, factor);
                return true;
            }
            // До прихода глубины сохраняем все деления колеса. Первое деление
            // тоже должно приближать к поверхности, а не к плоскости фокуса.
            wheel.factor *= factor;
            return false;
        }
        self.invalidate_navigation();
        self.wheel = Some(Wheel { at: (x, y), size, last: Instant::now(), factor, anchor: None });
        self.request_pick(x, y);
        false
    }

    fn picked(&mut self, version: Option<u64>, point: Option<V3>) -> bool {
        if self.pick_size.take() != Some(self.size()) || !self.can_navigate() {
            self.wheel = None;
            return false;
        }
        if let Some(needed) = self.tools.pick.take() {
            self.tools.pick_error = Segment::pick(&mut self.tools.line, needed, version, point).err();
            return false;
        }
        let layout = self.layout();
        let Some(scene) = &mut self.scene else { return false };
        let before = scene.state;
        if let Some(wheel) = &mut self.wheel {
            let (x, y) = wheel.at;
            let anchor = point.or_else(|| layout.focal_point(before, x, y)).unwrap_or(before.focal);
            wheel.anchor = Some(anchor);
            scene.state.zoom_at_point(anchor, wheel.factor);
        } else if let Some(point) = point {
            scene.state.focus_on(point);
        }
        if before == scene.state {
            return false;
        }
        self.history.record(before);
        true
    }

    fn handle_input(&mut self, input: InputEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        // При перепроверке источника щелчок по видимой сцене по-прежнему
        // возвращает ей клавиатуру, в том числе для быстрой смены файла.
        if matches!(input, InputEvent::Down { .. })
            && self.load == LoadState::Loading
            && self.scene.is_some()
            && !self.selecting
            && !self.help.is_open()
            && self.mode != Mode::Folder
        {
            window.focus(&self.focus[view::VIEWPORT], cx);
        }
        if !self.can_navigate() {
            return false;
        }
        if self.locator.visit.is_some() {
            self.visit_input(input, window, cx);
            return false;
        }
        if self.flat_input(input, window, cx) {
            return false;
        }
        match input {
            InputEvent::Down { button, x, y, shift } => {
                window.focus(&self.focus[view::VIEWPORT], cx);
                self.invalidate_navigation();
                if button == MouseButton::Left && !shift {
                    if self.layout().divider_hit(x, window.scale_factor()) {
                        self.dragging_divider = true;
                        return false;
                    }
                    if self.tools.measuring {
                        self.measure_at(x, y);
                        return false;
                    }
                }
                self.gesture =
                    Some(Gesture { pan: shift || button == MouseButton::Middle, last: (x, y), started: false });
            }
            InputEvent::Move { x, y, middle, shift } => {
                if self.dragging_divider {
                    self.comparison.drag_to(x, self.size().0);
                    self.worker.send(Cmd::Compare(Some(self.comparison)));
                    return false;
                }
                let height = self.size().1;
                if let (Some(gesture), Some(scene)) = (&mut self.gesture, &mut self.scene) {
                    return gesture.move_to((x, y), middle || shift, height, &mut scene.state, &mut self.history);
                }
            }
            InputEvent::Up => {
                self.gesture = None;
                self.dragging_divider = false;
            }
            InputEvent::DoubleClick { x, y } => {
                self.invalidate_navigation();
                if self.tools.measuring {
                    self.measure_at(x, y);
                } else {
                    self.request_pick(x, y);
                }
            }
            InputEvent::Wheel { delta, x, y } => return self.zoom(delta, x, y),
        }
        false
    }

    fn apply_events(&mut self, events: Vec<Evt>, window: &mut Window, cx: &mut Context<Self>) {
        if self.closing {
            return;
        }
        let mut changed = false;
        for event in events {
            match event {
                Evt::Readers(exts) => {
                    self.extensions = Arc::new(exts.into_iter().collect());
                    if let Some(path) = self.requested.clone() {
                        self.index_folder(&path, cx);
                    }
                }
                Evt::Version(v) => {
                    self.version = v;
                    if !self.entries().is_empty() {
                        self.queue_thumbnails();
                    }
                }
                Evt::Result(result) => {
                    changed = false;
                    self.finish_load(*result, cx);
                }
                Evt::Captured(result) => self.finish_capture(result, cx),
                Evt::ReviewReady => {
                    self.receive_review();
                    self.receive_batch(window, cx);
                }
                Evt::Frozen { ticket, motion } => {
                    if ticket.versions == self.versions() {
                        self.accept_motion(*motion);
                        self.refresh_transport(window, cx);
                        self.prepare_visit(ticket, cx);
                    }
                }
                Evt::Highlighted { stamp, result } => self.confirm_visit(stamp, result, window, cx),
                Evt::Surface { id, version, settings, result } => {
                    self.accept_surface(id, version, settings, result, cx)
                }
                Evt::Playback { versions, motion } => {
                    if versions == self.versions() {
                        self.accept_motion(*motion);
                        self.refresh_transport(window, cx);
                        cx.notify();
                    }
                }
                Evt::Fitted { seq, revision, state } if seq == self.seq && revision == self.revision => {
                    if let Some(scene) = &mut self.scene
                        && state != scene.state
                    {
                        self.history.record(scene.state);
                        scene.state = state;
                        changed = true;
                    }
                }
                Evt::Picked { seq, revision, version, point } if seq == self.seq && revision == self.revision => {
                    changed |= self.picked(version, point);
                }
                Evt::Thumbnail { generation, path, raw } => {
                    if generation == self.thumb_generation && self.library.visible.contains(&path) {
                        if let Some(icon) = raw.and_then(|(w, h, rgba)| RasterIcon::from_rgba(w, h, &rgba)) {
                            self.thumb_failed.remove(&path);
                            if let Some(RasterIcon::Render(old)) = self.thumbs.insert(path, icon) {
                                let _ = window.drop_image(old);
                            }
                        } else {
                            self.thumb_failed.insert(path);
                        }
                    }
                }
                Evt::Thumbnails(progress) if progress.generation == self.thumb_generation => {
                    self.worker.send(Cmd::Thumbnails(progress));
                    self.library.progress = progress;
                    if self.library.cache_open
                        && progress.total > 0
                        && progress.done == progress.total
                        && !self.library.confirm_clear
                    {
                        self.cache_operation(false, cx);
                    }
                }
                Evt::Dropped(path) => self.open_path(path, window, cx),
                Evt::Input(input) => {
                    if changed
                        && matches!(
                            input,
                            InputEvent::Down { .. } | InputEvent::DoubleClick { .. } | InputEvent::Wheel { .. }
                        )
                    {
                        self.send_camera();
                        changed = false;
                    }
                    changed |= self.handle_input(input, window, cx);
                }
                Evt::Fatal(msg) => {
                    self.fatal = Some(msg);
                    self.load = LoadState::Ready;
                    self.scene = None;
                    self.other = None;
                }
                _ => {}
            }
        }
        if changed {
            self.send_camera();
        }
        cx.notify();
    }

    fn on_viewport_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        if self.help.is_open() || self.closing || self.selecting || key.modifiers.control || key.modifiers.alt {
            return;
        }
        if self.measure_key(key.key.as_str(), key.modifiers.shift) {
            cx.notify();
            cx.stop_propagation();
            return;
        }
        if self.visit_key(key.key.as_str())
            || self.surface_key(key.key.as_str(), key.modifiers.shift, cx)
            || self.motion_key(key.key.as_str(), key.modifiers.shift)
        {
            cx.stop_propagation();
            return;
        }
        match key.key.as_str() {
            "a" | "ф" if self.mode == Mode::Compare => self.show_comparison(Display::Full(Side::A), cx),
            "b" | "и" if self.mode == Mode::Compare => self.show_comparison(Display::Full(Side::B), cx),
            "w" | "ц" if self.mode == Mode::Compare => self.show_comparison(Display::Wipe, cx),
            "s" | "ы" if self.mode == Mode::Compare => self.show_comparison(Display::Beside, cx),
            "x" | "ч" if self.mode == Mode::Compare => self.swap_models(cx),
            "left" => self.browse(false, cx),
            "right" => self.browse(true, cx),
            "home" => self.go_home(cx),
            "enter" => self.fit(),
            "backspace" => self.undo(cx),
            "1" => self.set_view("front", cx),
            "3" => self.set_view("right", cx),
            "7" => self.set_view("top", cx),
            "9" => self.set_view("iso", cx),
            "5" => self.toggle_ortho(cx),
            "p" | "P" | "з" | "З" => self.toggle_pin(cx),
            "h" | "H" | "р" | "Р" => self.toggle_only(window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn on_global_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        if self.closing || self.selecting {
            return;
        }
        if key.key == "f1" {
            self.toggle_help(window, cx);
        } else if self.help.is_open() {
            if !self.scroll_help(&key.key) {
                return;
            }
            cx.notify();
        } else if self.batch_key(event, window, cx)
            || self.library_key(event, window, cx)
            || self.tools_key(event, window, cx)
        {
            // Ввод в панели и команды инструментов обработаны до клавиш сцены.
        } else if key.modifiers.control && !key.modifiers.alt && matches!(key.key.as_str(), "i" | "I" | "ш" | "Ш") {
            if self.mode == Mode::Inspect {
                self.set_panel(None, window, cx);
            } else {
                self.set_mode(Mode::Inspect, window, cx);
            }
            self.surface_tab(true, window, cx);
        } else if key.modifiers.control && matches!(key.key.as_str(), "f" | "F" | "k" | "K" | "а" | "А" | "к" | "К")
        {
            if self.mode == Mode::Folder {
                window.focus(&self.search_focus, cx);
            } else {
                self.set_mode(Mode::Folder, window, cx);
            }
        } else if self.mode == Mode::Folder
            && self.batch.page == batch::Page::Grid
            && key.key == "enter"
            && window.focused(cx) == Some(self.search_focus.clone())
        {
            // Страховка к on_submit поля: IME может съесть Enter раньше поля.
            self.open_first_filtered(window, cx);
        } else if self.mode == Mode::Folder && self.folder_key(key.key.as_str(), window, cx) {
            // Выбор сетки обработан выше.
        } else if self.mode == Mode::Folder && key.key == "escape" {
            self.folder_escape(window, cx);
        } else if key.modifiers.control && matches!(key.key.as_str(), "o" | "O" | "щ" | "Щ") {
            self.open_dialog(cx);
        } else if key.key == "escape" && self.only {
            self.toggle_only(window, cx);
        } else if key.key == "escape"
            && self.mode == Mode::Inspect
            && (self.inspect_info.take().is_some() || self.surface.help.take().is_some())
        {
            window.focus(&self.focus[view::VIEWPORT], cx);
            cx.notify();
        } else if key.key == "escape"
            && self.mode == Mode::Inspect
            && (self.surface.busy
                || self.surface.shown.mode != faska::surface::Mode::Model
                || self.surface.problem.is_some())
        {
            self.show_surface(faska::surface::Mode::Model, cx);
            window.focus(&self.focus[view::VIEWPORT], cx);
        } else if key.key == "escape" && self.info {
            self.info = false;
            window.focus(&self.focus[view::VIEWPORT], cx);
            cx.notify();
        } else {
            return;
        }
        cx.stop_propagation();
    }
}

/// Отключение канала означает, что движок и окно уже освобождены.
fn spawn_events(rx: Receiver<Evt>, cx: &mut Context<Viewer>) {
    cx.spawn(async move |this, cx| {
        loop {
            cx.background_executor().timer(Duration::from_millis(8)).await;
            let mut events = Vec::new();
            let disconnected = loop {
                match rx.try_recv() {
                    Ok(event) => events.push(event),
                    Err(TryRecvError::Empty) => break false,
                    Err(TryRecvError::Disconnected) => break true,
                }
            };
            if events.is_empty() && !disconnected {
                continue;
            }
            let result = this.update_in(cx, |view, window, cx| {
                view.apply_events(events, window, cx);
                if disconnected {
                    view.worker.join();
                    if view.closing {
                        window.remove_window();
                    } else if view.fatal.is_none() {
                        view.fatal = Some("Render thread stopped".into());
                        view.scene = None;
                        cx.notify();
                    }
                }
            });
            if result.is_err() || disconnected {
                break;
            }
        }
    })
    .detach();
}
