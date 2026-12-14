//! Значок: по имени из темы значков или свой SVG. Размер — `[icons] size`
//! из темы, если не задан свой.

use std::{any::Any, rc::Rc, time::Duration};

use accesskit::{Node, Role};
use anyhow::Result;
use vello_cpu::kurbo::Rect;

use crate::{
    icons::Svg,
    paint::Painter,
    widget::{Cx, Input, Response, Widget, bounds},
};

/// Откуда значок.
#[derive(Clone)]
pub(crate) enum Source {
    Named(String),
    Svg(Rc<Svg>),
}

impl Source {
    pub(crate) fn resolve(&self, cx: &mut Cx) -> Option<Rc<Svg>> {
        match self {
            Source::Named(name) => cx.icons.get(name),
            Source::Svg(svg) => Some(svg.clone()),
        }
    }
}

pub struct Icon {
    id: String,
    source: Source,
    label: Option<String>,
    size: Option<f64>,
    muted: bool,
}

impl Icon {
    /// Из темы значков: «audio-volume-high-symbolic».
    pub fn named(id: &str, name: &str) -> Self {
        Self::new(id, Source::Named(name.into()))
    }

    /// Свой SVG. `symbolic` — красить цветом текста.
    pub fn svg(id: &str, data: &[u8], symbolic: bool) -> Result<Self> {
        let mut svg = Svg::parse(data)?;
        svg.symbolic = symbolic;
        Ok(Self::new(id, Source::Svg(Rc::new(svg))))
    }

    fn new(id: &str, source: Source) -> Self {
        Self {
            id: id.into(),
            source,
            label: None,
            size: None,
            muted: false,
        }
    }

    /// Что значок значит — для диктора. Без подписи он для диктора
    /// украшение и не читается.
    pub fn label(mut self, label: &str) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn size(mut self, size: f64) -> Self {
        self.size = Some(size);
        self
    }

    /// Приглушённым цветом (для symbolic).
    pub fn muted(mut self) -> Self {
        self.muted = true;
        self
    }

    /// Другой значок из темы: громкость поменялась — другая картинка.
    pub fn set_name(&mut self, name: &str) {
        self.source = Source::Named(name.into());
    }
}

impl Widget for Icon {
    fn kind(&self) -> &'static str {
        "icon"
    }
    fn id(&self) -> &str {
        &self.id
    }
    fn measure(&mut self, cx: &mut Cx) -> (f64, f64) {
        let size = self.size.unwrap_or(cx.theme.icons.size);
        (size, size)
    }
    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, rect: Rect) {
        let color = if self.muted {
            cx.theme.colors.text_muted
        } else {
            cx.theme.colors.text
        };
        if let Some(svg) = self.source.resolve(cx) {
            svg.paint(painter, rect, svg.symbolic.then_some(color));
        }
    }
    fn input(&mut self, _: &mut Cx, _: Rect, _: Input) -> Option<Response> {
        None
    }
    fn animating(&mut self, _: Duration) -> bool {
        false
    }
    fn access(&self, rect: Rect) -> Node {
        let mut node = Node::new(Role::Image);
        match &self.label {
            Some(label) => node.set_label(label.clone()),
            None => node.set_hidden(),
        }
        node.set_bounds(bounds(rect));
        node
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}
