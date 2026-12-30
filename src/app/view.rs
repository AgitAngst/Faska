//! Окно Anvil. Интерактивные элементы вынесены за границы нативной поверхности.

use super::{
    InspectKind, LoadState, Mode, Viewer, batch, explorer, game, locator,
    text::{self, Text},
    tools::{self, BookAction, Panel},
};
use faska::compare::{Display, Side};
mod caption;
mod folder_review;
mod library;
mod panels;
mod review;
mod surface;
mod timeline;
use crate::camera::{self, CamState};
use crate::cube::{CubeFace, hit_face, visible_faces};
use crate::inspect::{Appearance, model_rows};
use crate::util::human_size;
use crate::worker::Cmd;
use anvil_gpui::gpui::prelude::*;
use anvil_gpui::gpui::{
    AccessibleAction, ClipboardItem, Div, ElementId, ExternalPaths, FocusHandle, Hsla, KeyDownEvent, MouseButton,
    MouseDownEvent, ObjectFit, PathBuilder, Pixels, Point, Rgba, Role, StyledImage, Window, canvas, div, img, point,
    px,
};
use anvil_gpui::palette::ensure_contrast;
use anvil_gpui::{
    Button, Dialog, Icon, IconButton, Kind, KitSettings, Lang, Palette, RasterIcon, Segmented, SegmentedOption, Slider,
    Spinner, Switch, TabOption, Tabs, ThemeChoice, Title, Toggle, sizes, typography,
};
use caption::{mono, note};
use std::path::Path;

pub(super) const VIEWPORT: usize = 0;
pub(super) const FOLDER: usize = 28;
const REFRESH_FOLDER: usize = 275;
const CLOSE_HELP: usize = 25;
const INSPECT_TAB: usize = 30;
const ORIGINAL: usize = 31;
const CLAY: usize = 32;
const EDGES: usize = 33;
const GRID: usize = 34;
const LIGHT: usize = 35;
const INFO_APPEARANCE: usize = 36;
const INFO_EDGES: usize = 37;
const INFO_GRID: usize = 38;
const INFO_LIGHT: usize = 39;
const INSPECT_HOME: usize = 40;
const INSPECT_RESET: usize = 41;
const COPY_PATH: usize = 42;
const RETRY_LOAD: usize = 46;
pub(super) const FOCUS_COUNT: usize = batch::END;
const VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), ".", env!("FASKA_BUILD"));
const CUBE_SIDE: f64 = 52.0;
const CUBE_BOX: f32 = 96.0;

fn scene_bg(palette: Palette) -> [f64; 3] {
    let a = palette.bg;
    let b = palette.raised;
    let mix = |x: f32, y: f32| f64::from(x + (y - x) * 0.55);
    [mix(a.r, b.r), mix(a.g, b.g), mix(a.b, b.b)]
}

fn file_name(path: &Path) -> String {
    path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned()
}

fn axis_colors(p: Palette, axis: usize) -> (Rgba, Rgba) {
    let fill = [p.danger, p.success, p.accent][axis];
    (fill, ensure_contrast(p.on_accent, &[fill], 4.5))
}

fn row() -> Div {
    div().flex().flex_row().items_center().gap(px(sizes::GAP_X))
}

fn separator(p: Palette) -> Div {
    div().flex_none().w(px(1.0)).h(px(20.0)).bg(p.border)
}

impl Viewer {
    fn h(&self, index: usize) -> FocusHandle {
        self.focus[index].clone()
    }

    fn header(&self, p: Palette, t: &Text, settings: KitSettings, cx: &Context<Self>) -> Div {
        let languages = Segmented::new(
            p,
            "language",
            t.language,
            vec![
                SegmentedOption::new(Lang::Ru, "Русский").label("RU"),
                SegmentedOption::new(Lang::En, "English").label("EN"),
            ],
            settings.language,
        )
        .focus_handles(vec![self.h(1), self.h(2)])
        .on_change(cx, |_: &mut Viewer, lang, window, cx| {
            KitSettings::update(cx, |settings| settings.language = lang);
            window.set_window_title(super::window_title(lang));
            cx.notify();
        });
        let themes = Segmented::new(
            p,
            "theme",
            t.theme,
            vec![
                SegmentedOption::new(ThemeChoice::System, t.system),
                SegmentedOption::new(ThemeChoice::Light, t.light),
                SegmentedOption::new(ThemeChoice::Dark, t.dark),
            ],
            settings.theme,
        )
        .focus_handles(vec![self.h(3), self.h(4), self.h(5)])
        .on_change(cx, |_: &mut Viewer, theme, _, cx| {
            KitSettings::update(cx, |settings| settings.theme = theme);
            cx.notify();
        });
        row()
            .h(px(sizes::TOP_BAR_H))
            .w_full()
            .flex_none()
            .px(px(sizes::BAR_PAD_X))
            .bg(p.surface)
            .border_b_1()
            .border_color(p.border)
            .child(
                row()
                    .size(px(30.0))
                    .rounded(px(sizes::RADIUS_CONTROL))
                    .bg(p.accent)
                    .justify_center()
                    .child(Icon::Cube.element(px(18.0), p.on_accent)),
            )
            .child(Title::sized(p, "brand", text::BRAND, typography::CARD_TITLE.size))
            .child(mono(p, "version", VERSION).color(p.weak))
            .child(div().w(px(12.0)))
            .child(
                Tabs::new(
                    p,
                    "mode",
                    t.modes,
                    vec![
                        TabOption::new(t.view),
                        TabOption::new(t.folder),
                        TabOption::new(t.inspect),
                        TabOption::new(t.compare),
                    ],
                    match self.mode {
                        Mode::View => 0,
                        Mode::Folder => 1,
                        Mode::Inspect => 2,
                        Mode::Compare => 3,
                    },
                )
                .focus_handles(vec![self.h(26), self.h(27), self.h(INSPECT_TAB), self.h(43)])
                .on_select(cx, |this, idx, window, cx| {
                    this.set_mode(
                        match idx {
                            0 => Mode::View,
                            1 => Mode::Folder,
                            2 => Mode::Inspect,
                            _ => Mode::Compare,
                        },
                        window,
                        cx,
                    );
                }),
            )
            .when(self.mode != Mode::Folder, |header| {
                header.child(separator(p)).child(
                    Toggle::new(p, "tools", t.tools_hint, self.tools.panel.is_some())
                        .label(t.tools)
                        .focus(self.h(45))
                        .disabled(self.tools.capturing)
                        .on_click(cx, |this, w, cx| {
                            this.set_panel(this.tools.panel.is_none().then_some(Panel::Tools), w, cx);
                        }),
                )
            })
            .child(div().flex_1())
            .child(languages)
            .child(separator(p))
            .child(themes)
    }

