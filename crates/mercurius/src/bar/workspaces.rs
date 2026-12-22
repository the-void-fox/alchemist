//! Столы монитора: римские цифры (или арабские, или точки), каждая своей
//! ширины. Показанный — ярким и чертой снизу во всю цифру; черта едет к
//! новому столу, на ходу меняя ширину. Стол с окнами — приглушённым, пустой
//! — бледным. Щелчок — перейти, колесо — соседний.

use std::{any::Any, time::Duration};

use accesskit::{Action, ActionRequest, Node, Role};
use mercurius::{
    paint::Painter,
    text::TextStyle,
    theme::Rgba,
    widget::{Cx, Grow, Input, Response, Scroll, Wheel, Widget, bounds},
};
use parley::Layout;
use serde::Deserialize;
use transmutatio::Tween;
use vello_cpu::kurbo::{Point, Rect};

use super::cell::hover_rect;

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
    /// Ширина каждой цифры; пусто — ещё не верстали.
    widths: Vec<f64>,
    /// Половина промежутка до соседних модулей.
    pad: f64,
    hover: Option<usize>,
    pressed: Option<usize>,
    /// Где черта: индекс показанного, дробный — пока едет.
    bar: Tween,
    placed: bool,
}

/// Между цифрами.
const GAP: f64 = 14.0;
/// Квадратик вместо цифры.
const DOT: f64 = 6.0;
/// Черта под показанным: от середины высоты ряда.
const UNDERLINE: f64 = 11.0;

impl Workspaces {
    pub fn new(id: &str, style: Style) -> Self {
        Self {
            id: id.into(),
            style,
            desks: Vec::new(),
            focused: false,
            layouts: Vec::new(),
            widths: Vec::new(),
            pad: GAP / 2.0,
            hover: None,
            pressed: None,
            bar: Tween::new(0.0),
            placed: false,
        }
    }

    /// Поле слева и справа — половина промежутка до соседа.
    pub fn pad(mut self, pad: f64) -> Self {
        self.pad = pad;
        self
    }

