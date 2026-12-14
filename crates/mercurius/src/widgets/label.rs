//! Надпись: текст, обычный или приглушённый.

use std::{any::Any, time::Duration};

use accesskit::{Node, Role};
use parley::Layout;
use vello_cpu::kurbo::Rect;

use crate::{
    paint::Painter,
    theme::Rgba,
    widget::{Cx, Input, Response, Widget, bounds},
};

pub struct Label {
    id: String,
    text: String,
    muted: bool,
    /// Ширина — не меньше, чем у этого текста: соседи не скачут, когда
    /// текст меняется («5%» → «100%»).
    reserve: Option<String>,
    layout: Option<Layout<Rgba>>,
}

impl Label {
    pub fn new(id: &str, text: &str) -> Self {
        Self {
            id: id.into(),
            text: text.into(),
            muted: false,
            reserve: None,
            layout: None,
        }
    }

    /// Держать место под самый длинный текст, что здесь будет.
    pub fn reserve(mut self, widest: &str) -> Self {
        self.reserve = Some(widest.into());
        self
    }

    /// Второстепенная: приглушённым цветом.
    pub fn muted(mut self) -> Self {
        self.muted = true;
        self
    }

    pub fn set_text(&mut self, text: impl Into<String>) {
        self.text = text.into();
        self.layout = None;
    }

    fn ensure(&mut self, cx: &mut Cx) -> &Layout<Rgba> {
        let color = if self.muted {
            cx.theme.colors.text_muted
        } else {
            cx.theme.colors.text
        };
        self.layout
            .get_or_insert_with(|| cx.text(&self.text, color))
    }
}

impl Widget for Label {
    fn kind(&self) -> &'static str {
        "label"
    }
    fn id(&self) -> &str {
        &self.id
    }
    fn theme_changed(&mut self) {
        self.layout = None;
    }
    fn measure(&mut self, cx: &mut Cx) -> (f64, f64) {
        let reserved = match &self.reserve {
            Some(widest) => cx.text(widest, Rgba::default()).width(),
            None => 0.0,
        };
        let layout = self.ensure(cx);
        let width = layout.width().max(reserved);
        (f64::from(width.ceil()), f64::from(layout.height().ceil()))
    }
    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, rect: Rect) {
        let layout = self.ensure(cx);
        let y = rect.y0 + (rect.height() - f64::from(layout.height())) / 2.0;
        painter.text(layout, rect.x0, y);
    }
    fn input(&mut self, _: &mut Cx, _: Rect, _: Input) -> Option<Response> {
        None
    }
    fn animating(&mut self, _: Duration) -> bool {
        false
    }
    fn access(&self, rect: Rect) -> Node {
        let mut node = Node::new(Role::Label);
        node.set_value(self.text.clone());
        node.set_bounds(bounds(rect));
        node
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}
