//! Ползунок от 0 до 1: мышь, колесо, стрелки.

use std::{any::Any, time::Duration};

use accesskit::{Action, ActionData, ActionRequest, Node, Role};
use transmutatio::{Motion, Tween};
use vello_cpu::kurbo::Rect;

use crate::{
    paint::Painter,
    theme::Rgba,
    widget::{Cx, Grow, Input, Key, KeyName, Response, Scroll, Wheel, Widget, bounds},
};

pub struct Slider {
    id: String,
    label: String,
    /// От 0 до 1.
    value: f64,
    shown: Tween,
    hover: Tween,
    dragging: bool,
    width: f64,
    /// Чёрточка «как в конфиге», от 0 до 1.
    mark: Option<f64>,
}

impl Slider {
    pub fn new(id: &str, label: &str, value: f64) -> Self {
        let value = value.clamp(0.0, 1.0);
        Self {
            id: id.into(),
            label: label.into(),
            value,
            shown: Tween::new(value),
            hover: Tween::new(0.0),
            dragging: false,
            width: 160.0,
            mark: None,
        }
    }

    /// Чёрточка на дорожке — где значение в конфиге.
    pub fn mark(mut self, at: f64) -> Self {
        self.mark = Some(at.clamp(0.0, 1.0));
        self
    }

    /// Ширина дорожки по умолчанию.
    pub fn width(mut self, width: f64) -> Self {
        self.width = width;
        self
    }

    /// Поставить значение из программы (без ответа `Changed`), сразу. Пока
    /// ползунок тянут, не трогает.
    pub fn set_value(&mut self, value: f64) {
        let value = value.clamp(0.0, 1.0);
        if !self.dragging && value != self.value {
            self.value = value;
            self.shown = Tween::new(value);
        }
    }

    /// Чёрточка — на новом месте.
    pub fn set_mark(&mut self, at: Option<f64>) {
        self.mark = at.map(|at| at.clamp(0.0, 1.0));
    }

    pub fn value(&self) -> f64 {
        self.value
    }

    /// Новое значение: `animate` — поехать к нему, иначе сразу (тянут мышью).
    fn set(&mut self, cx: &Cx, value: f64, animate: bool) -> Option<Response> {
        let value = value.clamp(0.0, 1.0);
        let motion = if animate {
            cx.motion("slider", "move", &self.id)
        } else {
            Motion {
                enabled: false,
                ..Motion::default()
            }
        };
        self.shown.go(value, &motion, cx.now);
        if value == self.value {
            return None;
        }
        self.value = value;
        Some(Response::Changed(value))
    }

    fn knob(rect: Rect) -> f64 {
        rect.height() / 2.0
    }

    fn value_at(rect: Rect, x: f64) -> f64 {
        let r = Self::knob(rect);
        (x - rect.x0 - r) / (rect.width() - 2.0 * r).max(1.0)
    }
}

