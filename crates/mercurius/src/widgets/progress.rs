//! Полоса: сколько сделано, громкость в OSD. Только показывает; новое
//! значение подъезжает анимацией `progress.move`.

use std::{any::Any, time::Duration};

use accesskit::{Node, Role};
use transmutatio::Tween;
use vello_cpu::kurbo::Rect;

use crate::{
    paint::Painter,
    widget::{Cx, Grow, Input, Response, Widget, bounds},
};

pub struct Progress {
    id: String,
    label: String,
    value: f64,
    shown: Tween,
    /// Новое значение ещё не поехало: поедет при рисовании, там есть тема.
    pending: bool,
}

impl Progress {
    pub fn new(id: &str, label: &str, value: f64) -> Self {
        let value = value.clamp(0.0, 1.0);
        Self {
            id: id.into(),
            label: label.into(),
            value,
            shown: Tween::new(value),
            pending: false,
        }
    }

    pub fn value(&self) -> f64 {
        self.value
    }

    /// От 0 до 1.
    pub fn set(&mut self, value: f64) {
        self.value = value.clamp(0.0, 1.0);
        self.pending = true;
    }
}

impl Widget for Progress {
    fn kind(&self) -> &'static str {
        "progress"
    }
    fn id(&self) -> &str {
        &self.id
    }
    fn measure(&mut self, cx: &mut Cx) -> (f64, f64) {
        (120.0, f64::from(cx.theme.font.size))
    }
    fn grow(&self) -> Grow {
        Grow::X
    }
    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, rect: Rect) {
        if std::mem::take(&mut self.pending) {
            let motion = cx.motion("progress", "move", &self.id);
            self.shown.go(self.value, &motion, cx.now);
        }
        let c = &cx.theme.colors;
        let h = 6.0_f64.min(rect.height());
        let mid = rect.center().y;
        let track = Rect::new(rect.x0, mid - h / 2.0, rect.x1, mid + h / 2.0);
        painter.fill(track, h / 2.0, c.surface_hover);
        let x = track.x0 + track.width() * self.shown.value(cx.now).clamp(0.0, 1.0);
        if x > track.x0 {
            painter.fill(
                Rect::new(track.x0, track.y0, x, track.y1),
                h / 2.0,
                c.accent,
            );
        }
    }
    fn input(&mut self, _: &mut Cx, _: Rect, _: Input) -> Option<Response> {
        None
    }
    fn animating(&mut self, now: Duration) -> bool {
        self.pending || self.shown.moving(now)
    }
    fn access(&self, rect: Rect) -> Node {
        let mut node = Node::new(Role::ProgressIndicator);
        node.set_label(self.label.clone());
        node.set_numeric_value(self.value * 100.0);
        node.set_min_numeric_value(0.0);
        node.set_max_numeric_value(100.0);
        node.set_bounds(bounds(rect));
        node
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}
