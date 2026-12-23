//! Надпись: текст, обычный или приглушённый.

use std::{any::Any, time::Duration};

use accesskit::{Node, Role};
use parley::Layout;
use vello_cpu::kurbo::{Point, Rect, Vec2};

use crate::{
    paint::Painter,
    text::{TextStyle, ink_bounds},
    theme::Rgba,
    widget::{Cx, Grow, Input, Response, Widget, bounds},
};

/// Насколько заметна надпись.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ink {
    /// Главное: `text-strong`.
    Strong,
    Full,
    Muted,
    Faint,
}

pub struct Label {
    id: String,
    text: String,
    ink: Ink,
    /// Каким был до `set_muted(true)`.
    base: Ink,
    style: TextStyle,
    /// Ширина — не меньше, чем у этого текста: соседи не скачут, когда
    /// текст меняется («5%» → «100%»).
    reserve: Option<String>,
    layout: Option<Layout<Rgba>>,
    /// Сжимается, когда тесно: текст обрезается по краю.
    shrink: bool,
}

impl Label {
    pub fn new(id: &str, text: &str) -> Self {
        Self {
            id: id.into(),
            text: text.into(),
            ink: Ink::Full,
            base: Ink::Full,
            style: TextStyle::BODY,
            reserve: None,
            layout: None,
            shrink: false,
        }
    }

    /// Держать место под самый длинный текст, что здесь будет.
    pub fn reserve(mut self, widest: &str) -> Self {
        self.reserve = Some(widest.into());
        self
    }

    /// Сжимается вместе с рядом или колонкой, если места мало: лишнее
    /// обрезается.
    pub fn shrink(mut self) -> Self {
        self.shrink = true;
        self
    }

    /// Главная: цветом `text-strong`.
    pub fn strong(mut self) -> Self {
        self.ink = Ink::Strong;
        self.base = Ink::Strong;
        self
    }

    /// Второстепенная: приглушённым цветом.
    pub fn muted(mut self) -> Self {
        self.ink = Ink::Muted;
        self
    }

    /// Совсем бледная: номера, метки.
    pub fn faint(mut self) -> Self {
        self.ink = Ink::Faint;
        self
    }

    /// Стиль: метка, моноширинный, заголовок, знак (см. `TextStyle`).
    pub fn style(mut self, style: TextStyle) -> Self {
        self.style = style;
        self
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn set_text(&mut self, text: impl Into<String>) {
        let text = text.into();
        if text != self.text {
            self.text = text;
            self.layout = None;
        }
    }

    /// Ярче обычного (`text-strong`) или обычная.
    pub fn set_strong(&mut self, strong: bool) {
        let ink = if strong { Ink::Strong } else { Ink::Full };
        if ink != self.ink {
            self.ink = ink;
            self.base = ink;
            self.layout = None;
        }
    }

    /// Приглушить или вернуть обычный цвет.
    pub fn set_muted(&mut self, muted: bool) {
        let ink = if muted { Ink::Muted } else { self.base };
        if ink != self.ink {
            self.ink = ink;
            self.layout = None;
        }
    }

    fn ensure(&mut self, cx: &mut Cx) -> &Layout<Rgba> {
        let c = &cx.theme.colors;
        let color = match self.ink {
            Ink::Strong => c.text_strong,
            Ink::Full => c.text,
            Ink::Muted => c.text_muted,
            Ink::Faint => c.text_faint,
        };
        let style = self.style;
        self.layout
            .get_or_insert_with(|| cx.styled(&self.text, style, color))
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
            Some(widest) => cx.styled(widest, self.style, Rgba::default()).width(),
            None => 0.0,
        };
        let layout = self.ensure(cx);
        let width = layout.width().max(reserved);
        (f64::from(width.ceil()), f64::from(layout.height().ceil()))
    }
    fn grow(&self) -> Grow {
        Grow {
            shrink: self.shrink,
            ..Grow::NONE
        }
    }
    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, rect: Rect) {
        let shrink = self.shrink;
        let layout = self.ensure(cx);
        let y = rect.y0 + (rect.height() - f64::from(layout.height())) / 2.0;
        if shrink && f64::from(layout.width()) > rect.width() {
            painter.clipped(rect, |p| p.text(layout, rect.x0, y));
        } else {
            painter.text(layout, rect.x0, y);
        }
    }
    fn pivot(&self, rect: Rect) -> Point {
        let ink = self.layout.as_ref().and_then(|layout| {
            let y = rect.y0 + (rect.height() - f64::from(layout.height())) / 2.0;
            Some(ink_bounds(layout)? + Vec2::new(rect.x0, y))
        });
        ink.unwrap_or(rect).center()
    }
    fn tracks_motion(&self) -> bool {
        false
    }
    fn tracks_hover(&self) -> bool {
        false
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