    fn toolbar(&self, p: Palette, t: &Text, cx: &Context<Self>) -> impl IntoElement {
        let busy = self.load == LoadState::Loading;
        let ready = self.can_navigate();
        let browsing = self.siblings.len() > 1 && self.fatal.is_none();
        let mut title = row().flex_1().min_w(px(0.0));
        if let Some(scene) = self.selected_scene() {
            title = title.child(div().min_w(px(0.0)).overflow_hidden().child(
                Title::sized_at(p, "model-name".into(), file_name(&scene.path), typography::BODY.size).truncate(true),
            ));
            if let Some(idx) = self.siblings.iter().position(|item| *item == scene.path) {
                title = title.child(div().flex_none().child(note(
                    p,
                    "file-position",
                    format!("{} {} {}", idx + 1, t.of, self.siblings.len()),
                )));
            }
        }
        if busy {
            title = row()
                .flex_1()
                .min_w(px(0.0))
                .child(Spinner::new(p, "opening", t.loading))
                .child(note(p, "loading", t.loading));
            if let Some(path) = &self.requested {
                title = title.child(div().min_w(px(0.0)).overflow_hidden().child(
                    Title::sized_at(p, "requested-name".into(), file_name(path), typography::BODY.size).truncate(true),
                ));
            }
        }
        let visit = self.locator.visit.as_ref();
        let focus = self.locator.shown();
        let orthographic = focus
            .map(|f| f.camera.orthographic)
            .unwrap_or_else(|| self.scene.as_ref().is_some_and(|scene| scene.state.orthographic));
        row()
            .id("toolbar")
            .role(Role::Toolbar)
            .aria_label(t.view)
            .h(px(46.0))
            .w_full()
            .flex_none()
            .px(px(sizes::BAR_PAD_X))
            .bg(p.card)
            .border_b_1()
            .border_color(p.border)
            .child(
                Button::secondary(p, "open", t.open)
                    .focus(self.h(6))
                    .disabled(self.fatal.is_some())
                    .on_click(cx, |this, _, cx| this.open_dialog(cx)),
            )
            .child(
                IconButton::new(p, "prev", Icon::ArrowLeft, t.previous)
                    .focus(self.h(7))
                    .disabled(!browsing)
                    .on_click(cx, |this, _, cx| this.browse(false, cx)),
            )
            .child(
                IconButton::new(p, "next", Icon::ArrowRight, t.next)
                    .focus(self.h(8))
                    .disabled(!browsing)
                    .on_click(cx, |this, _, cx| this.browse(true, cx)),
            )
            .child(title)
            .child(
                IconButton::new(p, "reload", Icon::Refresh, t.reload_hint)
                    .focus(self.h(44))
                    .disabled(!ready)
                    .on_click(cx, |this, _, cx| this.reload(this.selected_side(), false, cx)),
            )
            .child(
                Toggle::new(p, "pin-view", t.pin_hint, self.pin)
                    .focus(self.h(9))
                    .label(t.pin)
                    .disabled(!ready || visit.is_some())
                    .on_click(cx, |this, _, cx| this.toggle_pin(cx)),
            )
            .child(
                Toggle::new(p, "ortho", t.ortho_hint, orthographic)
                    .focus(self.h(10))
                    .label(t.ortho)
                    .disabled(!ready || focus.is_some_and(|f| f.choice.uv))
                    .on_click(cx, |this, _, cx| this.toggle_ortho(cx)),
            )
            .child(
                Toggle::new(p, "ribbon-toggle", t.ribbon_hint, self.ribbon)
                    .focus(self.h(29))
                    .label(t.ribbon)
                    .disabled(self.siblings.len() < 2 || self.fatal.is_some())
                    .on_click(cx, |this, _, cx| {
                        this.ribbon = !this.ribbon;
                        if this.ribbon {
                            this.queue_thumbnails();
                        }
                        cx.notify();
                    }),
            )
            .child(IconButton::new(p, "info", Icon::Info, t.info).focus(self.h(11)).on_click(cx, |this, _, cx| {
                this.info = !this.info;
                cx.notify();
            }))
            .child(separator(p))
            .child(
                IconButton::new(p, "undo", Icon::Undo, t.undo_hint)
                    .focus(self.h(12))
                    .disabled(
                        !ready
                            || visit.map_or_else(|| self.history.is_empty(), |v| v.history.is_empty())
                            || focus.is_some_and(|f| f.choice.uv),
                    )
                    .on_click(cx, |this, _, cx| this.undo(cx)),
            )
            .child(
                IconButton::new(p, "fit", Icon::Expand, t.fit_hint)
                    .focus(self.h(13))
                    .disabled(!ready)
                    .on_click(cx, |this, _, _| this.fit()),
            )
            .child(
                Button::secondary(p, "only", t.only_hint)
                    .label(t.only)
                    .focus(self.h(14))
                    .disabled(self.scene.is_none())
                    .on_click(cx, |this, w, cx| this.toggle_only(w, cx)),
            )
    }

