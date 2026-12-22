//! Кнопка: текст, значок с текстом или только значок. Нажимается мышью,
//! Enter и пробелом.

use std::{any::Any, time::Duration};

use accesskit::{Action, ActionRequest, Node, Role};
use parley::Layout;
use transmutatio::Tween;
use vello_cpu::kurbo::Rect;

use crate::{
    paint::Painter,
    text::TextStyle,
    theme::Rgba,
    widget::{Cx, Input, Key, KeyName, Mods, Response, Widget, bounds},
    widgets::icon::Source,
};

pub struct Button {
    id: String,
    text: String,
    layout: Option<Layout<Rgba>>,
    icon: Option<Source>,
    /// Текст на кнопке; без него он — подпись для диктора.
    show_text: bool,
    /// Свой стиль текста (метка: моно, прописные) и рамка вместо подложки.
    style: Option<TextStyle>,
    outlined: bool,
    hover: Tween,
    press: Tween,
}

impl Button {
    pub fn new(id: &str, text: &str) -> Self {
        Self {
            id: id.into(),
            text: text.into(),
            layout: None,
            icon: None,
            show_text: true,
            style: None,
            outlined: false,
            hover: Tween::new(0.0),
            press: Tween::new(0.0),
        }
    }

    /// Только значок из темы; `label` — что кнопка делает, для диктора.
    pub fn icon_only(id: &str, icon: &str, label: &str) -> Self {
        let mut button = Self::new(id, label).icon(icon);
        button.show_text = false;
        button
    }

    /// Значок из темы слева от текста.
    pub fn icon(mut self, name: &str) -> Self {
        self.icon = Some(Source::Named(name.into()));
        self
    }

    /// Подпись-метка: моноширинная, прописными, вразрядку, а вместо
    /// подложки — рамка `line`.
    pub fn label_style(mut self) -> Self {
        self.style = Some(TextStyle::LABEL);
        self.outlined = true;
        self
    }

    pub fn set_text(&mut self, text: impl Into<String>) {
        self.text = text.into();
        self.layout = None;
    }

    /// Ширина значка, текста и промежутка между ними.
    fn content(&mut self, cx: &mut Cx) -> (f64, f64, f64) {
        let icon = if self.icon.is_some() {
            cx.theme.icons.size
        } else {
            0.0
        };
        let text = if self.show_text {
            f64::from(self.ensure(cx).width().ceil())
        } else {
            0.0
        };
        let gap = if icon > 0.0 && text > 0.0 {
            cx.theme.shape.padding
        } else {
            0.0
        };
        (icon, gap, text)
    }

    fn ensure(&mut self, cx: &mut Cx) -> &Layout<Rgba> {
        let color = cx.theme.colors.text;
        let style = self.style;
        self.layout.get_or_insert_with(|| match style {
            Some(style) => cx.styled(&self.text, style, color),
            None => cx.text(&self.text, color),
        })
    }
}

impl Widget for Button {
    fn kind(&self) -> &'static str {
        "button"
    }
    fn id(&self) -> &str {
        &self.id
    }
    fn theme_changed(&mut self) {
        self.layout = None;
    }
    fn measure(&mut self, cx: &mut Cx) -> (f64, f64) {
        let pad = cx.theme.shape.padding;
        let (icon, gap, text) = self.content(cx);
        let line = f64::from(self.ensure(cx).height().ceil());
        let height = line.max(icon) + pad * 2.0;
        if self.show_text {
            (icon + gap + text + pad * 4.0, height)
        } else {
            // Только значок — квадратная, той же высоты, что и с текстом.
            (height, height)
        }
    }
    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, rect: Rect) {
        let c = &cx.theme.colors;
        let fill = c
            .surface
            .mix(c.surface_hover, self.hover.value(cx.now))
            .mix(c.surface_pressed, self.press.value(cx.now));
        let radius = cx.theme.shape.radius;
        if self.outlined {
            painter.fill(rect, radius, c.surface_hover.fade(self.hover.value(cx.now)));
            painter.stroke(rect.inset(-0.5), radius, 1.0, c.line);
        } else {
            painter.fill(rect, radius, fill);
        }
        let (icon, gap, text) = self.content(cx);
        let mut x = rect.x0 + (rect.width() - icon - gap - text) / 2.0;
        if let Some(svg) = self.icon.as_ref().and_then(|s| s.resolve(cx)) {
            let y = rect.y0 + (rect.height() - icon) / 2.0;
            let color = cx.theme.colors.text;
            svg.paint(
                painter,
                Rect::new(x, y, x + icon, y + icon),
                svg.symbolic.then_some(color),
            );
        }
        x += icon + gap;
        if self.show_text {
            let layout = self.ensure(cx);
            let y = rect.y0 + (rect.height() - f64::from(layout.height())) / 2.0;
            painter.text(layout, x, y);
        }
    }
    fn input(&mut self, cx: &mut Cx, rect: Rect, input: Input) -> Option<Response> {
        let hover = cx.motion("button", "hover", &self.id);
        let press = cx.motion("button", "press", &self.id);
        match input {
            Input::Enter(_) => self.hover.go(1.0, &hover, cx.now),
            Input::Leave => {
                self.hover.go(0.0, &hover, cx.now);
                self.press.go(0.0, &press, cx.now);
            }
            Input::Press(_) => self.press.go(1.0, &press, cx.now),
            Input::Release(p) => {
                self.press.go(0.0, &press, cx.now);
                if rect.contains(p) {
                    return Some(Response::Clicked);
                }
            }
            _ => {}
        }
        None
    }
    fn animating(&mut self, now: Duration) -> bool {
        self.hover.moving(now) | self.press.moving(now)
    }
    fn access(&self, rect: Rect) -> Node {
        let mut node = Node::new(Role::Button);
        node.set_label(self.text.clone());
        node.add_action(Action::Click);
        node.set_bounds(bounds(rect));
        node
    }
    fn action(&mut self, _: &mut Cx, request: &ActionRequest) -> Option<Response> {
        (request.action == Action::Click).then_some(Response::Clicked)
    }
    fn focusable(&self) -> bool {
        true
    }
    fn key(&mut self, _: &mut Cx, _: Rect, key: &Key) -> Option<Response> {
        let plain = key.mods == Mods::default();
        (plain && matches!(key.name, KeyName::Enter | KeyName::Space)).then_some(Response::Clicked)
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}
