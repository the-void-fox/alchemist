//! Картинка PNG на обоях — вписанная, обрезанная или растянутая, по желанию
//! притемнённая. Неподвижна.

use std::{any::Any, sync::Arc, time::Duration};

use accesskit::{Node, Role};
use mercurius::{
    paint::Painter,
    widget::{Cx, Grow, Input, Response, Widget, bounds},
};
use serde::Deserialize;
use vello_cpu::{Pixmap, kurbo::Rect};

/// Как картинка ложится на экран.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Fit {
    /// Заполнить экран, обрезав лишнее.
    #[default]
    Cover,
    /// Целиком, с полями цвета бумаги.
    Contain,
    /// Растянуть, не глядя на пропорции.
    Stretch,
}

pub struct Picture {
    pub pixmap: Arc<Pixmap>,
    pub fit: Fit,
    /// Насколько притемнить: 0 — как есть.
    pub dim: f64,
}

impl Widget for Picture {
    fn kind(&self) -> &'static str {
        "wallpaper"
    }
    fn id(&self) -> &str {
        "picture"
    }
    fn measure(&mut self, _: &mut Cx) -> (f64, f64) {
        (0.0, 0.0)
    }
    fn grow(&self) -> Grow {
        Grow::BOTH
    }
    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, rect: Rect) {
        let (w, h) = (
            f64::from(self.pixmap.width()),
            f64::from(self.pixmap.height()),
        );
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        let (sx, sy) = (rect.width() / w, rect.height() / h);
        let scaled = |s: f64| Rect::from_center_size(rect.center(), (w * s, h * s));
        let target = match self.fit {
            Fit::Stretch => rect,
            Fit::Cover => scaled(sx.max(sy)),
            Fit::Contain => scaled(sx.min(sy)),
        };
        painter.clipped(rect, |p| p.image(&self.pixmap, target, 1.0));
        if self.dim > 0.0 {
            let paper = cx.theme.colors.background;
            painter.fill(rect, 0.0, paper.fade(self.dim.min(1.0)));
        }
    }
    fn input(&mut self, _: &mut Cx, _: Rect, _: Input) -> Option<Response> {
        None
    }
    fn tracks_motion(&self) -> bool {
        false
    }
    fn tracks_hover(&self) -> bool {
        false
    }
    fn animating(&mut self, _: Duration) -> bool {
        false
    }
    fn access(&self, rect: Rect) -> Node {
        let mut node = Node::new(Role::Image);
        node.set_label("Обои");
        node.set_bounds(bounds(rect));
        node
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}