    fn status(&self, p: Palette, t: &Text, lang: Lang, cx: &Context<Self>) -> Div {
        let mut details = div().min_w(px(0.0)).flex_1().overflow_hidden();
        if self.batch.page == batch::Page::Summary
            && let Some(run) = &self.batch.run
        {
            let found = folder_review::count_of(t, run.visible().len(), run.models().len(), lang == Lang::Ru);
            details = details.child(mono(p, "summary-count", format!("{}: {found}", t.batch_found)).color(p.text));
        } else if self.batch.page == batch::Page::Prepare {
            details = details.child(note(p, "summary-formats", t.batch_formats));
        } else if self.showing_favorites()
            && let Some(entry) = self.matched(self.folder_sel)
        {
            details =
                details.child(mono(p, "favorite-path", entry.path.display().to_string()).color(p.weak).truncate(true));
        } else if let Some(scene) = self.selected_scene() {
            let label = format!("{}  ·  {}", scene.path.display(), human_size(scene.bytes, lang == Lang::En));
            details = details.child(mono(p, "file-details", label).color(p.weak).truncate(true));
        } else {
            details = details.child(note(p, "read-only", t.read_only));
        }
        let mut bar = row()
            .h(px(sizes::STATUS_BAR_H))
            .w_full()
            .flex_none()
            .px(px(sizes::BAR_PAD_X))
            .bg(p.surface)
            .border_t_1()
            .border_color(p.border)
            .when(self.mode != Mode::Folder, |bar| bar.child(self.favorite_toggle(p, t, cx)).child(separator(p)))
            .child(details);
        if self.mode == Mode::Folder {
            let progress = self.library.progress;
            if progress.done < progress.total {
                bar = bar.child(
                    mono(p, "thumb-progress", format!("{}: {} / {}", t.thumbnails, progress.done, progress.total))
                        .color(p.text),
                );
            }
            if self.batch.page != batch::Page::Prepare {
                let hint = if self.batch.page == batch::Page::Summary { t.batch_list_hint } else { t.folder_keys_hint };
                bar = bar.child(note(p, "folder-hints", hint));
            }
        } else if self.tools.panel != Some(Panel::Capture)
            && let Some(tools::Message::Capture(result)) = self.tools.message
        {
            bar = bar.child(note(p, "capture-status", panels::capture_message(t, result)));
        } else if let Some(length) = self.tools.line.and_then(|line| line.length()) {
            bar = bar.child(mono(p, "distance-status", panels::distance(t, length, lang)).color(p.text));
        } else if self.scene.is_some() {
            let hint = match self.locator.shown() {
                Some(f) if f.choice.uv => t.locate_uv_hint,
                Some(_) => t.locate_3d_hint,
                None => t.mouse_hint,
            };
            bar = bar.child(note(p, "mouse-hints", hint));
        }
        if !self.version.is_empty() {
            bar = bar.child(separator(p)).child(mono(p, "runtime", format!("F3D {}", self.version)).color(p.weak));
        }
        bar.child(
            IconButton::new(p, "help", Icon::Keyboard, t.help)
                .focus(self.h(22))
                .on_click(cx, |this, w, cx| this.toggle_help(w, cx)),
        )
    }

    /// Плашки в режиме «Только модель» находятся за пределами HWND сцены.
    fn notice(&self, p: Palette, t: &Text, cx: &Context<Self>) -> Option<Div> {
        let base = row()
            .w_full()
            .flex_none()
            .px(px(sizes::BAR_PAD_X))
            .py(px(sizes::GAP_Y))
            .border_b_1()
            .border_color(p.border)
            .bg(p.surface);
        if self.closing {
            return Some(base.child(Spinner::new(p, "finishing", t.closing)).child(t.closing));
        }
        if self.only && self.load == LoadState::Loading {
            let name = self.requested.as_deref().map(file_name).unwrap_or_default();
            return Some(
                base.child(Spinner::new(p, "opening-only", t.loading))
                    .child(t.loading)
                    .child(div().min_w(px(0.0)).flex_1().child(note(p, "loading-only", name).truncate(true))),
            );
        }
        if let LoadState::Error(code) = self.load
            && self.scene.is_some()
        {
            let reason = if self.requested.is_some() { t.error(code) } else { t.dialog_error };
            let mut body = div().min_w(px(0.0)).flex_1().flex().flex_col();
            if let Some(path) = &self.requested {
                let name = match self.failure_side() {
                    Some(side) if self.mode == Mode::Compare => format!("{}: {}", side.label(), path.display()),
                    _ => path.display().to_string(),
                };
                body = body.child(Title::sized_at(p, "failed-name".into(), name, typography::BODY.size).truncate(true));
            }
            return Some(
                base.child(Icon::Warning.element(px(18.0), p.danger))
                    .child(
                        body.child(
                            div()
                                .id("read-error")
                                .role(Role::Alert)
                                .aria_label(reason)
                                .text_color(p.text)
                                .text_size(typography::NOTE.size_px())
                                .child(reason),
                        ),
                    )
                    .when(self.failure_side().is_some(), |bar| {
                        bar.child(
                            Button::secondary(p, "retry-load", t.retry)
                                .focus(self.h(RETRY_LOAD))
                                .on_click(cx, |v, _, cx| v.retry_load(cx)),
                        )
                    })
                    .child(
                        Button::secondary(p, "open-other", t.open_other)
                            .focus(self.h(15))
                            .on_click(cx, |this, _, cx| {
                                this.open_dialog_on(this.failure_side().unwrap_or(this.selected_side()), cx)
                            }),
                    )
                    .child(IconButton::new(p, "dismiss", Icon::Close, t.dismiss).focus(self.h(16)).on_click(
                        cx,
                        |this, w, cx| {
                            this.dismiss_error(cx);
                            w.focus(&this.focus[VIEWPORT], cx);
                            cx.notify();
                        },
                    )),
            );
        }
        None
    }

    fn empty(&self, p: Palette, t: &Text, cx: &Context<Self>) -> Div {
        let mut body =
            div().absolute().inset_0().px(px(32.0)).flex().flex_col().items_center().justify_center().gap(px(12.0));
        let (heading, hint, button) = if let Some(reason) = &self.fatal {
            (t.startup, format!("{}  {reason}", t.repair), None)
        } else if let LoadState::Error(code) = self.load {
            let reason = match &self.requested {
                Some(path) => format!("{} — {}", path.display(), t.error(code)),
                None => t.dialog_error.to_string(),
            };
            (t.failed, reason, Some(t.open_other))
        } else if self.load == LoadState::Loading {
            (t.loading, self.requested.as_deref().map(file_name).unwrap_or_default(), None)
        } else {
            (t.empty, t.drop_hint.to_owned(), Some(t.open))
        };
        let failure = self.fatal.is_some() || matches!(self.load, LoadState::Error(_));
        if self.load != LoadState::Loading {
            let (icon, color) = if failure { (Icon::Warning, p.danger) } else { (Icon::Cube, p.accent_text) };
            body = body.child(icon.element(px(44.0), color));
        }
        body = body
            .child(Title::new(p, "empty-title", heading))
            .child(div().max_w_full().child(note(p, "empty-hint", hint).truncate(!failure)));
        if let Some(label) = button {
            body = body.child(
                div().pt(px(6.0)).child(
                    Button::primary(p, "empty-open", label)
                        .focus(self.h(17))
                        .on_click(cx, |this, _, cx| this.open_dialog(cx)),
                ),
            );
        }
        if self.failure_side().is_some() {
            body = body.child(
                Button::secondary(p, "retry-empty", t.retry)
                    .focus(self.h(RETRY_LOAD))
                    .on_click(cx, |v, _, cx| v.retry_load(cx)),
            );
        }
        body
    }

