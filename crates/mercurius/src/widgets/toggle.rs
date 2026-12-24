//! Переключатель (вкл/выкл, как в настройках) и флажок с подписью. Оба
//! отвечают `Response::Toggled`: мышью, Enter, пробелом и от диктора.

use std::{any::Any, time::Duration};

use accesskit::{Action, ActionRequest, Node, Role, Toggled};
use parley::Layout;
use transmutatio::Tween;
use vello_cpu::kurbo::{Point, Rect};

use crate::{
    paint::Painter,
    theme::Rgba,
    widget::{Cx, Input, Key, KeyName, Mods, Response, Widget, bounds},
};

/// Общее у переключателя и флажка: состояние, нажатие, наведение.
struct Switch {
    id: String,
    on: bool,
    /// 0 — выключен, 1 — включён; едет анимацией.
    shown: Tween,
    hover: Tween,
    pressed: bool,
}

impl Switch {
    fn new(id: &str, on: bool) -> Self {
        Self {
            id: id.into(),
            on,
            shown: Tween::new(if on { 1.0 } else { 0.0 }),
            hover: Tween::new(0.0),
            pressed: false,
        }
    }

    fn set(&mut self, cx: &Cx, kind: &str, what: &str, on: bool) {
        self.on = on;
        let motion = cx.motion(kind, what, &self.id);
        self.shown.go(if on { 1.0 } else { 0.0 }, &motion, cx.now);
    }

    fn flip(&mut self, cx: &Cx, kind: &str, what: &str) -> Option<Response> {
        self.set(cx, kind, what, !self.on);
        Some(Response::Toggled(self.on))
    }

    fn input(
        &mut self,
        cx: &Cx,
        kind: &str,
        what: &str,
        rect: Rect,
        input: Input,
    ) -> Option<Response> {
        let hover = cx.motion(kind, "hover", &self.id);
        match input {
            Input::Enter(_) => self.hover.go(1.0, &hover, cx.now),
            Input::Leave => {
                self.pressed = false;
                self.hover.go(0.0, &hover, cx.now);
            }
            Input::Press(_) => self.pressed = true,
            Input::Release(p) => {
                let was = std::mem::take(&mut self.pressed);
                if was && rect.contains(p) {
                    return self.flip(cx, kind, what);
                }
            }
            _ => {}
        }
        None
    }

    fn key(&mut self, cx: &Cx, kind: &str, what: &str, key: &Key) -> Option<Response> {
        let plain = key.mods == Mods::default();
        if plain && matches!(key.name, KeyName::Enter | KeyName::Space) {
            return self.flip(cx, kind, what);
        }
        None
    }

    fn access(&self, role: Role, label: &str, rect: Rect) -> Node {
        let mut node = Node::new(role);
        node.set_label(label.to_owned());
        node.set_toggled(if self.on {
            Toggled::True
        } else {
            Toggled::False
        });
        node.add_action(Action::Click);
        node.set_bounds(bounds(rect));
        node
    }

    fn animating(&mut self, now: Duration) -> bool {
        self.shown.moving(now) | self.hover.moving(now)
    }
}

// ── Переключатель ───────────────────────────────────────────────────────

/// Переключатель вкл/выкл. Подпись — для диктора; на экране её ставят
/// рядом обычной надписью.
pub struct Toggle {
    switch: Switch,
    label: String,
}

impl Toggle {
    pub fn new(id: &str, label: &str, on: bool) -> Self {
        Self {
            switch: Switch::new(id, on),
            label: label.into(),
        }
    }

    pub fn is_on(&self) -> bool {
        self.switch.on
    }

    /// Включить или выключить из программы (без ответа `Toggled`).
    pub fn set(&mut self, on: bool) {
        self.switch.on = on;
        self.switch.shown = Tween::new(if on { 1.0 } else { 0.0 });
    }
}

