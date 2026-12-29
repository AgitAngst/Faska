//! У Role::Label в AccessKit для Windows имя берётся из value.
//! В Anvil 0.2.0 Note и Mono передают только label. Сохраняем те же роли
//! шрифтов, размеры и цвета, а полный текст передаём через aria_value.

use super::*;
use anvil_gpui::gpui::{Anchor, AnyView, App, Bounds, SharedString, Stateful, anchored, size};

pub(super) struct Caption {
    element: Stateful<Div>,
    palette: Palette,
    text: SharedString,
}

pub(super) fn note(p: Palette, id: impl Into<ElementId>, text: impl Into<SharedString>) -> Caption {
    caption(p, id.into(), text.into(), typography::NOTE)
}

pub(super) fn mono(p: Palette, id: impl Into<ElementId>, text: impl Into<SharedString>) -> Caption {
    caption(p, id.into(), text.into(), typography::MONO)
}

fn caption(p: Palette, id: ElementId, text: SharedString, font: typography::Role) -> Caption {
    let element = div()
        .id(id)
        .role(Role::Label)
        .aria_value(text.clone())
        .font(font.font())
        .text_size(font.size_px())
        .text_color(p.weak)
        .child(text.clone());
    Caption { element, palette: p, text }
}

impl Caption {
    pub(super) fn color(mut self, color: Rgba) -> Self {
        self.element = self.element.text_color(color);
        self
    }

    /// Число в таблице должно читаться вместе с названием показателя.
    pub(super) fn with_label(mut self, label: &str) -> Self {
        self.element = self.element.aria_value(format!("{label}: {}", self.text));
        self
    }

    pub(super) fn truncate(mut self, truncate: bool) -> Self {
        if truncate {
            let text = self.text.clone();
            let palette = self.palette;
            self.element =
                self.element.min_w(px(0.)).truncate().tooltip(move |_, cx| {
                    AnyView::from(cx.new(|_| Hint { palette, text: text.clone(), panel_y: None }))
                });
        }
        self
    }
}

impl IntoElement for Caption {
    type Element = Stateful<Div>;

    fn into_element(self) -> Self::Element {
        self.element
    }
}

struct Hint {
    palette: Palette,
    text: SharedString,
    panel_y: Option<Pixels>,
}

/// Слева от правой колонки подсказку перекрыло бы окно WGL.
pub(super) fn panel_hint(palette: Palette, text: String) -> impl Fn(&mut Window, &mut App) -> AnyView {
    let text = SharedString::from(text);
    move |w, cx| {
        let panel_y = Some(w.mouse_position().y);
        AnyView::from(cx.new(|_| Hint { palette, text: text.clone(), panel_y }))
    }
}

impl Render for Hint {
    fn render(&mut self, w: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let popup = div()
            .bg(p.popup)
            .border_1()
            .border_color(p.border_strong)
            .rounded(px(sizes::RADIUS_CARD))
            .shadow(vec![p.popup_shadow()])
            .px(px(sizes::GAP_X))
            .py(px(sizes::GAP_Y))
            .font(typography::NOTE.font())
            .text_size(typography::NOTE.size_px())
            .text_color(p.text);
        let Some(y) = self.panel_y else {
            return popup
                .max_w(w.viewport_size().width - px(2. * sizes::BAR_PAD_X))
                .child(self.text.clone())
                .into_any_element();
        };
        let right = w.viewport_size().width - px(sizes::SIDE_PAD_X);
        let gap = px(sizes::CONTROL_H / 2. + sizes::GAP_Y);
        let target = Bounds::new(point(right, y - gap), size(px(0.), gap * 2.));
        // Длинное имя можно прочитать целиком в пояснении с прокруткой.
        let preview = if self.text.chars().nth(144).is_some() {
            SharedString::from(format!("{}…", self.text.chars().take(144).collect::<String>()))
        } else {
            self.text.clone()
        };
        anchored()
            .anchor(Anchor::TopRight)
            .attach(target, Anchor::BottomRight)
            .child(
                popup
                    .w(px(sizes::SIDE_PANEL_W - 2. * sizes::SIDE_PAD_X))
                    .child(div().overflow_hidden().line_clamp(10).child(preview)),
            )
            .into_any_element()
    }
}