    fn viewport(&self, p: Palette, t: &Text, cx: &Context<Self>) -> impl IntoElement {
        let rect = self.rect.clone();
        let tx = self.worker.cmd.clone();
        let mut area = div()
            .id("viewport")
            .role(Role::Region)
            .aria_label(t.viewport)
            .relative()
            .h_full()
            .flex_1()
            .min_w(px(0.0))
            .bg(p.bg)
            .track_focus(&self.focus[VIEWPORT])
            .border_2()
            .border_color(p.bg)
            .focus_visible(move |style| style.border_color(p.accent_text))
            .on_key_down(cx.listener(Self::on_viewport_key))
            .child(
                canvas(
                    move |bounds, window, _| {
                        let scale = window.scale_factor();
                        let physical = |x: Pixels| (f32::from(x) * scale).round() as i32;
                        let (x, y) = (physical(bounds.left()), physical(bounds.top()));
                        let (w, h) = (physical(bounds.right()) - x, physical(bounds.bottom()) - y);
                        if w >= 2 && h >= 2 && rect.replace([x, y, w, h]) != [x, y, w, h] {
                            let _ = tx.send(Cmd::Resize { x, y, w, h });
                        }
                    },
                    |_, _, _, _| (),
                )
                .size_full(),
            );
        if self.scene.is_none() {
            area = area.child(self.empty(p, t, cx));
        }
        area
    }

    fn choose_face(&mut self, face: &CubeFace, cx: &mut Context<Self>) {
        if let Some(scene) = &self.scene {
            let mut cam = scene.state;
            let direction = camera::scale(camera::WORLD_AXES[face.axis], face.sign as f64);
            let up = if face.axis == 1 { [0.0, 0.0, -face.sign as f64] } else { [0.0, 1.0, 0.0] };
            cam.set_view_direction(direction, up);
            self.apply_camera(cam, cx);
        }
    }

    fn cube_click(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        if let (Some(bounds), Some(scene)) = (self.cube_bounds.get(), &self.scene) {
            let center = bounds.center();
            let rel = (f32::from(position.x - center.x) as f64, f32::from(position.y - center.y) as f64);
            if let Some(face) = hit_face(&visible_faces(&scene.state, CUBE_SIDE), rel) {
                self.choose_face(&face, cx);
            }
        }
    }

