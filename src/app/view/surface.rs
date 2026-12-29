use super::*;
use faska::surface::{Error, Mode as DisplayMode, Settings};

impl Viewer {
    pub(in crate::app) fn track_surface_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        for (index, handle) in self.focus.iter().enumerate().take(264).skip(182) {
            cx.on_focus(handle, window, move |v, w, _| {
                if w.last_input_was_keyboard() {
                    let row = match index {
                        182..=193 => (index - 182) / 2,
                        194 => 5,
                        195 => 0,
                        _ => 6,
                    };
                    v.inspect_scroll.scroll_to_item(
                        row + usize::from(index != 195 && (v.surface.busy || v.surface.problem.is_some())),
                    );
                }
            })
            .detach();
        }
    }

    pub(super) fn surface_fields(&self, p: Palette, t: &Text, cx: &Context<Self>) -> Vec<Div> {
        let ready = self.can_navigate();
        let s = &self.surface;
        let shown = s.shown;
        let mut list = Vec::new();
        let group = || div().flex_none().w_full().flex().flex_col().gap(px(sizes::GAP_Y));
        if let Some(problem) = s.problem {
            let message = match problem {
                Error::Unsupported => t.surface_unsupported,
                Error::Geometry => t.surface_geometry,
                Error::Pose => t.surface_pose,
                Error::Uv => t.surface_uv,
                Error::Limit => t.surface_limit,
                Error::Map => t.surface_map,
                Error::Cancelled | Error::Render => t.surface_failed,
            };
            list.push(
                group().child(note(p, "surface-problem", message)).child(
                    Button::secondary(p, "surface-retry", t.retry)
                        .focus(self.h(195))
                        .disabled(!ready)
                        .on_click(cx, |v, _, cx| v.request_surface(v.surface.desired, cx)),
                ),
            );
        } else if s.busy && s.desired.mode != shown.mode {
            list.push(
                row().flex_none().justify_between().child(Spinner::new(p, "surface-working", t.loading)).child(
                    Button::ghost(p, "surface-cancel", t.cancel)
                        .focus(self.h(195))
                        .on_click(cx, |v, _, cx| v.request_surface(v.surface.shown, cx)),
                ),
            );
        }
        for (i, (mode, name, key, help)) in [
            (DisplayMode::Model, t.surface_base, "0", t.surface_base_info),
            (DisplayMode::Normals, t.normals, "N", t.normals_info),
            (DisplayMode::Checker, t.checker, "U", t.checker_info),
            (DisplayMode::Flat, t.uv_layout, "L", t.uv_layout_info),
            (DisplayMode::Alpha, t.alpha_channel, "A", t.alpha_info),
            (DisplayMode::Opacity, t.opacity, "O", t.opacity_info),
        ]
        .into_iter()
        .enumerate()
        {
            let active = shown.mode == mode;
            let mut item = group().child(
                row()
                    .child(
                        div().flex_1().min_w(px(0.)).child(
                            Toggle::at(p, format!("diagnostic-{i}").into(), format!("{name} ({key})"), active)
                                .focus(self.h(182 + 2 * i))
                                .label(name)
                                .disabled(!ready)
                                .on_click(cx, move |v, w, cx| {
                                    v.show_surface(mode, cx);
                                    if !w.last_input_was_keyboard() {
                                        w.focus(&v.h(VIEWPORT), cx);
                                    }
                                }),
                        ),
                    )
                    .child(mono(p, format!("mode-key-{i}"), key).color(p.weak))
                    .child(
                        IconButton::at(
                            p,
                            format!("surface-info-{i}").into(),
                            Icon::Info,
                            format!("{}: {name}", t.surface_explain),
                        )
                        .focus(self.h(183 + 2 * i))
                        .on_click(cx, move |v, _, cx| {
                            v.surface.help = (v.surface.help != Some(mode)).then_some(mode);
                            if v.surface.help.is_some() {
                                v.inspect_scroll.scroll_to_item(i);
                            }
                            cx.notify();
                        }),
                    ),
            );
            if active && mode == DisplayMode::Normals {
                let source = match (s.info.original, s.info.calculated) {
                    (true, true) => t.normals_mixed,
                    (true, false) => t.normals_file,
                    _ => t.normals_faces,
                };
                item = item.child(note(p, "normal-source", source));
            }
            if active && mode == DisplayMode::Opacity {
                item = item.child(
                    div().px(px(sizes::FOCUS_RING_W)).child(
                        Slider::new(p, "inspect-opacity", t.opacity, f32::from(shown.opacity), 0.0..=100.)
                            .step(1.)
                            .page(10.)
                            .text(format!("{}%", shown.opacity))
                            .focus(self.h(194))
                            .state(s.slider.clone())
                            .disabled(!ready)
                            .on_change(cx, |v, n, _, cx| {
                                v.request_surface(Settings { opacity: n.round() as u8, ..v.surface.shown }, cx)
                            }),
                    ),
                );
            }
            if s.help == Some(mode) {
                item = item.child(note(p, "surface-info", help));
            }
            list.push(item);
        }
        if shown.mode.uv() && s.info.sets != 0 {
            let mut sets = row().flex_none().flex_wrap().id("surface-sets").role(Role::Group).aria_label(t.check_uv);
            for index in s.info.uv_sets() {
                let label = format!("UV {index}");
                sets = sets.child(
                    Toggle::at(p, format!("view-uv-{index}").into(), label.clone(), shown.set == Some(index))
                        .label(label)
                        .focus(self.h(200 + index))
                        .disabled(!ready)
                        .on_click(cx, move |v, _, cx| {
                            v.request_surface(
                                Settings { set: Some(index), flat: Default::default(), ..v.surface.shown },
                                cx,
                            )
                        }),
                );
            }
            list.push(group().child(t.check_uv).child(sets));
        }
        if s.info.partial && shown.mode.derived() {
            list.push(group().child(note(p, "surface-partial", t.surface_partial)));
        }
        list
    }
}
