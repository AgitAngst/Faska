//! Окно Anvil. Интерактивные элементы вынесены за границы нативной поверхности.

use super::{
    LoadState, Viewer,
    text::{self, Text},
};
use crate::camera::{self, CamState};
use crate::cube::{CubeFace, hit_face, visible_faces};
use crate::util::human_size;
use crate::worker::Cmd;
use anvil_gpui::gpui::prelude::*;
use anvil_gpui::gpui::{
    AccessibleAction, Div, ExternalPaths, FocusHandle, Hsla, KeyDownEvent, MouseButton, MouseDownEvent, PathBuilder,
    Pixels, Point, Rgba, Role, Window, canvas, div, point, px,
};
use anvil_gpui::palette::ensure_contrast;
use anvil_gpui::{
    Button, Dialog, Icon, IconButton, Kind, KitSettings, Lang, Mono, Note, Palette, Segmented, SegmentedOption,
    Spinner, ThemeChoice, Title, Toggle, sizes, typography,
};
use std::path::Path;

pub(super) const VIEWPORT: usize = 0;
pub(super) const FOCUS_COUNT: usize = 26;
const CLOSE_HELP: usize = 25;
const VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), ".", env!("F3D_UI_BUILD"));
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
            window.set_window_title(text::get(lang).title);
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
            .child(Title::sized(p, "brand", "F3D UI", typography::CARD_TITLE.size))
            .child(Mono::at(p, "version".into(), VERSION).color(p.weak))
            .child(div().w(px(12.0)))
            .child(
                row()
                    .h_full()
                    .px(px(8.0))
                    .border_b_2()
                    .border_color(p.accent)
                    .text_color(p.text)
                    .font(typography::CARD_TITLE.font())
                    .child(t.view),
            )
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
        if let Some(scene) = &self.scene {
            title = title.child(div().min_w(px(0.0)).overflow_hidden().child(
                Title::sized_at(p, "model-name".into(), file_name(&scene.path), typography::BODY.size).truncate(true),
            ));
            if let Some(idx) = self.siblings.iter().position(|item| *item == scene.path) {
                title = title.child(div().flex_none().child(Note::at(
                    p,
                    "file-position".into(),
                    format!("{} {} {}", idx + 1, t.of, self.siblings.len()),
                )));
            }
        }
        if busy {
            title = row()
                .flex_1()
                .min_w(px(0.0))
                .child(Spinner::new(p, "opening", t.loading))
                .child(Note::new(p, "loading", t.loading));
            if let Some(path) = &self.requested {
                title = title.child(div().min_w(px(0.0)).overflow_hidden().child(
                    Title::sized_at(p, "requested-name".into(), file_name(path), typography::BODY.size).truncate(true),
                ));
            }
        }
        let orthographic = self.scene.as_ref().is_some_and(|scene| scene.state.orthographic);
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
                Toggle::new(p, "pin-view", t.pin_hint, self.pin)
                    .focus(self.h(9))
                    .label(t.pin)
                    .disabled(!ready)
                    .on_click(cx, |this, _, cx| this.toggle_pin(cx)),
            )
            .child(
                Toggle::new(p, "ortho", t.ortho_hint, orthographic)
                    .focus(self.h(10))
                    .label(t.ortho)
                    .disabled(!ready)
                    .on_click(cx, |this, _, cx| this.toggle_ortho(cx)),
            )
            .child(IconButton::new(p, "info", Icon::Info, t.info).focus(self.h(11)).on_click(cx, |this, _, cx| {
                this.info = !this.info;
                cx.notify();
            }))
            .child(separator(p))
            .child(
                IconButton::new(p, "undo", Icon::Undo, t.undo_hint)
                    .focus(self.h(12))
                    .disabled(!ready || self.history.is_empty())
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
        if let Some(scene) = &self.scene {
            let label = format!("{}  ·  {}", scene.path.display(), human_size(scene.bytes, lang == Lang::En));
            details = details.child(Mono::at(p, "file-details".into(), label).color(p.weak).truncate(true));
        } else {
            details = details.child(Note::new(p, "read-only", t.read_only));
        }
        let mut bar = row()
            .h(px(sizes::STATUS_BAR_H))
            .w_full()
            .flex_none()
            .px(px(sizes::BAR_PAD_X))
            .bg(p.surface)
            .border_t_1()
            .border_color(p.border)
            .child(details);
        if self.scene.is_some() {
            bar = bar.child(Note::new(p, "mouse-hints", t.mouse_hint));
        }
        if !self.version.is_empty() {
            bar = bar
                .child(separator(p))
                .child(Mono::at(p, "runtime".into(), format!("F3D {}", self.version)).color(p.weak));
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
                base.child(Spinner::new(p, "opening-only", t.loading)).child(t.loading).child(
                    div().min_w(px(0.0)).flex_1().child(Note::at(p, "loading-only".into(), name).truncate(true)),
                ),
            );
        }
        if let LoadState::Error(code) = self.load
            && self.scene.is_some()
        {
            let reason = if self.requested.is_some() { t.error(code) } else { t.dialog_error };
            let mut body = div().min_w(px(0.0)).flex_1().flex().flex_col();
            if let Some(path) = &self.requested {
                body = body.child(
                    Title::sized_at(p, "failed-name".into(), file_name(path), typography::BODY.size).truncate(true),
                );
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
                    .child(
                        Button::secondary(p, "open-other", t.open_other)
                            .focus(self.h(15))
                            .on_click(cx, |this, _, cx| this.open_dialog(cx)),
                    )
                    .child(IconButton::new(p, "dismiss", Icon::Close, t.dismiss).focus(self.h(16)).on_click(
                        cx,
                        |this, w, cx| {
                            this.load = LoadState::Ready;
                            this.requested = this.scene.as_ref().map(|scene| scene.path.clone());
                            if let Some(path) = this.requested.clone() {
                                this.index_folder(&path, cx);
                            }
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
                Some(path) => format!("{} — {}", file_name(path), t.error(code)),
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
            .child(div().max_w_full().child(Note::at(p, "empty-hint".into(), hint).truncate(!failure)));
        if let Some(label) = button {
            body = body.child(
                div().pt(px(6.0)).child(
                    Button::primary(p, "empty-open", label)
                        .focus(self.h(17))
                        .on_click(cx, |this, _, cx| this.open_dialog(cx)),
                ),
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
            .child(Note::new(p, "orientation", t.orientation))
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

    fn help_dialog(&self, p: Palette, t: &Text, lang: Lang, cx: &Context<Self>) -> Dialog {
        let mut rows = div().flex().flex_col().gap(px(4.0));
        for (name, keys) in [
            (t.open, "Ctrl+O"),
            (t.browse, "← / →"),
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
        ] {
            rows = rows.child(
                row().py(px(2.0)).child(div().flex_1().text_color(p.text).child(name)).child(
                    div()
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
        Dialog::new(p, lang, "controls", t.controls, 500.0)
            .state(self.help.clone())
            .focus_close(self.h(CLOSE_HELP))
            .child(rows.child(div().pt(px(8.0)).child(Note::new(p, "key-hint", t.key_hint))))
            .on_close(cx, |this, w, cx| {
                this.help.complete(w, cx);
                this.update_visibility();
                cx.notify();
            })
    }
}

impl Render for Viewer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let settings = KitSettings::of(cx);
        let p = settings.palette(window);
        let t = text::get(settings.language);
        let bg = scene_bg(p);
        if self.last_bg != Some(bg) {
            self.worker.send(Cmd::SetBackground(bg));
            self.last_bg = Some(bg);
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
            root = root.child(self.header(p, t, settings, cx)).child(self.toolbar(p, t, cx));
            if self.info {
                root = root.child(
                    div()
                        .flex_none()
                        .px(px(sizes::BAR_PAD_X))
                        .py(px(sizes::GAP_Y))
                        .bg(p.surface)
                        .border_b_1()
                        .border_color(p.border)
                        .child(Note::new(p, "explanation", t.explanation)),
                );
            }
        }
        if let Some(notice) = self.notice(p, t, cx) {
            root = root.child(notice);
        }
        let mut content = div().flex_1().min_h(px(0.0)).w_full().flex().flex_row().child(self.viewport(p, t, cx));
        if !self.only
            && let Some(scene) = &self.scene
        {
            content = content.child(self.orientation(p, t, scene.state, cx));
        }
        root = root.child(content);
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