    fn cube_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(scene) = &self.scene else { return };
        let mut cam = scene.state;
        let step = std::f64::consts::FRAC_PI_4 * 100.0;
        match event.keystroke.key.as_str() {
            "left" => cam.orbit(-step, 0.0),
            "right" => cam.orbit(step, 0.0),
            "up" => cam.orbit(0.0, -step),
            "down" => cam.orbit(0.0, step),
            "enter" | "space" => {
                self.nearest_face(cx);
                cx.stop_propagation();
                return;
            }
            _ => return,
        }
        self.apply_camera(cam, cx);
        cx.stop_propagation();
    }

    fn nearest_face(&mut self, cx: &mut Context<Self>) {
        if let Some(scene) = &self.scene
            && let Some(face) = hit_face(&visible_faces(&scene.state, CUBE_SIDE), (0.0, 0.0))
        {
            self.choose_face(&face, cx);
        }
    }

    fn cube(&self, p: Palette, t: &Text, cam: CamState, cx: &Context<Self>) -> impl IntoElement {
        let store = self.cube_bounds.clone();
        let this = cx.weak_entity();
        let faces = visible_faces(&cam, CUBE_SIDE);
        let mut cube = div()
            .id("cube")
            .relative()
            .flex_none()
            .size(px(CUBE_BOX))
            .role(Role::Button)
            .aria_label(t.cube)
            .track_focus(&self.focus[18])
            .cursor_pointer()
            .border_2()
            .border_color(p.surface)
            .rounded(px(sizes::RADIUS_CONTROL))
            .focus_visible(move |style| style.border_color(p.accent_text))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.cube_click(event.position, cx);
                    window.focus(&this.focus[VIEWPORT], cx);
                }),
            )
            .on_key_down(cx.listener(Self::cube_key))
            .on_a11y_action(AccessibleAction::Click, move |_, _, cx| {
                let _ = this.update(cx, |view, cx| view.nearest_face(cx));
            })
            .child(
                canvas(
                    move |bounds, _, _| store.set(Some(bounds)),
                    move |bounds, _, window, _| {
                        let center = bounds.center();
                        for face in &faces {
                            let pts = face.points.map(|(x, y)| point(center.x + px(x as f32), center.y + px(y as f32)));
                            let mut builder = PathBuilder::fill();
                            builder.add_polygon(&pts, true);
                            if let Ok(path) = builder.build() {
                                window.paint_path(path, Hsla::from(axis_colors(p, face.axis).0));
                            }
                        }
                    },
                )
                .size_full(),
            );
        for face in visible_faces(&cam, CUBE_SIDE) {
            // Почти ребром буква не помещается, но сама грань остаётся кликабельной.
            if cam.forward()[face.axis].abs() < 0.34 {
                continue;
            }
            let (x, y) = face.centroid();
            cube = cube.child(
                row()
                    .absolute()
                    .justify_center()
                    .w(px(24.0))
                    .h(px(18.0))
                    .left(px(CUBE_BOX / 2.0 - 14.0 + x as f32))
                    .top(px(CUBE_BOX / 2.0 - 11.0 + y as f32))
                    .text_color(axis_colors(p, face.axis).1)
                    .text_size(typography::MONO.size_px())
                    .font(typography::MONO.font())
                    .child(face.label()),
            );
        }
        cube
    }

    fn orientation(&self, p: Palette, t: &Text, cam: CamState, cx: &Context<Self>) -> Div {
        let mut panel = div()
            .w(px(120.0))
            .h_full()
            .flex_none()
            .py(px(12.0))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(sizes::GAP_Y))
            .bg(p.surface)
            .border_l_1()
            .border_color(p.border)
            .child(note(p, "orientation", t.orientation))
            .child(self.cube(p, t, cam, cx));
        for (idx, id, label, key) in
            [(19, "front", t.front, "1"), (20, "right", t.right, "3"), (21, "top", t.top, "7"), (23, "iso", t.iso, "9")]
        {
            panel = panel.child(
                Button::at(Kind::Ghost, p, id.into(), format!("{label} · {key}"))
                    .label(label)
                    .disabled(!self.can_navigate())
                    .focus(self.h(idx))
                    .on_click(cx, move |this, _, cx| this.set_view(id, cx)),
            );
        }
        panel.child(
            Button::ghost(p, "home", t.home_hint)
                .label(t.home)
                .focus(self.h(24))
                .disabled(!self.can_navigate())
                .on_click(cx, |this, _, cx| this.go_home(cx)),
        )
    }

    /// В маленьком окне Tab прокручивает панель до строки, получившей фокус.
    pub(super) fn track_inspect_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        let groups: &[(Option<InspectKind>, &[usize])] = &[
            (Some(InspectKind::Appearance), &[INFO_APPEARANCE, ORIGINAL, CLAY]),
            (Some(InspectKind::Edges), &[EDGES, INFO_EDGES]),
            (Some(InspectKind::Grid), &[GRID, INFO_GRID]),
            (Some(InspectKind::Light), &[INFO_LIGHT, LIGHT]),
            (None, &[COPY_PATH]),
        ];
        for &(kind, handles) in groups {
            for &index in handles {
                cx.on_focus(&self.focus[index], window, move |this, window, cx| {
                    if window.last_input_was_keyboard() {
                        if let Some(field) = kind {
                            this.inspect_scroll.scroll_to_item(field as usize);
                        } else {
                            // Сведения могут быть выше области прокрутки. Кнопка — в самом низу.
                            this.inspect_scroll.scroll_to_bottom();
                        }
                        // Фокус приходит в конце отрисовки. Прокрутке нужен ещё один кадр.
                        cx.on_next_frame(window, |_, _, cx| cx.notify());
                    }
                })
                .detach();
            }
        }
    }

    fn inspect_field(
        &self,
        p: Palette,
        t: &Text,
        kind: InspectKind,
        control: impl IntoElement,
        cx: &Context<Self>,
    ) -> Div {
        let (id, label, details, explanation, focus) = match kind {
            InspectKind::Appearance => {
                ("info-appearance", Some(t.appearance), t.details_appearance, t.appearance_info, INFO_APPEARANCE)
            }
            InspectKind::Edges => ("info-edges", None, t.details_edges, t.edges_info, INFO_EDGES),
            InspectKind::Grid => ("info-grid", None, t.details_grid, t.grid_info, INFO_GRID),
            InspectKind::Light => ("info-light", Some(t.light_setting), t.details_light, t.light_info, INFO_LIGHT),
        };
        let info = IconButton::new(p, id, Icon::Info, details).focus(self.h(focus)).on_click(cx, move |this, _, cx| {
            this.inspect_info = (this.inspect_info != Some(kind)).then_some(kind);
            if this.inspect_info.is_some() {
                this.inspect_scroll.scroll_to_item(kind as usize);
            }
            cx.notify();
        });
        let mut group = div().w_full().flex_none().flex().flex_col().gap(px(sizes::GAP_Y));
        group = if let Some(label) = label {
            group.child(row().child(div().flex_1().child(label)).child(info)).child(control)
        } else {
            group.child(row().child(div().flex_1().child(control)).child(info))
        };
        if self.inspect_info == Some(kind) {
            group = group.child(note(p, "inspect-explanation", explanation));
        }
        group
    }

    fn model_info(&self, p: Palette, t: &Text, en: bool, cx: &Context<Self>) -> Div {
        let info = div()
            .w_full()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(sizes::GAP_Y))
            .pt(px(sizes::SIDE_PAD_Y))
            .mt(px(sizes::GAP_Y))
            .border_t_1()
            .border_color(p.border)
            .child(Title::sized(p, "model-info-title", t.model_info, typography::DIALOG_TITLE.size));
        let Some(scene) = &self.scene else {
            return info.child(note(p, "inspect-empty", t.inspect_empty));
        };
        let [name, format, size, path] = model_rows(&scene.path, scene.bytes, en);
        // Длинная всплывающая подсказка ушла бы под нативную сцену.
        // Внутри панели показываем имя и путь целиком, с переносами.
        let field = |id: &'static str, label, value: String| {
            div()
                .min_w(px(0.0))
                .flex_1()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(note(p, id, label))
                .child(mono(p, format!("{id}-value"), value).color(p.text))
        };
        info.child(row().child(field("info-name", t.name_label, name)))
            .child(row().child(field("info-format", t.format_label, format)).child(field(
                "info-size",
                t.size_label,
                size,
            )))
            .child(row().items_end().child(field("info-path", t.path_label, path)).child(
                IconButton::new(p, "copy-path", Icon::Copy, t.copy_path).focus(self.h(COPY_PATH)).on_click(
                    cx,
                    |this, _, cx| {
                        if let Some(scene) = &this.scene {
                            cx.write_to_clipboard(ClipboardItem::new_string(scene.path.display().to_string()));
                        }
                    },
                ),
            ))
    }

    fn inspect_panel(&self, p: Palette, t: &Text, lang: Lang, cx: &Context<Self>) -> impl IntoElement {
        let en = lang == Lang::En;
        let ready = self.can_navigate();
        let appearance = self.appearance;
        let material = Segmented::new(
            p,
            "appearance",
            t.appearance,
            vec![
                SegmentedOption::new(false, t.original_view).disabled(!ready),
                SegmentedOption::new(true, t.clay).disabled(!ready),
            ],
            appearance.clay,
        )
        .full(true)
        .focus_handles(vec![self.h(ORIGINAL), self.h(CLAY)])
        .on_change(cx, |this, clay, w, cx| this.set_appearance(Appearance { clay, ..this.appearance }, w, cx));
        let edges = Switch::new(p, "inspect-edges", t.edges, appearance.edges)
            .focus(self.h(EDGES))
            .disabled(!ready)
            .on_click(cx, |this, w, cx| {
                this.set_appearance(Appearance { edges: !this.appearance.edges, ..this.appearance }, w, cx);
            });
        let grid = Switch::new(p, "inspect-grid", t.floor_grid, appearance.grid)
            .focus(self.h(GRID))
            .disabled(!ready)
            .on_click(cx, |this, w, cx| {
                this.set_appearance(Appearance { grid: !this.appearance.grid, ..this.appearance }, w, cx);
            });
        let number = format!("{:.2}", appearance.light);
        let light = Slider::new(p, "inspect-light", t.light_setting, appearance.light as f32, 0.0..=2.0)
            .step(0.05)
            .page(0.25)
            .text(if en { number } else { number.replace('.', ",") })
            .focus(self.h(LIGHT))
            .state(self.slider_state.clone())
            .disabled(!ready)
            .on_change(cx, |this, value, w, cx| {
                this.set_appearance(Appearance { light: f64::from(value), ..this.appearance }, w, cx);
            });
        // Anvil рисует рамку клавиатурного фокуса снаружи дорожки.
        let light = div().pl(px(sizes::FOCUS_RING_W)).pb(px(sizes::FOCUS_RING_W)).child(light);
        let fields = div()
            .id("inspect-scroll")
            .flex_1()
            .min_h(px(0.0))
            .flex()
            .flex_col()
            .gap(px(sizes::GAP_Y))
            .overflow_y_scroll()
            .track_scroll(&self.inspect_scroll);
        let fields = if self.surface.tab {
            fields.children(self.surface_fields(p, t, cx))
        } else {
            fields
                .child(self.inspect_field(p, t, InspectKind::Appearance, material, cx))
                .child(self.inspect_field(p, t, InspectKind::Edges, edges, cx))
                .child(self.inspect_field(p, t, InspectKind::Grid, grid, cx))
                .child(self.inspect_field(p, t, InspectKind::Light, light, cx))
                .child(self.model_info(p, t, en, cx))
        };
        // Обе команды остаются видимыми даже при раскрытом пояснении.
        let actions = div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(sizes::GAP_Y))
            .border_t_1()
            .border_color(p.border)
            .pt(px(sizes::GAP_Y))
            .child(
                Button::secondary(p, "inspect-home", t.home_hint)
                    .label(if self.surface.flat() { t.flat_reset } else { t.inspect_home })
                    .focus(self.h(INSPECT_HOME))
                    .disabled(!ready)
                    .on_click(cx, |this, _, cx| {
                        if this.surface.flat() {
                            this.request_surface(
                                faska::surface::Settings { flat: Default::default(), ..this.surface.shown },
                                cx,
                            );
                        } else {
                            this.go_home(cx);
                        }
                    }),
            )
            .child(
                Button::ghost(p, "inspect-reset", t.reset_inspect)
                    .focus(self.h(INSPECT_RESET))
                    .disabled(
                        !ready
                            || (appearance == Appearance::default()
                                && self.surface.desired == Default::default()
                                && self.surface.problem.is_none()),
                    )
                    .on_click(cx, |this, w, cx| {
                        w.focus(&this.focus[VIEWPORT], cx);
                        this.leave_surface();
                        this.set_appearance(Appearance::default(), w, cx);
                        cx.notify();
                    }),
            );
        div()
            .id("inspect-panel")
            .role(Role::Region)
            .aria_label(t.inspect)
            .w(px(sizes::SIDE_PANEL_W))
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
            .child(Title::sized(p, "inspect-title", t.inspect, typography::DIALOG_TITLE.size))
            .child(
                Segmented::new(
                    p,
                    "inspect-tabs",
                    t.inspect,
                    vec![SegmentedOption::new(false, t.material), SegmentedOption::new(true, t.surface)],
                    self.surface.tab,
                )
                .focus_handles(vec![self.h(180), self.h(181)])
                .full(true)
                .on_change(cx, |v, tab, w, cx| v.surface_tab(tab, w, cx)),
            )
            .child(fields)
            .child(actions)
    }

    fn folder_message(
        &self,
        p: Palette,
        t: &Text,
        cx: &Context<Self>,
        heading: &'static str,
        hint: &'static str,
        open: bool,
    ) -> impl IntoElement {
        let mut body = div()
            .id("folder-message")
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .px(px(32.0))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(12.0));
        body = body
            .child(Icon::Folder.element(px(44.0), p.accent_text))
            .child(Title::new(p, "folder-message-title", heading))
            .child(div().max_w_full().child(note(p, "folder-message-hint", hint).truncate(false)));
        if open {
            body = body.child(
                div().pt(px(6.0)).child(
                    Button::primary(p, "folder-open", t.open)
                        .focus(self.h(17))
                        .on_click(cx, |this, _, cx| this.open_dialog(cx)),
                ),
            );
        }
        body
    }

    #[allow(clippy::too_many_arguments)]
    fn card(
        &self,
        p: Palette,
        t: &Text,
        en: bool,
        path: &Path,
        bytes: u64,
        active: bool,
        selected: bool,
        compact: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let (width, image_h) = if compact { (128.0, 56.0) } else { (176.0, 104.0) };
        let name = file_name(path);
        let saved = !compact && self.showing_favorites();
        let missing = saved && self.library.unavailable.contains(path);
        let failed = missing || self.thumb_failed.contains(path);
        let parent = path.parent().map(|p| p.display().to_string()).unwrap_or_default();
        let item = if saved { format!("{name} · {parent}") } else { name.clone() };
        let mut area = div().w_full().h(px(image_h)).bg(p.raised).flex().items_center().justify_center();
        match self.thumbs.get(path) {
            Some(RasterIcon::Render(image)) => {
                area = area.child(img(image.clone()).w_full().h(px(image_h)).object_fit(ObjectFit::Contain));
            }
            Some(RasterIcon::Encoded(image)) => {
                area = area.child(img(image.clone()).w_full().h(px(image_h)).object_fit(ObjectFit::Contain));
            }
            None => {
                area = if failed {
                    area.child(Icon::Warning.element(px(28.0), p.danger))
                } else {
                    area.child(Icon::Image.element(px(28.0), p.weak))
                };
            }
        }
        let mut card = div()
            .id(ElementId::from(format!("{}-{}", if compact { "ribbon" } else { "folder" }, path.display())))
            .relative()
            .w(px(width))
            .flex_none()
            .rounded(px(sizes::RADIUS_CARD))
            .overflow_hidden()
            .bg(p.card)
            .border_2()
            .border_color(if active {
                p.accent
            } else if selected {
                p.accent_text
            } else {
                p.border
            })
            .role(Role::Button)
            .aria_label(if missing {
                format!("{item} · {}", t.favorite_missing)
            } else if failed {
                format!("{item} · {} · {}", human_size(bytes, en), t.thumb_failed)
            } else {
                format!("{item} · {}", human_size(bytes, en))
            })
            .cursor_pointer()
            .hover(|style| style.bg(p.raised))
            .on_click(cx.listener({
                let path = path.to_path_buf();
                move |this, _, window, cx| this.open_card(path.clone(), window, cx)
            }))
            .on_a11y_action(AccessibleAction::Click, {
                let weak = cx.weak_entity();
                let path = path.to_path_buf();
                move |_, _, cx| {
                    let _ = weak.update_in(cx, |this, window, cx| this.open_card(path.clone(), window, cx));
                }
            })
            .child(area)
            .child(
                div().min_w(px(0.0)).px(px(8.0)).pt(px(6.0)).overflow_hidden().child(
                    Title::sized_at(p, format!("card-name-{}", path.display()).into(), name, typography::BODY.size)
                        .truncate(true),
                ),
            );
        if !compact {
            if saved {
                // При общем длинном префиксе различается именно имя папки.
                let folder = self.library.folders.get(path).cloned().unwrap_or(parent);
                card = card.child(
                    div()
                        .px(px(8.))
                        .overflow_hidden()
                        .child(mono(p, format!("card-dir-{}", path.display()), folder).color(p.weak).truncate(true)),
                );
            }
            let detail = if missing { t.favorite_missing.to_owned() } else { human_size(bytes, en) };
            card = card.child(
                div()
                    .px(px(8.0))
                    .pb(px(8.0))
                    .child(mono(p, format!("card-size-{}", path.display()), detail).color(p.weak).truncate(true)),
            );
        } else {
            card = card.child(div().h(px(8.0)));
        }
        if active {
            card = card
                .child(
                    div()
                        .absolute()
                        .top(px(6.0))
                        .right(px(6.0))
                        .size(px(22.0))
                        .rounded_full()
                        .bg(p.accent)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(Icon::Check.element(px(14.0), p.on_accent)),
                )
                .child(div().absolute().bottom(px(0.0)).left(px(0.0)).w_full().h(px(4.0)).bg(p.accent));
        }
        card
    }

    pub(super) fn scroll_help(&self, key: &str) -> bool {
        let scroll = &self.help_scroll;
        let mut offset = scroll.offset();
        let last = -scroll.max_offset().y;
        let line = px(sizes::CONTROL_H);
        let page = (scroll.bounds().size.height - line).max(line);
        offset.y = match key {
            "up" => offset.y + line,
            "down" => offset.y - line,
            "pageup" => offset.y + page,
            "pagedown" => offset.y - page,
            "home" => px(0.),
            "end" => last,
            _ => return false,
        }
        .max(last)
        .min(px(0.));
        scroll.set_offset(offset);
        true
    }

    fn help_dialog(&self, p: Palette, t: &Text, lang: Lang, cx: &Context<Self>) -> Dialog {
        let mut rows = div()
            .id("key-list")
            .max_h(px(440.))
            .overflow_y_scroll()
            .track_scroll(&self.help_scroll)
            .flex()
            .flex_col()
            .gap(px(4.0));
        for (index, (name, keys)) in [
            (t.scroll_help, "↑ ↓ / PgUp, PgDn / Home, End"),
            (t.open, "Ctrl+O"),
            (t.browse, "← / →"),
            (t.search, "Ctrl+F"),
            (t.inspect_hint, t.inspect),
            (t.surface, "Ctrl+I"),
            (t.normal_keys, "0 / N"),
            (t.layout_keys, "U / L"),
            (t.alpha_keys, "A / O"),
            (t.uv_keys, "V / Shift+V"),
            (t.flat_keys, "← ↑ ↓ → / PgUp, PgDn / Home"),
            (t.compare_keys, "S / W / A, B / X"),
            (t.choose_other, "Ctrl+Shift+O"),
            (t.tool_keys, "Ctrl+T / Ctrl+B / Ctrl+M"),
            (t.explorer_keys, "Ctrl+E / Ctrl+Shift+E"),
            (t.play_keys, "Space / Shift+Space"),
            (t.step_keys, "↑ ↓ / Shift+↑ ↓"),
            (t.motion_keys, "Ctrl+J"),
            (t.game_keys, "Ctrl+G / Ctrl+Shift+G"),
            (t.locate_keys, "Enter / Esc"),
            (t.report_keys, "Ctrl+Shift+S / Ctrl+C"),
            (t.reload, "F5"),
            (t.photo_keys, "Ctrl+S / Ctrl+Shift+C"),
            (t.folder_select, "↑↓←→ / Enter"),
            (t.batch_keys, "Ctrl+G / Ctrl+Shift+G"),
            (t.batch_report_keys, "Enter / Ctrl+Shift+S"),
            (t.batch_back, "Alt+←"),
            (t.favorites_keys, "Ctrl+D / Ctrl+Shift+D"),
            (t.refresh_list, "F5"),
            (t.pin, "P"),
            (t.orbit, t.drag),
            (t.pan, t.pan_gesture),
            (t.zoom, t.wheel),
            (t.focus, t.double_click),
            (t.views, "1  3  7  9"),
            (t.reset, "Enter / Home"),
            (t.undo, "Backspace"),
            (t.ortho, "5"),
            (t.only, "H"),
            (t.controls, "F1"),
            (t.restore, "Esc"),
        ]
        .into_iter()
        .enumerate()
        {
            rows = rows.child(
                row()
                    .id(("help-key", index))
                    .role(Role::Label)
                    .aria_value(format!("{name}: {keys}"))
                    .flex_none()
                    .child(div().flex_1().min_w(px(0.)).text_color(p.text).child(name))
                    .child(
                        div()
                            .flex_none()
                            .rounded(px(sizes::RADIUS_SMALL))
                            .px(px(8.0))
                            .py(px(2.0))
                            .bg(p.raised)
                            .font(typography::MONO.font())
                            .text_size(typography::MONO.size_px())
                            .text_color(p.text)
                            .child(keys),
                    ),
            );
        }
        Dialog::new(p, lang, "controls", t.controls, 560.0)
            .state(self.help.clone())
            .focus_close(self.h(CLOSE_HELP))
            .child(rows.child(div().flex_none().pt(px(8.0)).child(note(p, "key-hint", t.key_hint))))
            .on_close(cx, |this, w, cx| {
                this.help.complete(w, cx);
                this.update_visibility();
                cx.notify();
            })
    }
}

