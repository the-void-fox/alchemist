//! Столы монитора: римские цифры (или арабские, или точки). Показанный —
//! цветом текста и чертой снизу; черта едет к новому столу. Стол с окнами —
//! приглушённым, пустой — бледным. Щелчок — перейти, колесо — соседний.

use std::{any::Any, time::Duration};

use accesskit::{Action, ActionRequest, Node, Role};
use mercurius::{
    paint::Painter,
    text::TextStyle,
    theme::Rgba,
    widget::{Cx, Input, Response, Widget, bounds},
};
use parley::Layout;
use serde::Deserialize;
use transmutatio::Tween;
use vello_cpu::kurbo::{Point, Rect};

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Style {
    #[default]
    Roman,
    Arabic,
    /// Квадратики, без цифр.
    Dots,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Desk {
    pub number: usize,
    pub windows: usize,
    pub shown: bool,
}

pub struct Workspaces {
    id: String,
    style: Style,
    desks: Vec<Desk>,
    /// Монитор в фокусе: черта ярче.
    focused: bool,
    layouts: Vec<Option<Layout<Rgba>>>,
    hover: Option<usize>,
    pressed: Option<usize>,
    /// Где черта: индекс показанного, дробный — пока едет.
    bar: Tween,
    placed: bool,
}

const ITEM: f64 = 28.0;

impl Workspaces {
    pub fn new(id: &str, style: Style) -> Self {
        Self {
            id: id.into(),
            style,
            desks: Vec::new(),
            focused: false,
            layouts: Vec::new(),
            hover: None,
            pressed: None,
            bar: Tween::new(0.0),
            placed: false,
        }
    }

    /// Новые столы. `false` — всё как было: перерисовывать нечего.
    pub fn set(
        &mut self,
        desks: Vec<Desk>,
        focused: bool,
        now: Duration,
        motion: &transmutatio::Motion,
    ) -> bool {
        if desks == self.desks && focused == self.focused {
            return false;
        }
        let shown = desks.iter().position(|d| d.shown);
        self.layouts = vec![None; desks.len()];
        self.desks = desks;
        self.focused = focused;
        if let Some(i) = shown {
            if self.placed {
                self.bar.go(i as f64, motion, now);
            } else {
                self.bar = Tween::new(i as f64);
                self.placed = true;
            }
        }
        true
    }

    fn at(&self, rect: Rect, p: Point) -> Option<usize> {
        if !rect.contains(p) {
            return None;
        }
        let i = ((p.x - rect.x0) / ITEM).floor();
        (i >= 0.0 && (i as usize) < self.desks.len()).then_some(i as usize)
    }

    fn name(&self, number: usize) -> String {
        match self.style {
            Style::Roman => roman(number),
            Style::Arabic => number.to_string(),
            Style::Dots => String::new(),
        }
    }
}

/// Римская запись: столы редко больше двадцати, но мало ли.
pub fn roman(mut n: usize) -> String {
    if n == 0 || n >= 4000 {
        return n.to_string();
    }
    let table = [
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ];
    let mut out = String::new();
    for (value, digits) in table {
        while n >= value {
            out.push_str(digits);
            n -= value;
        }
    }
    out
}

impl Widget for Workspaces {
    fn kind(&self) -> &'static str {
        "workspaces"
    }
    fn id(&self) -> &str {
        &self.id
    }
    fn theme_changed(&mut self) {
        self.layouts.iter_mut().for_each(|l| *l = None);
    }
    fn smooth_size(&self) -> bool {
        // Стол появился или пропал — соседи сдвигаются плавно.
        true
    }
    fn measure(&mut self, _: &mut Cx) -> (f64, f64) {
        (ITEM * self.desks.len() as f64, 20.0)
    }
    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, rect: Rect) {
        let c = cx.theme.colors.clone();
        for i in 0..self.desks.len() {
            if self.layouts[i].is_some() || self.style == Style::Dots {
                continue;
            }
            let d = &self.desks[i];
            let color = if d.shown {
                c.text
            } else if d.windows > 0 {
                c.text_muted
            } else {
                c.text_faint
            };
            let name = self.name(d.number);
            self.layouts[i] = Some(cx.styled(&name, TextStyle::LABEL.scale(1.1), color));
        }
        let mid = rect.center().y;
        for (i, d) in self.desks.iter().enumerate() {
            let cell = Rect::new(
                rect.x0 + i as f64 * ITEM,
                rect.y0,
                rect.x0 + (i + 1) as f64 * ITEM,
                rect.y1,
            );
            if self.hover == Some(i) && !d.shown {
                painter.fill(cell, cx.theme.shape.radius, c.surface_hover);
            }
            match &self.layouts.get(i).and_then(Option::as_ref) {
                Some(l) => {
                    let (w, h) = (f64::from(l.width()), f64::from(l.height()));
                    painter.text(l, cell.center().x - w / 2.0, mid - h / 2.0);
                }
                None => {
                    // Точки: показанный — залитый квадрат, с окнами — рамка.
                    let s = if d.shown { 6.0 } else { 5.0 };
                    let dot = Rect::from_center_size(cell.center(), (s, s));
                    if d.shown {
                        painter.fill(dot, 0.0, c.text);
                    } else if d.windows > 0 {
                        painter.fill(dot, 0.0, c.text_muted);
                    } else {
                        painter.stroke(dot.inset(-0.5), 0.0, 1.0, c.line);
                    }
                }
            }
        }
        if self.desks.iter().any(|d| d.shown) {
            let at = self.bar.value(cx.now);
            let x = rect.x0 + at * ITEM + ITEM / 2.0;
            let color = if self.focused { c.text } else { c.line_strong };
            painter.fill(
                Rect::new(x - 6.0, rect.y1 - 2.0, x + 6.0, rect.y1 - 1.0),
                0.0,
                color,
            );
        }
    }
    fn input(&mut self, _: &mut Cx, rect: Rect, input: Input) -> Option<Response> {
        match input {
            Input::Enter(p) | Input::Move(p) => self.hover = self.at(rect, p),
            Input::Leave => {
                self.hover = None;
                self.pressed = None;
            }
            Input::Press(p) => self.pressed = self.at(rect, p),
            Input::Release(p) => {
                let i = self
                    .pressed
                    .take()
                    .filter(|&i| Some(i) == self.at(rect, p))?;
                return Some(Response::Selected(self.desks[i].number));
            }
            Input::Scroll(steps) => return Some(Response::Changed(steps)),
        }
        None
    }
    fn animating(&mut self, now: Duration) -> bool {
        self.bar.moving(now)
    }
    fn access(&self, rect: Rect) -> Node {
        let mut node = Node::new(Role::TabList);
        node.set_label("Столы");
        node.set_bounds(bounds(rect));
        node
    }
    fn access_children(&self, rect: Rect) -> Vec<Node> {
        self.desks
            .iter()
            .enumerate()
            .map(|(i, d)| {
                let mut node = Node::new(Role::Tab);
                node.set_label(format!("Стол {}", d.number));
                node.set_selected(d.shown);
                node.add_action(Action::Click);
                node.set_bounds(bounds(Rect::new(
                    rect.x0 + i as f64 * ITEM,
                    rect.y0,
                    rect.x0 + (i + 1) as f64 * ITEM,
                    rect.y1,
                )));
                node
            })
            .collect()
    }
    fn child_action(
        &mut self,
        _: &mut Cx,
        child: usize,
        request: &ActionRequest,
    ) -> Option<Response> {
        let d = self.desks.get(child)?;
        (request.action == Action::Click).then_some(Response::Selected(d.number))
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roman_numerals() {
        let r: Vec<String> = [1, 4, 9, 10, 14, 40, 1999].map(roman).to_vec();
        assert_eq!(r, ["I", "IV", "IX", "X", "XIV", "XL", "MCMXCIX"]);
        assert_eq!(roman(0), "0");
    }
}