    /// Есть что показать?
    pub fn visible(&self) -> bool {
        !self.desks.is_empty()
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

    /// Сверстать цифры, которых ещё нет.
    fn ensure(&mut self, cx: &mut Cx) {
        if self.style == Style::Dots {
            self.widths = vec![DOT; self.desks.len()];
            return;
        }
        if self.widths.len() == self.desks.len() && self.layouts.iter().all(Option::is_some) {
            return;
        }
        for i in 0..self.desks.len() {
            if self.layouts[i].is_some() {
                continue;
            }
            let c = &cx.theme.colors;
            let d = &self.desks[i];
            let color = if d.shown {
                c.text_strong
            } else if d.windows > 0 {
                c.text_muted
            } else {
                c.text_faint
            };
            let name = self.name(d.number);
            self.layouts[i] = Some(cx.styled(&name, TextStyle::MONO, color));
        }
        self.widths = (self.layouts.iter().flatten())
            .map(|l| f64::from(l.width()).round())
            .collect();
    }

    /// Где каждая цифра: начало и ширина, от левого края.
    fn spans(&self) -> Vec<(f64, f64)> {
        let mut x = self.pad;
        (self.widths.iter())
            .map(|&w| {
                let span = (x, w);
                x += w + GAP;
                span
            })
            .collect()
    }

    /// Место под щелчок у каждого стола: до середины промежутка с соседом,
    /// у крайних — до края.
    fn zones(&self, rect: Rect) -> Vec<Rect> {
        let spans = self.spans();
        let last = spans.len().saturating_sub(1);
        (spans.iter().enumerate())
            .map(|(i, &(x, w))| {
                let x0 = if i == 0 { 0.0 } else { x - GAP / 2.0 };
                let x1 = if i == last {
                    rect.width()
                } else {
                    x + w + GAP / 2.0
                };
                Rect::new(rect.x0 + x0, rect.y0, rect.x0 + x1.max(x0), rect.y1)
            })
            .collect()
    }

    /// Черта, когда она на `at`-м столе (дробное — между двумя): начало и
    /// ширина.
    fn underline(&self, at: f64) -> Option<(f64, f64)> {
        let spans = self.spans();
        let last = spans.len().checked_sub(1)?;
        let at = at.clamp(0.0, last as f64);
        let (a, b) = (spans[at.floor() as usize], spans[at.ceil() as usize]);
        let t = at.fract();
        Some((a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t))
    }

    fn at(&self, rect: Rect, p: Point) -> Option<usize> {
        self.zones(rect).iter().position(|zone| zone.contains(p))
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
    fn grow(&self) -> Grow {
        Grow::Y
    }
    fn measure(&mut self, cx: &mut Cx) -> (f64, f64) {
        self.ensure(cx);
        let Some((x, w)) = self.spans().last().copied() else {
            return (0.0, 20.0);
        };
        ((x + w + self.pad).ceil(), 20.0)
    }
    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, rect: Rect) {
        self.ensure(cx);
        let c = &cx.theme.colors;
        let mid = rect.center().y;
        let zones = self.zones(rect);
        for (i, (d, (x, w))) in self.desks.iter().zip(self.spans()).enumerate() {
            if self.hover == Some(i) && !d.shown {
                let zone = hover_rect(zones[i]);
                painter.fill(zone, cx.theme.shape.radius, c.surface_hover);
            }
            let x = rect.x0 + x;
            match &self.layouts.get(i).and_then(Option::as_ref) {
                Some(l) => painter.text(l, x, mid - f64::from(l.height()) / 2.0),
                None => {
                    // Точки: показанный — залитый квадрат, с окнами — рамка.
                    let s = if d.shown { w } else { w - 1.0 };
                    let dot = Rect::from_center_size((x + w / 2.0, mid), (s, s));
                    if d.shown {
                        painter.fill(dot, 0.0, c.text_strong);
                    } else if d.windows > 0 {
                        painter.fill(dot, 0.0, c.text_muted);
                    } else {
                        painter.stroke(dot.inset(-0.5), 0.0, 1.0, c.line);
                    }
                }
            }
        }
        if self.desks.iter().any(|d| d.shown)
            && let Some((x, w)) = self.underline(self.bar.value(cx.now))
        {
            let color = if self.focused {
                c.text_strong
            } else {
                c.line_strong
            };
            let (x, y) = (rect.x0 + x, (mid + UNDERLINE).min(rect.y1 - 1.0));
            painter.fill(Rect::new(x, y, x + w, y + 1.0), 0.0, color);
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
            Input::Scroll(Scroll { steps, .. }) => return Some(Response::Changed(steps)),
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
        (self.desks.iter().zip(self.zones(rect)))
            .map(|(d, zone)| {
                let mut node = Node::new(Role::Tab);
                node.set_label(format!("Стол {}", d.number));
                node.set_selected(d.shown);
                node.add_action(Action::Click);
                node.set_bounds(bounds(zone));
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
    fn wheel(&self) -> Wheel {
        Wheel::Value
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

    /// Столы с цифрами шириной 9, 18 и 27 точек, поле — 8.
    fn desks() -> Workspaces {
        let mut ws = Workspaces::new("ws", Style::Roman).pad(8.0);
        ws.widths = vec![9.0, 18.0, 27.0];
        ws.desks = (1..=3)
            .map(|number| Desk {
                number,
                windows: 0,
                shown: number == 1,
            })
            .collect();
        ws
    }

    #[test]
    fn underline_takes_the_width_of_its_numeral() {
        let ws = desks();
        assert_eq!(ws.underline(0.0), Some((8.0, 9.0)));
        assert_eq!(ws.underline(1.0), Some((31.0, 18.0)));
        // На полпути — между ними и шириной тоже посередине.
        assert_eq!(ws.underline(0.5), Some((19.5, 13.5)));
        // Стол исчез, пока черта ехала к нему, — остаётся на последнем.
        assert_eq!(ws.underline(7.0), Some((63.0, 27.0)));
        assert_eq!(Workspaces::new("ws", Style::Roman).underline(0.0), None);
    }

    #[test]
    fn clicks_find_the_desk_without_gaps() {
        let ws = desks();
        let rect = Rect::new(100.0, 6.0, 100.0 + 98.0, 34.0);
        let at = |x: f64| ws.at(rect, Point::new(x, 7.0));
        assert_eq!(at(100.0), Some(0), "поле слева — тоже первый");
        assert_eq!((at(123.9), at(124.1)), (Some(0), Some(1)), "пополам");
        assert_eq!(at(197.0), Some(2));
        assert_eq!(at(198.5), None);
    }
}