impl Viewer {
    // После ответа фоновой службы или закрытия справки команда может исчезнуть.
    // Если оставить на ней фокус, окно перестанет получать даже Esc и F5.
    fn restore_command_focus(&self, t: &Text, window: &mut Window, cx: &mut Context<Self>) {
        if self.help.is_open() || self.closing {
            return;
        }
        let Some(focus) = window.focused(cx) else { return };
        let retry_hidden = focus == self.focus[RETRY_LOAD] && !matches!(self.load, LoadState::Error(_));
        if self.mode == Mode::Folder {
            match self.batch.page {
                batch::Page::Summary => {
                    if let Some(run) = &self.batch.run
                        && ((focus == self.focus[batch::CANCEL] && !self.batch.busy())
                            || (run.selected().is_none() && self.focus[batch::LIST..=batch::OPEN].contains(&focus)))
                    {
                        self.focus_batch_list(window, cx);
                    }
                }
                batch::Page::Prepare | batch::Page::Grid => {
                    let refresh_busy = if self.showing_favorites() { self.library.busy } else { self.library.reading };
                    if retry_hidden
                        || (focus == self.focus[FOLDER] && self.library.matches.is_empty())
                        || (focus == self.focus[REFRESH_FOLDER] && refresh_busy)
                        || ((focus == self.focus[batch::PREPARE] || focus == self.focus[batch::START])
                            && self.batch_block(t).is_some())
                    {
                        window.focus(&self.search_focus, cx);
                    }
                }
            }
            return;
        }
        let results_hidden = self.tools.panel == Some(Panel::Review)
            && self.game.results[self.game.side].is_none()
            && (self.focus[game::QUERY..game::LIMITS].contains(&focus)
                || self.focus[locator::SHOW..locator::BACK].contains(&focus));
        if retry_hidden
            || results_hidden
            || (self.locator.visit.is_none() && self.focus[locator::BACK..locator::END].contains(&focus))
        {
            window.focus(&self.focus[VIEWPORT], cx);
        }
    }
}