impl Widget for Slider {
    fn kind(&self) -> &'static str {
        "slider"
    }
    fn id(&self) -> &str {
        &self.id
    }
    fn measure(&mut self, cx: &mut Cx) -> (f64, f64) {
        (
            self.width,
            f64::from(cx.theme.font.size) + cx.theme.shape.padding * 2.0,
        )
    }
    fn grow(&self) -> Grow {
        Grow::X
    }
    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, rect: Rect) {
        let c = &cx.theme.colors;
        let r = Self::knob(rect);
        let track = 4.0 + 2.0 * self.hover.value(cx.now);
        let mid = rect.center().y;
        let line = Rect::new(
            rect.x0 + r,
            mid - track / 2.0,
            rect.x1 - r,
            mid + track / 2.0,
        );
        painter.fill(line, track / 2.0, c.surface_hover);
        if let Some(at) = self.mark {
            let x = line.x0 + line.width() * at;
            let tick = Rect::new(x - 0.5, mid - r * 0.6, x + 0.5, mid + r * 0.6);
            painter.fill(tick, 0.0, c.text_muted);
        }
        let x = line.x0 + line.width() * self.shown.value(cx.now).clamp(0.0, 1.0);
        painter.fill(
            Rect::new(line.x0, line.y0, x, line.y1),
            track / 2.0,
            c.accent,
        );
        let knob = Rect::new(x - r * 0.7, mid - r * 0.7, x + r * 0.7, mid + r * 0.7);
        painter.shadow(knob, r * 0.7, 3.0, Rgba([0, 0, 0, 120]));
        painter.fill(knob, r * 0.7, c.text);
    }
    fn input(&mut self, cx: &mut Cx, rect: Rect, input: Input) -> Option<Response> {
        let hover = cx.motion("slider", "hover", &self.id);
        match input {
            Input::Enter(_) => self.hover.go(1.0, &hover, cx.now),
            Input::Leave => {
                self.dragging = false;
                self.hover.go(0.0, &hover, cx.now);
            }
            Input::Press(p) => {
                self.dragging = true;
                return self.set(cx, Self::value_at(rect, p.x), true);
            }
            Input::Move(p) if self.dragging => {
                return self.set(cx, Self::value_at(rect, p.x), false);
            }
            Input::Release(p) => {
                self.dragging = false;
                if !rect.contains(p) {
                    self.hover.go(0.0, &hover, cx.now);
                }
            }
            Input::Scroll(Scroll { steps, .. }) => {
                let to = self.shown.target() - steps * 0.05;
                return self.set(cx, to, true);
            }
            _ => {}
        }
        None
    }
    fn animating(&mut self, now: Duration) -> bool {
        self.shown.moving(now) | self.hover.moving(now)
    }
    fn access(&self, rect: Rect) -> Node {
        let mut node = Node::new(Role::Slider);
        node.set_label(self.label.clone());
        node.set_numeric_value(self.value * 100.0);
        node.set_min_numeric_value(0.0);
        node.set_max_numeric_value(100.0);
        node.set_numeric_value_step(5.0);
        node.add_action(Action::Increment);
        node.add_action(Action::Decrement);
        node.add_action(Action::SetValue);
        node.set_bounds(bounds(rect));
        node
    }
    fn focusable(&self) -> bool {
        true
    }
    /// Стрелки — на 5 %, PageUp/PageDown — на 20 %, Home/End — до края.
    fn key(&mut self, cx: &mut Cx, _: Rect, key: &Key) -> Option<Response> {
        if key.mods.ctrl || key.mods.alt || key.mods.logo {
            return None;
        }
        let to = match key.name {
            KeyName::Left | KeyName::Down => step(self.value, -0.05),
            KeyName::Right | KeyName::Up => step(self.value, 0.05),
            KeyName::PageDown => step(self.value, -0.2),
            KeyName::PageUp => step(self.value, 0.2),
            KeyName::Home => 0.0,
            KeyName::End => 1.0,
            _ => return None,
        };
        self.set(cx, to, true)
    }
    fn action(&mut self, cx: &mut Cx, request: &ActionRequest) -> Option<Response> {
        match (request.action, &request.data) {
            (Action::Increment, _) => self.set(cx, step(self.value, 0.05), true),
            (Action::Decrement, _) => self.set(cx, step(self.value, -0.05), true),
            (Action::SetValue, Some(ActionData::NumericValue(v))) => self.set(cx, v / 100.0, true),
            _ => None,
        }
    }
    fn wheel(&self) -> Wheel {
        Wheel::Value
    }
    fn takes_key(&self, key: &Key) -> bool {
        matches!(
            key.name,
            KeyName::PageUp | KeyName::PageDown | KeyName::Home | KeyName::End
        )
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

/// Сдвинуть значение на шаг и округлить до сотых: шаги не копят ошибку,
/// двадцать раз по 5 % — ровно 100.
fn step(value: f64, by: f64) -> f64 {
    ((value + by) * 100.0).round() / 100.0
}
