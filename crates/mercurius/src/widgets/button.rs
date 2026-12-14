//! Кнопка: мышь, Enter и пробел.

use std::{any::Any, time::Duration};

use accesskit::{Action, ActionRequest, Node, Role};
use parley::Layout;
use transmutatio::Tween;
use vello_cpu::kurbo::Rect;

use crate::{
    paint::Painter,
    theme::Rgba,
    widget::{Cx, Input, Key, KeyName, Mods, Response, Widget, bounds},
};

pub struct Button {
    id: String,
    text: String,
    layout: Option<Layout<Rgba>>,
    hover: Tween,
    press: Tween,
}

impl Button {
    pub fn new(id: &str, text: &str) -> Self {
        Self {
            id: id.into(),
            text: text.into(),
            layout: None,
            hover: Tween::new(0.0),
            press: Tween::new(0.0),
        }
    }

    fn ensure(&mut self, cx: &mut Cx) -> &Layout<Rgba> {
        let color = cx.theme.colors.text;
        self.layout
            .get_or_insert_with(|| cx.text(&self.text, color))
    }
}

impl Widget for Button {
    fn kind(&self) -> &'static str {
        "button"
    }
    fn id(&self) -> &str {
        &self.id
    }
    fn measure(&mut self, cx: &mut Cx) -> (f64, f64) {
        let pad = cx.theme.shape.padding;
        let layout = self.ensure(cx);
        (
            f64::from(layout.width().ceil()) + pad * 4.0,
            f64::from(layout.height().ceil()) + pad * 2.0,
        )
    }
    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, rect: Rect) {
        let c = &cx.theme.colors;
        let fill = c
            .surface
            .mix(c.surface_hover, self.hover.value(cx.now))
            .mix(c.surface_pressed, self.press.value(cx.now));
        let radius = cx.theme.shape.radius;
        painter.fill(rect, radius, fill);
        let layout = self.ensure(cx);
        let x = rect.x0 + (rect.width() - f64::from(layout.width())) / 2.0;
        let y = rect.y0 + (rect.height() - f64::from(layout.height())) / 2.0;
        painter.text(layout, x, y);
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