impl Widget for Toggle {
    fn kind(&self) -> &'static str {
        "toggle"
    }
    fn id(&self) -> &str {
        &self.switch.id
    }
    fn measure(&mut self, cx: &mut Cx) -> (f64, f64) {
        let h = f64::from(cx.theme.font.size) + 6.0;
        (h * 1.8, h)
    }
    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, rect: Rect) {
        let c = &cx.theme.colors;
        let t = self.switch.shown.value(cx.now);
        let hover = self.switch.hover.value(cx.now);
        let h = rect.height();
        let track = c
            .surface_hover
            .mix(c.surface_pressed, hover)
            .mix(c.accent, t.clamp(0.0, 1.0));
        painter.fill(rect, h / 2.0, track);
        let r = h / 2.0 - 3.0;
        let x = rect.x0 + 3.0 + r + (rect.width() - 6.0 - 2.0 * r) * t;
        let knob = Rect::new(x - r, rect.y0 + 3.0, x + r, rect.y1 - 3.0);
        #[cfg(feature = "liquid")]
        let knob =
            if t > 0.0 && t < 1.0 && cx.theme.appear.look("widgets") == crate::theme::Look::Mercury
            {
                // Капля вытягивается на ходу, в какую бы сторону ни шла.
                let (from, to) = (rect.x0 + 3.0, rect.x1 - 3.0 - 2.0 * r);
                let place = |x: f64| Rect::new(x, knob.y0, x + 2.0 * r, knob.y1);
                if self.switch.on {
                    crate::liquid::stretch(place(from), place(to), t)
                } else {
                    crate::liquid::stretch(place(to), place(from), 1.0 - t)
                }
            } else {
                knob
            };
        painter.shadow(knob, r, 2.0, Rgba([0, 0, 0, 90]));
        painter.fill(knob, r, c.text.mix(c.accent_text, t.clamp(0.0, 1.0)));
    }
    fn input(&mut self, cx: &mut Cx, rect: Rect, input: Input) -> Option<Response> {
        self.switch.input(cx, "toggle", "move", rect, input)
    }
    fn animating(&mut self, now: Duration) -> bool {
        self.switch.animating(now)
    }
    fn access(&self, rect: Rect) -> Node {
        self.switch.access(Role::Switch, &self.label, rect)
    }
    fn action(&mut self, cx: &mut Cx, request: &ActionRequest) -> Option<Response> {
        (request.action == Action::Click)
            .then(|| self.switch.flip(cx, "toggle", "move"))
            .flatten()
    }
    fn focusable(&self) -> bool {
        true
    }
    fn key(&mut self, cx: &mut Cx, _: Rect, key: &Key) -> Option<Response> {
        self.switch.key(cx, "toggle", "move", key)
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

// ── Флажок ──────────────────────────────────────────────────────────────

/// Флажок с подписью: щёлкнуть можно и по подписи.
pub struct Checkbox {
    switch: Switch,
    label: String,
    layout: Option<Layout<Rgba>>,
}

impl Checkbox {
    pub fn new(id: &str, label: &str, on: bool) -> Self {
        Self {
            switch: Switch::new(id, on),
            label: label.into(),
            layout: None,
        }
    }

    pub fn is_on(&self) -> bool {
        self.switch.on
    }

    pub fn set(&mut self, on: bool) {
        self.switch.on = on;
        self.switch.shown = Tween::new(if on { 1.0 } else { 0.0 });
    }

    fn ensure(&mut self, cx: &mut Cx) -> &Layout<Rgba> {
        let color = cx.theme.colors.text;
        self.layout
            .get_or_insert_with(|| cx.text(&self.label, color))
    }

    fn side(cx: &Cx) -> f64 {
        f64::from(cx.theme.font.size) + 2.0
    }
}

impl Widget for Checkbox {
    fn kind(&self) -> &'static str {
        "checkbox"
    }
    fn id(&self) -> &str {
        &self.switch.id
    }
    fn theme_changed(&mut self) {
        self.layout = None;
    }
    fn measure(&mut self, cx: &mut Cx) -> (f64, f64) {
        let side = Self::side(cx);
        let gap = cx.theme.shape.padding;
        let layout = self.ensure(cx);
        (
            side + gap + f64::from(layout.width().ceil()),
            side.max(f64::from(layout.height().ceil())),
        )
    }
    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, rect: Rect) {
        let side = Self::side(cx);
        let gap = cx.theme.shape.padding;
        let c = cx.theme.colors.clone();
        let t = self.switch.shown.value(cx.now).clamp(0.0, 1.0);
        let hover = self.switch.hover.value(cx.now);
        let y = rect.y0 + (rect.height() - side) / 2.0;
        let rbox = Rect::new(rect.x0, y, rect.x0 + side, y + side);
        let radius = (cx.theme.shape.radius / 2.0).min(side / 3.0);
        painter.fill(
            rbox,
            radius,
            c.surface.mix(c.surface_hover, hover).mix(c.accent, t),
        );
        painter.stroke(
            rbox.inset(-0.5),
            radius,
            1.0,
            c.surface_pressed.mix(c.accent, t),
        );
        if t > 0.0 {
            // Галочка дорисовывается вместе с анимацией.
            let a = Point::new(rbox.x0 + side * 0.25, rbox.y0 + side * 0.52);
            let b = Point::new(rbox.x0 + side * 0.43, rbox.y0 + side * 0.7);
            let e = Point::new(rbox.x0 + side * 0.77, rbox.y0 + side * 0.32);
            let first = (t * 2.0).min(1.0);
            let second = (t * 2.0 - 1.0).max(0.0);
            let mut points = vec![a, a.lerp(b, first)];
            if second > 0.0 {
                points.push(b.lerp(e, second));
            }
            painter.polyline(&points, 2.0, c.accent_text);
        }
        let layout = self.ensure(cx);
        let ty = rect.y0 + (rect.height() - f64::from(layout.height())) / 2.0;
        painter.text(layout, rect.x0 + side + gap, ty);
    }
    fn input(&mut self, cx: &mut Cx, rect: Rect, input: Input) -> Option<Response> {
        self.switch.input(cx, "checkbox", "check", rect, input)
    }
    fn animating(&mut self, now: Duration) -> bool {
        self.switch.animating(now)
    }
    fn access(&self, rect: Rect) -> Node {
        self.switch.access(Role::CheckBox, &self.label, rect)
    }
    fn action(&mut self, cx: &mut Cx, request: &ActionRequest) -> Option<Response> {
        (request.action == Action::Click)
            .then(|| self.switch.flip(cx, "checkbox", "check"))
            .flatten()
    }
    fn focusable(&self) -> bool {
        true
    }
    fn key(&mut self, cx: &mut Cx, _: Rect, key: &Key) -> Option<Response> {
        self.switch.key(cx, "checkbox", "check", key)
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{theme::Theme, ui::Ui};

    const T: Duration = Duration::ZERO;

    fn ui() -> Ui {
        let mut ui = Ui::new(Theme::default(), "test");
        ui.push(Toggle::new("wifi", "Wi-Fi", false))
            .push(Checkbox::new("remember", "Запомнить", true));
        ui.resize(400.0, 40.0);
        ui
    }

    #[test]
    fn click_and_keys_flip_them() {
        let mut ui = ui();
        let nodes = ui.access_tree(T).nodes;
        let center = |i: usize| {
            let b = nodes[i].1.bounds().unwrap();
            Point::new((b.x0 + b.x1) / 2.0, (b.y0 + b.y1) / 2.0)
        };
        let (toggle, check) = (center(0), center(1));
        ui.pointer(Input::Enter(toggle), T);
        ui.pointer(Input::Press(toggle), T);
        let out = ui.pointer(Input::Release(toggle), T);
        assert_eq!(out, vec![("wifi".into(), Response::Toggled(true))]);
        assert!(ui.animating(Duration::from_millis(1)), "едет");

        // Щелчок отдал фокус переключателю — до флажка один Tab.
        ui.keyboard_focus(true, T);
        ui.key(&Key::new(KeyName::Tab), T);
        let out = ui.key(&Key::new(KeyName::Space), T);
        assert_eq!(out, vec![("remember".into(), Response::Toggled(false))]);
        // Нажали на флажке, отпустили мимо — не считается.
        ui.pointer(Input::Press(check), T);
        assert!(
            ui.pointer(Input::Release(Point::new(399.0, 39.0)), T)
                .is_empty()
        );
        assert!(!ui.get_mut::<Checkbox>("remember").unwrap().is_on());
    }

    #[test]
    fn screen_reader_sees_state() {
        let mut ui = ui();
        let nodes = ui.access_tree(T).nodes;
        assert_eq!(nodes[0].1.role(), Role::Switch);
        assert_eq!(nodes[0].1.toggled(), Some(Toggled::False));
        assert_eq!(nodes[1].1.toggled(), Some(Toggled::True));
    }
}