impl Render for Viewer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let settings = KitSettings::of(cx);
        let p = settings.palette(window);
        let t = text::get(settings.language);
        self.restore_command_focus(t, window, cx);
        self.send_guides(p, window);
        let bg = scene_bg(p);
        if self.last_bg != Some(bg) {
            self.worker.send(Cmd::SetBackground(bg));
            self.last_bg = Some(bg);
        }
        if self.thumb_bg != bg {
            self.thumb_bg = bg;
            if !self.entries().is_empty() {
                self.queue_thumbnails();
            }
        }
        for icon in self.library.release.drain(..) {
            if let RasterIcon::Render(data) = icon {
                let _ = window.drop_image(data);
            }
        }
        let applied = (settings.language, p.bg, p.surface, p.text);
        if self.search_applied != Some(applied) {
            self.transport.localize(p, t, cx);
            self.game.localize(p, t, settings.language, cx);
            self.batch.search.update(cx, |input, cx| {
                input.set_palette(p, cx);
                input.set_localization(t.batch_search, t.name_label, cx);
                input.set_clear_name(t.clear_search, cx);
            });
            self.search_applied = Some(applied);
            self.search.update(cx, |input, cx| {
                input.set_palette(p, cx);
                input.set_localization(
                    if self.library.favorites { t.favorites_search } else { t.search },
                    t.search_ph,
                    cx,
                );
                input.set_clear_name(t.clear_search, cx);
            });
            self.tools.name.update(cx, |input, cx| {
                input.set_palette(p, cx);
                input.set_localization(t.book_name, t.book_example, cx);
            });
            self.tools.filter.update(cx, |input, cx| {
                input.set_palette(p, cx);
                input.set_localization(t.find_book, t.find_ph, cx);
                input.set_clear_name(t.clear_search, cx);
            });
        }
        let mut root = div()
            .id("viewer")
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(p.bg)
            .font(typography::BODY.font())
            .text_size(typography::BODY.size_px())
            .text_color(p.text)
            .on_key_down(cx.listener(Self::on_global_key))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                if let Some(path) = paths.paths().first() {
                    this.open_path(path.clone(), window, cx);
                }
            }));
        if !self.only {
            root = root.child(self.header(p, t, settings, cx));
            if self.mode == Mode::Folder {
                if self.batch.page == batch::Page::Grid {
                    root = root.child(self.folder_toolbar(p, t, cx));
                    if self.library.cache_open {
                        root = root.child(self.cache_panel(p, t, settings.language, cx));
                    }
                    root = root.child(self.batch_commands(p, t, settings.language == Lang::Ru, cx));
                }
            } else {
                root = root.child(self.toolbar(p, t, cx));
                if self.batch.linked() {
                    root = root.child(self.report_origin(p, t, cx));
                }
                if self.mode == Mode::Compare {
                    root = root.child(self.comparison_bar(p, t, cx));
                }
            }
            if self.info && self.mode != Mode::Folder {
                root = root.child(
                    div()
                        .flex_none()
                        .px(px(sizes::BAR_PAD_X))
                        .py(px(sizes::GAP_Y))
                        .bg(p.surface)
                        .border_b_1()
                        .border_color(p.border)
                        .child(note(p, "explanation", t.explanation)),
                );
            }
        }
        if (self.closing || self.batch.page == batch::Page::Grid)
            && let Some(notice) = self.notice(p, t, cx)
        {
            root = root.child(notice);
        } else if !self.only
            && self.batch.page == batch::Page::Grid
            && let Some(notice) = self.library_notice(p, t, cx)
        {
            root = root.child(notice);
        }
        if self.mode == Mode::Folder {
            if self.batch.page == batch::Page::Grid {
                root = root.child(self.folder_grid(p, t, settings.language, window, cx));
            } else {
                self.visible_cards(vec![], window);
                root = root.child(self.batch_view(p, t, settings.language == Lang::Ru, cx));
            }
        } else {
            let mut content = div().flex_1().min_h(px(0.0)).w_full().flex().flex_row().child(self.viewport(p, t, cx));
            if !self.only {
                if let Some(panel) = self.tools.panel {
                    content = content.child(self.tools_panel(p, t, settings.language, panel, cx));
                } else if self.mode == Mode::Inspect {
                    content = content.child(self.inspect_panel(p, t, settings.language, cx));
                } else if let Some(scene) = &self.scene {
                    content = content.child(self.orientation(p, t, scene.state, cx));
                }
            }
            root = root.child(content);
            if !self.only && self.has_motion() {
                root = root.child(self.timeline(p, t, settings.language, cx));
            }
            if !self.only && self.ribbon && self.folder_entries.len() > 1 {
                root = root.child(self.ribbon(p, t, settings.language, window, cx));
            } else {
                self.visible_cards(vec![], window);
            }
        }
        if !self.only {
            root = root.child(self.status(p, t, settings.language, cx));
        }
        if self.help.is_open() {
            root = root.child(self.help_dialog(p, t, settings.language, cx));
        }
        root
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anvil_gpui::{Accent, palette::contrast_ratio};

    #[test]
    fn text_and_cube_labels_have_required_contrast() {
        for dark in [true, false] {
            let p = Palette::new(dark, Accent::BLUE);
            for (fg, bg) in [
                (p.text, p.bg),
                (p.weak, p.bg),
                (p.weak, p.card),
                (p.weak, p.surface),
                (p.text, p.surface),
                (p.text, p.popup),
                (p.text, p.raised),
                (p.text, p.card),
                (p.on_accent, p.accent),
            ] {
                assert!(contrast_ratio(fg, bg) >= 4.5, "dark={dark}: {fg:?} on {bg:?}");
            }
            for axis in 0..3 {
                let (bg, fg) = axis_colors(p, axis);
                assert!(contrast_ratio(fg, bg) >= 4.5);
            }
        }
    }
}
